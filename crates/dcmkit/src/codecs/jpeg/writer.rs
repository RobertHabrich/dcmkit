//! Writing a codestream: its marker segments (T.81 §B.2) and its entropy-coded data (T.81 §F.1.2),
//! whatever the process.

use crate::codecs::CodecError;
use crate::codecs::decode::reserve;
use crate::codecs::jpeg::code_table::CodeTable;
use crate::codecs::jpeg::segments::marker;

/// A component in the frame header (T.81 §B.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Component {
    pub(super) identifier: u8,
    /// H and V.
    pub(super) sampling: (u8, u8),
    /// The destination of its quantization table, or of its Huffman tables.
    pub(super) destination: u8,
}

/// A codestream being written.
#[derive(Debug)]
pub(super) struct Writer {
    codestream: Vec<u8>,
}

impl Writer {
    /// The codestream with its marker SOI.
    pub(super) fn new() -> Self {
        Self {
            codestream: vec![0xFF, marker::SOI],
        }
    }

    /// The segment of `marker` with `parameters`, a few hundred bytes at most.
    fn segment(&mut self, marker: u8, parameters: &[u8]) {
        // The length counts its own two bytes.
        let length = u16::try_from(parameters.len() + 2).unwrap_or(u16::MAX);
        self.codestream.extend([0xFF, marker]);
        self.codestream.extend(length.to_be_bytes());
        self.codestream.extend(parameters);
    }

    /// The quantization table `destination`, its elements of 8 bits in the order of the data (T.81
    /// §B.2.4.1).
    pub(super) fn quantization_table(&mut self, destination: u8, elements: [u8; 64]) {
        self.segment(marker::DQT, &[&[destination], &elements[..]].concat());
    }

    /// The frame header with the marker `process` (T.81 §B.2.2).
    pub(super) fn frame_header(
        &mut self,
        process: u8,
        precision: u8,
        (rows, columns): (u16, u16),
        components: &[Component],
    ) {
        let mut parameters = vec![precision];
        parameters.extend(rows.to_be_bytes());
        parameters.extend(columns.to_be_bytes());
        parameters.push(number(components));
        for component in components {
            let (horizontal, vertical) = component.sampling;
            parameters.extend([
                component.identifier,
                horizontal << 4 | vertical,
                component.destination,
            ]);
        }
        self.segment(process, &parameters);
    }

    /// The Huffman table `destination` of a class: 0 for DC coefficients, and for a lossless process, 1
    /// for AC coefficients (T.81 §B.2.4.2).
    pub(super) fn huffman_table(&mut self, class: u8, destination: u8, table: &CodeTable) {
        let parameters = [
            &[class << 4 | destination],
            &table.counts()[..],
            table.values(),
        ];
        self.segment(marker::DHT, &parameters.concat());
    }

    /// The header of a scan of all `components`, each with the Huffman tables of both classes at its
    /// destination, and the parameters Ss, Se, and Ah and Al together (T.81 §B.2.3).
    pub(super) fn scan_header(&mut self, components: &[Component], parameters: [u8; 3]) {
        let mut all = vec![number(components)];
        for component in components {
            let destination = component.destination;
            all.extend([component.identifier, destination << 4 | destination]);
        }
        all.extend(parameters);
        self.segment(marker::SOS, &all);
    }

    /// The entropy-coded data of a scan: the code of each symbol by the one of `tables` it is for, and
    /// its extra bits.
    pub(super) fn entropy_coded<const N: usize>(
        &mut self,
        symbols: &Symbols<N>,
        tables: &[CodeTable; N],
    ) -> Result<(), CodecError> {
        // At once, for as many symbols: a code of 16 bits with 11 more, and a 0 after each byte.
        const AT_ONCE: usize = 4096;
        const LONGEST: usize = 8;
        let codestream = &mut self.codestream;
        let (mut buffer, mut held) = (0_u64, 0);
        for symbols in symbols.symbols.chunks(AT_ONCE) {
            reserve(codestream, LONGEST * AT_ONCE)?;
            for symbol in symbols {
                let (code, length) = tables[symbol.table()].code(symbol.value());
                let extra = symbol.extra_len();
                buffer = buffer << length | u64::from(code);
                buffer = buffer << extra | u64::from(symbol.extra());
                held += u32::from(length) + extra;
                while held >= 8 {
                    held -= 8;
                    put(codestream, buffer >> held);
                }
            }
        }
        if held > 0 {
            // Padded with 1-bits (T.81 §F.1.2.3).
            let padding = 8 - held;
            put(codestream, buffer << padding | ((1 << padding) - 1));
        }
        Ok(())
    }

    /// The codestream, with its marker EOI.
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.codestream.extend([0xFF, marker::EOI]);
        self.codestream
    }
}

/// The number of components, at most 3.
fn number(components: &[Component]) -> u8 {
    u8::try_from(components.len()).unwrap_or(u8::MAX)
}

/// The lowest byte of `bits`, and a 0 after `FF`, which would be a marker else (T.81 §B.1.1.5).
#[inline]
fn put(codestream: &mut Vec<u8>, bits: u64) {
    let [byte, ..] = bits.to_le_bytes();
    codestream.push(byte);
    if byte == 0xFF {
        codestream.push(0);
    }
}

/// What a scan is to have codes for, in order, for `N` Huffman tables: made first, as the tables that
/// suit it best are not known before all of it is.
#[derive(Debug)]
pub(super) struct Symbols<const N: usize> {
    symbols: Vec<Symbol>,
    /// How often each table is asked for each value.
    frequencies: [[u64; 256]; N],
}

/// The number of the table in the upper 8 bits, the value to look up there in the next 8, and in the
/// lower 16 the bits after its code. There are as many of these as the lower 4 bits of the value say
/// (T.81 §F.1.2.1, §F.1.2.2).
#[derive(Debug, Clone, Copy)]
struct Symbol(u32);

impl Symbol {
    fn table(self) -> usize {
        (self.0 >> 24) as usize
    }

    fn value(self) -> u8 {
        let [_, _, value, _] = self.0.to_le_bytes();
        value
    }

    fn extra(self) -> u32 {
        self.0 & 0xFFFF
    }

    fn extra_len(self) -> u32 {
        self.0 >> 16 & 0xF
    }
}

impl<const N: usize> Symbols<N> {
    pub(super) fn new() -> Self {
        Self {
            symbols: Vec::new(),
            frequencies: [[0; 256]; N],
        }
    }

    /// Makes room for `more` symbols.
    pub(super) fn reserve(&mut self, more: usize) -> Result<(), CodecError> {
        reserve(&mut self.symbols, more)
    }

    /// `value` for the table number `table`, without extra bits: its lower 4 bits are 0.
    #[inline]
    pub(super) fn push(&mut self, table: u8, value: u8) {
        self.add(table, value, 0);
    }

    /// `number`, of a magnitude of 2^15 at most, after `zeros` numbers that are 0, at most 15: the
    /// category of `number` together with `zeros` for the table number `table`, and the bits that tell
    /// it from the others of its category (T.81 §F.1.2.1, §F.1.2.2).
    ///
    /// The difference of a lossless process that is 2^15 or -2^15, the same modulo 2^16, is of the
    /// category 16 and has no bits after it (T.81 §H.1.2.2, Table H.2). Only `zeros` of 0 go with it.
    #[inline]
    pub(super) fn push_number(&mut self, table: u8, zeros: u8, number: i32) {
        let magnitude = number.unsigned_abs();
        let category = u32::BITS - magnitude.leading_zeros();
        // Of a negative number, the lowest bits of one less than it.
        let bits = if number < 0 { !magnitude } else { magnitude } & ((1 << category) - 1);
        // The 4 lower bits of the value say how many bits there are, and for 16 they are 0.
        let bits = if category > 15 { 0 } else { bits };
        #[expect(clippy::cast_possible_truncation, reason = "at most 16")]
        self.add(table, zeros << 4 | category as u8, bits);
    }

    #[inline]
    fn add(&mut self, table: u8, value: u8, extra: u32) {
        self.frequencies[usize::from(table)][usize::from(value)] += 1;
        let symbol = u32::from(table) << 24 | u32::from(value) << 16 | extra;
        self.symbols.push(Symbol(symbol));
    }

    /// For each table the one that suits the symbols best.
    pub(super) fn tables(&self) -> [CodeTable; N] {
        self.frequencies.each_ref().map(CodeTable::of)
    }
}

#[cfg(test)]
mod tests {
    use super::{Symbols, Writer};

    /// By hand, with the codes 0 for the category 1 and 10 for 3, twice one bit and once three: 1, -1, 5,
    /// -5 and 7 are 0 1, 0 0, 10 101, 10 010 and 10 111.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_number_is_its_category_and_the_bits_in_it() {
        let mut symbols = Symbols::<1>::new();
        for number in [1, -1, 5, -5, 7, 1, 1] {
            symbols.push_number(0, 0, number);
        }
        let tables = symbols.tables();
        assert_eq!((tables[0].code(1), tables[0].code(3)), ((0, 1), (0b10, 2)));
        let mut writer = Writer::new();
        writer.entropy_coded(&symbols, &tables).unwrap();
        // 0100 1010, 1100 1010, 1110 101 and a 1 that pads.
        let expected = [
            0xFF,
            0xD8,
            0b0100_1010,
            0b1100_1010,
            0b1110_1011,
            0xFF,
            0xD9,
        ];
        assert_eq!(writer.finish(), expected);
    }

    /// The difference 2^15 of a lossless process, or -2^15, the same modulo 2^16, is of the category 16 and
    /// has no bits after its code (T.81 §H.1.2.2, Table H.2), where those of a smaller one are as many
    /// as its category.
    // Covers: REQ-CODEC-0006
    #[test]
    fn the_category_16_has_no_bits_after_it() {
        let mut symbols = Symbols::<1>::new();
        for number in [-32768, 32768, 1, -32768, -32767, 32767] {
            symbols.push_number(0, 0, number);
        }
        let tables = symbols.tables();
        let length = |value| u32::from(tables[0].code(value).1);
        // The bits of the codes, and 1 for the category 1, and 15 for each of the others.
        let bits = 3 * length(16) + length(1) + 1 + 2 * length(15) + 30;
        let mut writer = Writer::new();
        writer.entropy_coded(&symbols, &tables).unwrap();
        let stream = writer.finish();
        // The 0 that follows each byte FF is not counted, and no code is of 1-bits only.
        let stuffed = stream[2..stream.len() - 2]
            .windows(2)
            .filter(|pair| pair[0] == 0xFF)
            .count();
        assert_eq!(stream.len() - 4 - stuffed, bits.div_ceil(8) as usize);
    }

    /// The value 15 · 16 + 0 is for 16 zeros, and one with a number carries the zeros before it.
    // Covers: REQ-CODEC-0006
    #[test]
    fn zeros_go_with_the_number_after_them() {
        let mut symbols = Symbols::<2>::new();
        symbols.push(1, 0xF0);
        symbols.push_number(1, 15, -1023);
        symbols.push_number(1, 0, 1023);
        let [none, table] = symbols.tables();
        assert_eq!(none.values(), [0_u8; 0]);
        let mut values = table.values().to_vec();
        values.sort_unstable();
        assert_eq!(values, [0x0A, 0xF0, 0xFA]);
    }

    /// Bits that make `FF`, in the middle and with the padding.
    // Covers: REQ-CODEC-0006
    #[test]
    fn a_0_follows_each_byte_ff() {
        let mut symbols = Symbols::<1>::new();
        // 0 and ten 1-bits, twice: 0111 1111 1110 1111 1111 11, and 11 that pad.
        symbols.push_number(0, 0, 1023);
        symbols.push_number(0, 0, 1023);
        let mut writer = Writer::new();
        writer.entropy_coded(&symbols, &symbols.tables()).unwrap();
        let stream = writer.finish();
        assert_eq!(stream[2..stream.len() - 2], [0x7F, 0xEF, 0xFF, 0]);
    }
}
