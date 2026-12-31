//! The output layer, with the squared clamped activation (`SCReLU`).
//!
//! An x86-64 build that targets AVX2 (`CPU=native` on a CPU that has it, for example)
//! computes it with AVX2 intrinsics; every other build uses the scalar code. Both give the
//! same sum.

use super::network::{MAX_OUTPUT_WEIGHT, QA, QB, Row, SCALE};

/// Number of terms per partial sum, rounded down to a power of two.
/// At the training limit, 256 × 255² × 127 = 2,114,092,800.
const I32_TERMS: usize = 256;
const _: () = {
    // Both paths multiply by the weight first. At the training limit that
    // product fits in i16 (255 × 127 = 32,385), whereas 255² does not.
    let product = QA as i32 * MAX_OUTPUT_WEIGHT as i32;
    assert!(
        product <= i16::MAX as i32,
        "QA times MAX_OUTPUT_WEIGHT must fit in i16"
    );
    assert!(
        I32_TERMS as i64 * QA as i64 * product as i64 <= i32::MAX as i64,
        "I32_TERMS saturated SCReLU terms must fit in i32"
    );
};

/// Evaluates both perspectives in centipawns, truncating towards zero at each division.
pub(super) fn evaluate<const N: usize>(
    us: &Row<N>,
    them: &Row<N>,
    weights: &[Row<N>; 2],
    bias: i16,
) -> i32 {
    // Folding the combined eight AVX2 lanes to four leaves N / 2 terms per lane.
    const {
        assert!(
            N.is_multiple_of(32),
            "SCReLU width must be a multiple of 32"
        );
        assert!(
            N <= 2 * I32_TERMS,
            "SCReLU width exceeds the safe AVX2 reduction limit"
        );
    }
    let sum = sum([us, them], weights);
    let output = sum / i64::from(QA) + i64::from(bias);
    // At width 512 the biased magnitude is at most 33,195,008 before scaling.
    (output * i64::from(SCALE) / (i64::from(QA) * i64::from(QB))) as i32
}

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
use avx2::sum;
#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
use scalar::sum;

// An AVX2 build uses the scalar code only to test the intrinsics against.
#[cfg(any(test, not(all(target_arch = "x86_64", target_feature = "avx2"))))]
mod scalar {
    use crate::eval::network::{QA, Row};

    pub(super) fn sum<const N: usize>(values: [&Row<N>; 2], weights: &[Row<N>; 2]) -> i64 {
        dot(values[0], &weights[0]) + dot(values[1], &weights[1])
    }

    /// The dot product of `weights` with the squared clamped activation of `values`,
    /// scaled by `QA² · QB`.
    fn dot<const N: usize>(values: &Row<N>, weights: &Row<N>) -> i64 {
        // Keep the inner reduction in i32 so it can vectorise, then widen
        // before adding chunks.
        values
            .0
            .chunks(super::I32_TERMS)
            .zip(weights.0.chunks(super::I32_TERMS))
            .map(|(values, weights)| {
                let sum: i32 = values
                    .iter()
                    .zip(weights)
                    .map(|(&value, &weight)| {
                        let value = value.clamp(0, QA);
                        i32::from(value * weight) * i32::from(value)
                    })
                    .sum();
                i64::from(sum)
            })
            .sum()
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
mod avx2 {
    //! In a native build on Zen 3, rustc 1.99 vectorised the scalar code with 128-bit
    //! registers only; these intrinsics use all 256 bits.
    #![expect(
        unsafe_code,
        reason = "loading vectors and entering AVX2 code are unsafe"
    )]
    #![deny(unsafe_op_in_unsafe_fn)]

    use std::arch::x86_64::{
        __m256i, _mm_add_epi32, _mm_cvtsi128_si32, _mm_extract_epi32, _mm_shuffle_epi32,
        _mm256_add_epi32, _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_loadu_si256,
        _mm256_madd_epi16, _mm256_max_epi16, _mm256_min_epi16, _mm256_mullo_epi16,
        _mm256_set1_epi16, _mm256_setzero_si256,
    };

    use crate::eval::network::{QA, Row};

    /// The `i16` values in one 256-bit vector.
    const LANES: usize = 16;

    /// The `_mm_shuffle_epi32` mask that swaps a vector's upper and lower pairs of `i32`s.
    const SWAP_PAIRS: i32 = 0b01_00_11_10;

    /// Combine perspectives before reducing the eight lanes, each holding at most
    /// 128 terms at width 512.
    pub(super) fn sum<const N: usize>(values: [&Row<N>; 2], weights: &[Row<N>; 2]) -> i64 {
        // SAFETY: this module is compiled only when the whole build targets AVX2.
        unsafe {
            let us = dot(values[0], &weights[0]);
            let them = dot(values[1], &weights[1]);
            horizontal_sum::<N>(_mm256_add_epi32(us, them))
        }
    }

    #[target_feature(enable = "avx2")]
    fn dot<const N: usize>(values: &Row<N>, weights: &Row<N>) -> __m256i {
        let zero = _mm256_setzero_si256();
        let qa = _mm256_set1_epi16(QA);
        let mut sums = zero;
        // N is a multiple of 32, so neither row has a remainder.
        let (values, _) = values.0.as_chunks::<LANES>();
        let (weights, _) = weights.0.as_chunks::<LANES>();
        for (value, weight) in values.iter().zip(weights) {
            let value = _mm256_min_epi16(_mm256_max_epi16(load(value), zero), qa);
            let product = _mm256_mullo_epi16(value, load(weight));
            sums = _mm256_add_epi32(sums, _mm256_madd_epi16(value, product));
        }
        sums
    }

    #[target_feature(enable = "avx2")]
    fn load(lanes: &[i16; LANES]) -> __m256i {
        // SAFETY: `lanes` is 32 readable bytes, and the load needs no alignment.
        unsafe { _mm256_loadu_si256(lanes.as_ptr().cast()) }
    }

    /// The sum of the eight `i32`s in `sums`.
    #[target_feature(enable = "avx2")]
    fn horizontal_sum<const N: usize>(sums: __m256i) -> i64 {
        let four = _mm_add_epi32(
            _mm256_castsi256_si128(sums),
            _mm256_extracti128_si256::<1>(sums),
        );
        // Each lane now holds at most 256 terms. Only the narrower networks
        // can take one more step before widening.
        if N <= super::I32_TERMS {
            let two = _mm_add_epi32(four, _mm_shuffle_epi32::<SWAP_PAIRS>(four));
            i64::from(_mm_cvtsi128_si32(two)) + i64::from(_mm_extract_epi32::<1>(two))
        } else {
            i64::from(_mm_cvtsi128_si32(four))
                + i64::from(_mm_extract_epi32::<1>(four))
                + i64::from(_mm_extract_epi32::<2>(four))
                + i64::from(_mm_extract_epi32::<3>(four))
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{evaluate, scalar};
    use crate::eval::network::{HIDDEN, MAX_OUTPUT_WEIGHT, QA, QB, Row, SCALE};

    fn reference<const N: usize>(values: &Row<N>, weights: &Row<N>) -> i128 {
        values
            .0
            .iter()
            .zip(&weights.0)
            .map(|(&v, &w)| i128::from(v).clamp(0, i128::from(QA)).pow(2) * i128::from(w))
            .sum()
    }

    fn check_output<const N: usize>(us: &Row<N>, them: &Row<N>, weights: &[Row<N>; 2], bias: i16) {
        let sum = reference(us, &weights[0]) + reference(them, &weights[1]);
        assert_eq!(
            i128::from(scalar::sum([us, them], weights)),
            sum,
            "scalar width {N}"
        );
        #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
        assert_eq!(
            i128::from(super::avx2::sum([us, them], weights)),
            sum,
            "AVX2 width {N}"
        );

        let expected = (sum / i128::from(QA) + i128::from(bias)) * i128::from(SCALE)
            / (i128::from(QA) * i128::from(QB));
        assert_eq!(
            i128::from(evaluate(us, them, weights, bias)),
            expected,
            "width {N}, sum {sum}, bias {bias}"
        );
    }

    #[test]
    fn extreme_inputs_match_wide_arithmetic() {
        check_extremes::<256>();
        check_extremes::<384>();
        check_extremes::<512>();
    }

    fn check_extremes<const N: usize>() {
        let full = Row([i16::MAX; N]);
        let off = Row([i16::MIN; N]);
        // Distinct pair sums in the last vector catch a dropped or repeated lane
        // in the horizontal reduction, even when the rest of the row saturates.
        let mut uneven = full;
        uneven.0[N - 8..].copy_from_slice(&[1, 0, 2, 0, 3, 0, 4, 0]);
        for weight in [-MAX_OUTPUT_WEIGHT, MAX_OUTPUT_WEIGHT] {
            let row = Row([weight; N]);
            let opposite = Row([-weight; N]);
            for bias in [i16::MIN, i16::MAX] {
                check_output(&full, &full, &[row, row], bias);
                check_output(&full, &off, &[row, opposite], bias);
                check_output(&off, &full, &[row, opposite], bias);
                check_output(&full, &full, &[row, opposite], bias);
                check_output(&uneven, &full, &[row, opposite], bias);
            }
        }
    }

    #[test]
    fn divisions_truncate_towards_zero_after_combining_perspectives() {
        let mut us = Row([0; HIDDEN]);
        let mut them = Row([0; HIDDEN]);
        them.0[0] = 174;
        for sign in [-1, 1] {
            let weights = [Row([sign; HIDDEN]); 2];
            // At scale 110 one centipawn requires 16320 / 110 ≈ 148.36.
            // Bias the combined result so 120 crosses that boundary and 119 does not.
            let bias = 29 * sign;
            // (18² + 174²) / 255 = 120. Dividing separately gives 119.
            us.0[0] = 18;
            assert_eq!(evaluate(&us, &them, &weights, bias), i32::from(sign));
            // (14² + 174²) / 255 truncates to 119. Deferring that division
            // until after scaling would give a whole centipawn.
            us.0[0] = 14;
            assert_eq!(evaluate(&us, &them, &weights, bias), 0);
        }
    }

    /// A row of `HIDDEN` values, each drawn from `value`.
    fn row(value: impl Strategy<Value = i16>) -> impl Strategy<Value = Row> {
        prop::collection::vec(value, HIDDEN)
            .prop_map(|values| Row(values.try_into().expect("the row has HIDDEN values")))
    }

    proptest! {
        #[test]
        fn mixed_inputs_match_wide_arithmetic(
            // Half the values lie in or near the clamp's range, half anywhere.
            values in prop::array::uniform2(row(prop_oneof![-32..=QA + 32, any::<i16>()])),
            weights in prop::array::uniform2(row(-MAX_OUTPUT_WEIGHT..=MAX_OUTPUT_WEIGHT)),
            bias in any::<i16>(),
        ) {
            check_output(&values[0], &values[1], &weights, bias);
        }
    }
}
