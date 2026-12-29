//! The attributes a frame is rendered by, read from the data set once.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::io::{self, Read, Seek};

use crate::codecs::description::is_empty;
use crate::codecs::{
    PhotometricInterpretation, RenderError, RenderIssue, SampleType, VoiLutFunction, Window,
};
use crate::core::{Tag, Vr};
use crate::dictionary::{tags, uids};
use crate::object::{DataElement, Dataset};

use super::lut::{Descriptor, Lut};
use super::palette::{COLORS, Palette, Stored as StoredTable};

/// The attributes of an image that its frames are rendered by.
#[derive(Debug, Clone, Default)]
pub(super) struct Attributes {
    padding: [Stated; 3],
    /// Those of the data set itself.
    image: Steps,
    /// The functional groups all frames share, and how many items the sequence of them has.
    shared: Steps,
    shared_items: usize,
    /// Those of each frame, by its index.
    frames: Vec<Steps>,
    /// Whether the data set says that the image is one of color.
    color: bool,
    /// The tables of a `PALETTE COLOR` image, or why there are none; `None` for another image.
    palette: Option<Box<Result<Palette, RenderError>>>,
}

/// The first two steps of the grayscale pipeline, those that are stated in one place. In a box,
/// since most of thousands of frames may have none.
#[derive(Debug, Clone, Default)]
struct Steps {
    modality: Option<Box<Modality>>,
    voi: Option<Box<VoiLut>>,
}

/// The Modality LUT step (PS3.3 §C.11.1), or the Pixel Value Transformation of a frame (PS3.3
/// §C.7.6.16.2.9).
#[derive(Debug, Clone, Default)]
pub(super) struct Modality {
    pub(super) transformation: Transformation,
    pub(super) issues: Box<[RenderIssue]>,
    /// What was left unread, and is needed.
    pub(super) unread: Option<Tag>,
}

/// What becomes of a stored value.
#[derive(Debug, Clone, Default)]
pub(super) enum Transformation {
    #[default]
    Identity,
    /// Both are finite, and the slope is not 0.
    Rescale {
        slope: f64,
        intercept: f64,
    },
    Lut(Lut),
}

/// The VOI LUT step (PS3.3 §C.11.2), or the Frame VOI LUT (PS3.3 §C.7.6.16.2.10).
#[derive(Debug, Clone, Default)]
pub(super) struct VoiLut {
    pub(super) windows: Windows,
    /// Those that can be used, by index, and those that were left unread.
    pub(super) luts: Vec<StoredLut>,
    /// The tables that cannot be used.
    pub(super) unusable_luts: Unusable,
    /// How many items the sequence has that holds these, if it is one.
    items: usize,
}

/// The windows of one VOI LUT step. There can be tens of thousands, so each takes as little as it can.
#[derive(Debug, Clone, Default)]
pub(super) struct Windows {
    /// Those that can be used, by index.
    usable: Vec<StoredWindow>,
    pub(super) unusable: Unusable,
    /// The function of all of them.
    function: VoiLutFunction,
    /// What VOI LUT Function has instead, if that is none.
    pub(super) unknown_function: Option<Box<str>>,
    /// What was left unread that says which windows there are, or what they are.
    pub(super) unread: Option<Tag>,
    explanations: Explanations,
}

/// Window Center and Window Width of a window that can be used.
#[derive(Debug, Clone, Copy)]
struct StoredWindow {
    center: f64,
    width: f64,
    index: u32,
}

/// The values of Window Center & Width Explanation (0028,1055), one after the other.
#[derive(Debug, Clone, Default)]
struct Explanations {
    text: Box<str>,
    /// Where each ends.
    ends: Box<[u32]>,
}

/// A window of the data set, as it is applied.
#[derive(Debug, Clone, Copy)]
pub(super) struct UsableWindow {
    pub(super) index: usize,
    pub(super) window: Window,
    /// Whether its function is `LINEAR_EXACT` only as it is too narrow for the one stated.
    pub(super) narrow: bool,
}

/// An item of VOI LUT Sequence (0028,3010).
#[derive(Debug, Clone)]
pub(super) struct StoredLut {
    pub(super) index: usize,
    /// Or what of it was left unread.
    pub(super) lut: Result<Lut, Tag>,
    pub(super) explanation: Option<Box<str>>,
}

/// Those of a list that cannot be used.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Unusable {
    first: usize,
    count: usize,
}

impl Unusable {
    fn add(&mut self, index: usize) {
        if self.count == 0 {
            self.first = index;
        }
        self.count += 1;
    }

    /// The first of these and how many there are, if there is one before number `used`.
    pub(super) fn before(self, used: usize) -> Option<(usize, usize)> {
        (self.count > 0 && self.first < used).then_some((self.first, self.count))
    }
}

impl Windows {
    /// All that can be used, by index.
    pub(super) fn iter(&self) -> impl Iterator<Item = UsableWindow> {
        self.usable
            .iter()
            .filter_map(|stored| self.applied(*stored))
    }

    /// Number `index`, if it can be used.
    pub(super) fn get(&self, index: usize) -> Option<UsableWindow> {
        let index = u32::try_from(index).ok()?;
        let at = self
            .usable
            .binary_search_by_key(&index, |window| window.index);
        self.applied(*self.usable.get(at.ok()?)?)
    }

    fn applied(&self, stored: StoredWindow) -> Option<UsableWindow> {
        let StoredWindow {
            center,
            width,
            index,
        } = stored;
        // Too narrow for `LINEAR`, but not for a line that is exact.
        let narrow = self.function == VoiLutFunction::Linear && width < 1.0;
        let function = if narrow {
            VoiLutFunction::LinearExact
        } else {
            self.function
        };
        Some(UsableWindow {
            index: usize::try_from(index).ok()?,
            window: Window::new(center, width, function).ok()?,
            narrow,
        })
    }

    /// The explanation of window `index`, if it has one.
    pub(super) fn explanation(&self, index: usize) -> Option<&str> {
        let Explanations { text, ends } = &self.explanations;
        let end = |index: usize| usize::try_from(*ends.get(index)?).ok();
        let start = match index.checked_sub(1) {
            Some(before) => end(before)?,
            None => 0,
        };
        text.get(start..end(index)?).filter(|text| !text.is_empty())
    }
}

/// Pixel Padding Value (0028,0120) and Pixel Padding Range Limit (0028,0121), or their
/// floating-point counterparts.
#[derive(Debug, Clone, Default)]
struct Stated {
    value: Option<Number>,
    limit: Option<Number>,
    issue: Option<RenderIssue>,
    unread: Option<Tag>,
}

/// A number, or 16 bits that are one by what the samples are.
#[derive(Debug, Clone, Copy)]
enum Number {
    Word(u16),
    Float(f64),
}

/// The stored values that are padding: those from one of two to the other, in either order.
#[derive(Debug, Clone, Copy)]
pub(super) struct Padding {
    low: f64,
    high: f64,
}

/// An end of the padding, as the number it is by what the samples are.
#[derive(Debug, Clone, Copy)]
enum End {
    /// One that a sample can have.
    Sample(i32),
    /// One that none can have, by Bits Stored.
    Beyond {
        stated: i32,
        /// What a sample with its low bits is, if the bits above them only extend these, with zeros or
        /// with the sign: then it is how a writer has that sample in 16 bits.
        low_bits: Option<i32>,
    },
    Float(f64),
}

impl End {
    fn of(word: u16, sample_type: SampleType, bits_stored: u16) -> Self {
        // How many bits are above those stored: none if all 16 are.
        let above = 16_u16.saturating_sub(bits_stored).min(15);
        let zeros = (word << above) >> above;
        let signs = (word << above).cast_signed() >> above;
        let (stated, low_bits) = if sample_type == SampleType::Signed {
            (i32::from(word.cast_signed()), i32::from(signs))
        } else {
            (i32::from(word), i32::from(zeros))
        };
        if stated == low_bits {
            return Self::Sample(stated);
        }
        let extended = word == zeros || word.cast_signed() == signs;
        Self::Beyond {
            stated,
            low_bits: extended.then_some(low_bits),
        }
    }

    fn stated(self) -> f64 {
        match self {
            Self::Sample(stated) | Self::Beyond { stated, .. } => stated.into(),
            Self::Float(number) => number,
        }
    }

    /// The number by its low bits, for one that a sample can have itself.
    fn low_bits(self) -> Option<f64> {
        match self {
            Self::Beyond { low_bits, .. } => low_bits.map(f64::from),
            Self::Sample(_) | Self::Float(_) => Some(self.stated()),
        }
    }
}

impl Padding {
    /// Padding that no value is.
    pub(super) const NONE: Self = Self {
        low: f64::NAN,
        high: f64::NAN,
    };

    #[inline]
    pub(super) fn holds(self, stored: f64) -> bool {
        // One of the two can be infinite. That it can be no number as well (PS3.3 §C.7.6.24.1) is
        // of no account: a pixel that is none is shown as padding is, in any case.
        self.low <= stored && stored <= self.high
    }
}

impl Attributes {
    /// The attributes of `dataset`. What was left unread is read from `source`, if there is one.
    pub(super) fn of<S: Read + Seek>(
        dataset: &Dataset<'_>,
        source: Option<&mut S>,
    ) -> io::Result<Self> {
        let mut reader = Reader {
            source,
            failed: None,
        };
        let attributes = reader.attributes(dataset);
        match reader.failed {
            Some(error) => Err(error),
            None => Ok(attributes),
        }
    }

    /// The padding of samples of this type and so many bits stored. What is wrong with the attributes
    /// of it goes into `issues`.
    ///
    /// # Errors
    /// The attribute that was left unread.
    pub(super) fn padding(
        &self,
        (sample_type, bits_stored): (SampleType, u16),
        issues: &mut Vec<RenderIssue>,
    ) -> Result<Padding, Tag> {
        let [integer, float, double] = &self.padding;
        let stated = match sample_type {
            SampleType::Unsigned | SampleType::Signed => integer,
            SampleType::Float => float,
            SampleType::Double => double,
        };
        if let Some(tag) = stated.unread {
            return Err(tag);
        }
        issues.extend(stated.issue.clone());

        let read = |number| match number {
            Number::Word(word) => End::of(word, sample_type, bits_stored),
            Number::Float(number) => End::Float(number),
        };
        let Some(value) = stated.value.map(read) else {
            return Ok(Padding::NONE);
        };
        let limit = stated.limit.map(read);

        // By their low bits only if that is what both ends are, and they do not change places by it.
        // Otherwise it could be that pixels far from the range are in it.
        let by_low_bits = match (value.low_bits(), limit.map(End::low_bits)) {
            (Some(_), None) => true,
            (Some(low), Some(Some(limit_low))) => {
                let order = limit.map(|limit| value.stated().partial_cmp(&limit.stated()));
                // Two that are the same sample then are in no order.
                let order_of_used = low.partial_cmp(&limit_low);
                order_of_used == Some(Ordering::Equal) || order == Some(order_of_used)
            }
            (None, _) | (_, Some(None)) => false,
        };
        let mut number = |end: End, tag| {
            let used = end.low_bits().filter(|_| by_low_bits);
            if let End::Beyond { stated, .. } = end {
                #[expect(clippy::cast_possible_truncation, reason = "it is one of 16 bits")]
                let used = used.map_or(stated, |used| used as i32);
                issues.push(RenderIssue::PaddingBeyondBits { tag, stated, used });
            }
            used.unwrap_or(end.stated())
        };
        let value = number(value, tags::PIXEL_PADDING_VALUE);
        let limit = limit.map_or(value, |limit| {
            number(limit, tags::PIXEL_PADDING_RANGE_LIMIT)
        });
        // `min` and `max` give the other one where one is no number.
        Ok(Padding {
            low: value.min(limit),
            high: value.max(limit),
        })
    }

    /// The Modality LUT step of frame `index`, if one is stated, and what is wrong with where it is.
    pub(super) fn modality(
        &self,
        index: usize,
        issues: &mut Vec<RenderIssue>,
    ) -> Option<&Modality> {
        let steps = [self.frames.get(index), Some(&self.shared)];
        let [own, shared] = steps.map(|steps| steps?.modality.as_deref());
        if own.is_some() && shared.is_some() {
            issues.push(RenderIssue::InBothGroups {
                sequence: tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
            });
        }
        self.several_shared(own.is_some(), issues);
        own.or(shared).or(self.image.modality.as_deref())
    }

    /// Reports that the sequence of the shared groups has several items, once, unless the frame has
    /// its `own` group, for which those are of no account.
    fn several_shared(&self, own: bool, issues: &mut Vec<RenderIssue>) {
        let several = several(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, self.shared_items);
        if let Some(several) = several
            && !own
            && !issues.contains(&several)
        {
            issues.push(several);
        }
    }

    /// The VOI LUT step of frame `index`, if one is stated, and what is wrong with where it is.
    pub(super) fn voi(&self, index: usize, issues: &mut Vec<RenderIssue>) -> Option<&VoiLut> {
        let steps = [self.frames.get(index), Some(&self.shared)];
        let [own, shared] = steps.map(|steps| steps?.voi.as_deref());
        if own.is_some() && shared.is_some() {
            issues.push(RenderIssue::InBothGroups {
                sequence: tags::FRAME_VOILUT_SEQUENCE,
            });
        }
        self.several_shared(own.is_some(), issues);
        let voi = own.or(shared).or(self.image.voi.as_deref())?;
        issues.extend(several(tags::FRAME_VOILUT_SEQUENCE, voi.items));
        Some(voi)
    }

    /// Whether the image is one of color by its Photometric Interpretation (0028,0004).
    pub(super) const fn is_color(&self) -> bool {
        self.color
    }

    /// The Palette Color Lookup Tables.
    ///
    /// # Errors
    /// [`RenderError::NoPalette`] or [`RenderError::Unread`].
    pub(super) fn palette(&self) -> Result<&Palette, RenderError> {
        match self.palette.as_deref() {
            Some(palette) => palette.as_ref().map_err(Clone::clone),
            // The data set is not one of `PALETTE COLOR`, though the frame is.
            None => Err(RenderError::NoPalette {
                tag: tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
                segmented: false,
            }),
        }
    }

    /// The issue that the functional groups have no item for frame `index`, if so.
    pub(super) fn no_item(&self, index: usize) -> Option<RenderIssue> {
        let items = self.frames.len();
        (items > 0 && index >= items).then_some(RenderIssue::NoFrameItem { items })
    }
}

/// The value field of an element.
type Field<'d> = (Vr, Cow<'d, [u8]>);

/// Reads attributes, those left unread from the source if there is one.
struct Reader<'s, S> {
    source: Option<&'s mut S>,
    /// The first error of the source.
    failed: Option<io::Error>,
}

impl<S: Read + Seek> Reader<'_, S> {
    fn attributes(&mut self, set: &Dataset<'_>) -> Attributes {
        let mut image = Steps {
            modality: self.modality(set).map(Box::new),
            voi: self.voi(set).map(Box::new),
        };
        self.keep_for_display(set, &mut image);
        let shared = items(set, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE);
        let shared_items = shared.len();
        let shared = shared.first().map(|item| self.groups(item));
        let frames = items(set, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE).iter();
        let interpretation = self.text(set, tags::PHOTOMETRIC_INTERPRETATION);
        let interpretation = interpretation.map(|code| PhotometricInterpretation::from_code(&code));
        let palette = match &interpretation {
            Ok(PhotometricInterpretation::PaletteColor) => Some(self.palette(set)),
            Ok(_) => None,
            Err(tag) => Some(Err(RenderError::Unread { tag: *tag })),
        };
        Attributes {
            color: interpretation.is_ok_and(|interpretation| {
                use PhotometricInterpretation::{Monochrome1, Monochrome2, Other};
                !matches!(interpretation, Monochrome1 | Monochrome2 | Other(_))
            }),
            palette: palette.map(Box::new),
            padding: [
                self.padding(
                    set,
                    tags::PIXEL_PADDING_VALUE,
                    tags::PIXEL_PADDING_RANGE_LIMIT,
                ),
                self.padding(
                    set,
                    tags::FLOAT_PIXEL_PADDING_VALUE,
                    tags::FLOAT_PIXEL_PADDING_RANGE_LIMIT,
                ),
                self.padding(
                    set,
                    tags::DOUBLE_FLOAT_PIXEL_PADDING_VALUE,
                    tags::DOUBLE_FLOAT_PIXEL_PADDING_RANGE_LIMIT,
                ),
            ],
            image,
            shared: shared.unwrap_or_default(),
            shared_items,
            frames: frames.map(|item| self.groups(item)).collect(),
        }
    }

    /// The steps of the functional groups in `set`, an item of one of the two sequences.
    fn groups(&mut self, set: &Dataset<'_>) -> Steps {
        let sequence = tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
        let held = items(set, sequence);
        let modality = held.first().and_then(|item| {
            let mut modality = self.modality(item)?;
            if let Some(several) = several(sequence, held.len()) {
                let issues = modality.issues.into_iter().chain([several]);
                modality.issues = issues.collect();
            }
            Some(modality)
        });
        let held = items(set, tags::FRAME_VOILUT_SEQUENCE);
        let voi = held.first().and_then(|item| self.voi(item));
        let voi = voi.map(|voi| VoiLut {
            items: held.len(),
            ..voi
        });
        Steps {
            modality: modality.map(Box::new),
            voi: voi.map(Box::new),
        }
    }

    /// The Modality LUT step that `set` itself states, `None` if it has none of the attributes.
    fn modality(&mut self, set: &Dataset<'_>) -> Option<Modality> {
        let sequence = tags::MODALITY_LUT_SEQUENCE;
        let tables = items(set, sequence);
        let mut unusable = Unusable::default();
        // The first that can be used, or that may be one that can: it was left unread.
        let mut found = None;
        for (index, item) in tables.iter().enumerate() {
            match self.lut(item, index) {
                Some(Ok(Some(lut))) => found = Some((index, Ok(lut))),
                Some(Ok(None)) => unusable.add(index),
                Some(Err(tag)) => found = Some((index, Err(tag))),
                None => {}
            }
            if found.is_some() {
                break;
            }
        }
        let used = found.as_ref().map_or(usize::MAX, |(index, _)| *index);

        let mut issues = Vec::new();
        if let Some((first, count)) = unusable.before(used) {
            issues.push(RenderIssue::LutsNotUsable {
                sequence,
                first,
                count,
            });
        }
        let numbers = [tags::RESCALE_SLOPE, tags::RESCALE_INTERCEPT];
        let numbers = numbers.map(|tag| self.text_field(set, tag));
        let rescaled = numbers.iter().any(|number| !matches!(number, Ok(None)));

        let mut unread = None;
        let transformation = match (found, numbers) {
            (Some((_, Ok(lut))), _) => {
                issues.extend(several(sequence, tables.len()));
                if rescaled {
                    issues.push(RenderIssue::ModalityLutAndRescale);
                }
                Transformation::Lut(lut)
            }
            (Some((_, Err(tag))), _) | (None, [Err(tag), _] | [_, Err(tag)]) => {
                unread = Some(tag);
                Transformation::Identity
            }
            (None, [Ok(None), Ok(None)]) if issues.is_empty() => return None,
            (None, [Ok(None), Ok(None)]) => Transformation::Identity,
            (None, [Ok(slope), Ok(intercept)]) => {
                match [slope, intercept].map(|field| decimal(field?.1)) {
                    [Some(slope), Some(intercept)] if slope != 0.0 => {
                        Transformation::Rescale { slope, intercept }
                    }
                    [slope, intercept] => {
                        issues.push(RenderIssue::RescaleNotUsable { slope, intercept });
                        Transformation::Identity
                    }
                }
            }
        };
        Some(Modality {
            transformation,
            issues: issues.into(),
            unread,
        })
    }

    /// Leaves out the Modality LUT step that `set` states for an X-Ray image if it leads away from
    /// what is to be displayed ([`RenderIssue::ModalityLutNotForDisplay`]). If what says so was left
    /// unread, the step is.
    fn keep_for_display(&mut self, set: &Dataset<'_>, steps: &mut Steps) {
        const X_RAY: [&str; 3] = [
            uids::X_RAY_ANGIOGRAPHIC_IMAGE_STORAGE,
            uids::X_RAY_ANGIOGRAPHIC_BI_PLANE_IMAGE_STORAGE,
            uids::X_RAY_RADIOFLUOROSCOPIC_IMAGE_STORAGE,
        ];
        let Some(modality) = &mut steps.modality else {
            return;
        };
        if let Transformation::Identity = modality.transformation
            && modality.unread.is_none()
        {
            return;
        }
        let class = self.text(set, tags::SOP_CLASS_UID);
        let relationship = self.text(set, tags::PIXEL_INTENSITY_RELATIONSHIP);
        // What is known of one of the two can rule it out, whatever the other is.
        if class.as_ref().is_ok_and(|class| !X_RAY.contains(&&**class))
            || relationship
                .as_ref()
                .is_ok_and(|relationship| !matches!(&**relationship, "LOG" | "DISP"))
        {
            return;
        }
        **modality = match (class, relationship) {
            (Ok(_), Ok(relationship)) => Modality {
                issues: [RenderIssue::ModalityLutNotForDisplay { relationship }].into(),
                ..Modality::default()
            },
            (Err(tag), _) | (_, Err(tag)) => Modality {
                unread: Some(tag),
                ..Modality::default()
            },
        };
    }

    /// The VOI LUT step that `set` itself states, `None` if it has none of the attributes.
    fn voi(&mut self, set: &Dataset<'_>) -> Option<VoiLut> {
        let windows = self.windows(set);
        let stated = windows.is_some();
        let mut voi = VoiLut {
            windows: windows.unwrap_or_default(),
            ..VoiLut::default()
        };
        for (index, item) in items(set, tags::VOILUT_SEQUENCE).iter().enumerate() {
            let lut = match self.lut(item, index) {
                Some(Ok(Some(lut))) => Ok(lut),
                Some(Ok(None)) => {
                    voi.unusable_luts.add(index);
                    continue;
                }
                Some(Err(tag)) => Err(tag),
                None => continue,
            };
            let explanation = self.texts(item, tags::LUT_EXPLANATION, 1).text;
            voi.luts.push(StoredLut {
                index,
                lut,
                explanation: Some(explanation).filter(|text| !text.is_empty()),
            });
        }
        voi.luts.shrink_to_fit();
        let stated = stated || !voi.luts.is_empty() || voi.unusable_luts.count > 0;
        stated.then_some(voi)
    }

    /// The windows of `set`, `None` if it has no attribute of them.
    fn windows(&mut self, set: &Dataset<'_>) -> Option<Windows> {
        let unread = |tag| {
            Some(Windows {
                unread: Some(tag),
                ..Windows::default()
            })
        };
        let fields = [tags::WINDOW_CENTER, tags::WINDOW_WIDTH];
        let (centers, widths) = match fields.map(|tag| self.text_field(set, tag)) {
            [Err(tag), _] | [_, Err(tag)] => return unread(tag),
            [Ok(None), Ok(None)] => return None,
            [Ok(centers), Ok(widths)] => (centers, widths),
        };

        let mut windows = Windows::default();
        let mut numbers = [&centers, &widths].map(|field| {
            let bytes = field.as_ref().map(|(_, bytes)| &**bytes);
            bytes.into_iter().flat_map(values)
        });
        let mut count = 0;
        for index in 0_u32.. {
            let [center, width] = numbers.each_mut().map(Iterator::next);
            if center.is_none() && width.is_none() {
                break;
            }
            // Whatever the function, this is what it takes: one too narrow for it is exact.
            let window = center.flatten().zip(width.flatten());
            match window.filter(|(_, width)| *width > 0.0) {
                Some((center, width)) => windows.usable.push(StoredWindow {
                    center,
                    width,
                    index,
                }),
                None => windows.unusable.add(count),
            }
            count += 1;
        }
        windows.usable.shrink_to_fit();
        if windows.usable.is_empty() {
            // Nothing else is of any account.
            return Some(windows);
        }

        match self.text(set, tags::VOILUT_FUNCTION) {
            Ok(stated) => {
                let function = VoiLutFunction::from_code(&stated);
                if function.is_none() && !stated.is_empty() {
                    windows.unknown_function = Some(stated.into());
                }
                windows.function = function.unwrap_or_default();
            }
            Err(tag) => return unread(tag),
        }
        let tag = tags::WINDOW_CENTER_WIDTH_EXPLANATION;
        windows.explanations = self.texts(set, tag, count);
        Some(windows)
    }

    /// The lookup table in `item`, number `index` of its sequence: `None` if it has none of the
    /// attributes of one, and in it `None` if they do not make one, or the one left unread.
    fn lut(&mut self, item: &Dataset<'_>, index: usize) -> Option<Result<Option<Lut>, Tag>> {
        let fields = [tags::LUT_DESCRIPTOR, tags::LUT_DATA].map(|tag| self.field(item, tag));
        Some(match fields {
            [Ok(None), Ok(None)] => return None,
            [Err(tag), _] | [_, Err(tag)] => Err(tag),
            [Ok(Some((vr, descriptor))), Ok(Some((_, data)))] => {
                Ok(Lut::of(index, (vr, &descriptor), &data))
            }
            _ => Ok(None),
        })
    }

    /// The Palette Color Lookup Tables of `set`.
    fn palette(&mut self, set: &Dataset<'_>) -> Result<Palette, RenderError> {
        let mut table = |color: super::palette::Color| {
            let unread = |tag| RenderError::Unread { tag };
            let none = |tag| RenderError::NoPalette {
                tag,
                segmented: set
                    .get(color.segmented_data)
                    .is_some_and(|element| !is_empty(element)),
            };
            let descriptor = self.field(set, color.descriptor).map_err(unread)?;
            let descriptor = descriptor.and_then(|(vr, value)| Descriptor::of((vr, &value)));
            let descriptor = descriptor.ok_or_else(|| none(color.descriptor))?;
            let data = self.field(set, color.data).map_err(unread)?;
            let table = data.and_then(|(_, data)| StoredTable::of(descriptor, data));
            table.ok_or_else(|| none(color.data))
        };
        let [red, green, blue] = COLORS;
        Ok(Palette::of(&[table(red)?, table(green)?, table(blue)?]))
    }

    fn padding(&mut self, set: &Dataset<'_>, value: Tag, limit: Tag) -> Stated {
        let mut stated = Stated::default();
        let [held_value, held_limit] = [value, limit].map(|tag| {
            let field = self.field(set, tag).unwrap_or_else(|tag| {
                stated.unread = Some(tag);
                None
            });
            field.map(|(vr, bytes)| single(vr, &bytes))
        });
        stated.value = held_value.flatten();
        stated.limit = held_limit.flatten();
        let unusable = if stated.value.is_none() && (held_value.is_some() || held_limit.is_some()) {
            // A limit alone is none either.
            Some(if held_value.is_some() { value } else { limit })
        } else {
            (held_limit.is_some() && stated.limit.is_none()).then_some(limit)
        };
        stated.issue = unusable.map(|tag| RenderIssue::PaddingNotUsable { tag });
        stated
    }

    /// The texts of the first `count` values of the LO attribute `tag`. There are none if they cannot
    /// be read or were left unread.
    fn texts(&mut self, set: &Dataset<'_>, tag: Tag, count: usize) -> Explanations {
        if is_too_long(set, tag) {
            return Explanations::default();
        }
        let Ok(Some(element)) = self.element(set, tag) else {
            return Explanations::default();
        };
        let texts = element.strings_in(set.character_set()).unwrap_or_default();
        let (mut text, mut ends) = (String::new(), Vec::new());
        for value in texts.iter().take(count) {
            text.push_str(value);
            let Ok(end) = u32::try_from(text.len()) else {
                break;
            };
            ends.push(end);
        }
        Explanations {
            text: text.into(),
            ends: ends.into(),
        }
    }

    /// The text of the one value of `tag`, without the padding around it, empty if there is none.
    ///
    /// # Errors
    /// The tag, if it was left unread.
    fn text(&mut self, set: &Dataset<'_>, tag: Tag) -> Result<String, Tag> {
        let field = self.text_field(set, tag)?;
        let bytes = field.map(|(_, bytes)| bytes).unwrap_or_default();
        let text = String::from_utf8_lossy(&bytes);
        Ok(text.trim_matches([' ', '\0']).to_owned())
    }

    /// [`field`](Self::field) for a text, empty for one that is too long.
    fn text_field<'d>(&mut self, set: &'d Dataset<'_>, tag: Tag) -> Result<Option<Field<'d>>, Tag> {
        if is_too_long(set, tag) {
            return Ok(Some((Vr::Un, Cow::Borrowed(&[]))));
        }
        self.field(set, tag)
    }

    /// The value of the element `tag` of `set`, or `None` without one. It is empty for a sequence,
    /// which none of the attributes read here is.
    ///
    /// # Errors
    /// The tag, if the value was left unread and there is no source to read it from.
    fn field<'d>(&mut self, set: &'d Dataset<'_>, tag: Tag) -> Result<Option<Field<'d>>, Tag> {
        Ok(self.element(set, tag)?.map(|element| match element {
            Cow::Borrowed(element) => {
                let bytes = element.value_bytes().unwrap_or_default();
                (element.vr, Cow::Borrowed(bytes))
            }
            Cow::Owned(element) => {
                let bytes = element.value_bytes().unwrap_or_default().to_vec();
                (element.vr, Cow::Owned(bytes))
            }
        }))
    }

    /// The element `tag` of `set`, `None` for one that is absent or empty.
    ///
    /// # Errors
    /// The tag, if the value was left unread and there is no source to read it from.
    fn element<'d, 'a>(
        &mut self,
        set: &'d Dataset<'a>,
        tag: Tag,
    ) -> Result<Option<Cow<'d, DataElement<'a>>>, Tag> {
        let Some(element) = set.get(tag) else {
            return Ok(None);
        };
        let element = if element.is_deferred() {
            let source = self.source.as_deref_mut().ok_or(tag)?;
            match element.load(source) {
                Ok(element) => Cow::Owned(element),
                Err(error) => {
                    self.failed.get_or_insert(error);
                    return Err(tag);
                }
            }
        } else {
            Cow::Borrowed(element)
        };
        Ok(Some(element).filter(|element| !is_empty(element)))
    }
}

/// Whether the element `tag` of `set` has a longer value than a DS, an LO or a CS of any number of
/// values can have in an explicit VR (PS3.5 §7.1.2). Only Implicit VR has room for one, and its
/// values would take many times the memory once they are told apart.
fn is_too_long(set: &Dataset<'_>, tag: Tag) -> bool {
    set.get(tag)
        .is_some_and(|element| element.value_len() > u64::from(u16::MAX))
}

/// The numbers that the values of a DS are.
fn values(bytes: &[u8]) -> impl Iterator<Item = Option<f64>> {
    bytes.split(|byte| *byte == b'\\').map(decimal)
}

/// The items of the sequence `tag`, none if there is no such sequence.
fn items<'d, 'a>(set: &'d Dataset<'a>, tag: Tag) -> &'d [Dataset<'a>] {
    set.get(tag)
        .and_then(DataElement::items)
        .unwrap_or_default()
}

/// The issue that `sequence`, which can have one item, has several, if so.
fn several(sequence: Tag, items: usize) -> Option<RenderIssue> {
    (items > 1).then_some(RenderIssue::SeveralItems { sequence, items })
}

/// The number that one value of a DS is, if it is one and finite.
///
/// It can be longer than the 16 characters a DS can have (PS3.5 Table 6.2-1), as many writers give
/// more, and be padded with NUL.
fn decimal(value: impl AsRef<[u8]>) -> Option<f64> {
    let text = std::str::from_utf8(value.as_ref()).ok()?;
    let text = text.trim_matches([' ', '\0']);
    // Not `inf`, `nan` or `infinity`, which `parse` knows.
    let numeric =
        |byte: u8| byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'.' | b'e' | b'E');
    let number = text
        .bytes()
        .all(numeric)
        .then(|| text.parse::<f64>().ok())??;
    number.is_finite().then_some(number)
}

/// The one number in the value of an attribute of the pixel padding, if it is one of a VR that can
/// have.
fn single(vr: Vr, bytes: &[u8]) -> Option<Number> {
    Some(match vr {
        Vr::Us | Vr::Ss => Number::Word(u16::from_le_bytes(bytes.try_into().ok()?)),
        Vr::Fl => Number::Float(f32::from_le_bytes(bytes.try_into().ok()?).into()),
        Vr::Fd => Number::Float(f64::from_le_bytes(bytes.try_into().ok()?)),
        _ => return None,
    })
}
