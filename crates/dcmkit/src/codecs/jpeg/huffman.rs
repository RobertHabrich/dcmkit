//! Huffman tables (T.81 Annex C).

/// A Huffman table: its codes by their length, and the value of each.
///
/// The codes are canonical: in the order of the table, each is the one before it plus 1, extended
/// with a 0 where it is longer. So with 0 after each to 16 bits, they divide the numbers from 0 on
/// into ranges, those of a length after those of the length below.
#[derive(Debug, Clone)]
pub(super) struct HuffmanTable {
    /// For each length from 0 to 16, where the range after its codes starts: at most 2^16.
    ends: [u32; 17],
    /// For each length, the place of its first code in `values`.
    firsts: [usize; 17],
    values: Vec<u8>,
}

/// A code of a [`HuffmanTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Code {
    /// The code, with 0 after it to 16 bits.
    pub(super) bits: u32,
    /// From 1 to 16.
    pub(super) length: u8,
    pub(super) value: u8,
}

impl HuffmanTable {
    /// The table with `counts` codes of each length from 1 to 16, for `values` in order, one for
    /// each code; `None` if there cannot be that many codes. A code of 1-bits only, which T.81
    /// Annex C reserves, is accepted.
    pub(super) fn new(counts: [u8; 16], values: &[u8]) -> Option<Self> {
        let (mut ends, mut firsts) = ([0; 17], [0; 17]);
        let (mut end, mut first) = (0, 0);
        for (length, count) in (1..).zip(counts) {
            firsts[length] = first;
            first += usize::from(count);
            end += u32::from(count) << (16 - length);
            ends[length] = end;
        }
        (end <= 1 << 16 && first == values.len()).then(|| Self {
            ends,
            firsts,
            values: values.to_vec(),
        })
    }

    /// The code that `bits` start with, `None` if there is none.
    pub(super) fn find(&self, bits: u16) -> Option<Code> {
        let bits = u32::from(bits);
        let length = (1..=16_u8).find(|length| bits < self.ends[usize::from(*length)])?;
        let start = self.ends[usize::from(length) - 1];
        let nth = (bits - start) >> (16 - length);
        let value = self.firsts[usize::from(length)] + usize::try_from(nth).ok()?;
        Some(Code {
            bits: start + (nth << (16 - length)),
            length,
            value: *self.values.get(value)?,
        })
    }

    /// All codes, in the order of the table.
    pub(super) fn codes(&self) -> impl Iterator<Item = Code> {
        let mut bits = 0;
        self.values.iter().enumerate().map(move |(at, value)| {
            // The last length that starts here or before: those after it have no codes up to here.
            let length = (1..=16_u8)
                .rev()
                .find(|length| self.firsts[usize::from(*length)] <= at)
                .unwrap_or(1);
            let code = Code {
                bits,
                length,
                value: *value,
            };
            bits += 1 << (16 - length);
            code
        })
    }
}

#[cfg(test)]
mod tests {
    use super::HuffmanTable;

    /// The table for luminance DC coefficients, T.81 Table K.3, whose codes are printed there.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_codes_are_those_of_annex_c() {
        let counts = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
        let values: Vec<u8> = (0..12).collect();
        let table = HuffmanTable::new(counts, &values).unwrap();
        let printed = [
            "00",
            "010",
            "011",
            "100",
            "101",
            "110",
            "1110",
            "11110",
            "111110",
            "1111110",
            "11111110",
            "111111110",
        ];
        assert_eq!(table.codes().count(), printed.len());
        for ((value, text), code) in (0..).zip(printed).zip(table.codes()) {
            let length = u8::try_from(text.len()).unwrap();
            let bits = u32::from_str_radix(text, 2).unwrap() << (16 - length);
            assert_eq!((code.bits, code.length, code.value), (bits, length, value));
            // Whatever follows the code.
            for bits in [bits, bits + (1 << (16 - length)) - 1] {
                assert_eq!(table.find(bits.try_into().unwrap()), Some(code));
            }
        }
        assert_eq!(table.find(0b1111_1111_1000_0000), None);
        assert_eq!(table.find(0xFFFF), None);
    }

    // Covers: REQ-CODEC-0006
    #[test]
    fn a_table_has_no_more_codes_than_there_can_be() {
        let with = |counts: &[(usize, u8)]| {
            let mut all = [0; 16];
            for (length, count) in counts {
                all[length - 1] = *count;
            }
            let values = vec![0; all.iter().map(|count| usize::from(*count)).sum()];
            HuffmanTable::new(all, &values)
        };
        assert!(with(&[(1, 2)]).is_some(), "complete, a code of 1-bits only");
        assert!(with(&[(1, 3)]).is_none());
        assert!(with(&[(1, 1), (2, 1), (16, 255)]).is_some());
        assert!(with(&[(1, 2), (16, 1)]).is_none());
        assert!(with(&[(8, 255), (16, 255)]).is_some());
        assert!(with(&[(1, 255), (2, 255)]).is_none());
        let empty = with(&[]).unwrap();
        assert_eq!((empty.find(0), empty.codes().count()), (None, 0));
        assert!(HuffmanTable::new([0; 16], &[0]).is_none());
    }
}
