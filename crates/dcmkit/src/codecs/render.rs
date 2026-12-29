//! Rendering a frame for display in 8 bits: the grayscale pipeline of PS3.4 §N.2.1, and the colors of
//! PS3.3 §C.7.6.3.1.2.

use std::io::{self, Read, Seek};

use crate::codecs::{
    Contradiction, FrameSamples, ImageFrame, PhotometricInterpretation, PixelDescription,
    SampleError, SampleType,
};
use crate::dictionary::tags;
use crate::object::Dataset;

mod attributes;
mod color;
mod issue;
mod lut;
mod palette;
mod pixels;
mod window;

use attributes::{Attributes, StoredLut, Transformation, UsableWindow, VoiLut};
use color::Color;
pub use issue::{RenderError, RenderIssue};
use lut::InputSign;
use palette::Colors;
use pixels::{Display, Input, Modality, Pipeline};
pub use window::{VoiLutFunction, Window, WindowError};

/// Renders the frames of an image for display, in gray or in color, by the attributes of its data
/// set.
///
/// Make one for an image ([`of`](Self::of)) and keep it: it has read what the frames are rendered by,
/// and borrows nothing. Keep the [`ImageFrame`] too while its window changes, since getting it again
/// decodes it again.
///
/// What a frame is, its own [description](ImageFrame::description) says, by the Photometric
/// Interpretation (0028,0004). The picture tells by its [`format`](Rendered::format) whether it is one
/// of grays or of colors.
///
/// # Grayscale
/// Each pixel of `MONOCHROME1` and `MONOCHROME2`, and of one sample whose meaning the standard does not
/// define, goes through these steps (PS3.4 §N.2.1):
/// 1. **Padding.** A pixel with the Pixel Padding Value (0028,0120), or between it and the Pixel
///    Padding Range Limit (0028,0121), in either order, is black whatever the rest says, in
///    `MONOCHROME1` too, and takes no part in a window computed from the values. It is compared as it
///    is stored (PS3.3 §C.7.5.1.1.2). A floating-point pixel that is no number is shown so as well.
/// 2. **Modality LUT** (PS3.3 §C.11.1): the lookup table of the Modality LUT Sequence (0028,3000), or
///    Rescale Slope (0028,1053) and Rescale Intercept (0028,1052), or nothing.
/// 3. **VOI LUT** (PS3.3 §C.11.2): a window or a lookup table, which [`Voi`] selects. Its output is
///    scaled to the 256 grays, and the nearest one taken, the lighter of two that are as near.
/// 4. **`MONOCHROME1`**: the gray is subtracted from 255, so that the lowest output is white.
///
/// So 0 is black and 255 is white, in every picture. The Presentation LUT is not applied, and the
/// Presentation LUT Shape (2050,0020) that some images have is not looked at. Neither are
/// presentation states, overlays, masks and shutters.
///
/// # Color
/// - **`PALETTE COLOR`**: each pixel is the entry it has in the Palette Color Lookup Tables of the data
///   set, (0028,1101) to (0028,1103) and (0028,1201) to (0028,1203), or the first or the last one if it
///   is below or beyond them (PS3.3 §C.7.6.3.1.5). Of an entry of 16 bits, that is the higher byte.
///   Padding is black, as in grayscale. Segmented tables are not read ([`RenderError::NoPalette`]).
/// - **`RGB`**: the range that Bits Stored (0028,0101) permits, signed or not, is scaled to 0 to 255,
///   and the nearest value taken. So 8 bits stay as they are.
/// - **`YBR_FULL`** and **`YBR_FULL_422`** are converted to RGB as [`to_rgb`](crate::codecs::to_rgb)
///   does, and then scaled so.
///
/// Nothing else is applied: no window or VOI LUT, which have no meaning for color (PS3.3
/// §C.11.2.1.2.2), so that [`Voi`] has no effect, whichever it is; no Modality LUT or rescale; and no
/// ICC profile, alpha table, or Supplemental Palette. A grayscale image that has a palette as well is
/// shown in gray.
///
/// # Which attributes
/// Those of a grayscale image can be other ones for each frame. For a multi-frame image with functional
/// groups, the Pixel Value Transformation (PS3.3 §C.7.6.16.2.9) and the Frame VOI LUT (PS3.3
/// §C.7.6.16.2.10) are each those of the frame's own item, or else the shared ones, or else what the
/// data set itself has. Each is taken as a whole: a frame with a window of its own has no use for a VOI
/// LUT at the top level. The palette is always that of the data set itself. An empty attribute is an
/// absent one.
///
/// The Modality LUT or rescale of an X-Ray angiographic or radiofluoroscopic image is left out if its
/// Pixel Intensity Relationship (0028,1040) is `LOG` or `DISP`, since it does not lead to what is to
/// be displayed ([`RenderIssue::ModalityLutNotForDisplay`]).
///
/// # What is wrong in the file
/// Attributes that contradict each other, or cannot be used, do not keep a frame from being rendered.
/// What was done instead is in the result, beside the picture ([`Applied::issues`]). Only what bears
/// on that picture is there: with a window of yours, nothing about those of the file.
///
/// An error is for what you ask for and the image does not have, for a `PALETTE COLOR` image without
/// its tables, and for a kind of frame that the library does not show ([`RenderError`]).
///
/// # Numbers and memory
/// The steps are worked out in `f64`, for samples of up to 53 bits without a loss. For up to 16 bits
/// stored, a table of the gray of each value is made first, of at most 65536 bytes, unless the frame
/// has fewer pixels than that takes; more is not allocated, whatever the size of the frame. So a new
/// window costs one pass over the pixels. For `PALETTE COLOR` it is a table of colors, three times as
/// large. `RGB` and YCbCr are worked out in integers, with a table as for gray.
///
/// The renderer itself holds two to four times what the attributes it reads take in the file as a
/// rule, and six times for a list of windows of one digit each, the most that was measured. Making it
/// takes twice that for a moment. Of a lookup table it holds at most 65536 entries, those of a palette
/// as one byte each.
///
/// # Examples
/// ```
/// use dcmkit::codecs::{AppliedVoi, CodecRegistry, ImageFrames, Renderer, Voi, Window};
/// use dcmkit::core::Vr;
/// use dcmkit::dictionary::{tags, uids};
/// use dcmkit::object::{DataElement, Dataset};
///
/// let mut image = Dataset::new();
/// image.set_u16s(tags::SAMPLES_PER_PIXEL, &[1])?;
/// image.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")?;
/// image.set_u16s(tags::ROWS, &[1])?;
/// image.set_u16s(tags::COLUMNS, &[4])?;
/// image.set_u16s(tags::BITS_ALLOCATED, &[16])?;
/// image.set_u16s(tags::BITS_STORED, &[12])?;
/// image.set_u16s(tags::HIGH_BIT, &[11])?;
/// image.set_u16s(tags::PIXEL_REPRESENTATION, &[0])?;
/// image.set_decimals(tags::RESCALE_SLOPE, &[1.0])?;
/// image.set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])?;
/// image.set_decimals(tags::WINDOW_CENTER, &[40.0])?;
/// image.set_decimals(tags::WINDOW_WIDTH, &[400.0])?;
/// // Air, water, 100 HU and bone.
/// let pixels = [24_u16, 1024, 1124, 2024].map(u16::to_le_bytes).concat();
/// image.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));
///
/// let renderer = Renderer::of(&image);
/// let frames = ImageFrames::of(&image, uids::EXPLICIT_VR_LITTLE_ENDIAN, &CodecRegistry::new())?;
/// let frame = frames.get(0)?;
///
/// // With the first window of the data set.
/// let picture = renderer.render(&frame, &Voi::Default)?;
/// assert_eq!((picture.rows(), picture.columns()), (1, 4));
/// assert_eq!(picture.pixels(), [0, 102, 166, 255]);
/// let window = Window::linear(40.0, 400.0)?;
/// let applied = picture.applied().voi();
/// assert!(matches!(applied, Some(AppliedVoi::WindowAt { index: 0, .. })));
/// assert_eq!(applied.and_then(AppliedVoi::window), Some(window));
///
/// // With one of yours, into the same buffer again.
/// let mut pixels = picture.into_pixels();
/// let bone = Voi::Window(Window::linear(500.0, 2000.0)?);
/// renderer.render_to(&frame, &bone, &mut pixels)?;
/// assert_eq!(pixels, [0, 64, 77, 191]);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
pub struct Renderer {
    attributes: Attributes,
}

/// What of the values of a frame is shown over the range of grays: the VOI LUT step. It has no effect
/// on a frame of color, whichever it is.
///
/// It is not `Copy`, as a variant to come may own what it applies, such as a lookup table of yours.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum Voi {
    /// What the data set says, or else what shows the frame as well as can be known: the first of
    /// these there is.
    /// 1. The first usable window of the data set for the frame.
    /// 2. The first usable VOI LUT. Where both are there, PS3.3 §C.11.2.1.2.2 has them for
    ///    alternatives; a window can be adjusted.
    /// 3. For up to 8 bits stored, the [full range](Self::FullRange). This is the identity that the
    ///    standard asks for where nothing is stated (PS3.3 §C.11.2.1.2.2).
    /// 4. For more bits, and floating-point samples, the [`Values`](Self::Values) of the frame. This
    ///    departs from the standard: with the identity, an image that uses a small part of its 16
    ///    bits, as one of CT does, is a nearly even gray. [`Values`](Self::Values) tells how it
    ///    differs from frame to frame.
    #[default]
    Default,
    /// This window of the data set for the frame, by its number among the values of Window Center
    /// (0028,1050) and Window Width (0028,1051), counted from 0. [`Renderer::windows`] lists them.
    WindowAt(usize),
    /// This item of the VOI LUT Sequence (0028,3010) for the frame, counted from 0.
    /// [`Renderer::voi_luts`] lists them.
    LutAt(usize),
    /// This window.
    Window(Window),
    /// From the lowest value of the frame to its highest, without the padding, on a line
    /// ([`VoiLutFunction::LinearExact`]). Infinite values are not counted, and are shown as the end
    /// they are at. If all pixels have the same value, it is the lowest output: black, or white in
    /// `MONOCHROME1`.
    ///
    /// The window is another one for each frame. To show all of a series alike, take that of one of
    /// them ([`Renderer::window_of`]) and use it as a [`Window`](Self::Window).
    Values,
    /// From the lowest value that Bits Stored (0028,0101) permits to the highest, after the rescale,
    /// or the whole range of the entries of the Modality LUT, on a line: the identity that PS3.3
    /// §C.11.2.1.2.1 describes, whatever values the frame has. Floating-point samples have such a
    /// range only after a Modality LUT.
    FullRange,
}

/// The VOI LUT step a frame was rendered with: that of [`Voi`], or what [`Voi::Default`] came to.
///
/// It is not `Copy`, as [`Voi`] is not.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum AppliedVoi {
    /// A window of the data set.
    #[non_exhaustive]
    WindowAt {
        /// Its number, counted from 0.
        index: usize,
        /// The window, as it was applied: with `LINEAR` for a function that is not known, and
        /// `LINEAR_EXACT` for a width below 1.
        window: Window,
    },
    /// A VOI LUT of the data set.
    #[non_exhaustive]
    LutAt {
        /// Its number, counted from 0.
        index: usize,
    },
    /// The window of the caller.
    Window(Window),
    /// The window from the lowest value of the frame to the highest; `None` if it has no value,
    /// since each pixel is padding, or no finite number. All of it is black then.
    Values(Option<Window>),
    /// The window over all values there can be.
    FullRange(Window),
}

impl AppliedVoi {
    /// The window that was applied; `None` for a lookup table, and for a frame without a value. To go
    /// on from what is shown, as with a mouse, start with this one.
    #[must_use]
    pub const fn window(&self) -> Option<Window> {
        match self {
            Self::WindowAt { window, .. } | Self::Window(window) | Self::FullRange(window) => {
                Some(*window)
            }
            Self::Values(window) => *window,
            Self::LutAt { .. } => None,
        }
    }
}

/// How a frame was rendered.
#[derive(Debug, Clone, PartialEq)]
pub struct Applied {
    voi: Option<AppliedVoi>,
    format: PixelFormat,
    issues: Vec<RenderIssue>,
}

impl Applied {
    /// The VOI LUT step, `None` for a frame of color, which has none.
    #[must_use]
    pub const fn voi(&self) -> Option<&AppliedVoi> {
        self.voi.as_ref()
    }

    /// What the bytes of the picture are.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.format
    }

    /// What is wrong with the attributes that the frame was rendered by, and what was done instead.
    #[must_use]
    pub fn issues(&self) -> &[RenderIssue] {
        &self.issues
    }
}

/// What the bytes of a rendered frame are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PixelFormat {
    /// One byte for each pixel, from 0, black, to 255, white.
    Gray8,
    /// Three bytes for each pixel, red, green and blue, each from 0, none of it, to 255.
    Rgb8,
}

impl PixelFormat {
    /// How many bytes a pixel has.
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Gray8 => 1,
            Self::Rgb8 => 3,
        }
    }
}

/// A frame rendered for display: its pixels row by row from the top, each from the left, without
/// gaps.
#[derive(Debug, Clone, PartialEq)]
pub struct Rendered {
    rows: u16,
    columns: u16,
    pixels: Vec<u8>,
    applied: Applied,
}

impl Rendered {
    /// The height in pixels.
    #[must_use]
    pub const fn rows(&self) -> u16 {
        self.rows
    }

    /// The width in pixels.
    #[must_use]
    pub const fn columns(&self) -> u16 {
        self.columns
    }

    /// What the bytes of the pixels are.
    #[must_use]
    pub const fn format(&self) -> PixelFormat {
        self.applied.format
    }

    /// The pixels.
    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// The pixels, as a buffer that [`Renderer::render_to`] can use again.
    #[must_use]
    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }

    /// How the frame was rendered.
    #[must_use]
    pub const fn applied(&self) -> &Applied {
        &self.applied
    }
}

/// A window of the data set, for the user to choose ([`Renderer::windows`]).
#[derive(Debug, Clone, Copy)]
pub struct WindowChoice<'r> {
    index: usize,
    window: Window,
    explanation: Option<&'r str>,
}

impl<'r> WindowChoice<'r> {
    /// Its number, for [`Voi::WindowAt`].
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// The window, as [`AppliedVoi::WindowAt`] has it.
    #[must_use]
    pub const fn window(&self) -> Window {
        self.window
    }

    /// Its value of Window Center & Width Explanation (0028,1055), such as `BONE`, if there is one.
    /// There is none either if the attribute was left unread ([`Renderer::open`] reads it).
    #[must_use]
    pub const fn explanation(&self) -> Option<&'r str> {
        self.explanation
    }
}

/// A VOI LUT of the data set, for the user to choose ([`Renderer::voi_luts`]).
#[derive(Debug, Clone, Copy)]
pub struct LutChoice<'r>(&'r StoredLut);

impl<'r> LutChoice<'r> {
    /// Its number, for [`Voi::LutAt`].
    #[must_use]
    pub const fn index(&self) -> usize {
        self.0.index
    }

    /// Its LUT Explanation (0028,3003), if there is one. There is none either if it was left unread
    /// ([`Renderer::open`] reads it).
    #[must_use]
    pub fn explanation(&self) -> Option<&'r str> {
        self.0.explanation.as_deref()
    }
}

impl Renderer {
    /// The renderer for the frames of the pixel data that `dataset` itself holds, those that
    /// [`ImageFrames::of`](crate::codecs::ImageFrames::of) gives for the same data set. Its
    /// attributes are read, once; the pixel data is not looked at.
    ///
    /// What was left unread
    /// ([`ReadOptions::defer_values_above`](crate::parser::ReadOptions::defer_values_above)), mostly
    /// the data of lookup tables, is not read by this: where a frame takes it, or it can be that it
    /// does, that is a [`RenderError::Unread`]. Only the explanations of windows and tables are
    /// absent then without an error. [`open`](Self::open) reads it all.
    #[must_use]
    pub fn of(dataset: &Dataset<'_>) -> Self {
        // Without a source, there is none that fails.
        let attributes = Attributes::of(dataset, None::<&mut io::Empty>).unwrap_or_default();
        Self { attributes }
    }

    /// The renderer as [`of`](Self::of) gives it, with those of its attributes that were left unread
    /// read from `source`, the one the data set was read from. Nothing else is read.
    ///
    /// # Errors
    /// That of `source`, if it fails, or ends before a value does.
    ///
    /// # Examples
    /// ```no_run
    /// use dcmkit::codecs::{CodecRegistry, ImageFrames, Renderer, Voi};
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
    /// let renderer = Renderer::open(&file.dataset, &mut source)?;
    /// let picture = renderer.render(&frames.load(0, &mut source)?, &Voi::Default)?;
    /// println!("{} by {} pixels", picture.columns(), picture.rows());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn open(dataset: &Dataset<'_>, source: &mut (impl Read + Seek)) -> io::Result<Self> {
        let attributes = Attributes::of(dataset, Some(source))?;
        Ok(Self { attributes })
    }

    /// The windows of the data set for frame `frame`, counted from 0, as [`Voi::WindowAt`] takes
    /// them: those that can be used. An image of color by its Photometric Interpretation (0028,0004)
    /// has none.
    ///
    /// Each has the number it has in the file, so there can be gaps: one that cannot be used does not
    /// shift those after it, and to ask for it is an error. If their center, width or function was left
    /// unread, there are none here ([`open`](Self::open)).
    pub fn windows(&self, frame: usize) -> impl Iterator<Item = WindowChoice<'_>> {
        let voi = self.listed_voi(frame);
        voi.into_iter().flat_map(|VoiLut { windows, .. }| {
            windows.iter().map(|usable| WindowChoice {
                index: usable.index,
                window: usable.window,
                explanation: windows.explanation(usable.index),
            })
        })
    }

    /// The VOI LUTs of the data set for frame `frame`, counted from 0, as [`Voi::LutAt`] takes them:
    /// those that can be used, numbered as [`windows`](Self::windows) are. One whose data was left
    /// unread is not there ([`open`](Self::open)), and an image of color has none.
    pub fn voi_luts(&self, frame: usize) -> impl Iterator<Item = LutChoice<'_>> {
        let voi = self.listed_voi(frame);
        let luts = voi.map(|voi| &voi.luts[..]).unwrap_or_default();
        luts.iter().filter(|lut| lut.lut.is_ok()).map(LutChoice)
    }

    /// The VOI LUT step stated for frame `frame` of an image that it has a meaning for.
    fn listed_voi(&self, frame: usize) -> Option<&VoiLut> {
        if self.attributes.is_color() {
            return None;
        }
        self.attributes.voi(frame, &mut Vec::new())
    }

    /// The window that [`Voi::Values`] applies to `frame`, `None` if the frame has no value or is one
    /// of color. It is not the one a frame is shown with otherwise: that is in [`Applied::voi`].
    ///
    /// Take a frame that has something on it. The window of one whose pixels all have the same value,
    /// such as an empty one at the end of a volume, is a threshold just above that value, which makes
    /// all others black and white.
    ///
    /// # Errors
    /// Those of [`render`](Self::render) that [`Voi::Values`] can have, but for
    /// [`RenderError::NoPalette`]: the tables are not looked at.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::codecs::{ImageFrames, Renderer, Voi};
    ///
    /// /// All frames of an image without a window, shown with that of the one in the middle.
    /// fn show(
    ///     renderer: &Renderer,
    ///     frames: &ImageFrames<'_>,
    /// ) -> Result<Vec<Vec<u8>>, Box<dyn std::error::Error>> {
    ///     let window = renderer.window_of(&frames.get(frames.len() / 2)?)?;
    ///     let voi = window.map_or(Voi::Default, Voi::Window);
    ///     let mut pictures = Vec::new();
    ///     for frame in frames.iter() {
    ///         pictures.push(renderer.render(&frame?, &voi)?.into_pixels());
    ///     }
    ///     Ok(pictures)
    /// }
    /// ```
    pub fn window_of(&self, frame: &ImageFrame<'_>) -> Result<Option<Window>, RenderError> {
        let Shown::Gray(gray) = Shown::of(frame)? else {
            return Ok(None);
        };
        let input = self.input(frame, &gray, &mut Vec::new())?;
        Ok(window_over(&input, &gray.samples))
    }

    /// How many bytes `frame` takes when it is rendered: the length of the buffer for
    /// [`render_to`](Self::render_to). That is one for each pixel in gray and three in color
    /// ([`PixelFormat`]).
    ///
    /// # Errors
    /// [`RenderError::Unsupported`] and [`RenderError::Samples`].
    pub fn rendered_len(&self, frame: &ImageFrame<'_>) -> Result<usize, RenderError> {
        Ok(Shown::of(frame)?.rendered_len()?)
    }

    /// `frame` as a picture.
    ///
    /// The frame is one of the data set this renderer is for: it is rendered by the attributes that
    /// the data set has for the frame of its [`index`](ImageFrame::index). The samples are read by the
    /// description of the frame itself, which in a compressed one can say otherwise than the data set.
    ///
    /// # Errors
    /// - [`RenderError::Unsupported`] for a frame of a kind that is not shown;
    /// - [`RenderError::Samples`] if the frame has no samples that can be read;
    /// - [`RenderError::NoPalette`] for a frame of `PALETTE COLOR` whose data set lacks a table;
    /// - [`RenderError::NoWindow`] and [`RenderError::NoVoiLut`] for a window or a table that the data
    ///   set does not have, or not in a form that can be used;
    /// - [`RenderError::NoFullRange`];
    /// - [`RenderError::Unread`] for an attribute that was left unread.
    pub fn render(&self, frame: &ImageFrame<'_>, voi: &Voi) -> Result<Rendered, RenderError> {
        let shown = Shown::of(frame)?;
        let len = shown.rendered_len()?;
        let (plan, applied) = self.plan(frame, &shown, voi)?;
        let mut pixels = vec![0; len];
        plan.render(&mut pixels);
        Ok(Rendered {
            rows: frame.description().rows(),
            columns: frame.description().columns(),
            pixels,
            applied,
        })
    }

    /// `frame` as [`render`](Self::render) gives it, written into `pixels`, which must have
    /// [`rendered_len`](Self::rendered_len) bytes. All of them are written over.
    ///
    /// This is for one buffer that is used again, for the next frame or the next window.
    ///
    /// # Errors
    /// Those of [`render`](Self::render), and [`RenderError::BufferLength`]. `pixels` is as it was
    /// then.
    pub fn render_to(
        &self,
        frame: &ImageFrame<'_>,
        voi: &Voi,
        pixels: &mut [u8],
    ) -> Result<Applied, RenderError> {
        let shown = Shown::of(frame)?;
        let expected = shown.rendered_len()?;
        if pixels.len() != expected {
            return Err(RenderError::BufferLength {
                expected,
                actual: pixels.len(),
            });
        }
        let (plan, applied) = self.plan(frame, &shown, voi)?;
        plan.render(pixels);
        Ok(applied)
    }

    /// What is done to the pixels of `frame`, and what to say of it.
    fn plan<'p>(
        &'p self,
        frame: &ImageFrame<'_>,
        shown: &'p Shown<'_>,
        voi: &Voi,
    ) -> Result<(Plan<'p>, Applied), RenderError> {
        let mut issues = Vec::new();
        let (plan, voi) = match shown {
            Shown::Gray(gray) => {
                let (pipeline, voi) = self.gray_plan(frame, gray, voi, &mut issues)?;
                (Plan::Gray(&gray.samples, pipeline), Some(voi))
            }
            Shown::Palette(samples) => {
                let unread = |tag| RenderError::Unread { tag };
                let palette = self.attributes.palette()?;
                let kind = samples.kind();
                let padding = self.attributes.padding(kind, &mut issues).map_err(unread)?;
                let colors = palette.colors(kind, padding, &mut issues);
                (Plan::Palette(samples, colors), None)
            }
            Shown::Color(samples, color) => {
                issues.extend(frame.contradictions().iter().filter_map(|contradiction| {
                    let Contradiction::ColorSpace { declared, marked } = contradiction else {
                        return None;
                    };
                    Some(RenderIssue::ColorSpace {
                        declared: declared.clone(),
                        marked: marked.clone(),
                    })
                }));
                (Plan::Color(samples, *color), None)
            }
        };
        let applied = Applied {
            voi,
            format: shown.format(),
            issues,
        };
        Ok((plan, applied))
    }

    /// The steps of a grayscale frame.
    fn gray_plan(
        &self,
        frame: &ImageFrame<'_>,
        gray: &Gray<'_>,
        voi: &Voi,
        issues: &mut Vec<RenderIssue>,
    ) -> Result<(Pipeline<'_>, AppliedVoi), RenderError> {
        if let term @ PhotometricInterpretation::Other(_) = gray.interpretation {
            issues.push(RenderIssue::PhotometricInterpretation(term.clone()));
        }
        let input = self.input(frame, gray, issues)?;
        let (display, voi) = self.display(frame, gray, &input, voi, issues)?;
        let pipeline = Pipeline {
            input,
            display,
            inverted: *gray.interpretation == PhotometricInterpretation::Monochrome1,
        };
        Ok((pipeline, voi))
    }

    /// The steps before the VOI LUT.
    fn input(
        &self,
        frame: &ImageFrame<'_>,
        gray: &Gray<'_>,
        issues: &mut Vec<RenderIssue>,
    ) -> Result<Input<'_>, RenderError> {
        let unread = |tag| RenderError::Unread { tag };
        issues.extend(self.attributes.no_item(frame.index()));
        let kind = gray.samples.kind();
        let padding = self.attributes.padding(kind, issues).map_err(unread)?;

        let Some(stated) = self.attributes.modality(frame.index(), issues) else {
            return Ok(Input {
                padding,
                modality: Modality::Identity,
            });
        };
        if let Some(tag) = stated.unread {
            return Err(unread(tag));
        }
        issues.extend_from_slice(&stated.issues);
        let modality = match &stated.transformation {
            Transformation::Identity => Modality::Identity,
            &Transformation::Rescale { slope, intercept } => Modality::Rescale { slope, intercept },
            Transformation::Lut(lut) => {
                let sequence = tags::MODALITY_LUT_SEQUENCE;
                let stored = Input {
                    padding,
                    modality: Modality::Identity,
                };
                let range = stored.range(kind);
                Modality::Lut(lut.mapping(sequence, stored_sign(kind.0), range, issues))
            }
        };
        Ok(Input { padding, modality })
    }

    /// The VOI LUT step that `voi` asks for.
    fn display<'r>(
        &'r self,
        frame: &ImageFrame<'_>,
        gray: &Gray<'_>,
        input: &Input<'_>,
        voi: &Voi,
        issues: &mut Vec<RenderIssue>,
    ) -> Result<(Display<'r>, AppliedVoi), RenderError> {
        let window = |window, applied| Ok((Display::Window(window), applied));
        let values = || {
            let over = window_over(input, &gray.samples);
            let display = over.map_or(Display::Nothing, Display::Window);
            Ok((display, AppliedVoi::Values(over)))
        };
        let full_range = || {
            let (low, high) = input
                .range(gray.samples.kind())
                .ok_or(RenderError::NoFullRange)?;
            let over = Window::over(low, high);
            window(over, AppliedVoi::FullRange(over))
        };
        let kind = gray.samples.kind();
        let range = input.range(kind);
        let sign = match input.modality {
            Modality::Identity => stored_sign(kind.0),
            Modality::Lut(_) => InputSign::Unsigned,
            Modality::Rescale { .. } if range.is_none_or(|(low, _)| low < 0.0) => InputSign::Signed,
            Modality::Rescale { .. } => InputSign::ByVr,
        };
        let input_values = (sign, range);
        let index = frame.index();
        match voi {
            &Voi::Window(own) => window(own, AppliedVoi::Window(own)),
            Voi::Values => values(),
            Voi::FullRange => full_range(),
            &Voi::WindowAt(number) => {
                let stated = self.attributes.voi(index, issues);
                let stored = match stated {
                    Some(stated) => window_at(stated, Some(number), issues)?,
                    None => None,
                };
                stored.ok_or(RenderError::NoWindow {
                    frame: index,
                    index: number,
                })
            }
            &Voi::LutAt(number) => {
                let stated = self.attributes.voi(index, issues);
                let stored = match stated {
                    Some(stated) => lut_at(stated, Some(number), input_values, issues)?,
                    None => None,
                };
                stored.ok_or(RenderError::NoVoiLut {
                    frame: index,
                    index: number,
                })
            }
            Voi::Default => {
                if let Some(stated) = self.attributes.voi(index, issues) {
                    if let Some(stored) = window_at(stated, None, issues)? {
                        return Ok(stored);
                    }
                    if let Some(stored) = lut_at(stated, None, input_values, issues)? {
                        return Ok(stored);
                    }
                }
                if gray.samples.kind().1 <= 8 {
                    full_range()
                } else {
                    values()
                }
            }
        }
    }
}

/// A frame that can be shown, by what it is.
enum Shown<'f> {
    Gray(Gray<'f>),
    Palette(FrameSamples<'f>),
    Color(FrameSamples<'f>, Color),
}

/// A frame of grayscale.
struct Gray<'f> {
    samples: FrameSamples<'f>,
    interpretation: &'f PhotometricInterpretation,
}

impl<'f> Shown<'f> {
    /// `frame`, if it is of a kind that is shown.
    fn of(frame: &'f ImageFrame<'_>) -> Result<Self, RenderError> {
        use PhotometricInterpretation::{Monochrome1, Monochrome2, Other, PaletteColor};

        let description: &PixelDescription = frame.description();
        let interpretation = description.photometric_interpretation();
        let samples_per_pixel = description.samples_per_pixel();
        match (interpretation, samples_per_pixel) {
            (Monochrome1 | Monochrome2 | Other(_), 1) => Ok(Self::Gray(Gray {
                samples: frame.samples()?,
                interpretation,
            })),
            (PaletteColor, 1) => Ok(Self::Palette(frame.samples()?)),
            _ => match Color::of(description) {
                Some(color) => Ok(Self::Color(frame.samples()?, color)),
                None => Err(RenderError::Unsupported {
                    photometric_interpretation: interpretation.clone(),
                    samples_per_pixel,
                    sample_type: description.sample_type(),
                    bits_stored: description.bits_stored(),
                }),
            },
        }
    }

    const fn format(&self) -> PixelFormat {
        match self {
            Self::Gray(_) => PixelFormat::Gray8,
            Self::Palette(_) | Self::Color(..) => PixelFormat::Rgb8,
        }
    }

    /// The bytes of the picture, no more than a `Vec` can have.
    fn rendered_len(&self) -> Result<usize, SampleError> {
        let samples = match self {
            // One byte for each sample.
            Self::Gray(Gray { samples, .. }) | Self::Color(samples, _) => {
                return Ok(samples.sample_count());
            }
            Self::Palette(samples) => samples.sample_count(),
        };
        let len = samples.checked_mul(self.format().bytes_per_pixel());
        len.filter(|len| *len <= isize::MAX.unsigned_abs())
            .ok_or(SampleError::TooLarge {
                samples: samples as u64,
                sample_size: self.format().bytes_per_pixel(),
            })
    }
}

/// What is done to the samples of a frame.
enum Plan<'p> {
    Gray(&'p FrameSamples<'p>, Pipeline<'p>),
    Palette(&'p FrameSamples<'p>, Colors<'p>),
    Color(&'p FrameSamples<'p>, Color),
}

impl Plan<'_> {
    /// Writes the picture into `pixels`, which has the length of it.
    fn render(&self, pixels: &mut [u8]) {
        match self {
            Self::Gray(samples, pipeline) => pipeline.render(samples, pixels),
            Self::Palette(samples, colors) => {
                let (pixels, _) = pixels.as_chunks_mut::<3>();
                pixels::show(samples, pixels, |stored| colors.color(stored));
            }
            Self::Color(samples, color) => color.render(samples, pixels),
        }
    }
}

/// Whether samples of a type can be negative.
fn stored_sign(sample_type: SampleType) -> InputSign {
    if sample_type == SampleType::Unsigned {
        InputSign::Unsigned
    } else {
        InputSign::Signed
    }
}

/// The window from the lowest value of the frame to its highest, if it has any.
fn window_over(input: &Input<'_>, samples: &FrameSamples<'_>) -> Option<Window> {
    let (low, high) = input.extent(samples)?;
    Some(Window::over(low, high))
}

/// Window `number` of those stated, or the first that can be used.
fn window_at<'r>(
    stated: &VoiLut,
    number: Option<usize>,
    issues: &mut Vec<RenderIssue>,
) -> Result<Option<(Display<'r>, AppliedVoi)>, RenderError> {
    let windows = &stated.windows;
    if let Some(tag) = windows.unread {
        return Err(RenderError::Unread { tag });
    }
    let found = if let Some(number) = number {
        windows.get(number)
    } else {
        let first = windows.iter().next();
        // Those that were passed over to get to it.
        let used = first.as_ref().map_or(usize::MAX, |window| window.index);
        if let Some((first, count)) = windows.unusable.before(used) {
            issues.push(RenderIssue::WindowsNotUsable { first, count });
        }
        first
    };
    Ok(found.map(|usable| {
        let UsableWindow { index, window, .. } = usable;
        let unknown = windows.unknown_function.as_deref();
        issues.extend(unknown.map(|term| RenderIssue::VoiLutFunction(term.to_owned())));
        if usable.narrow {
            let width = window.width();
            issues.push(RenderIssue::WindowBelowOne { index, width });
        }
        let applied = AppliedVoi::WindowAt { index, window };
        (Display::Window(window), applied)
    }))
}

/// VOI LUT `number` of those stated, or the first that can be used, for values of this sign and
/// range.
fn lut_at<'r>(
    stated: &'r VoiLut,
    number: Option<usize>,
    (sign, range): (InputSign, Option<(f64, f64)>),
    issues: &mut Vec<RenderIssue>,
) -> Result<Option<(Display<'r>, AppliedVoi)>, RenderError> {
    let luts = &stated.luts;
    let found = if let Some(number) = number {
        let at = luts.binary_search_by_key(&number, |lut| lut.index);
        at.ok().and_then(|at| luts.get(at))
    } else {
        let first = luts.first();
        let used = first.map_or(usize::MAX, |lut| lut.index);
        if let Some((first, count)) = stated.unusable_luts.before(used) {
            issues.push(RenderIssue::LutsNotUsable {
                sequence: tags::VOILUT_SEQUENCE,
                first,
                count,
            });
        }
        first
    };
    let Some(StoredLut { index, lut, .. }) = found else {
        return Ok(None);
    };
    let lut = lut
        .as_ref()
        .map_err(|tag| RenderError::Unread { tag: *tag })?;
    let mapping = lut.mapping(tags::VOILUT_SEQUENCE, sign, range, issues);
    Ok(Some((
        Display::Lut(mapping),
        AppliedVoi::LutAt { index: *index },
    )))
}
