/// An error decoding DICOM data. Decoding never panics on malformed input; it returns one of these.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The input ended before a complete tag, VR, length, or value could be read.
    #[error("unexpected end of input")]
    UnexpectedEof,

    /// The two-byte VR field did not spell a known VR code.
    #[error("unknown VR code {0:?}")]
    UnknownVr([u8; 2]),

    /// A value used the undefined length `0xFFFFFFFF` where it is not supported: [`decode_element`]
    /// never does, and the streaming reader in `dcmkit::parser` allows it only for SQ, for UN
    /// (PS3.5 §6.2.2), and for Pixel Data (7FE0,0010) in its encapsulated form (PS3.5 Annex A.4).
    ///
    /// [`decode_element`]: crate::encoding::decode_element
    #[error("undefined length is only supported for SQ, UN, and encapsulated Pixel Data")]
    UndefinedLengthUnsupported,

    /// An Item Delimitation Item or Sequence Delimitation Item carried a non-zero length, which
    /// the standard requires to be zero (PS3.5 §7.5.2, Table 7.5-3).
    #[error("delimitation item {tag} has non-zero length {length}")]
    DelimiterWithLength {
        /// The delimitation tag.
        tag: crate::core::Tag,
        /// The length field's value.
        length: u32,
    },

    /// The `deflate` stream of a Deflated Explicit VR Little Endian data set ended before its
    /// final block (PS3.5 Annex A.5; RFC 1951).
    #[error("deflate stream is truncated")]
    TruncatedDeflateStream,

    /// The data set of a Deflated Explicit VR Little Endian file is not a raw `deflate` stream
    /// (PS3.5 Annex A.5; RFC 1951) — corrupt, or wrapped in zlib or gzip framing.
    #[error("corrupt deflate stream")]
    CorruptDeflateStream,

    /// The `deflate` stream of a Deflated Explicit VR Little Endian data set inflates to more
    /// than the caller's limit; inflation stopped there, without allocating further.
    #[error("deflate stream inflates to more than the limit of {limit} bytes")]
    InflatedSizeExceeded {
        /// The limit, in bytes of inflated data set.
        limit: usize,
    },
}

/// An error encoding DICOM data.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum EncodeError {
    /// The value is longer than the element's length field can express.
    #[error("value length {length} exceeds the maximum for VR {vr}")]
    ValueTooLong {
        /// The VR code of the offending element.
        vr: &'static str,
        /// The value length in bytes.
        length: usize,
    },

    /// The value is of odd length and its VR names no padding byte to round it up with (PS3.5
    /// §6.2 Table 6.2-1) — the fixed-size binary VRs, the word-and-wider streams, and SQ, whose
    /// values are even by construction. See [`padding_for`](crate::encoding::padding_for).
    #[error("value of VR {vr} has odd length {length} and no padding byte is defined for it")]
    OddLengthValue {
        /// The VR code of the offending element.
        vr: &'static str,
        /// The value length in bytes.
        length: usize,
    },

    /// An undefined length was asked for on an element whose header has no field wide enough to
    /// express it: an explicit-VR short-form VR. Only SQ, UN and the OB of encapsulated Pixel
    /// Data may carry one (PS3.5 §7.5, §6.2.2, Annex A.4), and all use the long form.
    #[error("VR {vr} cannot express an undefined length")]
    UndefinedLengthUnsupported {
        /// The VR code of the offending element.
        vr: &'static str,
    },

    /// A sequence value was given an element whose VR cannot hold items. Items belong to SQ, and
    /// to UN of undefined length, which is an implicit VR sequence (PS3.5 §7.5, §6.2.2).
    #[error("VR {vr} cannot hold sequence items")]
    NotASequenceVr {
        /// The VR code of the offending element.
        vr: &'static str,
    },

    /// An element's value was left unread by a reader that defers values, so there is nothing to
    /// encode for it. It has to be read first.
    #[error("the value of {tag} was left unread; load it before encoding")]
    DeferredValue {
        /// The element's tag.
        tag: crate::core::Tag,
    },

    /// The data set, or an item in it, was read in part, so that what would be encoded is not
    /// the whole of it: reading stopped at a defect, or before a tag it was asked to stop at.
    #[error(
        "the data set was read in part, its content from {from} on unread; clear the mark to \
         encode it as it is"
    )]
    PartlyRead {
        /// The tag from which on elements may be unread, in the outermost data set or item that
        /// is marked so.
        from: crate::core::Tag,
    },

    /// A value of bytes, not items, under a tag the dictionary gives VR SQ would be written in an
    /// Implicit VR frame: the data set of an Implicit VR transfer syntax, or the items of a UN
    /// sequence, which are Implicit VR Little Endian in any (PS3.5 §6.2.2). There the header holds
    /// no VR, so a reader takes the value for the dictionary's SQ and parses it as items (PS3.5
    /// §7.1.3, §7.5). It is written only when the reader gets back what it was: a UN, or an SQ,
    /// whose bytes are such items. See [`SequenceTagProblem`] for why it was not.
    #[error(
        "{tag} of VR {vr} cannot be encoded in Implicit VR, where the dictionary's SQ applies: {problem}"
    )]
    ValueUnderSequenceTag {
        /// The element's tag.
        tag: crate::core::Tag,
        /// The VR code the element has.
        vr: &'static str,
        /// Why its value cannot be written there.
        problem: SequenceTagProblem,
    },
}

/// Why a value of bytes under a tag the dictionary gives VR SQ cannot be written in an Implicit VR
/// frame: see [`EncodeError::ValueUnderSequenceTag`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SequenceTagProblem {
    /// The element's VR is neither SQ nor UN. Implicit VR cannot carry it (PS3.5 §7.1.3), and it
    /// contradicts the dictionary (PS3.6), so a reader would take the value for items of a
    /// sequence it is not.
    #[error("its VR is neither SQ nor UN")]
    NotSequenceVr,

    /// The element is a UN, or an SQ, but its bytes are not a complete sequence of items encoded
    /// in Implicit VR Little Endian filling exactly its length, the form PS3.5 §6.2.2 lets a
    /// reader that knows the VR assume (PS3.5 §7.5), so a reader could not read it back.
    #[error("its value is not items in Implicit VR Little Endian: {reason}")]
    NotItems {
        /// Where in the value, counted from its first byte, the reader failed, or where the item
        /// or sequence it could not close begins.
        offset: u64,
        /// What the reader found there.
        reason: String,
    },
}
