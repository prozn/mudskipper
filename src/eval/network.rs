//! The **Network**'s weights, parsed at compile time.
//!
//! The file is bullet's `quantised.bin` for a `(768 → HIDDEN)x2 → 1` network: `i16`
//! values, little-endian, in the order feature weights, feature biases, output weights,
//! output bias, then padding to a multiple of 64 bytes. The feature weights are
//! column-major, so each input feature's `HIDDEN` weights are stored together.

use crate::chess::Square;

/// Neurons in the hidden layer, per perspective. A multiple of 32, so that every row of
/// `HIDDEN` `i16`s fills whole 64-byte cache lines.
pub const HIDDEN: usize = 512;

/// Input features per perspective: 2 colours × 6 piece types × 64 squares.
pub const INPUTS: usize = 768;

/// Each occupied square activates one feature per perspective, even in composed positions.
const MAX_ACTIVE_FEATURES: i32 = Square::ALL.len() as i32;

/// The quantisation of the feature weights and biases, and the top of the activation's
/// clamp.
pub const QA: i16 = 255;

/// The quantisation of the output weights.
pub const QB: i32 = 64;

/// Training clips output weights to ±1.98, or ±127 after quantisation by `QB`.
pub(super) const MAX_OUTPUT_WEIGHT: i16 = 127;

/// Centipawns per unit of the network's float output; the trainer's `eval_scale`.
pub const SCALE: i32 = 118;

const _: () = assert!(HIDDEN.is_multiple_of(32), "HIDDEN must be a multiple of 32");

/// The `i16` values in the network file, before padding.
const VALUES: usize = INPUTS * HIDDEN + HIDDEN + 2 * HIDDEN + 1;

/// The network file's size: its values padded to a multiple of 64 bytes.
const FILE_SIZE: usize = (VALUES * 2).next_multiple_of(64);

/// The network file named by `EVALFILE`, which `.cargo/config.toml` points at
/// `networks/default.bin` unless the environment sets it.
const FILE: &[u8; FILE_SIZE] = {
    const BYTES: &[u8] = include_bytes!(env!("EVALFILE"));
    assert!(
        BYTES.len() == FILE_SIZE,
        "the network file named by EVALFILE has the wrong size for HIDDEN"
    );
    match BYTES.first_chunk() {
        Some(file) => file,
        None => unreachable!(),
    }
};

/// The parsed weights live in read-only pages shared by engine processes.
#[expect(
    long_running_const_eval,
    reason = "decoding and checking nearly 400,000 weights at compile time"
)]
pub(super) static NETWORK: Network = Network::parse(FILE);

/// One cache-line-aligned row. Tests exercise the output layer at several widths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, align(64))]
pub(super) struct Row<const N: usize = HIDDEN>(pub(super) [i16; N]);

impl Row {
    const ZERO: Self = Self([0; HIDDEN]);
}

/// The weights of a `(768 → HIDDEN)x2 → 1` network.
#[derive(Debug)]
pub(super) struct Network {
    /// Each input feature's weights into the hidden layer.
    pub(super) feature_weights: [Row; INPUTS],
    pub(super) feature_bias: Row,
    /// Output weights for the side to move's half of the hidden layer, then the other
    /// side's.
    pub(super) output_weights: [Row; 2],
    pub(super) output_bias: i16,
}

impl Network {
    /// Parses a network file of exactly [`FILE_SIZE`] bytes.
    const fn parse(file: &[u8; FILE_SIZE]) -> Self {
        let (values, _) = file.as_chunks::<2>();
        let mut offset = 0;
        #[expect(
            clippy::large_stack_arrays,
            reason = "parsed at compile time except in tests, which use a larger stack"
        )]
        let mut network = Self {
            feature_weights: [Row::ZERO; INPUTS],
            feature_bias: Row::ZERO,
            output_weights: [Row::ZERO; 2],
            output_bias: 0,
        };
        let max_weight = read_rows(values, &mut offset, &mut network.feature_weights);
        let max_bias = read_rows(
            values,
            &mut offset,
            std::slice::from_mut(&mut network.feature_bias),
        );
        // Moves remove pieces before adding replacements, so the same bound
        // covers every intermediate sum.
        assert!(
            MAX_ACTIVE_FEATURES * max_weight + max_bias <= i16::MAX as i32,
            "feature weights and biases may overflow an accumulator (64 × max |weight| + max |bias| must be at most 32767)"
        );
        let max_output = read_rows(values, &mut offset, &mut network.output_weights);
        assert!(
            max_output <= MAX_OUTPUT_WEIGHT as i32,
            "output weight magnitude exceeds the training limit of 127"
        );
        network.output_bias = i16::from_le_bytes(values[offset]);
        network
    }
}

/// Reads consecutive rows and returns the largest magnitude for the bounds check.
const fn read_rows(values: &[[u8; 2]], offset: &mut usize, rows: &mut [Row]) -> i32 {
    let mut largest = 0;
    let mut i = 0;
    while i < rows.len() {
        let mut j = 0;
        while j < HIDDEN {
            let value = i16::from_le_bytes(values[*offset]);
            *offset += 1;
            rows[i].0[j] = value;
            let magnitude = (value as i32).abs();
            if magnitude > largest {
                largest = magnitude;
            }
            j += 1;
        }
        i += 1;
    }
    largest
}

#[cfg(test)]
mod tests {
    use super::*;

    // Parsing by value needs room for the 771 KiB network and its temporaries.
    fn parse_on_large_stack(bytes: Vec<u8>) {
        let result = std::thread::Builder::new()
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                Network::parse(bytes.as_slice().try_into().unwrap());
            })
            .unwrap()
            .join();
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    }

    #[test]
    #[should_panic(expected = "output weight magnitude exceeds the training limit of 127")]
    fn rejects_an_output_weight_beyond_the_training_limit() {
        let mut bytes = FILE.to_vec();
        let offset = 2 * (INPUTS + 1) * HIDDEN;
        bytes[offset..offset + 2].copy_from_slice(&(-128_i16).to_le_bytes());
        parse_on_large_stack(bytes);
    }

    #[test]
    #[should_panic(expected = "may overflow an accumulator")]
    fn rejects_feature_weights_that_can_overflow_an_accumulator() {
        let mut bytes = FILE.to_vec();
        bytes[..2].copy_from_slice(&i16::MIN.to_le_bytes());
        parse_on_large_stack(bytes);
    }

    #[test]
    fn the_file_is_read_in_bullets_order() {
        let network = &NETWORK;
        let value = |index: usize| i16::from_le_bytes([FILE[2 * index], FILE[2 * index + 1]]);
        assert_eq!(network.feature_weights.len(), INPUTS);
        assert_eq!(network.feature_weights[1].0[0], value(HIDDEN));
        assert_eq!(
            network.feature_weights[INPUTS - 1].0[HIDDEN - 1],
            value(INPUTS * HIDDEN - 1)
        );
        assert_eq!(network.feature_bias.0[0], value(INPUTS * HIDDEN));
        assert_eq!(network.output_weights[1].0[0], value((INPUTS + 2) * HIDDEN));
        assert_eq!(network.output_bias, value(VALUES - 1));
    }
}
