//! Which VR, US or SS, PS3.3 selects for an element the dictionary gives as `US or SS`
//! (REQ-PARSE-0019, REQ-VAL-0004).
//!
//! Other attributes select it, mostly Pixel Representation (0028,0103), of the data set or item
//! that holds the element or of one around it. [`Selectors`] carries those from a data set into its
//! items, and is the one place that says what they select. It answers two questions:
//!
//! - [`Selectors::vr`]: which VR to take where the encoding holds none. There always is one, if need
//!   be by what is left when an attribute is missing or damaged. The reader and `transcode` ask this;
//! - [`Selectors::certain`]: which VR the standard selects, and by what, if that is certain. It is
//!   not where an attribute it goes by is absent everywhere, malformed or may be unread, nor where
//!   two things that exclude each other give different VRs, nor US for a VOI LUT that a mask
//!   subtraction may precede, nor anything for one in a Modified Attributes Sequence (0400,0550). The
//!   validator asks this, as it reports an encoded VR that is another.
//!
//! What is certain is what [`Selectors::vr`] gives too.

use std::fmt;

use crate::core::{Tag, Vr};
use crate::dictionary::{tags, uids};
use crate::object::{DataElement, Dataset, Value, format_decimal_string, parse_decimal_string};

/// The longest value of a selecting attribute that is looked at. Each has one value of VR US, DS,
/// LO or UI, and none that selects anything is longer than the 64 characters of a UI (PS3.5 Table
/// 6.2-1). A longer one selects nothing, whether it was read or left unread.
pub(crate) const MAX_SELECTOR_LEN: u32 = 64;

/// What a data set or item itself holds of an attribute.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Fact<T> {
    /// It does not hold the attribute.
    #[default]
    Absent,
    /// It does not hold the attribute, or not all of it, but was read in part and may lack it for
    /// that.
    Unread,
    /// The attribute is there without a value, or without items.
    Empty,
    /// The attribute is there with a value that is not valid, or that was left unread.
    Invalid,
    /// The attribute's value.
    Value(T),
}

impl<T> Fact<T> {
    /// What `set`, which may be unread from `unread_from` on, holds of the attribute `tag`, whose
    /// value `read` gives if it is valid.
    fn of(
        set: &Dataset<'_>,
        unread_from: Option<Tag>,
        tag: Tag,
        read: impl FnOnce(&DataElement<'_>) -> Option<T>,
    ) -> Self {
        match set.get(tag) {
            None if reaches(unread_from, tag) => Self::Unread,
            None => Self::Absent,
            Some(element) if is_empty(element) => Self::Empty,
            Some(element) => read(element).map_or(Self::Invalid, Self::Value),
        }
    }

    /// The value, if it is there and valid.
    fn value(self) -> Option<T> {
        match self {
            Self::Value(value) => Some(value),
            _ => None,
        }
    }

    /// Whether the attribute is there with a value, valid or not.
    const fn is_held(&self) -> bool {
        matches!(self, Self::Invalid | Self::Value(_))
    }

    /// Whether the attribute is known to have no value: it is absent or empty.
    const fn is_nothing(&self) -> bool {
        matches!(self, Self::Absent | Self::Empty)
    }
}

/// What the nearest data set that holds an attribute says by it.
#[derive(Debug, Clone, Copy, Default)]
struct Held<T> {
    /// What the reader goes by, whatever the value is worth.
    taken: T,
    /// Whether that is certain: the value is valid, and no nearer data set may hold one unread.
    certain: bool,
}

/// What Rescale Type (0028,1054) says of the output units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RescaleType {
    /// Hounsfield Units, "which are always signed" (PS3.3 §C.11.2.1.1).
    Hounsfield,
    /// Any other.
    Other,
}

/// The Modality LUT or rescaling a data set or item itself holds (PS3.3 §C.11.1).
#[derive(Debug, Clone, Copy)]
struct Transformation {
    /// Modality LUT Sequence (0028,3000).
    lut: Fact<()>,
    /// Rescale Slope (0028,1053).
    slope: Fact<f64>,
    /// Rescale Intercept (0028,1052).
    intercept: Fact<f64>,
    /// Rescale Type (0028,1054).
    unit: Fact<RescaleType>,
}

impl Transformation {
    /// What `set`, which may be unread from `unread_from` on, holds.
    fn of(set: &Dataset<'_>, unread_from: Option<Tag>) -> Self {
        let lut = Fact::of(set, unread_from, tags::MODALITY_LUT_SEQUENCE, |element| {
            matches!(element.value, Value::Sequence(_)).then_some(())
        });
        let lut = match lut {
            // Its items may be what is unread.
            Fact::Empty if reaches(unread_from, tags::MODALITY_LUT_SEQUENCE) => Fact::Unread,
            lut => lut,
        };
        let unit = Fact::of(set, unread_from, tags::RESCALE_TYPE, |element| {
            text(element)
                .filter(|unit| !unit.contains('\\'))
                .map(|unit| match unit {
                    "" => None,
                    "HU" => Some(RescaleType::Hounsfield),
                    _ => Some(RescaleType::Other),
                })
        });
        Self {
            lut,
            slope: Fact::of(set, unread_from, tags::RESCALE_SLOPE, decimal),
            intercept: Fact::of(set, unread_from, tags::RESCALE_INTERCEPT, decimal),
            unit: match unit {
                Fact::Value(Some(unit)) => Fact::Value(unit),
                // Padding alone.
                Fact::Value(None) | Fact::Empty => Fact::Empty,
                Fact::Absent => Fact::Absent,
                Fact::Unread => Fact::Unread,
                Fact::Invalid => Fact::Invalid,
            },
        }
    }

    /// This as the input of a VOI LUT, if it is any: attributes without a value are none. Whether
    /// one is there is not certain where any may be unread, or is there without a value.
    fn step(self) -> Step {
        if self.lut.is_held() || self.slope.is_held() || self.intercept.is_held() {
            return Step {
                input: VoiInput::Transformed(self),
                check: Check::Nothing,
            };
        }
        let doubtful = self.lut == Fact::Unread
            || self.slope != Fact::Absent
            || self.intercept != Fact::Absent;
        Step::default().doubted_if(doubtful)
    }
}

/// What the input of a VOI LUT is, as far as it selects the VR of the LUT's descriptor (PS3.3
/// §C.11.2.1.1).
#[derive(Debug, Clone, Copy, Default)]
enum VoiInput {
    /// The stored pixel values: there is no Modality LUT and no rescaling.
    #[default]
    Stored,
    /// The output of a Modality LUT or rescaling.
    Transformed(Transformation),
    /// The outputs of several transformations, for one VOI LUT that serves them all.
    Several {
        /// Whether any of them may be negative.
        signed: bool,
        /// Whether that is certain.
        certain: bool,
        /// Whose transformations they are.
        of: Several,
    },
}

/// Whose several transformations precede one VOI LUT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Several {
    /// The frames', each with its Pixel Value Transformation (PS3.3 §C.7.6.16.2.9).
    Frames,
    /// The images', by the Variable Modality LUT Sequence (PS3.3 §C.11.35).
    Images,
}

/// What else decides whether the VR an input selects is certain.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Check {
    /// Nothing else.
    #[default]
    Nothing,
    /// A second transformation stands where there is to be one, whose output is signed or not: this
    /// one's is to be the same.
    Same(bool),
    /// It is not certain that this is the input.
    Doubt,
}

/// The step before a VOI LUT, as found in one place.
#[derive(Debug, Clone, Copy, Default)]
struct Step {
    /// The input it gives the VOI LUT; the stored values where there is no such step.
    input: VoiInput,
    /// What else decides whether that is certain.
    check: Check,
}

impl Step {
    /// Whether there is such a step.
    const fn is_there(&self) -> bool {
        !matches!(self.input, VoiInput::Stored)
    }

    /// Whether there may be such a step.
    fn may_be_there(&self) -> bool {
        self.is_there() || self.check == Check::Doubt
    }

    /// This, not certain if `doubt`.
    const fn doubted_if(mut self, doubt: bool) -> Self {
        if doubt {
            self.check = Check::Doubt;
        }
        self
    }
}

/// The images a VOI LUT is for, as far as it matters to a Variable Modality LUT Sequence (0028,3001).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Images {
    /// Not known to be all those the sequence is for.
    #[default]
    Unknown,
    /// This is the data set that holds the sequence.
    Holder,
    /// All of them: this is an item of the Softcopy VOI LUT Sequence (0028,3110) beside it that
    /// references no image, or an item of the VOI LUT Sequence in that.
    All,
}

/// What selects the VR of a `US or SS` element in a data set or item: attributes it holds itself
/// or, where it does not, the nearest data set around it that does.
///
/// The default is that of a data set nothing encloses, before [`entering`](Self::entering) it.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Selectors {
    /// The sequence whose item this is.
    sequence: Option<Tag>,
    /// Whether the SOP Class of the data set nothing encloses has the CT Image IOD; `None` where that
    /// is not known.
    ct_image: Option<bool>,
    /// Whether Pixel Representation (0028,0103) is 1: 2's complement.
    signed: Held<bool>,
    /// Bits Stored (0028,0101).
    bits_stored: Held<Option<u16>>,
    /// Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009), if there is any.
    float: Fact<Tag>,
    /// What a VOI LUT is applied to.
    voi: Step,
    /// Whether the data set holds, or may hold, Pixel Value Transformations in functional groups, and
    /// this is not one of those groups: which of them a VOI LUT here goes with is not said.
    beside_groups: bool,
    /// The images a VOI LUT is for.
    images: Images,
    /// Whether a Mask Subtraction Sequence (0028,6100) is there or may be unread, here or around this.
    masked: bool,
    /// Whether this is in an item of a Modified Attributes Sequence (0400,0550), at any depth.
    modified: bool,
    /// In a data set of functional groups, the Pixel Value Transformation all frames share: for a
    /// VOI LUT of a frame that has none of its own.
    shared: Step,
    /// In a data set of functional groups, those of its frames, if any has one: for a VOI LUT that
    /// all frames share.
    frames: Step,
}

impl Selectors {
    /// These for an item of the sequence `tag`, before [`entering`](Self::entering) it.
    pub(crate) fn within(mut self, tag: Tag) -> Self {
        self.sequence = Some(tag);
        self
    }

    /// These for the elements of `set`, wherever among them the selecting ones are.
    ///
    /// It looks at a fixed number of elements of `set`, and of each of its functional group items and
    /// Variable Modality LUTs; what those come to is kept, not looked for again in each item.
    pub(crate) fn entering(self, set: &Dataset<'_>) -> Self {
        self.entering_unread_from(set, set.unread_from())
    }

    /// [`entering`](Self::entering) a data set whose own content, but for its items', may be unread
    /// from the tag `unread_from` on, whatever its mark says. It matters to [`certain`](Self::certain)
    /// alone.
    pub(crate) fn entering_unread_from(self, set: &Dataset<'_>, unread_from: Option<Tag>) -> Self {
        let mut entered = self.holding(set, unread_from);
        entered.look_at_variable_modality_luts(set, unread_from);
        entered.look_at_groups(set, unread_from);
        entered
    }

    /// These with what `set` itself holds in place of what a data set around it does.
    fn holding(self, set: &Dataset<'_>, unread_from: Option<Tag>) -> Self {
        let mut held = self.holding_pixel_attributes(set, unread_from);
        if held.sequence.is_none() {
            held.ct_image = is_ct_image(set);
        }
        held.modified |= held.sequence == Some(tags::MODIFIED_ATTRIBUTES_SEQUENCE);
        let mask = tags::MASK_SUBTRACTION_SEQUENCE;
        held.masked |= set.get(mask).is_some() || reaches(unread_from, mask);
        // PS3.3 Table C.11.8-1: an item without the sequence is for all images.
        let references = |tag| Fact::of(set, unread_from, tag, |_| Some(()));
        held.images = match (held.sequence, held.images) {
            (Some(tags::SOFTCOPY_VOILUT_SEQUENCE), Images::Holder)
                if references(tags::REFERENCED_IMAGE_SEQUENCE) == Fact::Absent =>
            {
                Images::All
            }
            (Some(tags::VOILUT_SEQUENCE), Images::All) => Images::All,
            _ => Images::Unknown,
        };

        // PS3.3 §C.7.6.16.2.9: the Pixel Value Transformation is the Modality LUT of a frame. It is
        // in one of the two sequences, not both (§C.7.6.16.1.1); if it is in both, the frame's counts.
        let groups = match held.sequence {
            Some(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) => Some(held.shared),
            Some(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE) => Some(held.frames),
            _ => None,
        };
        let own = Transformation::of(set, unread_from).step();
        let steps = if let Some(elsewhere) = groups {
            held.beside_groups = false;
            let mut grouped = pixel_value_transformation(set, unread_from);
            if grouped.is_there() && elsewhere.may_be_there() {
                let same = held.input_certain(elsewhere).map(|why| why.signed());
                grouped.check = match (grouped.check, same) {
                    (Check::Nothing, Some(signed)) if elsewhere.is_there() => Check::Same(signed),
                    _ => Check::Doubt,
                };
            }
            [grouped, own, elsewhere]
        } else {
            [own, Step::default(), Step::default()]
        };
        let found = steps.iter().position(Step::is_there);
        // A nearer step there may be hides the one found.
        let nearer = steps.iter().take(found.unwrap_or(steps.len()));
        let doubt = nearer.copied().any(|step| step.may_be_there());
        if let Some(step) = found.and_then(|index| steps.get(index)) {
            held.voi = *step;
            held.beside_groups = false;
        }
        held.voi = held.voi.doubted_if(doubt);
        held
    }

    /// These with the attributes of the pixel data that `set` itself holds.
    fn holding_pixel_attributes(mut self, set: &Dataset<'_>, unread_from: Option<Tag>) -> Self {
        if let Some(representation) = set.get(tags::PIXEL_REPRESENTATION) {
            self.signed = Held {
                taken: number(representation) == Some(1),
                certain: matches!(single(representation), Some(0 | 1)),
            };
        } else if reaches(unread_from, tags::PIXEL_REPRESENTATION) {
            self.signed.certain = false;
        }
        if let Some(bits_stored) = set.get(tags::BITS_STORED) {
            self.bits_stored = Held {
                taken: number(bits_stored),
                certain: matches!(single(bits_stored), Some(1..=64)),
            };
        } else if reaches(unread_from, tags::BITS_STORED) {
            self.bits_stored.certain = false;
        }
        let float = [tags::FLOAT_PIXEL_DATA, tags::DOUBLE_FLOAT_PIXEL_DATA];
        let held = float.into_iter().find(|&tag| set.get(tag).is_some());
        if self.float.value().is_none() {
            if let Some(tag) = held {
                self.float = Fact::Value(tag);
            } else if float.iter().any(|&tag| reaches(unread_from, tag)) {
                self.float = Fact::Unread;
            }
        }
        self
    }

    /// Takes the Variable Modality LUT Sequence (0028,3001) of `set` for the step before a VOI LUT, if
    /// it has an item that tells: signed if the output is for any of the images it is for (PS3.3
    /// §C.11.35). The images each item references are not matched with those a VOI LUT is for.
    fn look_at_variable_modality_luts(&mut self, set: &Dataset<'_>, unread_from: Option<Tag>) {
        let tag = tags::VARIABLE_MODALITY_LUT_SEQUENCE;
        let mut signed = None;
        let mut certain = false;
        for item in items(set, tag) {
            let mut own = self.holding_pixel_attributes(item, item.unread_from());
            own.voi = Transformation::of(item, item.unread_from()).step();
            if !own.voi.is_there() {
                continue;
            }
            if let Some(output) = own.modality_output_is_signed() {
                signed = Some(signed.unwrap_or(false) || output);
            }
            certain |= own.input_certain(own.voi).is_some_and(|why| why.signed());
        }
        if let Some(signed) = signed {
            self.voi = Step {
                input: VoiInput::Several {
                    signed,
                    certain,
                    of: Several::Images,
                },
                check: Check::Nothing,
            };
            self.images = Images::Holder;
        } else if set.get(tag).is_some() || reaches(unread_from, tag) {
            self.voi.check = Check::Doubt;
        }
    }

    /// Notes the Pixel Value Transformations in the functional groups of `set`.
    fn look_at_groups(&mut self, set: &Dataset<'_>, unread_from: Option<Tag>) {
        // Only a data set nothing encloses has functional groups by the standard, so that an item read
        // in part is not taken to lack any.
        let top = self.sequence.is_none();
        let unread = |tag| reaches(unread_from, tag);
        let held_as_items = |tag| match set.get(tag).map(|element| &element.value) {
            None => !(top && unread(tag)),
            Some(Value::Sequence(_)) => true,
            Some(_) => false,
        };

        // The Shared Functional Groups Sequence has one item (PS3.3 Table C.7.6.16-1).
        let tag = tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE;
        let groups = items(set, tag);
        let odd =
            !held_as_items(tag) || groups.len() > 1 || (groups.is_empty() && unread(tag) && top);
        self.shared = groups
            .first()
            .map(|group| pixel_value_transformation(group, group.unread_from()))
            .unwrap_or_default()
            .doubted_if(odd);

        let tag = tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE;
        let frames = items(set, tag);
        // Whether all frames are there.
        let whole = held_as_items(tag) && !(set.get(tag).is_some() && unread(tag));
        let mut any = false;
        let mut doubt = !whole;
        for frame in frames {
            let step = pixel_value_transformation(frame, frame.unread_from());
            any |= step.is_there();
            doubt |= step.check == Check::Doubt;
        }
        self.frames = if any {
            let around = self.within(tag);
            let (mut signed, mut certainly, mut all) = (false, false, whole);
            for frame in frames {
                let frame = around.holding(frame, frame.unread_from());
                signed |= frame.voi_input_is_signed();
                let why = frame.input_certain(frame.voi);
                certainly |= why.is_some_and(|why| why.signed());
                all &= why.is_some();
            }
            Step {
                input: VoiInput::Several {
                    signed,
                    certain: certainly || all,
                    of: Several::Frames,
                },
                check: Check::Nothing,
            }
        } else {
            Step::default().doubted_if(doubt)
        };
        self.beside_groups |= self.shared.may_be_there() || self.frames.may_be_there();
    }

    /// The VR, US or SS, of the element `tag`, one the dictionary gives exactly these, in the data set
    /// or item last entered.
    pub(crate) fn vr(&self, tag: Tag) -> Vr {
        let signed = match tag {
            // PS3.3 §C.7.6.16.2.11.1.2: by Pixel Representation "in the case of integer pixel
            // data, or is SS in the case of floating point pixel data".
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED
            | tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED => self.float.is_held() || self.signed.taken,
            tags::LUT_DESCRIPTOR => match self.sequence {
                // PS3.3 §C.11.4.1, §C.11.6.1.1: "always US".
                Some(tags::PRESENTATION_LUT_SEQUENCE) => false,
                Some(tags::VOILUT_SEQUENCE) => self.voi_input_is_signed(),
                // PS3.3 §C.11.1.1.1 for a Modality LUT.
                _ => self.signed.taken,
            },
            // PS3.3 §C.7.6.3.1.5 for the palettes, §C.7.5.1 for Pixel Padding Value, and others.
            _ => self.signed.taken,
        };
        vr_of(signed)
    }

    /// The VR the standard selects for the element `tag` in the data set or item last entered, and
    /// what does, where PS3.3 states a rule for it and what that goes by is certain; `None` otherwise,
    /// as for a palette's descriptor or Smallest Image Pixel Value (0028,0106), for which it states
    /// none. It is what [`vr`](Self::vr) gives.
    pub(crate) fn certain(&self, tag: Tag) -> Option<Selected> {
        let by_representation = |clause| {
            self.signed.certain.then_some(Selected {
                why: Why::PixelRepresentation(self.signed.taken),
                clause,
            })
        };
        match tag {
            tags::PIXEL_PADDING_VALUE => by_representation("PS3.3 §C.7.5.1"),
            tags::PIXEL_PADDING_RANGE_LIMIT => by_representation("PS3.3 §C.7.6.3"),
            tags::HISTOGRAM_FIRST_BIN_VALUE | tags::HISTOGRAM_LAST_BIN_VALUE => {
                by_representation("PS3.3 §C.11.5")
            }
            tags::ZERO_VELOCITY_PIXEL_VALUE => by_representation("PS3.3 §C.7.6.16.2.24.3"),
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED
            | tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED => {
                let clause = "PS3.3 §C.7.6.16.2.11.1.2";
                match self.float {
                    Fact::Value(float) => Some(Selected {
                        why: Why::FloatPixelData(float),
                        clause,
                    }),
                    // Not known to be integer pixel data.
                    Fact::Unread => None,
                    _ => by_representation(clause),
                }
            }
            tags::LUT_DESCRIPTOR => match self.sequence? {
                tags::MODALITY_LUT_SEQUENCE => by_representation("PS3.3 §C.11.1.1.1"),
                tags::PRESENTATION_LUT_SEQUENCE => Some(Selected {
                    why: Why::PresentationLut,
                    clause: "PS3.3 §C.11.4.1, §C.11.6.1.1",
                }),
                // PS3.3 §C.12.1.1.9: an item of the Modified Attributes Sequence has what one change
                // replaced or removed, so that neither it nor what is around it now tells what
                // preceded the VOI LUT then.
                tags::VOILUT_SEQUENCE if !self.beside_groups && !self.modified => {
                    let why = self.input_certain(self.voi)?;
                    // PS3.4 §N.2.1.2: a mask subtraction comes between the Modality LUT and the VOI
                    // LUT, and its result is signed. PS3.3 §C.11.2.1.1 does not mention it, but has
                    // the VR "dictated by the VR needed to represent the second Value".
                    if self.masked && !why.signed() {
                        return None;
                    }
                    let clause = why.voi_clause();
                    Some(Selected { why, clause })
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// Whether the input of a VOI LUT is signed (PS3.3 §C.11.2.1.1): as the stored pixel values are
    /// where nothing precedes it, or where what precedes it does not tell.
    fn voi_input_is_signed(&self) -> bool {
        self.modality_output_is_signed()
            .unwrap_or(self.signed.taken)
    }

    /// Whether what precedes a VOI LUT gives signed values (PS3.3 §C.11.2.1.1): "if the possible
    /// output range after application of the Rescale Slope and Intercept may be signed". `None`
    /// where nothing precedes it, or where that range cannot be told.
    fn modality_output_is_signed(&self) -> Option<bool> {
        match self.voi.input {
            VoiInput::Stored => None,
            VoiInput::Several { signed, .. } => Some(signed),
            // PS3.3 §C.11.1.1.1: "This range is always unsigned."
            VoiInput::Transformed(step) if step.lut.is_held() => Some(false),
            VoiInput::Transformed(step) => {
                if step.unit == Fact::Value(RescaleType::Hounsfield) {
                    return Some(true);
                }
                let (slope, intercept) = step.slope.value().zip(step.intercept.value())?;
                output_is_signed(slope, intercept, self.bits_stored.taken, self.signed.taken)
            }
        }
    }

    /// What makes the input `step` gives a VOI LUT here signed or not, if that is certain.
    fn input_certain(&self, step: Step) -> Option<Why> {
        let why = match step.input {
            VoiInput::Stored => self
                .signed
                .certain
                .then_some(Why::PixelRepresentation(self.signed.taken)),
            VoiInput::Transformed(transformation) => self.output_certain(transformation),
            VoiInput::Several {
                signed,
                certain,
                of,
            } => match of {
                Several::Frames => certain.then_some(Why::Frames { signed }),
                // Whether none of the images this VOI LUT is for has a signed output is not looked at.
                Several::Images => {
                    (certain && self.images == Images::All).then_some(Why::VariableModalityLut)
                }
            },
        }?;
        match step.check {
            Check::Nothing => Some(why),
            Check::Same(signed) => (why.signed() == signed).then_some(why),
            Check::Doubt => None,
        }
    }

    /// What makes the output of `transformation` signed or not, if that is certain. Where a Modality
    /// LUT and a rescaling stand side by side, which PS3.3 §C.11.1 forbids, both are to give the same.
    fn output_certain(&self, transformation: Transformation) -> Option<Why> {
        let rescaled = self.rescaled_certain(transformation);
        let never_signed = rescaled.filter(|why| !why.signed());
        match transformation.lut {
            Fact::Value(()) => {
                let alone =
                    transformation.slope.is_nothing() && transformation.intercept.is_nothing();
                (alone || never_signed.is_some()).then_some(Why::ModalityLut)
            }
            Fact::Invalid => None,
            Fact::Unread => never_signed,
            Fact::Absent | Fact::Empty => rescaled,
        }
    }

    /// What makes the output of the rescaling of `transformation` signed or not, if that is certain.
    fn rescaled_certain(&self, transformation: Transformation) -> Option<Why> {
        let slope = transformation.slope.value()?;
        let intercept = transformation.intercept.value()?;
        if transformation.unit == Fact::Value(RescaleType::Hounsfield) {
            return Some(Why::Hounsfield);
        }
        let bits = self.bits_stored.taken.filter(|_| self.bits_stored.certain);
        let output = |signed: bool| {
            output_is_signed(slope, intercept, bits, signed).or_else(|| {
                // Whatever Bits Stored is, no stored value is below 0.
                (!signed && slope >= 0.0 && intercept >= 0.0).then_some(false)
            })
        };
        let representation = self.signed.certain.then_some(self.signed.taken);
        let signed = match representation {
            Some(signed) => output(signed)?,
            // Either way the same.
            None => output(false).filter(|&signed| output(true) == Some(signed))?,
        };
        let unit_known = match transformation.unit {
            Fact::Value(_) => true,
            // PS3.3 §C.8.2.1: the CT Image Module requires it only "if the Rescale Type is not HU".
            Fact::Absent | Fact::Empty => self.ct_image == Some(false),
            Fact::Unread | Fact::Invalid => false,
        };
        (signed || unit_known).then_some(Why::Rescaled {
            slope,
            intercept,
            bits,
            representation,
            signed,
        })
    }
}

/// The VR the standard selects for an element, and why.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Selected {
    /// What selects it.
    pub(crate) why: Why,
    /// The clause that says so.
    pub(crate) clause: &'static str,
}

impl Selected {
    /// The VR selected.
    pub(crate) fn vr(&self) -> Vr {
        vr_of(self.why.signed())
    }
}

/// What selects US or SS. Its text says so, as `"Pixel Representation (0028,0103) of 1 selects SS"`.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Why {
    /// Pixel Representation (0028,0103), and whether it is 1.
    PixelRepresentation(bool),
    /// Float or Double Float Pixel Data.
    FloatPixelData(Tag),
    /// The element is in a Presentation LUT.
    PresentationLut,
    /// A Modality LUT precedes the VOI LUT.
    ModalityLut,
    /// A rescaling to Hounsfield Units does.
    Hounsfield,
    /// A rescaling does, by the range of its output.
    Rescaled {
        /// Rescale Slope (0028,1053).
        slope: f64,
        /// Rescale Intercept (0028,1052).
        intercept: f64,
        /// Bits Stored (0028,0101), if known.
        bits: Option<u16>,
        /// Whether Pixel Representation (0028,0103) is 1, if known.
        representation: Option<bool>,
        /// Whether the output can be negative.
        signed: bool,
    },
    /// The Pixel Value Transformations of all frames do.
    Frames {
        /// Whether the output of any can be negative.
        signed: bool,
    },
    /// The Variable Modality LUT Sequence does, with an output that can be negative.
    VariableModalityLut,
}

impl Why {
    /// Whether it selects SS.
    const fn signed(&self) -> bool {
        match *self {
            Self::PixelRepresentation(signed)
            | Self::Rescaled { signed, .. }
            | Self::Frames { signed } => signed,
            Self::FloatPixelData(_) | Self::Hounsfield | Self::VariableModalityLut => true,
            Self::PresentationLut | Self::ModalityLut => false,
        }
    }

    /// The clause by which it selects the VR of a VOI LUT's descriptor.
    const fn voi_clause(&self) -> &'static str {
        match self {
            Self::ModalityLut => "PS3.3 §C.11.1.1.1, §C.11.2.1.1",
            Self::Frames { .. } => "PS3.3 §C.7.6.16.2.9, §C.11.2.1.1",
            Self::VariableModalityLut => "PS3.3 §C.11.35, §C.11.2.1.1",
            _ => "PS3.3 §C.11.2.1.1",
        }
    }
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let vr = vr_of(self.signed());
        let can_be = |signed| if signed { "can be" } else { "is never" };
        match *self {
            Self::PixelRepresentation(signed) => write!(
                f,
                "Pixel Representation (0028,0103) of {} selects {vr}",
                u8::from(signed)
            ),
            Self::FloatPixelData(tag) => {
                let name = if tag == tags::FLOAT_PIXEL_DATA {
                    "Float Pixel Data"
                } else {
                    "Double Float Pixel Data"
                };
                write!(f, "{name} {tag} selects {vr}")
            }
            Self::PresentationLut => write!(
                f,
                "in the Presentation LUT Sequence (2050,0010) it is always {vr}"
            ),
            Self::ModalityLut => write!(
                f,
                "the output of the Modality LUT (0028,3000) applied before it is never negative, \
                 which selects {vr}"
            ),
            Self::Hounsfield => write!(
                f,
                "Rescale Type (0028,1054) of HU, Hounsfield Units, which are always signed, \
                 selects {vr}"
            ),
            Self::Rescaled {
                slope,
                intercept,
                bits,
                representation,
                signed,
            } => {
                let number = |value| format_decimal_string(value).unwrap_or_default();
                write!(
                    f,
                    "with Rescale Slope (0028,1053) of {} and Rescale Intercept (0028,1052) of {}, \
                     the output for ",
                    number(slope),
                    number(intercept)
                )?;
                match (bits, representation) {
                    (Some(bits), Some(signed)) => {
                        let (min, max) = stored_integers(bits, signed);
                        write!(f, "stored values of {min} to {max} ")?;
                    }
                    (Some(bits), None) => {
                        write!(f, "stored values of {bits} bits, signed or unsigned, ")?;
                    }
                    (None, Some(false)) => f.write_str("unsigned stored values ")?,
                    (None, _) => f.write_str("a stored value of 0 ")?,
                }
                write!(f, "{} negative, which selects {vr}", can_be(signed))
            }
            Self::Frames { signed } => write!(
                f,
                "the output of the Pixel Value Transformation (0028,9145) applied before it {} \
                 negative in {} frame, which selects {vr}",
                if signed { "can be" } else { "is" },
                if signed { "at least one" } else { "no" },
            ),
            Self::VariableModalityLut => write!(
                f,
                "the output of an item of the Variable Modality LUT Sequence (0028,3001) applied \
                 before it {} negative, which selects {vr}",
                can_be(true)
            ),
        }
    }
}

/// SS for signed values, US for others.
const fn vr_of(signed: bool) -> Vr {
    if signed { Vr::Ss } else { Vr::Us }
}

/// Whether the attribute `tag` is at or after `from`, the tag from which on content may be unread.
fn reaches(from: Option<Tag>, tag: Tag) -> bool {
    from.is_some_and(|from| tag >= from)
}

/// Whether the SOP Class of `set` has the CT Image IOD (PS3.4 Table B.5-1); `None` where the standard
/// registers no such SOP Class, as a private one may specialize any, and where there is none.
fn is_ct_image(set: &Dataset<'_>) -> Option<bool> {
    let uid = set.get(tags::SOP_CLASS_UID).and_then(text)?;
    crate::dictionary::sop_class(uid)?;
    Some(matches!(
        uid,
        uids::CT_IMAGE_STORAGE | uids::CT_IMAGE_STORAGE_FOR_PROCESSING
    ))
}

/// Whether the rescaled values can be negative, for stored values of `bits` bits that are `signed` or
/// not; `None` where `bits` are not told and it is not by the value 0, which there always can be.
fn output_is_signed(slope: f64, intercept: f64, bits: Option<u16>, signed: bool) -> Option<bool> {
    match stored_range(bits, signed) {
        Some((min, max)) => {
            Some(goes_below_zero(slope, intercept, min) || goes_below_zero(slope, intercept, max))
        }
        None => goes_below_zero(slope, intercept, 0.0).then_some(true),
    }
}

/// The lowest and highest stored pixel value there can be, "determined by Bits Stored and Pixel
/// Representation" (PS3.3 §C.11.1.1.1).
fn stored_range(bits: Option<u16>, signed: bool) -> Option<(f64, f64)> {
    let bits = bits.filter(|bits| (1..=64).contains(bits))?;
    let values = f64::from(bits).exp2();
    Some(if signed {
        (-values / 2.0, values / 2.0 - 1.0)
    } else {
        (0.0, values - 1.0)
    })
}

/// [`stored_range`] in integers, for a message: `f64` does not hold that of more than 53 bits.
fn stored_integers(bits: u16, signed: bool) -> (i128, i128) {
    let values = 1_i128 << bits.clamp(1, 64);
    if signed {
        (-values / 2, values / 2 - 1)
    } else {
        (0, values - 1)
    }
}

/// Whether `slope * stored + intercept` is negative, by more than the rounding of its decimal
/// operands to binary can make it: -0.01 * 255 + 2.55 is 0, and -4e-16 in `f64`.
fn goes_below_zero(slope: f64, intercept: f64, stored: f64) -> bool {
    let scaled = slope * stored;
    // Finite, or a product too large for `f64` would be below no tolerance.
    let rounding = (4.0 * f64::EPSILON * (scaled.abs() + intercept.abs())).min(f64::MAX);
    scaled + intercept < -rounding
}

/// The items of the sequence `tag` of `set`; none where it has none, or not as items.
fn items<'s, 'a>(set: &'s Dataset<'a>, tag: Tag) -> &'s [Dataset<'a>] {
    match set.get(tag).map(|element| &element.value) {
        Some(Value::Sequence(items)) => items,
        _ => &[],
    }
}

/// The Pixel Value Transformation Sequence (0028,9145) of a functional group item, which may be
/// unread from `unread_from` on, "equivalent with the Modality LUT transformation in non Multi-frame
/// IODs" (PS3.3 §C.7.6.16.2.9). It has one item.
fn pixel_value_transformation(group: &Dataset<'_>, unread_from: Option<Tag>) -> Step {
    let tag = tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
    let items = items(group, tag);
    let step = items
        .first()
        .map(|item| Transformation::of(item, item.unread_from()).step())
        .unwrap_or_default();
    let absent = group.get(tag).is_none();
    let odd = !absent && (items.len() != 1 || !step.is_there());
    step.doubted_if(odd || reaches(unread_from, tag))
}

/// Whether `element` holds nothing: no items, or a value of no bytes.
fn is_empty(element: &DataElement<'_>) -> bool {
    match &element.value {
        Value::Sequence(items) => items.is_empty(),
        _ => element.value_len() == 0,
    }
}

/// The value of a selecting attribute, if it was read and is not too long to be one.
fn selector<'s>(element: &'s DataElement<'_>) -> Option<&'s [u8]> {
    element
        .value_bytes()
        .filter(|value| u32::try_from(value.len()).is_ok_and(|length| length <= MAX_SELECTOR_LEN))
}

/// The first value of a US element, whatever VR it was encoded with.
fn number(element: &DataElement<'_>) -> Option<u16> {
    match selector(element)? {
        [low, high, ..] => Some(u16::from_le_bytes([*low, *high])),
        _ => None,
    }
}

/// The value of a text element without its padding, whatever VR it was encoded with.
fn text<'s>(element: &'s DataElement<'_>) -> Option<&'s str> {
    let value = std::str::from_utf8(selector(element)?).ok()?;
    Some(value.trim_matches([' ', '\0']))
}

/// The one value of a DS element, whatever VR it was encoded with.
fn decimal(element: &DataElement<'_>) -> Option<f64> {
    parse_decimal_string(text(element)?).ok()
}

/// The value of a US element that has exactly one, whatever VR it was encoded with.
fn single(element: &DataElement<'_>) -> Option<u16> {
    let bytes = <[u8; 2]>::try_from(element.value_bytes()?).ok()?;
    Some(u16::from_le_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    /// A value of one of `values` for `tag`.
    fn one_of(
        tag: Tag,
        vr: Vr,
        values: &'static [&'static [u8]],
    ) -> impl Strategy<Value = DataElement<'static>> {
        prop::sample::select(values).prop_map(move |value| DataElement::bytes(tag, vr, value))
    }

    /// An attribute that selects, valid or not.
    fn selecting() -> impl Strategy<Value = DataElement<'static>> {
        const NUMBERS: &[&[u8]] = &[
            b"1 ", b"-1", b"0 ", b"-0.5", b"2048", b"-2048 ", b"", b"1\\2 ",
        ];
        prop_oneof![
            3 => one_of(tags::PIXEL_REPRESENTATION, Vr::Us, &[
                &[0, 0], &[1, 0], &[1, 0], &[2, 0], &[], &[1], &[1, 0, 0, 0], &[1; 70],
            ]),
            2 => one_of(tags::BITS_STORED, Vr::Us, &[
                &[12, 0], &[12, 0], &[1, 0], &[16, 0], &[0, 0], &[65, 0], &[], &[12, 0, 8, 0],
            ]),
            3 => one_of(tags::RESCALE_SLOPE, Vr::Ds, NUMBERS),
            3 => one_of(tags::RESCALE_INTERCEPT, Vr::Ds, NUMBERS),
            2 => one_of(tags::RESCALE_TYPE, Vr::Lo, &[
                b"HU", b"US", b"", b"  ", b"HU\\HU ", b"\xFF ",
            ]),
            1 => one_of(tags::MODALITY_LUT_SEQUENCE, Vr::Un, &[b"", b"ab"]),
            1 => one_of(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, Vr::Un, &[b"", b"ab"]),
            1 => one_of(tags::FLOAT_PIXEL_DATA, Vr::Of, &[&[0; 4]]),
            1 => prop::sample::select(vec![
                uids::CT_IMAGE_STORAGE, uids::MR_IMAGE_STORAGE, "1.2.3", "",
            ]).prop_map(|uid| DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, uid.as_bytes())),
        ]
    }

    const SEQUENCES: [Tag; 13] = [
        tags::MASK_SUBTRACTION_SEQUENCE,
        tags::MODALITY_LUT_SEQUENCE,
        tags::VOILUT_SEQUENCE,
        tags::VOILUT_SEQUENCE,
        tags::SOFTCOPY_VOILUT_SEQUENCE,
        tags::FRAME_VOILUT_SEQUENCE,
        tags::REFERENCED_IMAGE_SEQUENCE,
        tags::MODIFIED_ATTRIBUTES_SEQUENCE,
        tags::VARIABLE_MODALITY_LUT_SEQUENCE,
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
        tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
        tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
    ];

    /// A data set of selecting attributes, here and there read in part.
    fn sets() -> impl Strategy<Value = Dataset<'static>> {
        let mark = || {
            prop_oneof![
                6 => Just(None),
                1 => prop::sample::select(vec![
                    tags::SOP_CLASS_UID, tags::PIXEL_REPRESENTATION, tags::RESCALE_INTERCEPT,
                    tags::RESCALE_TYPE, tags::MODALITY_LUT_SEQUENCE, tags::VOILUT_SEQUENCE,
                    tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE,
                    tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, tags::PIXEL_DATA,
                ]).prop_map(Some),
            ]
        };
        let set = |elements: Vec<DataElement<'static>>, mark| {
            let mut set = set_of(elements);
            set.set_unread_from(mark);
            set
        };
        let leaf = (prop::collection::vec(selecting(), 0..6), mark())
            .prop_map(move |(elements, mark)| set(elements, mark));
        leaf.prop_recursive(4, 40, 4, move |inner| {
            let nested = (
                prop::sample::select(&SEQUENCES[..]),
                prop::collection::vec(inner, 0..3),
            )
                .prop_map(|(tag, items)| DataElement::sequence(tag, items));
            (
                prop::collection::vec(selecting(), 0..6),
                prop::collection::vec(nested, 0..5),
                mark(),
            )
                .prop_map(move |(mut elements, nested, mark)| {
                    elements.extend(nested);
                    set(elements, mark)
                })
        })
    }

    /// A data set of `elements`.
    fn set_of(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
        let mut set = Dataset::new();
        for element in elements {
            set.insert(element);
        }
        set
    }

    /// An image of functional groups or a presentation state, its VOI LUTs where the standard has them.
    fn images() -> impl Strategy<Value = Dataset<'static>> {
        const NUMBERS: &[&[u8]] = &[b"1 ", b"-1", b"0 ", b"2048", b"-1024 "];
        let rescaling = || {
            (
                one_of(tags::RESCALE_SLOPE, Vr::Ds, NUMBERS),
                one_of(tags::RESCALE_INTERCEPT, Vr::Ds, NUMBERS),
                one_of(tags::RESCALE_TYPE, Vr::Lo, &[b"HU", b"US", b"US", b"US"]),
            )
                .prop_map(|(slope, intercept, unit)| set_of([slope, intercept, unit]))
        };
        let voi = || DataElement::sequence(tags::VOILUT_SEQUENCE, vec![Dataset::new()]);
        let group = move || {
            prop::option::weighted(0.6, rescaling()).prop_map(move |item| {
                let frame_voi = set_of([voi()]);
                let item = item.map(|item| {
                    DataElement::sequence(tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, vec![item])
                });
                let frame_voi = DataElement::sequence(tags::FRAME_VOILUT_SEQUENCE, vec![frame_voi]);
                set_of([frame_voi].into_iter().chain(item))
            })
        };
        let softcopy = any::<bool>().prop_map(move |all| {
            let images = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![]);
            set_of([voi()].into_iter().chain((!all).then_some(images)))
        });
        (
            prop::collection::vec(selecting(), 0..4),
            prop::collection::vec(group(), 0..2),
            prop::collection::vec(group(), 0..4),
            prop::collection::vec(rescaling(), 0..3),
            softcopy,
            any::<bool>(),
        )
            .prop_map(|(own, shared, frames, variable, softcopy, state)| {
                let sequence = DataElement::sequence;
                let mut set = set_of(own);
                if state {
                    set.insert(sequence(tags::VARIABLE_MODALITY_LUT_SEQUENCE, variable));
                    set.insert(sequence(tags::SOFTCOPY_VOILUT_SEQUENCE, vec![softcopy]));
                } else {
                    set.insert(sequence(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, shared));
                    set.insert(sequence(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames));
                }
                set
            })
    }

    /// Checks `set`, in what `around` holds, and every item in it.
    fn check(around: Selectors, set: &Dataset<'_>) -> Result<(), TestCaseError> {
        let selectors = around.entering(set);
        for entry in crate::dictionary::entries() {
            if let Some(selected) = selectors.certain(entry.tag) {
                prop_assert_eq!(entry.vrs, [Vr::Us, Vr::Ss]);
                let why = selected.why.to_string();
                prop_assert_eq!(selected.vr(), selectors.vr(entry.tag), "{}", &why);
                let vr = format!(" {}", selected.vr().code());
                prop_assert!(why.ends_with(&vr), "{}", why);
            }
        }
        for element in set {
            for item in element.items().unwrap_or_default() {
                check(selectors.within(element.tag), item)?;
            }
        }
        Ok(())
    }

    #[test]
    fn floating_point_pixel_data_around_an_item_read_in_part_still_selects() {
        // Covers: REQ-VAL-0004, REQ-PARSE-0019
        let tag = tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED;
        let integer = DataElement::bytes(tags::PIXEL_REPRESENTATION, Vr::Us, vec![0, 0]);
        let float = DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, vec![0; 4]);
        let mut item = Dataset::new();
        item.set_unread_from(Some(tags::FLOAT_PIXEL_DATA));
        let in_item = |elements: Vec<DataElement<'static>>| {
            Selectors::default()
                .entering(&set_of(elements))
                .within(tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE)
                .entering(&item)
        };
        let selectors = in_item(vec![integer.clone(), float]);
        assert_eq!(selectors.vr(tag), Vr::Ss);
        assert_eq!(selectors.certain(tag).map(|by| by.vr()), Some(Vr::Ss));
        // With none around it, the item may have some unread.
        let selectors = in_item(vec![integer]);
        assert_eq!(selectors.vr(tag), Vr::Us);
        assert!(selectors.certain(tag).is_none());
    }

    proptest! {
        #![proptest_config(dcmkit_test_support::proptest_config(512, 2))]

        #[test]
        fn what_is_certain_is_what_the_reader_takes(set in prop_oneof![sets(), images()]) {
            // Covers: REQ-VAL-0004, REQ-PARSE-0019
            check(Selectors::default(), &set)?;
        }

        /// The range rule against every stored value there is.
        #[test]
        fn the_output_is_signed_if_that_of_any_stored_value_is(
            // Covers: REQ-VAL-0004, REQ-PARSE-0019
            slope in -3_i32..=3,
            intercept in -40_i32..=40,
            bits in 1_u16..=5,
            signed in any::<bool>(),
        ) {
            let stored = if signed {
                -(1_i32 << (bits - 1))..(1_i32 << (bits - 1))
            } else {
                0..(1_i32 << bits)
            };
            let wanted = stored.clone().any(|value| slope * value + intercept < 0);
            let (slope, intercept) = (f64::from(slope), f64::from(intercept));
            prop_assert_eq!(output_is_signed(slope, intercept, Some(bits), signed), Some(wanted));
            let (min, max) = stored_integers(bits, signed);
            prop_assert_eq!(
                (min, max + 1),
                (i128::from(stored.start), i128::from(stored.end))
            );
        }
    }
}
