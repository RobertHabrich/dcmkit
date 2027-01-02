//! The frames of an image, compressed or not.

use std::borrow::Cow;
use std::io::{self, Read, Seek};
use std::sync::Arc;

use crate::codecs::decode::{decode_frame, len};
use crate::codecs::description::held_pixel_data;
use crate::codecs::registry::{IsStart, unpadded};
use crate::codecs::{
    CodecError, CodecRegistry, Contradiction, DecodeLimits, DecodeRequest, Decoder, FrameSamples,
    ImageFrameError, NativeFrames, PixelDescription, SampleError,
};
use crate::core::Tag;
use crate::dictionary::tags;
use crate::encoding::TransferSyntax;
use crate::object::{
    ByteRange, DataElement, Dataset, FrameError, FrameLayout, Frames, OffsetTable, Value,
};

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
/// bytes: an item, such as an icon, can hold native pixel data where that of the image is
/// compressed (PS3.5 Annex A.4).
///
/// Under an encapsulated transfer syntax the Pixel Data (7FE0,0010) of the data set itself shall
/// be in Encapsulated Format (PS3.5 Annex A.4, §8.2). If it was read as one run of bytes anyway,
/// loaded or left unread, nothing tells whether those bytes are native samples or compressed data
/// that was written with a defined length, so [`of`](Self::of) and [`open`](Self::open) refuse it
/// with [`ImageFrameError::NotEncapsulated`], and never give those bytes as frames. That includes
/// a Pixel Data with no bytes. Only a transfer syntax the library knows to be encapsulated is
/// judged: under one it does not know (`TransferSyntax::from_uid` gives `None`), the bytes are taken
/// as native. Float Pixel Data (7FE0,0008) and Double Float Pixel Data (7FE0,0009) can only be
/// native, so they are given as native frames under any transfer syntax.
///
/// The image in an item, such as an icon, is read with [`of_item`](Self::of_item) and
/// [`open_item`](Self::open_item), which give its pixel data as it is, native or compressed, and
/// never refuse bytes for the transfer syntax. [`NativeFrames::of`] has no transfer syntax to judge
/// by either, and takes any bytes as native.
///
/// Native pixel data cannot be `YBR_RCT`, `YBR_ICT` or `YBR_PARTIAL_420` (PS3.5 §8.2). A decoded
/// frame with such a label is refused. Pixel data that is native in the data set and labelled
/// `YBR_RCT` or `YBR_ICT` all the same is given as it is, as [`NativeFrames`] does.
///
/// # Where the compressed frames start
/// The offset tables tell, or else the number of the fragments, by the rules [`Frames`] has. Those
/// leave open several frames in more fragments than frames without a table. Then the frames are
/// told apart by how the codestreams of the transfer syntax start, such as the start marker of a
/// JPEG image, if `codecs` knows that: [`CodecRegistry`] has a table of the transfer syntaxes the
/// library knows it of, and an application can add its own. Each fragment that begins with such a
/// start starts a frame. The first 32 bytes of each fragment are looked at, no more.
///
/// This holds only if the first fragment is one of these and there are as many as the Number of
/// Frames (0028,0008). Otherwise the result is an error, [`FrameError::FirstFragmentNoStart`] or
/// [`FrameError::CodestreamStarts`], and never a guess. An offset table that contradicts the
/// fragments stays an error; the starts are not asked instead.
///
/// The start has to be whole in its fragment. One that is cut within its first bytes, such as a
/// first fragment of `FF D8` alone, is not found, and gives one of these errors.
///
/// The starts say no more than that. The ends of the frames are not looked at, so a frame that was
/// cut short is given as it is. What is compared is two numbers, so faults that cancel each other
/// out go undetected, and the frames are then wrong. The faults are a frame that lacks its start; a
/// fragment within a frame that begins with one by accident, as one does that is cut where the
/// thumbnail in the metadata of a JPEG image starts; and a wrong Number of Frames. With a start
/// missing and a Number of Frames that is one too low, for example, two frames are given as one.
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

/// Whether `element` is Pixel Data (7FE0,0010), held as a value that is not in Encapsulated Format,
/// under the transfer syntax `uid` that is a known encapsulated one. Float Pixel Data (7FE0,0008) and
/// Double Float Pixel Data (7FE0,0009) are native whatever the transfer syntax, and a transfer syntax
/// that is not known is not judged (PS3.5 Annex A.4, §8.2).
fn not_encapsulated(element: Option<&DataElement<'_>>, uid: &str) -> bool {
    element.is_some_and(|element| element.tag == tags::PIXEL_DATA)
        && TransferSyntax::from_uid(uid).is_some_and(TransferSyntax::is_encapsulated)
}

/// Whether the pixel data asked for is that of a data set itself or of an item in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    DataSet,
    Item,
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

/// The fragments of one compressed frame: in memory, or where they are in a source.
enum Stored<'d, 's, S> {
    Loaded(&'d [Cow<'d, [u8]>]),
    Unread(&'d [ByteRange], &'s mut S),
}

/// One frame of an image ([`ImageFrames`]): its native bytes, the description that holds for them,
/// and which frame it is.
///
/// Two frames are equal if all of this is, their [`index`](Self::index) included: frames of the same
/// pixels at two places of an image are not. To compare only the pixels, compare
/// [`data`](Self::data) and [`description`](Self::description).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFrame<'d> {
    index: usize,
    data: Cow<'d, [u8]>,
    description: PixelDescription,
    contradictions: Vec<Contradiction>,
    loss: Option<Cow<'static, str>>,
}

impl<'d> ImageFrame<'d> {
    /// Which frame of the image it is, counted from 0: what [`ImageFrames::get`] was asked for. The
    /// attributes that a [`Renderer`](crate::codecs::Renderer) renders it by can be other ones for
    /// each frame.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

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

    /// The samples, as numbers: [`FrameSamples::of`] the bytes and the description.
    ///
    /// # Errors
    /// Those of [`FrameSamples::of`]. That the length is wrong is none that a frame of
    /// [`ImageFrames`] can have.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames, PlanarConfiguration};
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::object::{DataElement, Dataset};
    ///
    /// let mut image = Dataset::new();
    /// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// image.set_u16s(tags::ROWS, &[1])?;
    /// image.set_u16s(tags::COLUMNS, &[2])?;
    /// image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
    /// image.set_u16s(tags::BITS_STORED, &[16])?;
    /// image.set_u16s(tags::HIGH_BIT, &[15])?;
    /// image.set_u16s(tags::PIXEL_REPRESENTATION, &[1])?;
    /// let pixels = vec![0x18, 0xFC, 0x28, 0x00];
    /// image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));
    ///
    /// let syntax = uids::EXPLICIT_VR_LITTLE_ENDIAN;
    /// let frames = ImageFrames::of(&image, syntax, &CodecRegistry::new())?;
    /// let frame = frames.get(0)?;
    /// let samples = frame.samples()?;
    /// assert_eq!(samples.sample_count(), 2);
    /// let values = samples.to_vec::<i32>(PlanarConfiguration::ColorByPixel)?;
    /// assert_eq!(values, [-1000, 40]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn samples(&self) -> Result<FrameSamples<'_>, SampleError> {
        FrameSamples::of(&self.data, &self.description)
    }

    /// Where the compressed frame is not what the attributes of the data set say. A native frame
    /// has none.
    #[must_use]
    pub fn contradictions(&self) -> &[Contradiction] {
        &self.contradictions
    }

    /// The method of the loss that the codestream of this frame was compressed with, if its decoder
    /// said so ([`Decoded::with_loss`](crate::codecs::Decoded::with_loss)): a Defined Term of Lossy
    /// Image Compression Method (0028,2114) (PS3.3 §C.7.6.1.1.5.1), such as `ISO_14495_1`. `None`
    /// where the decoder says nothing, and for every native frame. A transfer syntax that always
    /// loses something, as JPEG Baseline does, is no loss that a decoder has to report.
    #[must_use]
    pub fn loss(&self) -> Option<&str> {
        self.loss.as_deref()
    }
}

impl<'d> ImageFrames<'d> {
    /// The frames of the pixel data that `dataset` itself holds, by the attributes beside it. It is
    /// the data set of a file or a message, not an item of it: for the image in an item, such as an
    /// icon, use [`of_item`](Self::of_item).
    ///
    /// `transfer_syntax_uid` is that of the file or the message the data set is from, as a UID in
    /// text ([`FileMeta::transfer_syntax_uid`](crate::object::FileMeta::transfer_syntax_uid)) or as a
    /// [`TransferSyntax`] ([`FileMeta::transfer_syntax`](crate::object::FileMeta::transfer_syntax)); both select the same decoder in
    /// `codecs`. NULs and spaces that pad a UID are ignored. A transfer syntax that the library does
    /// not know is a UID in text only, which is how a decoder of your own gets its frames
    /// ([`CodecRegistry::with_decoder`]).
    ///
    /// Nothing is read or decoded. Of compressed pixel data left unread, the frames can be told
    /// apart only if its Basic Offset Table is empty, an Extended Offset Table (7FE0,0001), if
    /// there is one, was read, and it does not take
    /// [the starts of the fragments](Self#where-the-compressed-frames-start). [`open`](Self::open)
    /// reads all of these.
    ///
    /// That there is no decoder for the transfer syntax is an error of each compressed frame, not
    /// of this.
    ///
    /// # Examples
    /// The two forms of the transfer syntax of a file, and what each gives for one that the library
    /// does not know:
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames};
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::object::{DataElement, Dataset, FileMeta};
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// # image.set_u16s(tags::ROWS, &[1])?;
    /// # image.set_u16s(tags::COLUMNS, &[2])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// # image.set_u16s(tags::BITS_STORED, &[8])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[7])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![1, 2]));
    ///
    /// let file_meta = |uid: &str| -> Result<FileMeta<'static>, Box<dyn std::error::Error>> {
    ///     let mut elements = Dataset::new();
    ///     elements.set_str(tags::TRANSFER_SYNTAX_UID, uid)?;
    ///     Ok(FileMeta::new(elements))
    /// };
    /// let codecs = CodecRegistry::new();
    ///
    /// // A known transfer syntax is both: the enum, and its UID.
    /// let meta = file_meta(uids::EXPLICIT_VR_LITTLE_ENDIAN)?;
    /// assert_eq!(meta.transfer_syntax(), Some(TransferSyntax::ExplicitVrLittleEndian));
    /// assert_eq!(meta.transfer_syntax_uid(), Some(uids::EXPLICIT_VR_LITTLE_ENDIAN));
    /// let by_enum = ImageFrames::of(&image, TransferSyntax::ExplicitVrLittleEndian, &codecs)?;
    /// let by_uid = ImageFrames::of(&image, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs)?;
    /// assert_eq!(by_enum.get(0)?.data(), by_uid.get(0)?.data());
    ///
    /// // An unknown one, a UID of your own: no enum, only the text.
    /// let meta = file_meta("1.2.826.0.1.3680043.9.9999.7")?;
    /// assert_eq!(meta.transfer_syntax(), None);
    /// assert_eq!(meta.transfer_syntax_uid(), Some("1.2.826.0.1.3680043.9.9999.7"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    /// - [`ImageFrameError::NotEncapsulated`] if the transfer syntax is a known encapsulated one and
    ///   the Pixel Data (7FE0,0010) was read as one run of bytes
    ///   ([`Compressed or native`](Self#compressed-or-native));
    /// - [`ImageFrameError::Description`] if the attributes give no description, or one of which a
    ///   native frame has no size;
    /// - [`ImageFrameError::Native`] if there is no pixel data;
    /// - [`ImageFrameError::OffsetTableUnread`] for a table that was left unread;
    /// - [`ImageFrameError::FragmentStartsUnread`] if the starts of the fragments are needed, and
    ///   they were left unread;
    /// - [`ImageFrameError::Frames`] if the fragments do not tell the frames apart.
    pub fn of(
        dataset: &'d Dataset<'_>,
        transfer_syntax_uid: impl AsRef<str>,
        codecs: &CodecRegistry,
    ) -> Result<Self, ImageFrameError> {
        Self::find(
            dataset,
            transfer_syntax_uid.as_ref(),
            codecs,
            None::<&mut io::Empty>,
            Level::DataSet,
        )
    }

    /// [`of`](Self::of) for the image in an item of a sequence, such as an icon: the item is `item`,
    /// and `transfer_syntax_uid` that of the file or message it is from. Native Pixel Data is
    /// allowed in an item under an encapsulated transfer syntax (PS3.5 Annex A.4), so it is given
    /// as native frames, and compressed pixel data as compressed ones; bytes are never refused for
    /// the transfer syntax. The errors are those of [`of`](Self::of) but
    /// [`ImageFrameError::NotEncapsulated`].
    ///
    /// # Errors
    /// Those of [`of`](Self::of), but [`ImageFrameError::NotEncapsulated`].
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames};
    /// use dcmkit::core::Vr;
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::object::{DataElement, Dataset};
    ///
    /// let mut icon = Dataset::new();
    /// icon.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// icon.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// icon.set_u16s(tags::ROWS, &[1])?;
    /// icon.set_u16s(tags::COLUMNS, &[2])?;
    /// icon.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// icon.set_u16s(tags::BITS_STORED, &[8])?;
    /// icon.set_u16s(tags::HIGH_BIT, &[7])?;
    /// icon.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![5, 6]));
    ///
    /// // The icon of an image that is compressed: its own pixel data is native.
    /// let syntax = uids::JPEG_BASELINE8_BIT;
    /// let frames = ImageFrames::of_item(&icon, syntax, &CodecRegistry::new())?;
    /// assert_eq!(frames.get(0)?.data(), [5, 6]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn of_item(
        item: &'d Dataset<'_>,
        transfer_syntax_uid: impl AsRef<str>,
        codecs: &CodecRegistry,
    ) -> Result<Self, ImageFrameError> {
        Self::find(
            item,
            transfer_syntax_uid.as_ref(),
            codecs,
            None::<&mut io::Empty>,
            Level::Item,
        )
    }

    /// The frames as [`of`](Self::of) gives them, reading the offset tables that were left unread
    /// from `source`, the one the data set was read from. If it takes
    /// [the starts of the fragments](Self#where-the-compressed-frames-start) to tell the frames
    /// apart, and the fragments were left unread, the first 32 bytes of each are read as well, or
    /// all of a shorter one. No frame is read, and `source` is not touched if there is no such table
    /// and the starts are not needed.
    ///
    /// # Errors
    /// Those of [`of`](Self::of) but [`ImageFrameError::OffsetTableUnread`] and
    /// [`ImageFrameError::FragmentStartsUnread`], and [`ImageFrameError::Read`] if `source` fails.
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
        transfer_syntax_uid: impl AsRef<str>,
        codecs: &CodecRegistry,
        source: &mut (impl Read + Seek),
    ) -> Result<Self, ImageFrameError> {
        Self::find(
            dataset,
            transfer_syntax_uid.as_ref(),
            codecs,
            Some(source),
            Level::DataSet,
        )
    }

    /// [`of_item`](Self::of_item) reading what was left unread from `source`, as
    /// [`open`](Self::open) does.
    ///
    /// # Errors
    /// Those of [`open`](Self::open), but [`ImageFrameError::NotEncapsulated`].
    pub fn open_item(
        item: &'d Dataset<'_>,
        transfer_syntax_uid: impl AsRef<str>,
        codecs: &CodecRegistry,
        source: &mut (impl Read + Seek),
    ) -> Result<Self, ImageFrameError> {
        Self::find(
            item,
            transfer_syntax_uid.as_ref(),
            codecs,
            Some(source),
            Level::Item,
        )
    }

    fn find<S: Read + Seek>(
        dataset: &'d Dataset<'_>,
        transfer_syntax_uid: &str,
        codecs: &CodecRegistry,
        mut source: Option<&mut S>,
        level: Level,
    ) -> Result<Self, ImageFrameError> {
        let uid = unpadded(transfer_syntax_uid);
        let element = held_pixel_data(dataset)
            .map_err(ImageFrameError::Description)?
            .and_then(|tag| dataset.get(tag));
        let describe = || PixelDescription::of(dataset).map_err(ImageFrameError::Description);
        let (description, fragments) = match element.map(|element| &element.value) {
            Some(Value::Encapsulated(pixels)) => {
                let description = describe()?;
                let layout = layout(dataset, source)?;
                let fragments = &pixels.fragments;
                let frames = match pixels.frames(&layout) {
                    Err(error) => {
                        let (is_start, number_of_frames) = start_needed(error, codecs, uid)?;
                        let starts = fragments.iter().enumerate();
                        let starts = starts.filter(|(_, fragment)| {
                            is_start(fragment.get(..START_LEN).unwrap_or(fragment))
                        });
                        let starts = starts.map(|(index, _)| index).collect();
                        Frames::at_starts(fragments, starts, number_of_frames)?
                    }
                    Ok(frames) => frames,
                };
                (description, Fragments::Loaded(frames))
            }
            Some(Value::DeferredEncapsulated(pixels)) => {
                let description = describe()?;
                let layout = layout(dataset, source.as_deref_mut())?;
                let table = match source.as_deref_mut() {
                    Some(source) => pixels
                        .load_offset_table(source)
                        .map_err(ImageFrameError::Read)?,
                    None if pixels.offset_table.length == 0 => Vec::new(),
                    None => {
                        let table = OffsetTable::Basic;
                        return Err(ImageFrameError::OffsetTableUnread { table });
                    }
                };
                let frames = match pixels.frames(&table, &layout) {
                    Err(error) => {
                        let (is_start, number_of_frames) = start_needed(error, codecs, uid)?;
                        let source = source.ok_or(ImageFrameError::FragmentStartsUnread)?;
                        let starts = pixels
                            .find_starts::<START_LEN>(source, is_start)
                            .map_err(ImageFrameError::Read)?;
                        Frames::at_starts(&pixels.fragments, starts, number_of_frames)?
                    }
                    Ok(frames) => frames,
                };
                (description, Fragments::Deferred(frames))
            }
            // Pixel Data (7FE0,0010) at the top level that was read as one run of bytes, loaded or
            // left unread, is not in Encapsulated Format (PS3.5 Annex A.4).
            Some(Value::Bytes(_) | Value::Deferred(_))
                if level == Level::DataSet && not_encapsulated(element, uid) =>
            {
                return Err(ImageFrameError::NotEncapsulated { uid: uid.into() });
            }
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
                transfer_syntax_uid: uid.into(),
                decoder: codecs.decoder(uid),
            }),
        })
    }

    /// These frames within other limits than the default ones: for decoding, and for the length of a
    /// compressed frame, which [`compressed`](Self::compressed) and
    /// [`load_compressed`](Self::load_compressed) are bound by as well. They do not apply to native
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
        match &self.held {
            Held::Native(frames) => Ok(native(frames, index, frames.get(index)?)),
            Held::Compressed(compressed) => {
                let stored = compressed.stored(index, None::<&mut io::Empty>)?;
                self.decode(compressed, index, stored)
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
        match &self.held {
            Held::Native(frames) => Ok(native(frames, index, frames.load(index, source)?)),
            Held::Compressed(compressed) => {
                let stored = compressed.stored(index, Some(source))?;
                self.decode(compressed, index, stored)
            }
        }
    }

    /// Each frame in order, as [`get`](Self::get) gives it: of pixel data left unread, each is an
    /// error.
    pub fn iter(&self) -> impl Iterator<Item = Result<ImageFrame<'d>, ImageFrameError>> {
        (0..self.len()).map(|index| self.get(index))
    }

    /// Frame `index`, counted from 0, of compressed pixel data in memory, as it is stored: its
    /// fragments, joined. It is borrowed where it is a single one.
    ///
    /// This takes no decoder, and nothing is checked but the length. The last fragment can end with
    /// a byte that pads it to an even length (PS3.5 Annex A.4), which is given with the rest: where
    /// a codestream ends is for its decoder to say.
    ///
    /// # Errors
    /// - [`ImageFrameError::NotCompressed`] if the pixel data is native;
    /// - [`ImageFrameError::NoSuchFrame`] past the last frame;
    /// - [`ImageFrameError::Deferred`] if the pixel data was left unread: use
    ///   [`load_compressed`](Self::load_compressed);
    /// - [`ImageFrameError::Codec`] with [`CodecError::FrameTooLarge`] if the frame is over the
    ///   limit there is for compressed ones in decoding ([`with_limits`](Self::with_limits)).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames};
    /// use dcmkit::dictionary::{tags, uids};
    /// use dcmkit::object::{DataElement, EncapsulatedPixelData};
    /// # use dcmkit::object::Dataset;
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// # image.set_u16s(tags::ROWS, &[1])?;
    /// # image.set_u16s(tags::COLUMNS, &[3])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// # image.set_u16s(tags::BITS_STORED, &[8])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[7])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    ///
    /// // `image` is a data set with the attributes of an image. Its two frames are JPEG images, the
    /// // first in two fragments, and the offset table says where each starts.
    /// image.set_integers(tags::NUMBER_OF_FRAMES, &[2])?;
    /// let first = [&[0xFF, 0xD8, 0xFF, 0xDB][..], &[0xFF, 0xD9]];
    /// let second = &[0xFF, 0xD8, 0xFF, 0xC4, 0xFF, 0xD9][..];
    /// let pixels = EncapsulatedPixelData::new(vec![0, 22], [first[0], first[1], second]);
    /// image.insert(DataElement::encapsulated_pixel_data(pixels));
    ///
    /// let frames = ImageFrames::of(&image, uids::JPEG_BASELINE8_BIT, &CodecRegistry::new())?;
    /// assert_eq!(frames.len(), 2);
    /// assert_eq!(*frames.compressed(0)?, first.concat());
    /// assert_eq!(*frames.compressed(1)?, *second);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn compressed(&self, index: usize) -> Result<Cow<'d, [u8]>, ImageFrameError> {
        let compressed = self.held_compressed()?;
        self.join(index, compressed.stored(index, None::<&mut io::Empty>)?)
    }

    /// Frame `index`, counted from 0, of compressed pixel data in memory or left unread, as
    /// [`compressed`](Self::compressed) gives it. `source` is the one the data set was read from; it
    /// is not touched for pixel data in memory. Of pixel data left unread, only that frame is read.
    ///
    /// # Errors
    /// Those of [`compressed`](Self::compressed) but [`ImageFrameError::Deferred`], and
    /// [`ImageFrameError::Read`] if `source` fails, or ends before the frame does.
    pub fn load_compressed(
        &self,
        index: usize,
        source: &mut (impl Read + Seek),
    ) -> Result<Cow<'d, [u8]>, ImageFrameError> {
        let compressed = self.held_compressed()?;
        self.join(index, compressed.stored(index, Some(source))?)
    }

    fn held_compressed(&self) -> Result<&Compressed<'d>, ImageFrameError> {
        match &self.held {
            Held::Native(_) => Err(ImageFrameError::NotCompressed),
            Held::Compressed(compressed) => Ok(compressed),
        }
    }

    /// Decodes frame `index`, whose fragments are `stored`. Nothing is read without a decoder.
    fn decode(
        &self,
        compressed: &Compressed<'d>,
        index: usize,
        stored: Stored<'d, '_, impl Read + Seek>,
    ) -> Result<ImageFrame<'d>, ImageFrameError> {
        let failed = |source| ImageFrameError::Codec { index, source };
        let decoder = compressed.decoder().map_err(failed)?;
        let codestream = self.join(index, stored)?;
        self.decode_codestream(compressed, decoder, index, &codestream)
            .map_err(failed)
    }

    /// Puts frame `index` together from its fragments, `stored`, reading them if need be. Its length
    /// is checked before.
    fn join(
        &self,
        index: usize,
        stored: Stored<'d, '_, impl Read + Seek>,
    ) -> Result<Cow<'d, [u8]>, ImageFrameError> {
        let check = |len| {
            let checked = self.limits.check_codestream(len);
            checked.map_err(|source| ImageFrameError::Codec { index, source })
        };
        match stored {
            Stored::Loaded(fragments) => {
                check(total(fragments.iter().map(|fragment| len(fragment))))?;
                Ok(match fragments {
                    [fragment] => Cow::Borrowed(&**fragment),
                    several => Cow::Owned(several.concat()),
                })
            }
            Stored::Unread(ranges, source) => {
                check(total(ranges.iter().map(|range| u64::from(range.length))))?;
                let mut codestream = Vec::new();
                for range in ranges {
                    let fragment = range.read_from(source).map_err(ImageFrameError::Read)?;
                    if codestream.is_empty() {
                        codestream = fragment;
                    } else {
                        codestream.extend(fragment);
                    }
                }
                Ok(Cow::Owned(codestream))
            }
        }
    }

    fn decode_codestream(
        &self,
        compressed: &Compressed<'d>,
        decoder: &dyn Decoder,
        index: usize,
        codestream: &[u8],
    ) -> Result<ImageFrame<'d>, CodecError> {
        let request = DecodeRequest::new(&compressed.description, &compressed.transfer_syntax_uid)
            .with_limits(self.limits);
        let mut frame = decode_frame(decoder, codestream, &request)?;
        let loss = frame.take_loss();
        let (data, description, contradictions) = frame.into_parts();
        Ok(ImageFrame {
            index,
            data: Cow::Owned(data),
            description,
            contradictions,
            loss,
        })
    }
}

impl<'d> Compressed<'d> {
    /// The fragments of frame `index`, with `source` to read them from if they were left unread.
    fn stored<'s, S>(
        &self,
        index: usize,
        source: Option<&'s mut S>,
    ) -> Result<Stored<'d, 's, S>, ImageFrameError> {
        match &self.fragments {
            Fragments::Loaded(frames) => Ok(Stored::Loaded(fragments_of(frames, index)?)),
            Fragments::Deferred(frames) => {
                let ranges = fragments_of(frames, index)?;
                let source = source.ok_or(ImageFrameError::Deferred)?;
                Ok(Stored::Unread(ranges, source))
            }
        }
    }

    fn decoder(&self) -> Result<&dyn Decoder, CodecError> {
        self.decoder
            .as_deref()
            .ok_or_else(|| CodecRegistry::no_decoder(&self.transfer_syntax_uid))
    }
}

/// How many bytes of a fragment are looked at for the start of a codestream.
const START_LEN: usize = CodecRegistry::CODESTREAM_START_LEN;

/// What tells the start of a codestream in the transfer syntax `uid`, and the Number of Frames, if
/// the frames can be found by these starts where the offset tables and the number of fragments
/// ended in `error`. Otherwise `error` stands.
fn start_needed<'c>(
    error: FrameError,
    codecs: &'c CodecRegistry,
    uid: &str,
) -> Result<(&'c IsStart, usize), FrameError> {
    match error {
        FrameError::Unsettled {
            fragments,
            number_of_frames,
        } if fragments > number_of_frames => match codecs.codestream_start(uid) {
            Some(is_start) => Ok((is_start, number_of_frames)),
            None => Err(error),
        },
        _ => Err(error),
    }
}

/// The length of a compressed frame in fragments of these lengths.
fn total(lengths: impl Iterator<Item = u64>) -> u64 {
    lengths.fold(0, u64::saturating_add)
}

/// Frame `index` of native pixel data, whose bytes are `data`.
fn native<'d>(frames: &NativeFrames<'d>, index: usize, data: Cow<'d, [u8]>) -> ImageFrame<'d> {
    ImageFrame {
        index,
        data,
        description: frames.description().clone(),
        contradictions: Vec::new(),
        loss: None,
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
