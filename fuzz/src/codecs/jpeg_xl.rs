//! What the target `jpeg_xl` checks: what `codec` does, of a codestream of JPEG XL (REQ-CODEC-0009).
//!
//! JPEG XL has a target of its own, as `jxl`, which decodes it, does not bound its memory by the limit of
//! the caller (issue 990): it cannot keep to the limits that the other codecs hold in `codec` and in
//! `transcode`. So those leave it out, by [`in_codec`] and [`in_transcode`].
//!
//! The input is that of [`codec`], and only one whose transfer syntax is of JPEG XL is checked. The
//! frame is at most [`MAX_FRAME_LEN`] bytes long, whatever the input says, so that a run is short.

use dcmkit::dictionary::uids;

use super::{codec, limit, transcode};

/// The transfer syntaxes of JPEG XL.
pub const JPEG_XL: [&str; 3] = [
    uids::JPEGXL_LOSSLESS,
    uids::JPEGXLJPEG_RECOMPRESSION,
    uids::JPEGXL,
];

/// The most bytes of a frame.
pub const MAX_FRAME_LEN: usize = 64 * 1024;

/// The byte for that limit, as [`limit`] has it.
const MAX_LIMIT: u8 = 0xA0;

/// Whether the target `codec` decodes `input` as JPEG XL. By the parsed input, as a byte that names no
/// transfer syntax stands for one all the same.
pub fn in_codec(input: &[u8]) -> bool {
    JPEG_XL.contains(&codec::Input::parse(input).transfer_syntax_uid)
}

/// Whether the source of `input` is in JPEG XL for the target `transcode`. Nothing is converted to it.
pub fn in_transcode(input: &[u8]) -> bool {
    JPEG_XL.contains(&transcode::Input::parse(input).from.uid())
}

/// Applies [`codec::check`] to an input of JPEG XL. `None` for another.
///
/// # Panics
/// When a promise is broken: that is the finding.
pub fn check(input: &[u8]) -> Option<codec::Outcome> {
    if !in_codec(input) {
        return None;
    }
    let mut input = input.to_vec();
    if let Some(byte) = input.get_mut(1)
        && limit(*byte) > MAX_FRAME_LEN
    {
        *byte = MAX_LIMIT;
    }
    Some(codec::check(&input))
}
