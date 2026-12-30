//! Writing the marker segments that a codestream of JPEG and one of JPEG-LS both have (T.81 §B.2, which
//! T.87 §C.2 takes over).

use crate::codecs::markers::marker;

/// A component in the frame header (T.81 §B.2.2, T.87 §C.2.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Component {
    pub(super) identifier: u8,
    /// H and V.
    pub(super) sampling: (u8, u8),
    /// The destination of its quantization table, or of its Huffman tables. JPEG-LS has neither, and 0
    /// here.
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
    pub(super) fn segment(&mut self, marker: u8, parameters: &[u8]) {
        // The length counts its own two bytes.
        let length = u16::try_from(parameters.len() + 2).unwrap_or(u16::MAX);
        self.codestream.extend([0xFF, marker]);
        self.codestream.extend(length.to_be_bytes());
        self.codestream.extend(parameters);
    }

    /// The frame header with the marker `process` (T.81 §B.2.2, T.87 §C.2.2).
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

    /// The header of a scan of all `components`, each with the Huffman tables of both classes at its
    /// destination, and the parameters Ss, Se, and Ah and Al together (T.81 §B.2.3). In JPEG-LS, the
    /// destination 0 is no mapping table, and the parameters are NEAR, ILV, and Ah and Al (T.87 §C.2.3).
    pub(super) fn scan_header(&mut self, components: &[Component], parameters: [u8; 3]) {
        let mut all = vec![number(components)];
        for component in components {
            let destination = component.destination;
            all.extend([component.identifier, destination << 4 | destination]);
        }
        all.extend(parameters);
        self.segment(marker::SOS, &all);
    }

    /// The codestream so far, to add coded data to.
    pub(super) fn codestream(&mut self) -> &mut Vec<u8> {
        &mut self.codestream
    }

    /// The codestream, with its marker EOI.
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.codestream.extend([0xFF, marker::EOI]);
        self.codestream
    }
}

/// The number of `components`, at most 3.
fn number(components: &[Component]) -> u8 {
    u8::try_from(components.len()).unwrap_or(u8::MAX)
}
