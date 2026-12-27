//! Pixel data: what the pixels of an image are, by the attributes that describe them (PS3.3
//! §C.7.6.3), and the frames of native pixel data (PS3.5 §8.1.1, §8.2).
//!
//! [`PixelDescription::of`] takes the data set that holds the pixel data, or a sequence item that
//! does, and gives the size of the image, how its samples are stored and what they mean, checked:
//! where an attribute that is needed is missing or not valid, or attributes contradict each other
//! on how the samples are stored, there is a [`PixelDescriptionError`] that names them and no
//! description. Some departures from the standard that leave this clear are accepted;
//! [`PixelDescription::of`] lists them.
//!
//! [`NativeFrames::of`] gives the frames of native (uncompressed) pixel data, one at a time: of a
//! value in memory, and of one left unread, where only the bytes of that frame are read. Decoding
//! encapsulated pixel data is not here yet.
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

mod description;
mod error;
mod native;
mod photometric;

pub use description::{PixelDescription, PlanarConfiguration, SampleType};
pub use error::{AttributeError, NativeFrameError, PixelDescriptionError};
pub use native::NativeFrames;
pub use photometric::PhotometricInterpretation;
