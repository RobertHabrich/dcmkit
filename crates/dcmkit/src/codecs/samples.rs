//! The samples of a native frame as numbers (PS3.5 §8.1.1, PS3.3 §C.7.6.3.1).

use std::borrow::Cow;

use crate::codecs::{
    PhotometricInterpretation, PixelDescription, PlanarConfiguration, SampleError, SampleType,
};

mod cells;
mod sample;

use cells::Cells;
pub use sample::Sample;

/// The samples of one native frame: its bytes, seen as numbers by its description.
///
/// [`ImageFrame::samples`] gives them of a frame of any image, [`of`](Self::of) of any bytes that
/// are a native frame, such as those that [`NativeFrames`] or a codec gives. Making one costs
/// nothing: the samples are read when they are asked for, in one of three ways:
/// - [`values`](Self::values): in the narrowest type that holds them, borrowed from the bytes where
///   they permit it;
/// - [`to_vec`](Self::to_vec): in the type you want, if that holds every value there can be;
/// - [`copy_to`](Self::copy_to): the same into a buffer of yours, which can be used for one frame
///   after the other. For large images most of the time of `to_vec` goes into the memory it
///   allocates.
///
/// # What a sample is
/// The Bits Stored (0028,0101) of its cell that end at High Bit (0028,0102), as an unsigned or a
/// two's complement integer by Pixel Representation (0028,0103), or a floating-point number (PS3.5
/// §8.1.1, §8.2). What the other bits of the cell hold does not matter; the standard does not say
/// what it is. Neither a rescale nor a conversion of color is applied.
///
/// Cells of 1 bit and of any number of whole bytes are read, with the samples anywhere in them, up
/// to 64 bits stored.
///
/// # The order
/// Each of the three gives the samples color by pixel (R1, G1, B1, R2, …) or color by plane (R1,
/// R2, …, G1, …), as you ask, whatever the order they are stored in (Planar Configuration
/// (0028,0006), PS3.3 §C.7.6.3.1.3). For one sample per pixel there is no difference.
///
/// # Shared chrominance
/// In `YBR_FULL_422` and the retired `YBR_PARTIAL_422`, two pixels share a CB and a CR value, which
/// are those at the first of them (PS3.3 §C.7.6.3.1.2). Here each pixel has all three samples: the
/// CB and the CR are given for both pixels, as they are stored, not interpolated. So the samples of
/// a `YBR_FULL_422` frame mean what those of a `YBR_FULL` one do.
///
/// # Memory
/// The result has [`sample_count`](Self::sample_count) numbers, which can take far more memory than
/// the bytes of the frame: `size_of::<T>() * 8 / bits_allocated` times as much, and 1.5 times that
/// for shared chrominance. For cells of 1 bit, that is 8 times in the `u8` that
/// [`values`](Self::values) gives, and 64 times in an `i64` or an `f64`. There is no limit on it
/// here, nor on the size of a native frame. To bound it, compare `sample_count` with what you
/// accept before you ask for the samples, or read them into a buffer of your own with
/// [`copy_to`](Self::copy_to).
///
/// # Examples
/// Two pixels of 12 bits in 16, signed, with something in the four bits that are not theirs:
/// ```
/// use dcmkit::codecs::{FrameSamples, PixelDescription, PlanarConfiguration, SampleValues};
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::Dataset;
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[1])?;
/// image.set_u16s(tags::COLUMNS, &[2])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
/// image.set_u16s(tags::BITS_STORED, &[12])?;
/// image.set_u16s(tags::HIGH_BIT, &[11])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[1])?;
///
/// let order = PlanarConfiguration::ColorByPixel; // no matter which, for one sample per pixel
/// let bytes = [0x05, 0xA0, 0xFF, 0x7F];
/// let description = PixelDescription::of(&image)?;
/// let samples = FrameSamples::of(&bytes, &description)?;
/// assert_eq!(samples.values(order), SampleValues::I16(vec![5, -1].into()));
/// assert_eq!(samples.to_vec::<f32>(order)?, [5.0, -1.0]);
/// assert!(samples.to_vec::<i8>(order).is_err(), "12 bits do not fit");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// [`ImageFrame::samples`]: crate::codecs::ImageFrame::samples
/// [`NativeFrames`]: crate::codecs::NativeFrames
#[derive(Debug, Clone, Copy)]
pub struct FrameSamples<'a> {
    cells: Cells<'a>,
    stored: Stored,
    /// The samples of one plane. Not 0.
    pixels: usize,
    /// All samples, the shared ones counted for each pixel. As many of the narrowest type that
    /// holds them fit in memory by their number.
    count: usize,
}

/// The order the samples are stored in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stored {
    /// One sample per pixel.
    Single,
    /// So many samples per pixel, above 1, in this order.
    Full(usize, PlanarConfiguration),
    /// The two Y of two pixels, and the CB and the CR they share (PS3.3 §C.7.6.3.1.2).
    Shared,
}

/// The samples of a frame in the narrowest type that holds Bits Stored (0028,0101) of them, by
/// [`FrameSamples::values`]: up to 8 bits in [`U8`](Self::U8) or [`I8`](Self::I8), also where the
/// cell is larger, up to 16 in [`U16`](Self::U16) or [`I16`](Self::I16), and so on.
///
/// For one type instead of ten, use [`FrameSamples::to_vec`]: an `i32` holds the samples of nearly
/// all images, and an `f64` also unsigned ones of 32 bits and floating-point ones.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
#[expect(
    missing_docs,
    reason = "each is the values in the type it is named after"
)]
pub enum SampleValues<'a> {
    U8(Cow<'a, [u8]>),
    I8(Cow<'a, [i8]>),
    U16(Cow<'a, [u16]>),
    I16(Cow<'a, [i16]>),
    U32(Cow<'a, [u32]>),
    I32(Cow<'a, [i32]>),
    U64(Cow<'a, [u64]>),
    I64(Cow<'a, [i64]>),
    F32(Cow<'a, [f32]>),
    F64(Cow<'a, [f64]>),
}

/// How many samples are read at once where their order changes: a multiple of 3 and of 4, for the
/// samples of whole pixels, and of 8, for whole bytes of 1-bit cells.
const BLOCK: usize = 1536;

impl<'a> FrameSamples<'a> {
    /// The samples of `frame`, the bytes of a native frame as `description` says. Nothing is read
    /// yet.
    ///
    /// `YBR_RCT` and `YBR_ICT`, which no native frame should have (PS3.5 §8.2), are three samples
    /// per pixel as any other; whether the label is right is not for this to say.
    ///
    /// # Errors
    /// The first of these that holds:
    /// - [`SampleError::Description`] if there is no native frame of this description:
    ///   `YBR_PARTIAL_420`, or shared chrominance with an odd number of columns;
    /// - [`SampleError::SharedByPlane`] for shared chrominance with Planar Configuration 1;
    /// - [`SampleError::BitsStored`] for more than 64 bits stored;
    /// - [`SampleError::WrongLength`] if `frame` does not have exactly
    ///   [`PixelDescription::frame_len`] bytes;
    /// - [`SampleError::TooLarge`] if the samples do not fit into memory by their number, as those
    ///   of a large image of 1-bit cells on a 32-bit target.
    ///
    /// # Examples
    /// An RGB image of two pixels, stored color by plane:
    /// ```
    /// # use dcmkit::codecs::{PhotometricInterpretation, PixelDescription, SampleType};
    /// # use dcmkit::dictionary::tags;
    /// # use dcmkit::object::Dataset;
    /// use dcmkit::codecs::{FrameSamples, PlanarConfiguration};
    ///
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[3])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "RGB")?;
    /// # image.set_u16s(tags::PLANAR_CONFIGURATION, &[1])?;
    /// # image.set_u16s(tags::ROWS, &[1])?;
    /// # image.set_u16s(tags::COLUMNS, &[2])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// # image.set_u16s(tags::BITS_STORED, &[8])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[7])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// # let description = PixelDescription::of(&image)?;
    /// let samples = FrameSamples::of(&[1, 2, 10, 20, 100, 200], &description)?;
    /// let by_pixel = samples.to_vec::<u8>(PlanarConfiguration::ColorByPixel)?;
    /// assert_eq!(by_pixel, [1, 10, 100, 2, 20, 200]);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn of(frame: &'a [u8], description: &PixelDescription) -> Result<Self, SampleError> {
        use PhotometricInterpretation::{YbrFull422, YbrPartial422};

        let expected = description.frame_len()?;
        let per_pixel = description.samples_per_pixel();
        let planar_configuration = description.planar_configuration();
        let stored = match (
            description.photometric_interpretation(),
            planar_configuration,
        ) {
            (YbrFull422 | YbrPartial422, Some(PlanarConfiguration::ColorByPlane)) => {
                return Err(SampleError::SharedByPlane {
                    photometric_interpretation: description.photometric_interpretation().clone(),
                });
            }
            (YbrFull422 | YbrPartial422, _) => Stored::Shared,
            (_, Some(order)) => Stored::Full(per_pixel.into(), order),
            (_, None) => Stored::Single,
        };
        let bits_stored = description.bits_stored();
        if bits_stored > 64 {
            return Err(SampleError::BitsStored { bits_stored });
        }
        let actual = u64::try_from(frame.len()).unwrap_or(u64::MAX);
        if actual != expected {
            return Err(SampleError::WrongLength { expected, actual });
        }

        // Three factors below 2^16 each.
        let pixels = u64::from(description.rows()) * u64::from(description.columns());
        let samples = pixels * u64::from(per_pixel);
        let size = match natural(description.sample_type(), bits_stored) {
            Natural::U8 | Natural::I8 => 1,
            Natural::U16 | Natural::I16 => 2,
            Natural::U32 | Natural::I32 | Natural::F32 => 4,
            Natural::U64 | Natural::I64 | Natural::F64 => 8,
        };
        Ok(Self {
            cells: Cells::new(frame, description),
            stored,
            pixels: in_memory(pixels, size, MAX_BYTES)?,
            count: in_memory(samples, size, MAX_BYTES)?,
        })
    }

    /// How many samples there are: Samples per Pixel (0028,0002) for each pixel, also where pixels
    /// share some in the bytes. What [`values`](Self::values) and [`to_vec`](Self::to_vec) give,
    /// and the length [`copy_to`](Self::copy_to) asks for, whatever the type.
    #[must_use]
    pub const fn sample_count(&self) -> usize {
        self.count
    }

    /// The samples in the narrowest type that holds Bits Stored of them, in `order`, which has no
    /// effect for one sample per pixel.
    ///
    /// They are borrowed from the bytes of the frame if these are that already: if they are in the
    /// order asked for, no chrominance is shared, the cells have the size of the type, the bits
    /// that are not stored are 0 or, of a signed sample, all like its sign, and the bytes are
    /// aligned for the type on a little-endian machine. Whether these bits are so is looked up,
    /// which is much faster than a copy. Otherwise the samples are copied, which takes at most 8
    /// times the memory of the bytes for cells of 1 bit and 1.6 times for larger ones, and 1.5 times
    /// that if chrominance is shared ([more](Self#memory)).
    ///
    /// # Examples
    /// ```
    /// # use dcmkit::codecs::PixelDescription;
    /// # use dcmkit::dictionary::tags;
    /// # use dcmkit::object::Dataset;
    /// use dcmkit::codecs::{FrameSamples, PlanarConfiguration, SampleValues};
    ///
    /// # let mut image = Dataset::new();
    /// # image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
    /// # image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
    /// # image.set_u16s(tags::ROWS, &[1])?;
    /// # image.set_u16s(tags::COLUMNS, &[3])?;
    /// # image.set_u16s(tags::BITS_ALLOCATED, &[8])?;
    /// # image.set_u16s(tags::BITS_STORED, &[8])?;
    /// # image.set_u16s(tags::HIGH_BIT, &[7])?;
    /// # image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
    /// # let description = PixelDescription::of(&image)?;
    /// let samples = FrameSamples::of(&[7, 9, 8], &description)?;
    /// let brightest = match samples.values(PlanarConfiguration::ColorByPixel) {
    ///     SampleValues::U8(values) => values.iter().max().map(|value| u32::from(*value)),
    ///     SampleValues::U16(values) => values.iter().max().map(|value| u32::from(*value)),
    ///     _ => None,
    /// };
    /// assert_eq!(brightest, Some(9));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[must_use]
    pub fn values(&self, order: PlanarConfiguration) -> SampleValues<'a> {
        match natural(self.cells.sample_type(), self.cells.bits_stored()) {
            Natural::U8 => SampleValues::U8(self.natural(order)),
            Natural::I8 => SampleValues::I8(self.natural(order)),
            Natural::U16 => SampleValues::U16(self.natural(order)),
            Natural::I16 => SampleValues::I16(self.natural(order)),
            Natural::U32 => SampleValues::U32(self.natural(order)),
            Natural::I32 => SampleValues::I32(self.natural(order)),
            Natural::U64 => SampleValues::U64(self.natural(order)),
            Natural::I64 => SampleValues::I64(self.natural(order)),
            Natural::F32 => SampleValues::F32(self.natural(order)),
            Natural::F64 => SampleValues::F64(self.natural(order)),
        }
    }

    /// The samples as numbers of type `T`, in `order`, which has no effect for one sample per
    /// pixel.
    ///
    /// `T` can be any type that holds exactly every value a sample can have by the description, by
    /// Bits Stored and what the sample is; which values this frame has is not looked at, so that a
    /// type goes for all frames of an image or for none:
    ///
    /// | `T` | unsigned samples | signed samples | floating point |
    /// |-----|------------------|----------------|----------------|
    /// | `u8`, `u16`, `u32`, `u64` | up to 8, 16, 32, 64 bits stored | none | none |
    /// | `i8`, `i16`, `i32`, `i64` | up to 7, 15, 31, 63 | up to 8, 16, 32, 64 | none |
    /// | `f32` | up to 24 | up to 25 | 32 bits |
    /// | `f64` | up to 53 | up to 54 | 32 and 64 bits |
    ///
    /// A floating-point sample in its own type has the bits it is stored with, those of a NaN too.
    /// As an `f64`, a NaN of 32 bits is a NaN, of which bits is not said.
    ///
    /// The result can take up to 64 times the memory of the bytes: 1-bit cells in a `T` of 8 bytes,
    /// or 96 times if their chrominance is shared as well ([more](Self#memory)). To bound it, look
    /// at [`sample_count`](Self::sample_count) first, or use [`copy_to`](Self::copy_to).
    ///
    /// # Errors
    /// - [`SampleError::Type`] if `T` does not hold every value;
    /// - [`SampleError::TooLarge`] if so many of `T` do not fit into memory by their number.
    pub fn to_vec<T: Sample>(&self, order: PlanarConfiguration) -> Result<Vec<T>, SampleError> {
        self.check_type::<T>()?;
        let samples = u64::try_from(self.count).unwrap_or(u64::MAX);
        in_memory(samples, size_of::<T>(), MAX_BYTES)?;
        Ok(self.collected(order))
    }

    /// The samples as [`to_vec`](Self::to_vec) gives them, written into `out`, which must have
    /// [`sample_count`](Self::sample_count) places. All of them are written over. Nothing is
    /// allocated: `out` is the one with up to 64 times the memory of the bytes, or 96
    /// ([more](Self#memory)).
    ///
    /// # Errors
    /// - [`SampleError::Type`] if `T` does not hold every value a sample can have;
    /// - [`SampleError::BufferLength`] if `out` has another length.
    ///
    /// `out` is as it was then.
    ///
    /// # Examples
    /// One buffer for all frames of an image:
    /// ```
    /// use dcmkit::codecs::{ImageFrameError, ImageFrames, PlanarConfiguration};
    ///
    /// fn sum(frames: &ImageFrames<'_>) -> Result<i64, Box<dyn std::error::Error>> {
    ///     let mut buffer: Vec<i32> = Vec::new();
    ///     let mut sum = 0;
    ///     for frame in frames.iter() {
    ///         let frame = frame?;
    ///         let samples = frame.samples()?;
    ///         buffer.resize(samples.sample_count(), 0);
    ///         samples.copy_to(PlanarConfiguration::ColorByPixel, &mut buffer)?;
    ///         sum += buffer.iter().map(|value| i64::from(*value)).sum::<i64>();
    ///     }
    ///     Ok(sum)
    /// }
    /// ```
    pub fn copy_to<T: Sample>(
        &self,
        order: PlanarConfiguration,
        out: &mut [T],
    ) -> Result<(), SampleError> {
        self.check_type::<T>()?;
        if out.len() != self.count {
            return Err(SampleError::BufferLength {
                expected: self.count,
                actual: out.len(),
            });
        }
        self.fill(order, out);
        Ok(())
    }

    /// The samples from number `start` on, in the order they are stored in, into `out`, all of which
    /// must be there: for those who go through a frame without a copy of it.
    ///
    /// Each is converted with `as`, whether `T` holds its values or not.
    pub(in crate::codecs) fn read_stored<T: Sample>(&self, start: usize, out: &mut [T]) {
        self.cells.read(start, out);
    }

    /// What the samples are, and how many bits they have.
    pub(in crate::codecs) const fn kind(&self) -> (SampleType, u16) {
        (self.cells.sample_type(), self.cells.bits_stored())
    }

    fn check_type<T: Sample>(&self) -> Result<(), SampleError> {
        let (sample_type, bits_stored) = (self.cells.sample_type(), self.cells.bits_stored());
        if T::RANGE.holds(sample_type, bits_stored) {
            Ok(())
        } else {
            Err(SampleError::Type {
                name: T::NAME,
                sample_type,
                bits_stored,
            })
        }
    }

    /// The samples as `T`, the [`Natural`] type for them.
    fn natural<T: Sample>(&self, order: PlanarConfiguration) -> Cow<'a, [T]> {
        match self.borrowed(order) {
            Some(values) => Cow::Borrowed(values),
            None => Cow::Owned(self.collected(order)),
        }
    }

    /// The bytes as the samples in `order`, if they are that. `T` is the [`Natural`] type for them.
    fn borrowed<T: Sample>(&self, order: PlanarConfiguration) -> Option<&'a [T]> {
        let little_endian = cfg!(target_endian = "little") || size_of::<T>() == 1;
        if !little_endian
            || usize::from(self.cells.bits_allocated()) != size_of::<T>() * 8
            || !self.is_stored_in(order)
        {
            return None;
        }
        bytemuck::try_cast_slice(self.cells.bytes())
            .ok()
            .filter(|_| self.cells.are_samples())
    }

    /// Whether the samples in `order` are those of the cells, one after the other.
    fn is_stored_in(&self, order: PlanarConfiguration) -> bool {
        match self.stored {
            Stored::Single => true,
            Stored::Full(_, stored) => stored == order,
            Stored::Shared => false,
        }
    }

    /// The samples as `T`, which holds them, and as many fit into memory by their number.
    fn collected<T: Sample>(&self, order: PlanarConfiguration) -> Vec<T> {
        let mut out = vec![T::zeroed(); self.count];
        self.fill(order, &mut out);
        out
    }

    /// Writes the samples into `out`, which has a place for each, as `T`, which holds them.
    fn fill<T: Sample>(&self, order: PlanarConfiguration, out: &mut [T]) {
        use PlanarConfiguration::{ColorByPixel, ColorByPlane};
        match (self.stored, order) {
            (Stored::Shared, ColorByPixel) => self.expand_by_pixel(out),
            (Stored::Shared, ColorByPlane) => self.expand_by_plane(out),
            (Stored::Full(3, ColorByPlane), ColorByPixel) => self.three_by_pixel(out),
            (Stored::Full(3, ColorByPixel), ColorByPlane) => self.three_by_plane(out),
            (Stored::Full(planes, ColorByPlane), ColorByPixel) => self.any_by_pixel(planes, out),
            (Stored::Full(planes, ColorByPixel), ColorByPlane) => self.any_by_plane(planes, out),
            (Stored::Single, _)
            | (Stored::Full(_, ColorByPixel), ColorByPixel)
            | (Stored::Full(_, ColorByPlane), ColorByPlane) => self.cells.read(0, out),
        }
    }

    /// Two Y, CB and CR of the cells as Y, CB, CR of either pixel.
    fn expand_by_pixel<T: Sample>(&self, out: &mut [T]) {
        let mut block = [T::zeroed(); BLOCK];
        for (index, pixels) in out.chunks_mut(BLOCK / 4 * 6).enumerate() {
            let (block, _) = block.split_at_mut(pixels.len() / 6 * 4);
            self.cells.read(index * BLOCK, block);
            let (pairs, _) = pixels.as_chunks_mut::<6>();
            for (pair, [y1, y2, cb, cr]) in pairs.iter_mut().zip(block.as_chunks().0) {
                *pair = [*y1, *cb, *cr, *y2, *cb, *cr];
            }
        }
    }

    /// Two Y, CB and CR of the cells into three planes.
    fn expand_by_plane<T: Sample>(&self, out: &mut [T]) {
        const PIXELS: usize = BLOCK / 2;
        let mut block = [T::zeroed(); BLOCK];
        let (y, rest) = out.split_at_mut(self.pixels);
        let (cb, cr) = rest.split_at_mut(self.pixels);
        let planes = y.chunks_mut(PIXELS).zip(cb.chunks_mut(PIXELS));
        for (index, ((y, cb), cr)) in planes.zip(cr.chunks_mut(PIXELS)).enumerate() {
            let (block, _) = block.split_at_mut(y.len() * 2);
            self.cells.read(index * BLOCK, block);
            let luminance = y.as_chunks_mut::<2>().0.iter_mut();
            let chrominance = (cb.as_chunks_mut::<2>().0.iter_mut()).zip(cr.as_chunks_mut::<2>().0);
            for ((y, (cb, cr)), pair) in luminance.zip(chrominance).zip(block.as_chunks().0) {
                let [y1, y2, blue, red] = *pair;
                *y = [y1, y2];
                *cb = [blue; 2];
                *cr = [red; 2];
            }
        }
    }

    /// Three planes of cells as pixels.
    fn three_by_pixel<T: Sample>(&self, out: &mut [T]) {
        const PIXELS: usize = BLOCK / 3;
        let mut blocks = [[T::zeroed(); PIXELS]; 3];
        for (index, pixels) in out.chunks_mut(BLOCK).enumerate() {
            let (pixels, _) = pixels.as_chunks_mut::<3>();
            for (plane, block) in blocks.iter_mut().enumerate() {
                let (block, _) = block.split_at_mut(pixels.len());
                self.cells.read(plane * self.pixels + index * PIXELS, block);
            }
            let [first, second, third] = &blocks;
            for (((pixel, a), b), c) in pixels.iter_mut().zip(first).zip(second).zip(third) {
                *pixel = [*a, *b, *c];
            }
        }
    }

    /// Pixels of three cells into three planes.
    fn three_by_plane<T: Sample>(&self, out: &mut [T]) {
        const PIXELS: usize = BLOCK / 3;
        let mut block = [T::zeroed(); BLOCK];
        let (first, rest) = out.split_at_mut(self.pixels);
        let (second, third) = rest.split_at_mut(self.pixels);
        let planes = first.chunks_mut(PIXELS).zip(second.chunks_mut(PIXELS));
        for (index, ((first, second), third)) in planes.zip(third.chunks_mut(PIXELS)).enumerate() {
            let (block, _) = block.split_at_mut(first.len() * 3);
            self.cells.read(index * BLOCK, block);
            let samples = first.iter_mut().zip(second).zip(third);
            for (((a, b), c), pixel) in samples.zip(block.as_chunks().0) {
                [*a, *b, *c] = *pixel;
            }
        }
    }

    /// `planes` planes of cells as pixels.
    fn any_by_pixel<T: Sample>(&self, planes: usize, out: &mut [T]) {
        let mut block = [T::zeroed(); BLOCK];
        for plane in 0..planes {
            let mut left = out.iter_mut().skip(plane).step_by(planes);
            for at in (0..self.pixels).step_by(BLOCK) {
                let (block, _) = block.split_at_mut(BLOCK.min(self.pixels - at));
                self.cells.read(plane * self.pixels + at, block);
                for (sample, place) in block.iter().zip(left.by_ref()) {
                    *place = *sample;
                }
            }
        }
    }

    /// Pixels of `planes` cells, which can be more than a block, into as many planes.
    fn any_by_plane<T: Sample>(&self, planes: usize, out: &mut [T]) {
        let mut block = [T::zeroed(); BLOCK];
        let (mut plane, mut pixel) = (0, 0);
        for at in (0..self.count).step_by(BLOCK) {
            let (block, _) = block.split_at_mut(BLOCK.min(self.count - at));
            self.cells.read(at, block);
            for sample in block {
                if let Some(place) = out.get_mut(plane * self.pixels + pixel) {
                    *place = *sample;
                }
                plane += 1;
                if plane == planes {
                    (plane, pixel) = (0, pixel + 1);
                }
            }
        }
    }
}

impl SampleValues<'_> {
    /// How many samples there are.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::U8(values) => values.len(),
            Self::I8(values) => values.len(),
            Self::U16(values) => values.len(),
            Self::I16(values) => values.len(),
            Self::U32(values) => values.len(),
            Self::I32(values) => values.len(),
            Self::U64(values) => values.len(),
            Self::I64(values) => values.len(),
            Self::F32(values) => values.len(),
            Self::F64(values) => values.len(),
        }
    }

    /// Whether there are none. A frame always has some.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The variant of [`SampleValues`] for a sample.
#[derive(Debug, Clone, Copy)]
enum Natural {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    U64,
    I64,
    F32,
    F64,
}

/// The narrowest type that holds samples of `bits_stored`, at most 64.
const fn natural(sample_type: SampleType, bits_stored: u16) -> Natural {
    match (sample_type, bits_stored) {
        (SampleType::Float, _) => Natural::F32,
        (SampleType::Double, _) => Natural::F64,
        (SampleType::Unsigned, ..=8) => Natural::U8,
        (SampleType::Unsigned, ..=16) => Natural::U16,
        (SampleType::Unsigned, ..=32) => Natural::U32,
        (SampleType::Unsigned, _) => Natural::U64,
        (SampleType::Signed, ..=8) => Natural::I8,
        (SampleType::Signed, ..=16) => Natural::I16,
        (SampleType::Signed, ..=32) => Natural::I32,
        (SampleType::Signed, _) => Natural::I64,
    }
}

/// The most bytes that one allocation can have.
const MAX_BYTES: u64 = isize::MAX.unsigned_abs() as u64;

/// `samples` as a length, if as many numbers of `size` bytes take no more than `max_bytes`, at
/// most [`MAX_BYTES`], with which a `Vec` would panic.
fn in_memory(samples: u64, size: usize, max_bytes: u64) -> Result<usize, SampleError> {
    let too_large = SampleError::TooLarge {
        samples,
        sample_size: size,
    };
    let bytes = u64::try_from(size)
        .ok()
        .and_then(|size| samples.checked_mul(size));
    match bytes {
        Some(bytes) if bytes <= max_bytes => usize::try_from(samples).map_err(|_| too_large),
        _ => Err(too_large),
    }
}

#[cfg(test)]
mod tests;
