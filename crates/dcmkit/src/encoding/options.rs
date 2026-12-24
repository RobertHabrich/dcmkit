/// How an encoder writes the structures whose form the standard leaves to the producer.
///
/// The defaults are what a fresh `EncodeOptions` gives: defined sequence and item lengths, the
/// form that lets a reader skip a sequence without scanning it.
///
/// # Examples
/// ```
/// use dcmkit::encoding::{EncodeOptions, SequenceLength};
///
/// assert_eq!(EncodeOptions::default().sequence_length, SequenceLength::Defined);
/// let options = EncodeOptions::default().with_sequence_length(SequenceLength::Undefined);
/// assert_eq!(options.sequence_length, SequenceLength::Undefined);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct EncodeOptions {
    /// Which length form sequences and their items are written with — all of them, or, with
    /// [`ReadLengths::Keep`], those that do not record the form they were read with.
    pub sequence_length: SequenceLength,
    /// Whether the length forms a data set records from being read are written back.
    pub read_lengths: ReadLengths,
}

impl Default for EncodeOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl EncodeOptions {
    /// The default options, usable where [`Default::default`] is not: a `const` context.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            sequence_length: SequenceLength::Defined,
            read_lengths: ReadLengths::Ignore,
        }
    }

    /// Returns these options with `sequence_length` replaced.
    #[must_use]
    pub const fn with_sequence_length(mut self, sequence_length: SequenceLength) -> Self {
        self.sequence_length = sequence_length;
        self
    }

    /// Returns these options with `read_lengths` replaced.
    #[must_use]
    pub const fn with_read_lengths(mut self, read_lengths: ReadLengths) -> Self {
        self.read_lengths = read_lengths;
        self
    }
}

/// Whether an encoder writes each sequence and item in the length form it was read with.
///
/// A reader records the form of every sequence and item it decodes. A file whose sequences mix
/// the forms — an undefined-length sequence of defined-length items is common — is reproduced
/// byte for byte only if those forms are kept (PS3.5 §7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum ReadLengths {
    /// Write every sequence and item in [`EncodeOptions::sequence_length`].
    #[default]
    Ignore,
    /// Write each sequence and item in the form it records; one that records none — built in
    /// memory rather than read — in [`EncodeOptions::sequence_length`].
    Keep,
}

/// The length form an encoder writes sequences and their items with (PS3.5 §7.5.1, §7.5.2).
///
/// Both forms are conformant and a reader must accept either; which one a producer writes is its
/// own choice. An element with VR UN that holds items is the one exception — it has no
/// defined-length form, because a defined-length UN is an opaque byte stream rather than a
/// sequence (PS3.5 §6.2.2) — so it is written with an undefined length whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SequenceLength {
    /// Write the byte count of the encoded content in the length field, computed after the
    /// content is encoded. A reader can skip the whole sequence or item by its length.
    #[default]
    Defined,
    /// Write `0xFFFFFFFF` and close the content with a Sequence Delimitation Item (FFFE,E0DD)
    /// or, for an item, an Item Delimitation Item (FFFE,E00D). Lets a producer emit a sequence
    /// without knowing its length in advance, as a streaming writer must.
    Undefined,
}

#[cfg(test)]
mod tests {
    use super::{EncodeOptions, SequenceLength};

    #[test]
    fn defined_lengths_are_the_default() {
        // Covers: REQ-ENC-0013
        assert_eq!(SequenceLength::default(), SequenceLength::Defined);
        assert_eq!(
            EncodeOptions::default().sequence_length,
            SequenceLength::Defined
        );
    }

    #[test]
    fn sequence_length_is_selectable() {
        // Covers: REQ-ENC-0013
        let options = EncodeOptions::default().with_sequence_length(SequenceLength::Undefined);
        assert_eq!(options.sequence_length, SequenceLength::Undefined);
        assert_eq!(
            options.with_sequence_length(SequenceLength::Defined),
            EncodeOptions::default()
        );
    }
}
