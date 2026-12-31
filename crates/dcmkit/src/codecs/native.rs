//! The frames of native Pixel Data (PS3.5 §8.1.1, §8.2).

use std::borrow::Cow;
use std::io::{self, Read, Seek};
use std::iter;

use crate::codecs::description::{held_pixel_data, pixel_data_may_be_unread};
use crate::codecs::{NativeFrameError, PixelDescription};
use crate::core::Vr;
use crate::encoding::{ByteOrder, swap_value_bytes};
use crate::object::{ByteRange, Dataset, DeferredValue, Value};

/// The frames of the native (uncompressed) pixel data of a data set: of Pixel Data (7FE0,0010),
/// Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009) (PS3.5 §8.2), read into
/// memory or left unread.
///
/// [`get`](Self::get) gives a frame of a value in memory. [`load`](Self::load) gives the same
/// bytes of either, and of a value left unread
/// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)) it reads
/// that frame alone.
///
/// # The bytes of a frame
/// Always [`PixelDescription::frame_len`] bytes, in little-endian byte order whatever the transfer
/// syntax, as every value in the object model:
/// - The frames follow each other without padding, so one of 1-bit pixels can start within a byte
///   (PS3.5 §8.1.1). It is shifted, so that its first pixel is the least significant bit of its
///   first byte.
/// - The bits of its last byte that no pixel is in are 0.
///
/// The bytes are borrowed from the data set unless that takes shifting them or clearing bits. The
/// samples are as they are stored: the bits of a cell beyond Bits Stored (0028,0101) can hold
/// anything, and the order of the samples is that of Planar Configuration (0028,0006).
/// [`FrameSamples::of`](crate::codecs::FrameSamples::of) reads them as numbers.
///
/// # A value of another length
/// Where the value is too short for all the frames that the attributes declare, those that are
/// not completely there are each [`NativeFrameError::Truncated`], and the others can be read.
/// Where it is longer, [`surplus_len`](Self::surplus_len) tells by how much.
///
/// # Examples
/// Two frames of 3 by 3 pixels of 1 bit, the second of which starts at the second bit of a byte:
/// ```
/// use dcmkit::codecs::{NativeFrameError, NativeFrames};
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{DataElement, Dataset};
///
/// let mut mask = Dataset::new();
/// mask.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// mask.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// mask.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
/// mask.set_u16s(tags::ROWS, &[3])?;
/// mask.set_u16s(tags::COLUMNS, &[3])?;
/// mask.set_u16s(tags::BITS_ALLOCATED, &[1])?;
/// mask.set_u16s(tags::BITS_STORED, &[1])?;
/// mask.set_u16s(tags::HIGH_BIT, &[0])?;
/// mask.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let pixels = vec![0b1111_1111, 0b0000_0011, 0b0000_0010, 0];
/// mask.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, pixels));
///
/// let frames = NativeFrames::of(&mask)?;
/// assert_eq!(frames.len(), 2);
/// assert_eq!(*frames.get(0)?, [0b1111_1111, 1], "nine pixels, all set");
/// assert_eq!(*frames.get(1)?, [0b0000_0001, 1], "the first and the last");
/// assert!(matches!(frames.get(2), Err(NativeFrameError::NoSuchFrame { index: 2, .. })));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct NativeFrames<'d> {
    description: PixelDescription,
    /// The bits of one frame: a multiple of 8 but for 1-bit pixels. With all frames together
    /// they fit a `u64`, as the description guarantees.
    frame_bits: u64,
    held: Held<'d>,
}

/// The value the frames are in.
#[derive(Debug, Clone, Copy)]
enum Held<'d> {
    /// In memory, in little-endian byte order.
    Loaded(&'d [u8]),
    /// Left unread, of an element of this VR.
    Deferred(DeferredValue, Vr),
}

/// Where a frame is in the value.
struct Place {
    /// The byte its first bit is in.
    start: u64,
    /// The byte after the one its last bit is in; within the value.
    end: u64,
    /// The bits of the first byte that belong to the frame before.
    shift: u8,
}

impl<'d> NativeFrames<'d> {
    /// The frames of the pixel data that `dataset` itself holds, by the attributes beside it
    /// ([`PixelDescription::of`]): give it the item of a sequence for the image in there, such as
    /// an icon. Nothing is read or copied, and the length of the value is not held against it.
    ///
    /// A data set does not know its transfer syntax. Pixel data is encapsulated if it was read as
    /// fragments, and native if it was read as one run of bytes, also where a file has compressed
    /// data there against the standard (PS3.5 Annex A.4), such as an icon in a private sequence or
    /// the Pixel Data of an image under an encapsulated transfer syntax: its "frames" are then those
    /// bytes, or [`Truncated`](NativeFrameError::Truncated) if they are too few. This does not judge
    /// by the transfer syntax and stays so; [`ImageFrames::of`](crate::codecs::ImageFrames::of)
    /// does, and refuses such bytes of the image itself.
    ///
    /// # Errors
    /// The first of these that holds:
    /// - [`NativeFrameError::Description`] if there are several elements of pixel data;
    /// - [`NativeFrameError::Unread`] or [`NativeFrameError::NoPixelData`] if there is none;
    /// - [`NativeFrameError::Encapsulated`] or [`NativeFrameError::Sequence`] if its value is not
    ///   native pixel data;
    /// - [`NativeFrameError::Description`] if the attributes give no description, or one of which
    ///   a frame has no native size ([`PixelDescription::frame_len`]).
    pub fn of(dataset: &'d Dataset<'_>) -> Result<Self, NativeFrameError> {
        let Some(element) = held_pixel_data(dataset)?.and_then(|tag| dataset.get(tag)) else {
            return Err(if pixel_data_may_be_unread(dataset) {
                NativeFrameError::Unread
            } else {
                NativeFrameError::NoPixelData
            });
        };
        let held = match &element.value {
            Value::Bytes(bytes) => Held::Loaded(bytes),
            Value::Deferred(deferred) => Held::Deferred(*deferred, element.vr),
            Value::Encapsulated(_) | Value::DeferredEncapsulated(_) => {
                return Err(NativeFrameError::Encapsulated);
            }
            Value::Sequence(_) => return Err(NativeFrameError::Sequence),
        };
        let description = PixelDescription::of(dataset)?;
        let frame_bits = description.native_frame_bits()?;
        Ok(Self {
            description,
            frame_bits,
            held,
        })
    }

    /// The description of the frames, by the attributes of the data set.
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        &self.description
    }

    /// The number of frames that the attributes declare
    /// ([`PixelDescription::number_of_frames`]), whether the value holds them all or not.
    #[must_use]
    pub fn len(&self) -> usize {
        // An index above `usize::MAX` cannot be asked for.
        usize::try_from(self.description.number_of_frames()).unwrap_or(usize::MAX)
    }

    /// Whether there are no frames. There is always one: a Number of Frames (0028,0008) of 0 is an
    /// error of the description.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Frame `index`, counted from 0, of pixel data in memory, in the form the
    /// [type](Self#the-bytes-of-a-frame) describes. This never reads from a source.
    ///
    /// # Errors
    /// - [`NativeFrameError::NoSuchFrame`] past the last frame;
    /// - [`NativeFrameError::Truncated`] if the value ends before the frame does, also of a value
    ///   left unread, whose length is known;
    /// - [`NativeFrameError::Deferred`] if the value was left unread: use [`load`](Self::load).
    pub fn get(&self, index: usize) -> Result<Cow<'d, [u8]>, NativeFrameError> {
        let place = self.place(index)?;
        match self.held {
            Held::Loaded(value) => self.cut(value, &place, index),
            Held::Deferred(..) => Err(NativeFrameError::Deferred),
        }
    }

    /// Frame `index`, counted from 0, of pixel data in memory or left unread, in the form the
    /// [type](Self#the-bytes-of-a-frame) describes. `source` is the one the data set was read
    /// from; it is not touched for a value in memory, nor for a frame that is not there.
    ///
    /// Of a value left unread, only the bytes the frame is in are read, not the other frames, and
    /// nothing is kept: each call reads them again. In big-endian byte order they are read in
    /// whole words of the element's VR, 2 bytes for OW, 4 for OF and 8 for OD, so where a frame
    /// starts or ends within a word, the rest of that word is read too.
    ///
    /// # Errors
    /// Those of [`get`](Self::get) but [`NativeFrameError::Deferred`], and
    /// [`NativeFrameError::Read`] if `source` fails, or ends before the frame does.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::NativeFrames;
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::encoding::ByteOrder;
    /// use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, Value};
    /// use std::io::Cursor;
    ///
    /// let mut image = Dataset::new();
    /// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// image.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
    /// image.set_u16s(tags::ROWS, &[1])?;
    /// image.set_u16s(tags::COLUMNS, &[2])?;
    /// image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
    /// image.set_u16s(tags::BITS_STORED, &[16])?;
    /// image.set_u16s(tags::HIGH_BIT, &[15])?;
    /// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// // What a reader records of a value it leaves unread, here one encoded big endian.
    /// let range = ByteRange { offset: 0, length: 8 };
    /// let value = Value::Deferred(DeferredValue::new(range, ByteOrder::BigEndian));
    /// image.insert(DataElement::new(tags::PIXEL_DATA, Vr::Ow, value));
    /// let mut source = Cursor::new([0, 1, 0, 2, 0, 3, 0, 4]);
    ///
    /// let frames = NativeFrames::of(&image)?;
    /// assert_eq!(*frames.load(1, &mut source)?, [3, 0, 4, 0], "little endian");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn load(
        &self,
        index: usize,
        source: &mut (impl Read + Seek),
    ) -> Result<Cow<'d, [u8]>, NativeFrameError> {
        let place = self.place(index)?;
        let (value, vr) = match self.held {
            Held::Loaded(value) => return self.cut(value, &place, index),
            Held::Deferred(value, vr) => (value, vr),
        };
        let word = match value.byte_order {
            ByteOrder::LittleEndian => 1,
            ByteOrder::BigEndian => word_len(vr),
        };
        // The words are counted from the start of the value. One it ends within is not swapped,
        // here as in the whole value.
        let start = place.start - place.start % word;
        let end = place
            .end
            .next_multiple_of(word)
            .min(u64::from(value.range.length));
        let mut bytes = read(value.range, start, end, source).map_err(NativeFrameError::Read)?;
        if value.byte_order == ByteOrder::BigEndian {
            swap_value_bytes(vr, &mut bytes);
        }
        // Less than a word on either side.
        let before = usize::try_from(place.start - start).unwrap_or(usize::MAX);
        let after = usize::try_from(end - place.end).unwrap_or(usize::MAX);
        bytes.truncate(bytes.len().saturating_sub(after));
        bytes.drain(..before.min(bytes.len()));
        Ok(self.normalized(Cow::Owned(bytes), place.shift))
    }

    /// Each frame that the attributes declare, in order, as [`get`](Self::get) gives it: of a
    /// value left unread, each is an error.
    ///
    /// There are as many as [`len`](Self::len) says, up to some two billion in a damaged file,
    /// however short the value is. A loop that cannot use what comes after a frame that is
    /// [`Truncated`](NativeFrameError::Truncated) should end there, as no later one is complete.
    pub fn iter(&self) -> impl Iterator<Item = Result<Cow<'d, [u8]>, NativeFrameError>> {
        (0..self.len()).map(|index| self.get(index))
    }

    /// The number of bytes after the last frame, 0 if there are none or the value is too short.
    /// The byte that pads frames of an odd length together to an even one (PS3.5 §8.1.1) is not
    /// counted.
    ///
    /// More than that is against the standard today, but older applications may send it, and an
    /// application should accept it (PS3.5 §8.1.1); or the attributes are wrong.
    #[must_use]
    pub fn surplus_len(&self) -> u64 {
        // Below 2^61, as all bits together fit a `u64`.
        let frames = (self.frame_bits * u64::from(self.description.number_of_frames())).div_ceil(8);
        self.value_len().saturating_sub(frames.next_multiple_of(2))
    }

    /// The length of the value in bytes.
    fn value_len(&self) -> u64 {
        match self.held {
            // `usize` is at most 64 bits on every target Rust supports.
            Held::Loaded(value) => u64::try_from(value.len()).unwrap_or(u64::MAX),
            Held::Deferred(value, _) => u64::from(value.range.length),
        }
    }

    /// Where frame `index` is, if there is one and the value holds all of it.
    fn place(&self, index: usize) -> Result<Place, NativeFrameError> {
        let number_of_frames = u64::from(self.description.number_of_frames());
        let frame = u64::try_from(index)
            .ok()
            .filter(|frame| *frame < number_of_frames)
            .ok_or(NativeFrameError::NoSuchFrame {
                index,
                number_of_frames: self.len(),
            })?;
        // At most the bits of all frames together, which fit.
        let first_bit = frame * self.frame_bits;
        let end = (first_bit + self.frame_bits).div_ceil(8);
        let value_len = self.value_len();
        if end > value_len {
            return Err(NativeFrameError::Truncated {
                index,
                needed: end,
                value_len,
            });
        }
        Ok(Place {
            start: first_bit / 8,
            end,
            shift: first_bit.to_le_bytes()[0] % 8,
        })
    }

    /// The frame `index` at `place` in the whole value.
    fn cut(
        &self,
        value: &'d [u8],
        place: &Place,
        index: usize,
    ) -> Result<Cow<'d, [u8]>, NativeFrameError> {
        let bytes = usize::try_from(place.start)
            .ok()
            .zip(usize::try_from(place.end).ok())
            .and_then(|(start, end)| value.get(start..end))
            // Never: `place` lies in the value.
            .ok_or(NativeFrameError::Truncated {
                index,
                needed: place.end,
                value_len: self.value_len(),
            })?;
        Ok(self.normalized(Cow::Borrowed(bytes), place.shift))
    }

    /// The bytes a frame is in, with its first bit, bit `shift` of the first byte, moved to bit 0
    /// and the bits after its last one cleared.
    fn normalized<'b>(&self, mut bytes: Cow<'b, [u8]>, shift: u8) -> Cow<'b, [u8]> {
        if shift != 0 {
            let len = usize::try_from(self.frame_bits.div_ceil(8)).unwrap_or(usize::MAX);
            let next = bytes.iter().skip(1).chain(iter::once(&0));
            bytes = bytes
                .iter()
                .zip(next)
                .map(|(byte, next)| (byte >> shift) | (next << (8 - shift)))
                .take(len)
                .collect();
        }
        clear_unused_bits(bytes, self.frame_bits)
    }
}

/// `bytes`, a frame of `frame_bits` in as many bytes as they take, with the bits of the last one
/// that no pixel is in cleared. They are copied only if one of those is set.
pub(super) fn clear_unused_bits(mut bytes: Cow<'_, [u8]>, frame_bits: u64) -> Cow<'_, [u8]> {
    let used = frame_bits % 8;
    if used != 0 {
        let unused = u8::MAX << used;
        if bytes.last().is_some_and(|last| last & unused != 0)
            && let Some(last) = bytes.to_mut().last_mut()
        {
            *last &= !unused;
        }
    }
    bytes
}

/// Reads the bytes from `start` to `end`, offsets into the value at `value`.
fn read(
    value: ByteRange,
    start: u64,
    end: u64,
    source: &mut (impl Read + Seek),
) -> io::Result<Vec<u8>> {
    let offset = value.offset.checked_add(start);
    // `end` is within the value, whose length is a `u32`.
    match (offset, u32::try_from(end - start)) {
        (Some(offset), Ok(length)) => ByteRange { offset, length }.read_from(source),
        _ => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            format!(
                "no source reaches {start} bytes past the byte offset {}",
                value.offset
            ),
        )),
    }
}

/// The length of the words [`swap_value_bytes`] reverses in a value of `vr`, 1 if it leaves the
/// value as it is: read off what it does to one, so that the two cannot disagree.
fn word_len(vr: Vr) -> u64 {
    // No word is longer than 8 bytes, the size of a FD (PS3.5 §6.2). Reversed, a word starts with
    // its last byte.
    let mut bytes = [0, 1, 2, 3, 4, 5, 6, 7];
    swap_value_bytes(vr, &mut bytes);
    u64::from(bytes[0]) + 1
}

#[cfg(test)]
mod tests;
