//! The output layer's dot product, with the squared clamped activation (`SCReLU`).
//!
//! An x86-64 build that targets AVX2 (`CPU=native` on a CPU that has it, for example)
//! computes it with AVX2 intrinsics; every other build uses the scalar code. Both give the
//! same sum.

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
pub(super) use avx2::dot;
#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
pub(super) use scalar::dot;

// An AVX2 build uses the scalar code only to test the intrinsics against.
#[cfg(any(test, not(all(target_arch = "x86_64", target_feature = "avx2"))))]
mod scalar {
    use crate::eval::network::{QA, Row};

    /// The dot product of `weights` with the squared clamped activation of `values`,
    /// scaled by `QA² · QB`.
    pub(in crate::eval) fn dot(values: &Row, weights: &Row) -> i32 {
        values
            .0
            .iter()
            .zip(&weights.0)
            .map(|(&value, &weight)| {
                let value = value.clamp(0, QA);
                // value · weight fits in an i16 because training clips the output weights
                // to ±1.98, so |weight| ≤ 127 and |value · weight| ≤ 32,385.
                i32::from(value * weight) * i32::from(value)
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
        __m256i, _mm_add_epi32, _mm_cvtsi128_si32, _mm_shuffle_epi32, _mm256_add_epi32,
        _mm256_castsi256_si128, _mm256_extracti128_si256, _mm256_loadu_si256, _mm256_madd_epi16,
        _mm256_max_epi16, _mm256_min_epi16, _mm256_mullo_epi16, _mm256_set1_epi16,
        _mm256_setzero_si256,
    };

    use crate::eval::network::{QA, Row};

    /// The `i16` values in one 256-bit vector.
    const LANES: usize = 16;

    /// The `_mm_shuffle_epi32` mask that swaps a vector's upper and lower pairs of `i32`s.
    const SWAP_PAIRS: i32 = 0b01_00_11_10;

    /// The `_mm_shuffle_epi32` mask that moves the second `i32` into the first's place.
    const SECOND_TO_FIRST: i32 = 0b00_00_00_01;

    /// The same sum as the scalar code's `dot`.
    pub(in crate::eval) fn dot(values: &Row, weights: &Row) -> i32 {
        // SAFETY: this module is compiled only when the whole build targets AVX2.
        unsafe { dot_avx2(values, weights) }
    }

    #[target_feature(enable = "avx2")]
    fn dot_avx2(values: &Row, weights: &Row) -> i32 {
        let zero = _mm256_setzero_si256();
        let qa = _mm256_set1_epi16(QA);
        let mut sums = zero;
        // HIDDEN is a multiple of 32, so neither row has a remainder.
        let (values, _) = values.0.as_chunks::<LANES>();
        let (weights, _) = weights.0.as_chunks::<LANES>();
        for (value, weight) in values.iter().zip(weights) {
            let value = _mm256_min_epi16(_mm256_max_epi16(load(value), zero), qa);
            // Multiplying by the weight before squaring keeps the product in an i16, for
            // the reason the scalar code gives.
            let product = _mm256_mullo_epi16(value, load(weight));
            sums = _mm256_add_epi32(sums, _mm256_madd_epi16(value, product));
        }
        horizontal_sum(sums)
    }

    #[target_feature(enable = "avx2")]
    fn load(lanes: &[i16; LANES]) -> __m256i {
        // SAFETY: `lanes` is 32 readable bytes, and the load needs no alignment.
        unsafe { _mm256_loadu_si256(lanes.as_ptr().cast()) }
    }

    /// The sum of the eight `i32`s in `sums`.
    #[target_feature(enable = "avx2")]
    fn horizontal_sum(sums: __m256i) -> i32 {
        let four = _mm_add_epi32(
            _mm256_castsi256_si128(sums),
            _mm256_extracti128_si256::<1>(sums),
        );
        let two = _mm_add_epi32(four, _mm_shuffle_epi32::<SWAP_PAIRS>(four));
        let one = _mm_add_epi32(two, _mm_shuffle_epi32::<SECOND_TO_FIRST>(two));
        _mm_cvtsi128_si32(one)
    }
}

#[cfg(all(test, target_arch = "x86_64", target_feature = "avx2"))]
mod tests {
    use proptest::prelude::*;

    use super::{avx2, scalar};
    use crate::eval::network::{HIDDEN, QA, Row};

    /// The largest output weight training allows: 1.98 · `QB`, rounded.
    const MAX_WEIGHT: i16 = 127;

    /// A row of `HIDDEN` values, each drawn from `value`.
    fn row(value: impl Strategy<Value = i16>) -> impl Strategy<Value = Row> {
        prop::collection::vec(value, HIDDEN)
            .prop_map(|values| Row(values.try_into().expect("the row has HIDDEN values")))
    }

    proptest! {
        #[test]
        fn avx2_and_scalar_agree(
            // Half the values lie in or near the clamp's range, half anywhere.
            values in row(prop_oneof![-32..=QA + 32, any::<i16>()]),
            weights in row(-MAX_WEIGHT..=MAX_WEIGHT),
        ) {
            prop_assert_eq!(avx2::dot(&values, &weights), scalar::dot(&values, &weights));
        }
    }

    #[test]
    fn avx2_and_scalar_agree_at_the_largest_sums() {
        for weight in [-MAX_WEIGHT, MAX_WEIGHT] {
            let (values, weights) = (Row([i16::MAX; HIDDEN]), Row([weight; HIDDEN]));
            assert_eq!(
                avx2::dot(&values, &weights),
                scalar::dot(&values, &weights),
                "every weight {weight}"
            );
        }
    }
}
