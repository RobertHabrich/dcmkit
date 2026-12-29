//! The quantization tables of the encoder (T.81 §A.3.4, §K.1), by a quality from 1 to 100.

/// The example for luminance, T.81 Table K.1: line after line of the vertical frequencies.
const LUMINANCE: [u8; 64] = [
    16, 11, 10, 16, 24, 40, 51, 61, //
    12, 12, 14, 19, 26, 58, 60, 55, //
    14, 13, 16, 24, 40, 57, 69, 56, //
    14, 17, 22, 29, 51, 87, 80, 62, //
    18, 22, 37, 56, 68, 109, 103, 77, //
    24, 35, 55, 64, 81, 104, 113, 92, //
    49, 64, 78, 87, 103, 121, 120, 101, //
    72, 92, 95, 98, 112, 100, 103, 99,
];

/// The example for chrominance, T.81 Table K.2.
const CHROMINANCE: [u8; 64] = [
    17, 18, 24, 47, 99, 99, 99, 99, //
    18, 21, 26, 66, 99, 99, 99, 99, //
    24, 26, 56, 99, 99, 99, 99, 99, //
    47, 66, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99, //
    99, 99, 99, 99, 99, 99, 99, 99,
];

/// The tables for luminance, which red, green and blue have as well, and for chrominance.
///
/// `quality` is on the scale that most encoders have: at 50 the elements are those of the examples,
/// below that they are multiplied by 50 / `quality`, and above by (100 - `quality`) / 50, so that they
/// are all 1 at 100. The factor is a whole number of percent. An element is from 1 to 255, as Baseline
/// has it (T.81 Table B.4).
pub(super) fn tables(quality: u8) -> [[u8; 64]; 2] {
    let quality = u32::from(quality.clamp(1, 100));
    let percent = if quality < 50 {
        5000 / quality
    } else {
        2 * (100 - quality)
    };
    [LUMINANCE, CHROMINANCE].map(|table| {
        table.map(|element| {
            let element = (u32::from(element) * percent + 50) / 100;
            u8::try_from(element).unwrap_or(u8::MAX).max(1)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{CHROMINANCE, LUMINANCE, tables};

    // Covers: REQ-CODEC-0006
    #[test]
    fn the_tables_are_the_examples_at_50_and_scaled_elsewhere() {
        assert_eq!(tables(50), [LUMINANCE, CHROMINANCE]);
        assert_eq!(tables(100), [[1; 64]; 2]);
        // Half, rounded up from the middle: 16 and 11.
        assert_eq!(tables(75)[0][..2], [8, 6]);
        // Twice, then 50 times but for those over 255.
        assert_eq!(tables(25)[1][..5], [34, 36, 48, 94, 198]);
        assert_eq!(tables(1), [[255; 64]; 2]);
        assert_eq!(tables(90)[0][..8], [3, 2, 2, 3, 5, 8, 10, 12]);
    }

    /// A higher quality never has a larger element.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_elements_fall_with_the_quality() {
        for quality in 1..100 {
            let (lower, higher) = (tables(quality), tables(quality + 1));
            let mut pairs = lower.iter().flatten().zip(higher.iter().flatten());
            assert!(pairs.all(|(lower, higher)| lower >= higher && *higher > 0));
        }
    }
}
