//! Pixel data: what the pixels of an image are, by the attributes that describe them (PS3.3
//! §C.7.6.3), and the frames of an image, native or compressed (PS3.5 §8.2, Annex A.4).
//!
//! [`PixelDescription::of`] takes the data set that holds the pixel data, or a sequence item that
//! does, and gives the size of the image, how its samples are stored and what they mean, checked:
//! where an attribute that is needed is missing or not valid, or attributes contradict each other
//! on how the samples are stored, there is a [`PixelDescriptionError`] that names them and no
//! description. Some departures from the standard that leave this clear are accepted;
//! [`PixelDescription::of`] lists them.
//!
//! [`NativeFrames::of`] gives the frames of native (uncompressed) pixel data, one at a time: of a
//! value in memory, and of one left unread, where only the bytes of that frame are read.
//!
//! [`ImageFrames::of`] gives the frames of any pixel data in the same form, compressed ones decoded
//! with the codec that a [`CodecRegistry`] has for the transfer syntax. [`CodecRegistry::encode`] is
//! the way back: it compresses a native frame. The table there says for which transfer syntaxes the
//! library has a codec; an application can add its own, or replace one. [`ImageFrames::compressed`]
//! gives a frame as it is stored, which takes no codec.
//!
//! [`ImageFrame::samples`], or [`FrameSamples::of`] for the bytes of any native frame, gives the
//! samples of a frame as numbers, whatever the cells they are in, color by pixel or color by plane.
//!
//! [`to_rgb`] converts the bytes of a color frame in YCbCr, native or decoded, to RGB.
//!
//! [`Renderer`] makes the 8-bit picture of a frame that a screen shows: of grayscale by the Modality
//! LUT or rescale and the VOI LUT or window of the data set, or by a window of yours; of color, also of
//! one in YCbCr or with a palette, in RGB.
//!
//! [`Transcoder`] converts a whole file, or a bare data set, to another transfer syntax, compressed or
//! not, and rewrites the attributes that say how its pixel data is encoded. It compresses with a loss
//! only if you allow it ([`Transcoder::with_lossy`]).
//!
//! [`JpegEncapsulator`] makes a DICOM file from a JPEG file, whose codestream stays as it is.
//!
//! # Examples
//! ```
//! use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, PlanarConfiguration};
//! use dcmkit::dictionary::tags;
//! use dcmkit::object::Dataset;
//!
//! let mut image = Dataset::new();
//! image.set_u16s(tags::SAMPLES_PER_PIXEL, &[3])?;
//! image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
//! image.set_u16s(tags::PLANAR_CONFIGURATION, &[0])?;
//! image.set_u16s(tags::ROWS, &[480])?;
//! image.set_u16s(tags::COLUMNS, &[640])?;
//! image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
//! image.set_u16s(tags::BITS_STORED, &[8])?;
//! image.set_u16s(tags::HIGH_BIT, &[7])?;
//! image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
//!
//! let pixels = PixelDescription::of(&image)?;
//! assert_eq!((pixels.rows(), pixels.columns()), (480, 640));
//! assert_eq!(*pixels.photometric_interpretation(), PhotometricInterpretation::Rgb);
//! assert_eq!(pixels.planar_configuration(), Some(PlanarConfiguration::ColorByPixel));
//! assert_eq!(pixels.number_of_frames(), 1, "one where the attribute is absent");
//! assert_eq!(pixels.frame_len()?, 480 * 640 * 3);
//!
//! image.set_u16s(tags::BITS_STORED, &[12])?;
//! assert_eq!(
//!     PixelDescription::of(&image).unwrap_err().to_string(),
//!     "Bits Stored (0028,0101) 12 is above Bits Allocated (0028,0100) 8"
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The second frame of a file, without reading the rest of its pixel data:
//! ```no_run
//! use dcmkit::codecs::NativeFrames;
//! use dcmkit::parser::{ReadOptions, read_file_from};
//! use std::fs::File;
//! use std::io::BufReader;
//!
//! let mut source = BufReader::new(File::open("image.dcm")?);
//! let options = ReadOptions::new().with_defer_values_above(1024);
//! let file = read_file_from(&mut source, options)?;
//!
//! let frames = NativeFrames::of(&file.dataset)?;
//! println!("{} frames of {} bytes", frames.len(), frames.description().frame_len()?);
//! let second = frames.load(1, &mut source)?;
//! println!("the first byte of the second: {}", second[0]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # A codec of your own
//! A type that implements [`Decoder`], [`Encoder`] or both, registered for a transfer syntax: a
//! private one, or one the library has a codec for, which it then replaces. The one here writes an
//! image as its number of rows, its number of columns, and how often each sample repeats:
//! ```
//! use dcmkit::codecs::{
//!     CodecError, CodecRegistry, CodestreamHeader, Compression, DecodeRequest, Decoded, Decoder,
//!     Encoded, Encoder, ImageFrames, PixelDescription,
//! };
//! use dcmkit::dictionary::tags;
//! use dcmkit::object::{DataElement, Dataset, EncapsulatedPixelData};
//!
//! #[derive(Debug)]
//! struct Runs;
//!
//! /// The numbers of rows and columns, and what follows them.
//! fn split(codestream: &[u8]) -> Result<([u8; 2], &[u8]), CodecError> {
//!     match codestream {
//!         [rows, columns, runs @ ..] => Ok(([*rows, *columns], runs)),
//!         _ => Err(CodecError::malformed("no header")),
//!     }
//! }
//!
//! impl Decoder for Runs {
//!     fn header(&self, codestream: &[u8]) -> Result<CodestreamHeader, CodecError> {
//!         let ([rows, columns], _) = split(codestream)?;
//!         Ok(CodestreamHeader::new().with_rows(rows.into()).with_columns(columns.into()))
//!     }
//!
//!     fn decode(
//!         &self,
//!         codestream: &[u8],
//!         request: &DecodeRequest<'_>,
//!     ) -> Result<Decoded, CodecError> {
//!         let ([rows, columns], runs) = split(codestream)?;
//!         // The size is the codestream's, everything else that of the data set.
//!         let description = request.description().clone().with_size(rows.into(), columns.into())?;
//!         if description.bits_allocated() != 8 {
//!             return Err(CodecError::unsupported("only samples of 8 bits"));
//!         }
//!         let len = usize::from(rows) * usize::from(columns);
//!         let mut frame = Vec::with_capacity(len);
//!         for run in runs.chunks_exact(2) {
//!             if usize::from(run[0]) > len - frame.len() {
//!                 return Err(CodecError::malformed("more samples than pixels"));
//!             }
//!             frame.extend(std::iter::repeat_n(run[1], run[0].into()));
//!         }
//!         if frame.len() < len {
//!             return Err(CodecError::malformed("fewer samples than pixels"));
//!         }
//!         Ok(Decoded::new(frame, description))
//!     }
//! }
//!
//! impl Encoder for Runs {
//!     fn encode(
//!         &self,
//!         frame: &[u8],
//!         description: &PixelDescription,
//!     ) -> Result<Encoded, CodecError> {
//!         let size = (u8::try_from(description.rows()), u8::try_from(description.columns()));
//!         let (Ok(rows), Ok(columns)) = size else {
//!             return Err(CodecError::unsupported("only up to 255 rows and columns"));
//!         };
//!         if (description.samples_per_pixel(), description.bits_allocated()) != (1, 8) {
//!             return Err(CodecError::unsupported("only one sample of 8 bits per pixel"));
//!         }
//!         let mut codestream = vec![rows, columns];
//!         for same in frame.chunk_by(|one, next| one == next) {
//!             for run in same.chunks(255) {
//!                 codestream.extend([run.len() as u8, run[0]]);
//!             }
//!         }
//!         Ok(Encoded::new(codestream, description.clone(), Compression::Lossless))
//!     }
//!
//!     fn is_lossy(&self) -> bool {
//!         false
//!     }
//! }
//!
//! let mut image = Dataset::new();
//! image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
//! image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
//! image.set_u16s(tags::ROWS, &[100])?;
//! image.set_u16s(tags::COLUMNS, &[100])?;
//! image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
//! image.set_u16s(tags::BITS_STORED, &[8])?;
//! image.set_u16s(tags::HIGH_BIT, &[7])?;
//! image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
//!
//! // A UID of your own, for a transfer syntax of your own.
//! let syntax = "1.2.826.0.1.3680043.9.9999.7";
//! let codecs = CodecRegistry::new().with_decoder(syntax, Runs).with_encoder(syntax, Runs);
//!
//! let encoded = codecs.encode(syntax, &[42; 10_000], &PixelDescription::of(&image)?)?;
//! assert_eq!(*encoded.compression(), Compression::Lossless);
//! assert!(encoded.ratio() > 100.0);
//! let pixels = EncapsulatedPixelData::new(vec![], encoded.into_fragments());
//! image.insert(DataElement::encapsulated_pixel_data(pixels));
//!
//! let frames = ImageFrames::of(&image, syntax, &codecs)?;
//! assert_eq!(frames.get(0)?.data(), [42; 10_000]);
//!
//! // Attributes that are wrong do not harm the frame, and it says so.
//! image.set_u16s(tags::ROWS, &[90])?;
//! let frames = ImageFrames::of(&image, syntax, &codecs)?;
//! let frame = frames.get(0)?;
//! assert_eq!(frame.data().len(), 10_000);
//! assert_eq!(frame.description().rows(), 100);
//! assert_eq!(
//!     frame.contradictions()[0].to_string(),
//!     "the codestream has 100 rows, and Rows (0028,0010) is 90"
//! );
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod codec;
mod color;
mod contradiction;
mod decode;
mod deflated;
mod description;
mod encapsulate;
mod encode;
mod error;
mod image;
mod jpeg;
mod jpeg2000;
mod jpeg_ls;
#[cfg(feature = "jpeg-xl")]
mod jpeg_xl;
mod markers;
mod native;
mod photometric;
mod registry;
mod render;
mod rle;
mod samples;
mod start;
mod transcode;
mod uncompressed;
mod writer;

pub use codec::{
    CodestreamHeader, Compression, DecodeLimits, DecodeRequest, Decoded, Decoder, Encoded, Encoder,
};
pub use color::to_rgb;
pub use contradiction::Contradiction;
pub use deflated::{DeflatedImageFrame, DeflatedImageFrameError};
pub use description::{PixelDescription, PlanarConfiguration, SampleType};
pub use encapsulate::{
    EncapsulateJpegError, EncapsulateJpegIssue, EncapsulatedJpeg, JpegEncapsulator, JpegMetadata,
};
pub use error::{
    AttributeError, CodecError, ColorError, ImageFrameError, NativeFrameError,
    PixelDescriptionError, SampleError,
};
pub use image::{ImageFrame, ImageFrames};
pub use jpeg::{JpegBaselineEncoder, JpegColor, JpegDecoder, JpegError, JpegLosslessEncoder};
pub use jpeg_ls::{JpegLsDecoder, JpegLsEncoder, JpegLsError};
#[cfg(feature = "jpeg-xl")]
#[cfg_attr(docsrs, doc(cfg(feature = "jpeg-xl")))]
pub use jpeg_xl::{JpegXlDecoder, JpegXlError};
pub use jpeg2000::{Jpeg2000Decoder, Jpeg2000Encoder, Jpeg2000Error};
pub use native::NativeFrames;
pub use photometric::PhotometricInterpretation;
pub use registry::{CodecRegistry, EncodedFrame};
pub use render::{
    Applied, AppliedVoi, LutChoice, PixelFormat, RenderError, RenderIssue, Rendered, Renderer, Voi,
    VoiLutFunction, Window, WindowChoice, WindowError,
};
pub use rle::{RleLossless, RleLosslessError};
pub use samples::{FrameSamples, Sample, SampleValues};
pub use transcode::{ImageTranscodeError, LossyUid, TranscodeIssue, Transcoded, Transcoder};
pub use uncompressed::{EncapsulatedUncompressed, EncapsulatedUncompressedError};
