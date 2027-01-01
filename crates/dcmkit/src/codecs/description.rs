//! The description of a data set's pixel data by its attributes (PS3.3 §C.7.6.3).

use std::borrow::Cow;

use crate::codecs::photometric::without_padding;
use crate::codecs::{AttributeError, PhotometricInterpretation, PixelDescriptionError};
use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::{DataElement, Dataset, ValueError, parse_integer_string, trim_padding};

/// The elements that hold pixel data. A top level data set may hold one of them (PS3.5 §8.2), and
/// so, by this library's choice, may an item. The Pixel Data Provider URL (0028,7FE0), which that
/// rule names as well, holds no pixel data and is not consulted.
const PIXEL_DATA: [Tag; 3] = [
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::PIXEL_DATA,
];

/// What the pixel data of a data set is: the size of the image, how its samples are stored and what
/// they mean, by the attributes of the Image Pixel Module (PS3.3 §C.7.6.3) or of its
/// floating-point counterparts (PS3.3 §C.7.6.24, §C.7.6.25).
///
/// It says what the attributes say, which in encapsulated pixel data the compressed image itself
/// may contradict.
///
/// There is one only where the attributes hold together ([`of`](Self::of)), and the `with_*`
/// functions, which say what holds after decoding or encoding, check the same. So its values can be
/// relied on:
/// - Rows, Columns, Samples per Pixel, Bits Stored and Number of Frames are not 0;
/// - Bits Allocated is 1 or a multiple of 8, and the Bits Stored that end at High Bit lie within
///   it;
/// - Samples per Pixel is the number the Photometric Interpretation goes with, and there is a
///   Planar Configuration where it is above 1, and only there;
/// - the number of bits of all frames together fits a `u64`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PixelDescription {
    rows: u16,
    columns: u16,
    samples_per_pixel: u16,
    photometric_interpretation: PhotometricInterpretation,
    planar_configuration: Option<PlanarConfiguration>,
    bits_allocated: u16,
    bits_stored: u16,
    high_bit: u16,
    sample_type: SampleType,
    number_of_frames: u32,
}

/// The order of the samples of a color image: Planar Configuration (0028,0006) (PS3.3
/// §C.7.6.3.1.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the Enumerated Values of the attribute (PS3.3 §C.7.6.3.1.3)"
)]
pub enum PlanarConfiguration {
    /// `0`: the samples of the first pixel, then those of the second: R1, G1, B1, R2, G2, B2, …
    ColorByPixel,
    /// `1`: the first sample of every pixel, then the second of every pixel: R1, R2, …, G1, G2, …
    ColorByPlane,
}

/// What a sample is: an integer by Pixel Representation (0028,0103) (PS3.5 §8.1.1), or a
/// floating-point number by the element it is in (PS3.5 §8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SampleType {
    /// An unsigned integer: Pixel Representation 0.
    Unsigned,
    /// A two's complement integer, its sign bit at High Bit: Pixel Representation 1.
    Signed,
    /// A 32-bit floating-point number, in Float Pixel Data (7FE0,0008).
    Float,
    /// A 64-bit floating-point number, in Double Float Pixel Data (7FE0,0009).
    Double,
}

impl PixelDescription {
    /// The description of the pixel data of `dataset`, from the attributes beside it.
    ///
    /// Give it the data set that itself holds the pixel data: that of an instance, or the item of a
    /// sequence for an image in there, such as a preview in an Icon Image Sequence (0088,0200).
    /// Nothing is taken from the data set around an item, whose attributes are about another image.
    ///
    /// The pixel data need not be there, so this works on a data set read up to it
    /// ([`ReadOptions::stop_before`]); the samples are then integers. Its value is not looked at:
    /// that it has the length the description asks for is not checked, nor whether it is native or
    /// encapsulated.
    ///
    /// What it takes, and what it does not hold against the data set:
    /// - An empty attribute, or one of padding only, is an absent one. Number of Frames (0028,0008)
    ///   is then 1.
    /// - NULs that end Photometric Interpretation (0028,0004) or Number of Frames are dropped as
    ///   padding, with the spaces among them: a lenient reading, as some writers pad with NUL what
    ///   PS3.5 §6.2 pads with a space. A NUL elsewhere is part of the value.
    /// - High Bit (0028,0102) may be anywhere in the cell that Bits Stored (0028,0101) fits below
    ///   it. The standard asks for one less than Bits Stored, but did not up to its 2014c edition,
    ///   and where another value puts the sample is clear (PS3.5 §8.1.1).
    /// - Planar Configuration (0028,0006) is ignored for one sample per pixel, whatever its value;
    ///   the standard has it absent there (PS3.3 §C.7.6.3.1.3).
    /// - Planar Configuration 1 with a Photometric Interpretation that asks for 0, such as
    ///   `YBR_RCT`, is accepted. Those are for compressed pixel data, or mostly used there, where
    ///   the attribute is not meaningful (PS3.3 §C.7.6.3.1.3).
    /// - Bits Stored, High Bit and Pixel Representation (0028,0103) are ignored for floating-point
    ///   samples, which take the whole cell (PS3.5 §8.2).
    /// - Floating-point pixel data may have any Photometric Interpretation, and with it several
    ///   samples per pixel, although the standard has only `MONOCHROME2` there (PS3.3 §C.7.6.24,
    ///   §C.7.6.25): where the samples are is clear, and checking the value against the IOD is for
    ///   [`validate`](crate::validate).
    /// - A Photometric Interpretation the standard does not define goes with any number of samples
    ///   per pixel.
    ///
    /// # Errors
    /// The first contradiction or invalid attribute found, going through the attributes by tag; a
    /// data set that holds more than one element of pixel data is refused before that, and one
    /// whose frames are too large together last. See [`PixelDescriptionError`] for each case but
    /// [`NoNativeSize`](PixelDescriptionError::NoNativeSize), which is for
    /// [`frame_len`](Self::frame_len) alone, and [`NotNative`](PixelDescriptionError::NotNative),
    /// which is for the codecs.
    ///
    /// # Examples
    /// The image of an instance, and the preview in it, each by its own attributes:
    /// ```
    /// use dcmkit::codecs::{PixelDescription, PixelDescriptionError};
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::{Dataset, SetError};
    ///
    /// fn image(rows: u16, columns: u16, bits: u16) -> Result<Dataset<'static>, SetError> {
    ///     let mut image = Dataset::new();
    ///     image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    ///     image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    ///     image.set_u16s(tags::ROWS, &[rows])?;
    ///     image.set_u16s(tags::COLUMNS, &[columns])?;
    ///     image.set_u16s(tags::BITS_ALLOCATED, &[bits])?;
    ///     image.set_u16s(tags::BITS_STORED, &[bits])?;
    ///     image.set_u16s(tags::HIGH_BIT, &[bits - 1])?;
    ///     image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    ///     Ok(image)
    /// }
    ///
    /// let mut instance = image(512, 512, 16)?;
    /// instance.set_sequence(tags::ICON_IMAGE_SEQUENCE, vec![image(64, 64, 8)?])?;
    ///
    /// assert_eq!(PixelDescription::of(&instance)?.frame_len()?, 512 * 512 * 2);
    /// let icon = instance.item(tags::ICON_IMAGE_SEQUENCE, 0).expect("set above");
    /// assert_eq!(PixelDescription::of(icon)?.frame_len()?, 64 * 64);
    ///
    /// // What is not there is an error, not a default.
    /// instance.remove(tags::SAMPLES_PER_PIXEL);
    /// let missing = PixelDescriptionError::Missing { tag: tags::SAMPLES_PER_PIXEL };
    /// assert_eq!(PixelDescription::of(&instance), Err(missing));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// [`ReadOptions::stop_before`]: crate::parser::ReadOptions::stop_before
    pub fn of(dataset: &Dataset<'_>) -> Result<Self, PixelDescriptionError> {
        let held = held_pixel_data(dataset)?;

        let samples_per_pixel = positive(dataset, tags::SAMPLES_PER_PIXEL)?;
        let photometric_interpretation = photometric_interpretation(dataset)?;
        check_samples(samples_per_pixel, &photometric_interpretation)?;
        let planar_configuration = if samples_per_pixel > 1 {
            Some(zero_or_one(
                dataset,
                tags::PLANAR_CONFIGURATION,
                PlanarConfiguration::ColorByPixel,
                PlanarConfiguration::ColorByPlane,
            )?)
        } else {
            None
        };
        let number_of_frames = number_of_frames(dataset)?;
        let rows = positive(dataset, tags::ROWS)?;
        let columns = positive(dataset, tags::COLUMNS)?;
        let Cell {
            bits_allocated,
            bits_stored,
            high_bit,
            sample_type,
        } = Cell::of(dataset, held)?;

        Self {
            rows,
            columns,
            samples_per_pixel,
            photometric_interpretation,
            planar_configuration,
            bits_allocated,
            bits_stored,
            high_bit,
            sample_type,
            number_of_frames,
        }
        .fitting()
    }

    /// This description of an image of `rows` by `columns` pixels: what a decoder says of a
    /// compressed image that is of another size than the attributes say.
    ///
    /// # Errors
    /// [`PixelDescriptionError::Value`] for one that is 0, and [`PixelDescriptionError::TooLarge`].
    ///
    /// # Examples
    /// ```
    /// # use dcmkit::dictionary::tags;
    /// # use dcmkit::object::Dataset;
    /// use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, PlanarConfiguration};
    /// use dcmkit::codecs::SampleType;
    ///
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// # image.set_u16s(tags::ROWS, &[512])?;
    /// # image.set_u16s(tags::COLUMNS, &[512])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
    /// # image.set_u16s(tags::BITS_STORED, &[12])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[11])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// // Of a data set with an image of 512 by 512 pixels, 12 bits stored in 16:
    /// let declared = PixelDescription::of(&image)?;
    /// let rgb = PhotometricInterpretation::Rgb;
    /// let decoded = declared
    ///     .with_size(480, 640)?
    ///     .with_samples(3, rgb, Some(PlanarConfiguration::ColorByPixel))?
    ///     .with_cell(8, 8, 7, SampleType::Unsigned)?;
    /// assert_eq!(decoded.frame_len()?, 480 * 640 * 3);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn with_size(self, rows: u16, columns: u16) -> Result<Self, PixelDescriptionError> {
        Self {
            rows: nonzero(tags::ROWS, rows)?,
            columns: nonzero(tags::COLUMNS, columns)?,
            ..self
        }
        .fitting()
    }

    /// This description with these samples for each pixel. As in [`of`](Self::of),
    /// `planar_configuration` is ignored for one sample per pixel, which has none, and a
    /// Photometric Interpretation the standard does not define goes with any number of samples.
    ///
    /// # Errors
    /// - [`PixelDescriptionError::Value`] for no samples;
    /// - [`PixelDescriptionError::SamplesPerPixel`] if `photometric_interpretation` goes with
    ///   another number;
    /// - [`PixelDescriptionError::Missing`] if there are several samples and no
    ///   `planar_configuration`;
    /// - [`PixelDescriptionError::TooLarge`].
    pub fn with_samples(
        self,
        samples_per_pixel: u16,
        photometric_interpretation: PhotometricInterpretation,
        planar_configuration: Option<PlanarConfiguration>,
    ) -> Result<Self, PixelDescriptionError> {
        nonzero(tags::SAMPLES_PER_PIXEL, samples_per_pixel)?;
        check_samples(samples_per_pixel, &photometric_interpretation)?;
        let planar_configuration = if samples_per_pixel > 1 {
            let tag = tags::PLANAR_CONFIGURATION;
            Some(planar_configuration.ok_or(PixelDescriptionError::Missing { tag })?)
        } else {
            None
        };
        Self {
            samples_per_pixel,
            photometric_interpretation,
            planar_configuration,
            ..self
        }
        .fitting()
    }

    /// This description with its samples stored so: `bits_stored` bits that end at `high_bit`, in
    /// a cell of `bits_allocated`. As in [`of`](Self::of), `bits_stored` and `high_bit` are ignored
    /// for floating-point samples, which take the whole cell.
    ///
    /// # Errors
    /// - [`PixelDescriptionError::BitsAllocated`] for a cell samples of `sample_type` cannot be in;
    /// - [`PixelDescriptionError::Value`] if no bits are stored;
    /// - [`PixelDescriptionError::BitsStored`] and [`PixelDescriptionError::HighBit`] if the bits
    ///   do not lie in the cell;
    /// - [`PixelDescriptionError::TooLarge`].
    pub fn with_cell(
        self,
        bits_allocated: u16,
        bits_stored: u16,
        high_bit: u16,
        sample_type: SampleType,
    ) -> Result<Self, PixelDescriptionError> {
        let pixel_data = match sample_type {
            SampleType::Unsigned | SampleType::Signed => tags::PIXEL_DATA,
            SampleType::Float => tags::FLOAT_PIXEL_DATA,
            SampleType::Double => tags::DOUBLE_FLOAT_PIXEL_DATA,
        };
        let float = float_cell(bits_allocated, pixel_data)?;
        let cell = if let Some(cell) = float {
            cell
        } else {
            nonzero(tags::BITS_STORED, bits_stored)?;
            check_bits_stored(bits_stored, bits_allocated)?;
            check_high_bit(high_bit, bits_stored, bits_allocated)?;
            Cell {
                bits_allocated,
                bits_stored,
                high_bit,
                sample_type,
            }
        };
        Self {
            bits_allocated: cell.bits_allocated,
            bits_stored: cell.bits_stored,
            high_bit: cell.high_bit,
            sample_type: cell.sample_type,
            ..self
        }
        .fitting()
    }

    /// This description, if the bits of all its frames fit a `u64`.
    fn fitting(self) -> Result<Self, PixelDescriptionError> {
        // With every sample counted, those that pixels share too, so that the frames fit once they
        // are decoded to one value per sample as well.
        let frame = self.frame_bits(u64::from(self.samples_per_pixel));
        if frame
            .checked_mul(u64::from(self.number_of_frames))
            .is_none()
        {
            return Err(PixelDescriptionError::TooLarge {
                rows: self.rows,
                columns: self.columns,
                samples_per_pixel: self.samples_per_pixel,
                bits_allocated: self.bits_allocated,
                number_of_frames: self.number_of_frames,
            });
        }
        Ok(self)
    }

    /// Rows (0028,0010): the height of a frame in pixels.
    #[must_use]
    pub const fn rows(&self) -> u16 {
        self.rows
    }

    /// Columns (0028,0011): the width of a frame in pixels.
    #[must_use]
    pub const fn columns(&self) -> u16 {
        self.columns
    }

    /// Samples per Pixel (0028,0002): the number of color components, also where pixels share some
    /// of their samples, as in `YBR_FULL_422`, which has 3 (PS3.3 §C.7.6.3.1.1).
    #[must_use]
    pub const fn samples_per_pixel(&self) -> u16 {
        self.samples_per_pixel
    }

    /// Photometric Interpretation (0028,0004): what the samples mean.
    #[must_use]
    pub const fn photometric_interpretation(&self) -> &PhotometricInterpretation {
        &self.photometric_interpretation
    }

    /// Planar Configuration (0028,0006): the order of the samples, or `None` for one sample per
    /// pixel. Not meaningful for most compressed pixel data (PS3.3 §C.7.6.3.1.3).
    #[must_use]
    pub const fn planar_configuration(&self) -> Option<PlanarConfiguration> {
        self.planar_configuration
    }

    /// Bits Allocated (0028,0100): the size of the cell a sample is in, 1 or a multiple of 8.
    #[must_use]
    pub const fn bits_allocated(&self) -> u16 {
        self.bits_allocated
    }

    /// Bits Stored (0028,0101): how many bits of its cell a sample takes. All of them for a
    /// floating-point sample.
    #[must_use]
    pub const fn bits_stored(&self) -> u16 {
        self.bits_stored
    }

    /// High Bit (0028,0102): the bit of the cell, counted from 0 for the least significant, that is
    /// the most significant one of the sample. The cell's top bit for a floating-point sample.
    #[must_use]
    pub const fn high_bit(&self) -> u16 {
        self.high_bit
    }

    /// What a sample is: by Pixel Representation (0028,0103) for an integer, by the element the
    /// pixel data is in for a floating-point number.
    #[must_use]
    pub const fn sample_type(&self) -> SampleType {
        self.sample_type
    }

    /// Number of Frames (0028,0008), 1 where the attribute is absent.
    #[must_use]
    pub const fn number_of_frames(&self) -> u32 {
        self.number_of_frames
    }

    /// The size in bytes of one frame in native form, uncompressed as in Pixel Data (7FE0,0010):
    /// one cell of Bits Allocated after the other, without gaps, for each sample of each pixel
    /// (PS3.5 §8.2). Of encapsulated pixel data, it is the size of a frame once decompressed, in
    /// the form the attributes describe.
    ///
    /// `YBR_FULL_422` and the retired `YBR_PARTIAL_422` have two samples for each pixel there, not
    /// three, as two pixels share the chrominance samples (PS3.3 §C.7.6.3.1.2). `YBR_ICT` and
    /// `YBR_RCT` have all three. An odd number of Rows is fine there: the chrominance is sampled at
    /// half the rate horizontally only (PS3.3 §C.7.6.3.1.2), although the example in PS3.3 Table
    /// C.7-11c asks for even Rows as well.
    ///
    /// Pixels of 1 bit are packed, eight to a byte (PS3.5 §8.1.1), and a frame whose number of
    /// pixels is no multiple of 8 counts up to the next whole byte. In native pixel data of several
    /// frames the next one starts right after the last pixel, within that byte (PS3.5 §8.1.1):
    /// there frame `n` does not start at `n * frame_len()`. [`NativeFrames`] finds it.
    ///
    /// [`NativeFrames`]: crate::codecs::NativeFrames
    ///
    /// # Errors
    /// [`PixelDescriptionError::NoNativeSize`] for `YBR_PARTIAL_420`, which has no native form,
    /// and for a 4:2:2 interpretation with an odd number of Columns. A compressed image can have
    /// either, which is why there is a description of one.
    pub fn frame_len(&self) -> Result<u64, PixelDescriptionError> {
        Ok(self.native_frame_bits()?.div_ceil(8))
    }

    /// [`frame_len`](Self::frame_len) of a description that native pixel data can have by its
    /// Photometric Interpretation too (PS3.5 §8.2).
    pub(super) fn native_frame_len(&self) -> Result<u64, PixelDescriptionError> {
        use PhotometricInterpretation::{YbrIct, YbrPartial420, YbrRct};
        if let YbrIct | YbrRct | YbrPartial420 = self.photometric_interpretation {
            return Err(PixelDescriptionError::NotNative {
                photometric_interpretation: self.photometric_interpretation.clone(),
            });
        }
        self.frame_len()
    }

    /// The bits of one frame in native form, those of [`frame_len`](Self::frame_len) that hold
    /// pixels: a multiple of 8 but for pixels of 1 bit. All frames together fit a `u64`.
    pub(super) fn native_frame_bits(&self) -> Result<u64, PixelDescriptionError> {
        use PhotometricInterpretation::{YbrFull422, YbrPartial420, YbrPartial422};
        let samples = match &self.photometric_interpretation {
            YbrFull422 | YbrPartial422 if self.columns.is_multiple_of(2) => 2,
            YbrFull422 | YbrPartial422 | YbrPartial420 => {
                return Err(PixelDescriptionError::NoNativeSize {
                    photometric_interpretation: self.photometric_interpretation.clone(),
                    columns: self.columns,
                });
            }
            _ => u64::from(self.samples_per_pixel),
        };
        Ok(self.frame_bits(samples))
    }

    /// The bits of a frame with `samples` cells for each pixel, at most `u16::MAX`.
    fn frame_bits(&self, samples: u64) -> u64 {
        // Four factors below 2^16 each, so the product is below 2^64.
        u64::from(self.rows) * u64::from(self.columns) * samples * u64::from(self.bits_allocated)
    }
}

/// The cell each sample is in, and where the sample is in it (PS3.5 §8.1.1).
struct Cell {
    bits_allocated: u16,
    bits_stored: u16,
    high_bit: u16,
    sample_type: SampleType,
}

impl Cell {
    /// The cell of the samples in the element `held` of `dataset`, or, for `None`, in the Pixel
    /// Data it does not hold.
    fn of(dataset: &Dataset<'_>, held: Option<Tag>) -> Result<Self, PixelDescriptionError> {
        let bits_allocated = unsigned(dataset, tags::BITS_ALLOCATED)?;
        let pixel_data = match held {
            Some(tag) => tag,
            None => pixel_data_to_come(dataset, bits_allocated)?,
        };
        if let Some(cell) = float_cell(bits_allocated, pixel_data)? {
            return Ok(cell);
        }

        let bits_stored = positive(dataset, tags::BITS_STORED)?;
        check_bits_stored(bits_stored, bits_allocated)?;
        let high_bit = unsigned(dataset, tags::HIGH_BIT)?;
        check_high_bit(high_bit, bits_stored, bits_allocated)?;
        let sample_type = zero_or_one(
            dataset,
            tags::PIXEL_REPRESENTATION,
            SampleType::Unsigned,
            SampleType::Signed,
        )?;
        Ok(Self {
            bits_allocated,
            bits_stored,
            high_bit,
            sample_type,
        })
    }
}

/// The cell of the floating-point samples in the element `pixel_data`, `None` where that holds
/// integers.
///
/// # Errors
/// [`PixelDescriptionError::BitsAllocated`] if samples in there cannot be of `bits_allocated`.
fn float_cell(bits_allocated: u16, pixel_data: Tag) -> Result<Option<Cell>, PixelDescriptionError> {
    let float = match pixel_data {
        tags::FLOAT_PIXEL_DATA => Some((SampleType::Float, 32)),
        tags::DOUBLE_FLOAT_PIXEL_DATA => Some((SampleType::Double, 64)),
        _ => None,
    };
    let fits = match float {
        Some((_, width)) => bits_allocated == width,
        None => bits_allocated == 1 || (bits_allocated > 0 && bits_allocated.is_multiple_of(8)),
    };
    if !fits {
        return Err(PixelDescriptionError::BitsAllocated {
            bits_allocated,
            pixel_data,
        });
    }
    Ok(float.map(|(sample_type, width)| Cell {
        bits_allocated: width,
        bits_stored: width,
        high_bit: width - 1,
        sample_type,
    }))
}

fn check_bits_stored(bits_stored: u16, bits_allocated: u16) -> Result<(), PixelDescriptionError> {
    if bits_stored > bits_allocated {
        return Err(PixelDescriptionError::BitsStored {
            bits_stored,
            bits_allocated,
        });
    }
    Ok(())
}

/// Checks that the `bits_stored`, not 0 and within the cell, that end at `high_bit` lie in it.
fn check_high_bit(
    high_bit: u16,
    bits_stored: u16,
    bits_allocated: u16,
) -> Result<(), PixelDescriptionError> {
    if high_bit >= bits_allocated || high_bit < bits_stored - 1 {
        return Err(PixelDescriptionError::HighBit {
            high_bit,
            bits_stored,
            bits_allocated,
        });
    }
    Ok(())
}

/// Checks that `photometric_interpretation` goes with this number of samples.
fn check_samples(
    samples_per_pixel: u16,
    photometric_interpretation: &PhotometricInterpretation,
) -> Result<(), PixelDescriptionError> {
    match photometric_interpretation.samples_per_pixel() {
        Some(samples) if samples != samples_per_pixel => {
            Err(PixelDescriptionError::SamplesPerPixel {
                samples_per_pixel,
                photometric_interpretation: photometric_interpretation.clone(),
            })
        }
        _ => Ok(()),
    }
}

/// The element of pixel data `dataset` holds, if it holds one, whatever its value.
pub(super) fn held_pixel_data(dataset: &Dataset<'_>) -> Result<Option<Tag>, PixelDescriptionError> {
    let mut held = PIXEL_DATA
        .into_iter()
        .filter(|tag| dataset.get(*tag).is_some());
    match (held.next(), held.next()) {
        (Some(first), Some(second)) => {
            Err(PixelDescriptionError::SeveralPixelData { first, second })
        }
        (first, _) => Ok(first),
    }
}

/// Whether `dataset`, which holds no pixel data, was read only up to before an element that could
/// hold it.
pub(super) fn pixel_data_may_be_unread(dataset: &Dataset<'_>) -> bool {
    PIXEL_DATA
        .into_iter()
        .any(|tag| may_be_unread(dataset, tag))
}

/// The element the pixel data of `dataset`, which holds none, is taken to be in: Pixel Data
/// (7FE0,0010). Where the data set was read in part, up to before a floating-point one that samples
/// of `bits_allocated` can be in, that is not known. Samples of another size can only be in Pixel
/// Data.
fn pixel_data_to_come(
    dataset: &Dataset<'_>,
    bits_allocated: u16,
) -> Result<Tag, PixelDescriptionError> {
    let float = match bits_allocated {
        32 => Some(tags::FLOAT_PIXEL_DATA),
        64 => Some(tags::DOUBLE_FLOAT_PIXEL_DATA),
        _ => None,
    };
    match float {
        Some(tag) if may_be_unread(dataset, tag) => Err(PixelDescriptionError::Unread { tag }),
        _ => Ok(tags::PIXEL_DATA),
    }
}

/// Whether `dataset`, which does not hold `tag`, was read only up to before it.
fn may_be_unread(dataset: &Dataset<'_>, tag: Tag) -> bool {
    dataset.unread_from().is_some_and(|from| tag >= from)
}

/// The element `tag` of `dataset`, `None` if it is absent or has no value.
///
/// # Errors
/// [`PixelDescriptionError::Unread`] if the value was left unread, or whether there is one is not
/// known.
fn attribute<'d, 'a>(
    dataset: &'d Dataset<'a>,
    tag: Tag,
) -> Result<Option<&'d DataElement<'a>>, PixelDescriptionError> {
    match dataset.get(tag) {
        Some(element) if element.is_deferred() => Err(PixelDescriptionError::Unread { tag }),
        Some(element) => Ok(Some(element).filter(|element| !is_empty(element))),
        None if may_be_unread(dataset, tag) => Err(PixelDescriptionError::Unread { tag }),
        None => Ok(None),
    }
}

/// Whether `element` has no value: its value field is empty, or, of a character string, only
/// padding, NULs included ([`without_padding`]).
pub(super) fn is_empty(element: &DataElement<'_>) -> bool {
    element.value_bytes().is_some_and(|bytes| {
        trim_padding(element.vr, bytes).unwrap_or(bytes).is_empty()
            || (element.vr.padding() == Some(b' ') && bytes.iter().all(|b| matches!(b, b' ' | 0)))
    })
}

/// [`attribute`], one that must be there.
fn required<'d, 'a>(
    dataset: &'d Dataset<'a>,
    tag: Tag,
) -> Result<&'d DataElement<'a>, PixelDescriptionError> {
    attribute(dataset, tag)?.ok_or(PixelDescriptionError::Missing { tag })
}

/// The one value of the required US attribute `tag`.
fn unsigned(dataset: &Dataset<'_>, tag: Tag) -> Result<u16, PixelDescriptionError> {
    let element = required(dataset, tag)?;
    single_us(element).map_err(|source| PixelDescriptionError::Value { tag, source })
}

/// [`unsigned`], one that cannot be 0.
fn positive(dataset: &Dataset<'_>, tag: Tag) -> Result<u16, PixelDescriptionError> {
    nonzero(tag, unsigned(dataset, tag)?)
}

/// `value`, that of `tag`, which cannot be 0.
pub(super) fn nonzero(tag: Tag, value: u16) -> Result<u16, PixelDescriptionError> {
    match value {
        0 => Err(not_allowed(tag, 0)),
        value => Ok(value),
    }
}

/// [`unsigned`], one whose Enumerated Values are 0 and 1, which mean `zero` and `one`.
fn zero_or_one<T>(
    dataset: &Dataset<'_>,
    tag: Tag,
    zero: T,
    one: T,
) -> Result<T, PixelDescriptionError> {
    match unsigned(dataset, tag)? {
        0 => Ok(zero),
        1 => Ok(one),
        value => Err(not_allowed(tag, i32::from(value))),
    }
}

fn not_allowed(tag: Tag, value: i32) -> PixelDescriptionError {
    PixelDescriptionError::Value {
        tag,
        source: AttributeError::NotAllowed { value },
    }
}

fn photometric_interpretation(
    dataset: &Dataset<'_>,
) -> Result<PhotometricInterpretation, PixelDescriptionError> {
    let tag = tags::PHOTOMETRIC_INTERPRETATION;
    let element = required(dataset, tag)?;
    let code = single_text(element, &[Vr::Cs])
        .map_err(|source| PixelDescriptionError::Value { tag, source })?;
    Ok(PhotometricInterpretation::from_code(&code))
}

/// Number of Frames (0028,0008), 1 without one.
fn number_of_frames(dataset: &Dataset<'_>) -> Result<u32, PixelDescriptionError> {
    let tag = tags::NUMBER_OF_FRAMES;
    let Some(element) = attribute(dataset, tag)? else {
        return Ok(1);
    };
    let value =
        single_is(element).map_err(|source| PixelDescriptionError::Value { tag, source })?;
    u32::try_from(value)
        .ok()
        .filter(|frames| *frames > 0)
        .ok_or_else(|| not_allowed(tag, value))
}

/// The one value of `element`, which is not empty, as a US.
fn single_us(element: &DataElement<'_>) -> Result<u16, AttributeError> {
    expect_vr(element, &[Vr::Us])?;
    let values = element.as_u16s()?;
    match *values {
        [value] => Ok(value),
        ref several => Err(AttributeError::SeveralValues {
            count: several.len(),
        }),
    }
}

/// The one value of `element`, which is not empty, as an IS.
fn single_is(element: &DataElement<'_>) -> Result<i32, AttributeError> {
    let text = single_text(element, &[Vr::Is])?;
    parse_integer_string(&text).map_err(|source| {
        AttributeError::Unreadable(ValueError::Parse {
            index: 0,
            vr: Vr::Is,
            source,
        })
    })
}

/// The text of `element`, of one of the VRs `vrs`, which can have several values, if it is one,
/// without the padding at its end.
fn single_text<'d>(
    element: &'d DataElement<'_>,
    vrs: &'static [Vr],
) -> Result<Cow<'d, str>, AttributeError> {
    expect_vr(element, vrs)?;
    // The field as a whole, not a list of its values, which could take many times its size.
    let text = element.text()?;
    match text.split('\\').count() {
        1 => Ok(match text {
            Cow::Borrowed(text) => Cow::Borrowed(without_padding(text)),
            Cow::Owned(text) => Cow::Owned(without_padding(&text).to_owned()),
        }),
        count => Err(AttributeError::SeveralValues { count }),
    }
}

fn expect_vr(element: &DataElement<'_>, expected: &'static [Vr]) -> Result<(), ValueError> {
    if expected.contains(&element.vr) {
        Ok(())
    } else {
        Err(ValueError::VrMismatch {
            expected,
            actual: element.vr,
        })
    }
}

#[cfg(test)]
mod tests;
