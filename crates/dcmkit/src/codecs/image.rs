//! The frames of an image, compressed or not.

use std::borrow::Cow;
use std::io::{self, Read, Seek};
use std::sync::Arc;

use crate::codecs::decode::{decode_frame, len};
use crate::codecs::description::held_pixel_data;
use crate::codecs::registry::unpadded;
use crate::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeLimits, DecodeRequest, Decoder,
    ImageFrameError, NativeFrames, PixelDescription,
};
use crate::core::Tag;
use crate::dictionary::tags;
use crate::object::{ByteRange, Dataset, FrameError, FrameLayout, Frames, OffsetTable, Value};

/// The frames of the pixel data of a data set, native ones as they are and compressed ones decoded,
/// each with the description that holds for it.
///
/// [`get`](Self::get) gives a frame of pixel data in memory. [`load`](Self::load) gives the same of
/// that and of pixel data left unread
/// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)), of which
/// it reads that frame alone. Nothing is kept: each call decodes the frame again.
///
/// The bytes of a frame are always in the form [`NativeFrames`] has, whatever they were
/// compressed with: [`PixelDescription::frame_len`] of them, by the description of the frame, in
/// little-endian byte order. The samples of a compressed frame are as its codec gives them, without
/// a conversion of color.
///
/// # Compressed or native
/// Pixel data is compressed if it was read as fragments, and native if it was read as one run of
/// bytes, whatever the transfer syntax: an item, such as an icon, can hold native pixel data where
/// that of the image is compressed (PS3.5 Annex A.4). A file that has compressed pixel data of the
/// image itself as one run of bytes, against the standard, gives those bytes as "frames", or
/// [`Truncated`](crate::codecs::NativeFrameError::Truncated) if they are too few.
///
/// Native pixel data cannot be `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420` (PS3.5 §8.2). A decoded
/// frame with such a label is refused. Pixel data that is native in the data set and labelled
/// `YBR_RCT` or `YBR_ICT` all the same is given as it is, as [`NativeFrames`] does.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{CodecRegistry, ImageFrames};
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
/// image.set_u16s(tags::ROWS, &[1])?;
/// image.set_u16s(tags::COLUMNS, &[3])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
/// image.set_u16s(tags::BITS_STORED, &[8])?;
/// image.set_u16s(tags::HIGH_BIT, &[7])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// let fragments = [[1_u8, 2, 3, 0], [4, 5, 6, 0]].map(Vec::from);
/// let pixels = EncapsulatedPixelData::new(vec![], fragments);
/// image.insert(DataElement::encapsulated_pixel_data(pixels));
///
/// let syntax = uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN;
/// let frames = ImageFrames::of(&image, syntax, &CodecRegistry::new())?;
/// assert_eq!(frames.len(), 2);
/// let second = frames.get(1)?;
/// assert_eq!(second.data(), [4, 5, 6]);
/// assert_eq!(second.description().columns(), 3);
/// assert!(second.contradictions().is_empty());
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct ImageFrames<'d> {
    limits: DecodeLimits,
    held: Held<'d>,
}

#[derive(Debug, Clone)]
enum Held<'d> {
    Native(NativeFrames<'d>),
    Compressed(Compressed<'d>),
}

#[derive(Debug, Clone)]
struct Compressed<'d> {
    description: PixelDescription,
    fragments: Fragments<'d>,
    transfer_syntax_uid: Box<str>,
    /// `None` if there is none for the transfer syntax.
    decoder: Option<Arc<dyn Decoder>>,
}

/// The fragments of each compressed frame.
#[derive(Debug, Clone)]
enum Fragments<'d> {
    Loaded(Frames<'d, Cow<'d, [u8]>>),
    Deferred(Frames<'d, ByteRange>),
}

impl Fragments<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Loaded(frames) => frames.len(),
            Self::Deferred(frames) => frames.len(),
        }
    }
}

/// One frame of an image ([`ImageFrames`]): its native bytes, and the description that holds for
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFrame<'d> {
    data: Cow<'d, [u8]>,
    description: PixelDescription,
    contradictions: Vec<Contradiction>,
}

impl<'d> ImageFrame<'d> {
    /// The bytes, in the form [`NativeFrames`] describes.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The bytes. Those of a native frame are borrowed from the data set where [`NativeFrames`]
    /// borrows them.
    #[must_use]
    pub fn into_data(self) -> Cow<'d, [u8]> {
        self.data
    }

    /// The description that holds for the bytes: that of the data set, except where a compressed
    /// frame is something else, or decoding changed it, as the Photometric Interpretation and the
    /// Planar Configuration can be (PS3.5 §8.2).
    ///
    /// Its [`number_of_frames`](PixelDescription::number_of_frames) is that of the attributes, 1
    /// where they have none. How many frames there are is [`ImageFrames::len`].
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        &self.description
    }

    /// Where the compressed frame is not what the attributes of the data set say. A native frame
    /// has none.
    #[must_use]
    pub fn contradictions(&self) -> &[Contradiction] {
        &self.contradictions
    }
}

impl<'d> ImageFrames<'d> {
    /// The frames of the pixel data that `dataset` itself holds, by the attributes beside it: give
    /// it the item of a sequence for the image in there, such as an icon.
    ///
    /// `transfer_syntax_uid` is that of the file or the message the data set is from, also for an
    /// item. NULs and spaces that pad it are ignored. It selects the decoder in `codecs`.
    ///
    /// Nothing is read or decoded. Of compressed pixel data left unread, the frames can be told
    /// apart only if its Basic Offset Table is empty and an Extended Offset Table (7FE0,0001), if
    /// there is one, was read. [`open`](Self::open) reads them.
    ///
    /// That there is no decoder for the transfer syntax is an error of each compressed frame, not
    /// of this.
    ///
    /// # Errors
    /// - [`ImageFrameError::Description`] if the attributes give no description, or one of which a
    ///   native frame has no size;
    /// - [`ImageFrameError::Native`] if there is no pixel data;
    /// - [`ImageFrameError::OffsetTableUnread`] for a table that was left unread;
    /// - [`ImageFrameError::Frames`] if the fragments do not tell the frames apart.
    pub fn of(
        dataset: &'d Dataset<'_>,
        transfer_syntax_uid: &str,
        codecs: &CodecRegistry,
    ) -> Result<Self, ImageFrameError> {
        Self::find(dataset, transfer_syntax_uid, codecs, None::<&mut io::Empty>)
    }

    /// The frames as [`of`](Self::of) gives them, reading the offset tables that were left unread
    /// from `source`, the one the data set was read from. No frame is read, and `source` is not
    /// touched if there is no such table.
    ///
    /// # Errors
    /// Those of [`of`](Self::of) but [`ImageFrameError::OffsetTableUnread`], and
    /// [`ImageFrameError::Read`] if `source` fails.
    ///
    /// # Examples
    /// ```no_run
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames};
    /// use dcmkit::parser::{ReadOptions, read_file_from};
    /// use std::fs::File;
    /// use std::io::BufReader;
    ///
    /// let mut source = BufReader::new(File::open("image.dcm")?);
    /// let options = ReadOptions::new().with_defer_values_above(1024);
    /// let file = read_file_from(&mut source, options)?;
    ///
    /// let codecs = CodecRegistry::new();
    /// let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    /// let frames = ImageFrames::open(&file.dataset, syntax, &codecs, &mut source)?;
    /// let last = frames.load(frames.len() - 1, &mut source)?;
    /// println!("{} bytes", last.data().len());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open(
        dataset: &'d Dataset<'_>,
        transfer_syntax_uid: &str,
        codecs: &CodecRegistry,
        source: &mut (impl Read + Seek),
    ) -> Result<Self, ImageFrameError> {
        Self::find(dataset, transfer_syntax_uid, codecs, Some(source))
    }

    fn find<S: Read + Seek>(
        dataset: &'d Dataset<'_>,
        transfer_syntax_uid: &str,
        codecs: &CodecRegistry,
        mut source: Option<&mut S>,
    ) -> Result<Self, ImageFrameError> {
        let element = held_pixel_data(dataset)
            .map_err(ImageFrameError::Description)?
            .and_then(|tag| dataset.get(tag));
        let describe = || PixelDescription::of(dataset).map_err(ImageFrameError::Description);
        let (description, fragments) = match element.map(|element| &element.value) {
            Some(Value::Encapsulated(pixels)) => {
                let description = describe()?;
                let layout = layout(dataset, source)?;
                (description, Fragments::Loaded(pixels.frames(&layout)?))
            }
            Some(Value::DeferredEncapsulated(pixels)) => {
                let description = describe()?;
                let layout = layout(dataset, source.as_deref_mut())?;
                let table = match source {
                    Some(source) => pixels
                        .load_offset_table(source)
                        .map_err(ImageFrameError::Read)?,
                    None if pixels.offset_table.length == 0 => Vec::new(),
                    None => {
                        let table = OffsetTable::Basic;
                        return Err(ImageFrameError::OffsetTableUnread { table });
                    }
                };
                let frames = pixels.frames(&table, &layout)?;
                (description, Fragments::Deferred(frames))
            }
            // Deferred (#882): compressed pixel data at the top level that was read as one run of
            // bytes is taken for native here, although the transfer syntax tells.
            _ => {
                return Ok(Self {
                    limits: DecodeLimits::new(),
                    held: Held::Native(NativeFrames::of(dataset)?),
                });
            }
        };
        Ok(Self {
            limits: DecodeLimits::new(),
            held: Held::Compressed(Compressed {
                description,
                fragments,
                transfer_syntax_uid: unpadded(transfer_syntax_uid).into(),
                decoder: codecs.decoder(transfer_syntax_uid),
            }),
        })
    }

    /// These frames, decoded within other limits than the default ones. They do not apply to native
    /// pixel data.
    #[must_use]
    pub const fn with_limits(mut self, limits: DecodeLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The description of the image by the attributes of the data set, which that of a frame can
    /// differ from.
    #[must_use]
    pub const fn description(&self) -> &PixelDescription {
        match &self.held {
            Held::Native(frames) => frames.description(),
            Held::Compressed(compressed) => &compressed.description,
        }
    }

    /// The number of frames: Number of Frames (0028,0008), or, of compressed pixel data without
    /// one, as many as an offset table has entries.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.held {
            Held::Native(frames) => frames.len(),
            Held::Compressed(compressed) => compressed.fragments.len(),
        }
    }

    /// Whether there are no frames. There is always one.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Frame `index`, counted from 0, of pixel data in memory. This never reads from a source.
    ///
    /// # Errors
    /// - [`ImageFrameError::NoSuchFrame`] past the last frame;
    /// - [`ImageFrameError::Deferred`] if the pixel data was left unread: use [`load`](Self::load);
    /// - [`ImageFrameError::Native`] if native pixel data ends before the frame does;
    /// - [`ImageFrameError::Codec`] if a compressed frame cannot be decoded.
    pub fn get(&self, index: usize) -> Result<ImageFrame<'d>, ImageFrameError> {
        let compressed = match &self.held {
            Held::Native(frames) => return Ok(native(frames, frames.get(index)?)),
            Held::Compressed(compressed) => compressed,
        };
        match &compressed.fragments {
            Fragments::Loaded(frames) => {
                self.decode_loaded(compressed, index, fragments_of(frames, index)?)
            }
            Fragments::Deferred(frames) => {
                fragments_of(frames, index)?;
                Err(ImageFrameError::Deferred)
            }
        }
    }

    /// Frame `index`, counted from 0, of pixel data in memory or left unread. `source` is the one
    /// the data set was read from; it is not touched for pixel data in memory. Of pixel data left
    /// unread, only that frame is read.
    ///
    /// # Errors
    /// Those of [`get`](Self::get) but [`ImageFrameError::Deferred`], and
    /// [`ImageFrameError::Read`] if `source` fails, or ends before the frame does.
    pub fn load(
        &self,
        index: usize,
        source: &mut (impl Read + Seek),
    ) -> Result<ImageFrame<'d>, ImageFrameError> {
        let compressed = match &self.held {
            Held::Native(frames) => return Ok(native(frames, frames.load(index, source)?)),
            Held::Compressed(compressed) => compressed,
        };
        let ranges = match &compressed.fragments {
            Fragments::Loaded(frames) => {
                return self.decode_loaded(compressed, index, fragments_of(frames, index)?);
            }
            Fragments::Deferred(frames) => fragments_of(frames, index)?,
        };
        let failed = |source| ImageFrameError::Codec { index, source };
        let decoder = compressed.decoder().map_err(failed)?;
        self.check_codestream(ranges.iter().map(|range| u64::from(range.length)))
            .map_err(failed)?;
        let mut codestream = Vec::new();
        for range in ranges {
            let fragment = range.read_from(source).map_err(ImageFrameError::Read)?;
            if codestream.is_empty() {
                codestream = fragment;
            } else {
                codestream.extend(fragment);
            }
        }
        self.decode(compressed, decoder, &codestream)
            .map_err(failed)
    }

    /// Each frame in order, as [`get`](Self::get) gives it: of pixel data left unread, each is an
    /// error.
    pub fn iter(&self) -> impl Iterator<Item = Result<ImageFrame<'d>, ImageFrameError>> {
        (0..self.len()).map(|index| self.get(index))
    }

    /// Decodes frame `index`, whose `fragments` are in memory.
    fn decode_loaded(
        &self,
        compressed: &Compressed<'d>,
        index: usize,
        fragments: &[Cow<'_, [u8]>],
    ) -> Result<ImageFrame<'d>, ImageFrameError> {
        let decode = || {
            let decoder = compressed.decoder()?;
            self.check_codestream(fragments.iter().map(|fragment| len(fragment)))?;
            let codestream = match fragments {
                [fragment] => Cow::Borrowed(&**fragment),
                several => Cow::Owned(several.concat()),
            };
            self.decode(compressed, decoder, &codestream)
        };
        decode().map_err(|source| ImageFrameError::Codec { index, source })
    }

    /// Checks the length of a compressed frame in fragments of these lengths, before they are read
    /// or put together.
    fn check_codestream(&self, lengths: impl Iterator<Item = u64>) -> Result<(), CodecError> {
        self.limits
            .check_codestream(lengths.fold(0, u64::saturating_add))
    }

    fn decode(
        &self,
        compressed: &Compressed<'d>,
        decoder: &dyn Decoder,
        codestream: &[u8],
    ) -> Result<ImageFrame<'d>, CodecError> {
        let request = DecodeRequest::new(&compressed.description, &compressed.transfer_syntax_uid)
            .with_limits(self.limits);
        let (data, description, contradictions) =
            decode_frame(decoder, codestream, &request)?.into_parts();
        Ok(ImageFrame {
            data: Cow::Owned(data),
            description,
            contradictions,
        })
    }
}

impl Compressed<'_> {
    fn decoder(&self) -> Result<&dyn Decoder, CodecError> {
        self.decoder
            .as_deref()
            .ok_or_else(|| CodecError::NoDecoder {
                uid: self.transfer_syntax_uid.to_string(),
                feature: None,
            })
    }
}

/// The frame `data` of native pixel data.
fn native<'d>(frames: &NativeFrames<'d>, data: Cow<'d, [u8]>) -> ImageFrame<'d> {
    ImageFrame {
        data,
        description: frames.description().clone(),
        contradictions: Vec::new(),
    }
}

/// The fragments of frame `index`.
fn fragments_of<'f, F>(frames: &Frames<'f, F>, index: usize) -> Result<&'f [F], ImageFrameError> {
    frames.get(index).ok_or(ImageFrameError::NoSuchFrame {
        index,
        number_of_frames: frames.len(),
    })
}

/// What `dataset` says of where its compressed frames are, reading an Extended Offset Table left
/// unread from `source`, if there is one.
fn layout<S: Read + Seek>(
    dataset: &Dataset<'_>,
    source: Option<&mut S>,
) -> Result<FrameLayout, ImageFrameError> {
    const TABLE: [Tag; 2] = [
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
    ];
    match FrameLayout::of(dataset) {
        Err(FrameError::Deferred { tag }) if TABLE.contains(&tag) => {
            let Some(source) = source else {
                let table = OffsetTable::Extended;
                return Err(ImageFrameError::OffsetTableUnread { table });
            };
            // What the layout is made from, all of it read.
            let mut read = Dataset::new();
            for tag in [tags::NUMBER_OF_FRAMES].into_iter().chain(TABLE) {
                if let Some(element) = dataset.get(tag) {
                    read.insert(element.load(source).map_err(ImageFrameError::Read)?);
                }
            }
            Ok(FrameLayout::of(&read)?)
        }
        layout => Ok(layout?),
    }
}
