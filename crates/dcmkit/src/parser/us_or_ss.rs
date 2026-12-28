//! The VR of an element the dictionary gives as `US or SS`, where the encoding holds none
//! (REQ-PARSE-0019): Implicit VR Little Endian, the items of a UN included (PS3.5 §6.2.2, §7.1.3,
//! Annex A.1).
//!
//! PS3.3 selects it by other attributes, mostly Pixel Representation (0028,0103), of the data set
//! or item that holds the element or of one around it. [`Selectors`] carries those from a data set
//! into its items, and [`Selectors::vr`] is the one place that says what they select. The reader
//! applies it with [`refine`] to what it read, `transcode` to a data set it converts out of
//! Implicit VR.

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::{DataElement, Dataset, Value, parse_decimal_string};

/// The longest value of a selecting attribute that is looked at. Each has one value of VR US, DS
/// or LO, and none that selects anything is longer than the 16 bytes of a DS (PS3.5 Table 6.2-1);
/// the rest is room for padding. A longer one selects nothing, whether it was read or left unread.
const MAX_SELECTOR_LEN: u32 = 64;

/// Whether the dictionary gives `tag` exactly the VRs US and SS. Not Gray Lookup Table Data
/// (0028,1200), `US or SS or OW`.
pub(in crate::parser) fn is_us_or_ss(tag: Tag) -> bool {
    crate::dictionary::get(tag).is_some_and(|entry| entry.vrs == [Vr::Us, Vr::Ss])
}

/// Whether the value of `length` bytes of the element `tag` may select a VR, so that a read that
/// leaves values unread has to read it whatever its threshold: it is short, too.
pub(in crate::parser) fn is_selector(tag: Tag, length: u32) -> bool {
    const SELECTORS: [Tag; 5] = [
        tags::PIXEL_REPRESENTATION,
        tags::BITS_STORED,
        tags::RESCALE_INTERCEPT,
        tags::RESCALE_SLOPE,
        tags::RESCALE_TYPE,
    ];
    length <= MAX_SELECTOR_LEN && SELECTORS.contains(&tag)
}

/// What the input of a VOI LUT is, as far as it selects the VR of the LUT's descriptor (PS3.3
/// §C.11.2.1.1).
#[derive(Debug, Clone, Copy, Default)]
enum VoiInput {
    /// The stored pixel values: there is no Modality LUT and no rescaling.
    #[default]
    Stored,
    /// The output of a Modality LUT, which is never negative (PS3.3 §C.11.1.1.1).
    ModalityLut,
    /// The stored pixel values, rescaled.
    Rescaled {
        /// Rescale Slope (0028,1053) and Rescale Intercept (0028,1052), if both are valid.
        by: Option<(f64, f64)>,
        /// Whether Rescale Type (0028,1054) is Hounsfield Units, "which are always signed".
        hounsfield: bool,
    },
    /// The outputs of several transformations, for one VOI LUT that serves them all.
    Several {
        /// Whether any of them may be negative.
        signed: bool,
    },
}

/// What selects the VR of a `US or SS` element in a data set or item: attributes it holds itself
/// or, where it does not, the nearest data set around it that does.
///
/// The default is that of a data set nothing encloses, before [`entering`](Self::entering) it.
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::parser) struct Selectors {
    /// The sequence whose item this is.
    sequence: Option<Tag>,
    /// Whether Pixel Representation (0028,0103) is 1: 2's complement.
    signed: bool,
    /// Bits Stored (0028,0101).
    bits_stored: Option<u16>,
    /// Whether there is Float or Double Float Pixel Data.
    float: bool,
    /// What a VOI LUT is applied to.
    voi_input: VoiInput,
    /// In a data set of functional groups, the Pixel Value Transformation all frames share: for a
    /// VOI LUT of a frame that has none of its own.
    shared: Option<VoiInput>,
    /// In a data set of functional groups, those of its frames, if any has one: for a VOI LUT that
    /// all frames share.
    frames: Option<VoiInput>,
}

impl Selectors {
    /// These for an item of the sequence `tag`, before [`entering`](Self::entering) it.
    pub(in crate::parser) fn within(mut self, tag: Tag) -> Self {
        self.sequence = Some(tag);
        self
    }

    /// These for the elements of `set`, wherever among them the selecting ones are.
    ///
    /// It looks at a fixed number of elements of `set`, and of each of its functional group items and
    /// Variable Modality LUTs; what those come to is kept, not looked for again in each item.
    pub(in crate::parser) fn entering(self, set: &Dataset<'_>) -> Self {
        let mut entered = self.holding(set);
        if let Some(signed) = entered.variable_modality_lut_is_signed(set) {
            entered.voi_input = VoiInput::Several { signed };
        }
        // The Shared Functional Groups Sequence has one item (PS3.3 Table C.7.6.16-1).
        entered.shared = items(set, tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE)
            .first()
            .and_then(pixel_value_transformation);
        let frames = items(set, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
        let by_frame = frames
            .iter()
            .any(|frame| pixel_value_transformation(frame).is_some());
        entered.frames = by_frame.then(|| {
            let around = entered.within(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE);
            VoiInput::Several {
                signed: frames
                    .iter()
                    .any(|frame| around.holding(frame).voi_input_is_signed()),
            }
        });
        entered
    }

    /// These with what `set` itself holds in place of what a data set around it does.
    fn holding(mut self, set: &Dataset<'_>) -> Self {
        if let Some(representation) = set.get(tags::PIXEL_REPRESENTATION) {
            self.signed = number(representation) == Some(1);
        }
        if let Some(bits_stored) = set.get(tags::BITS_STORED) {
            self.bits_stored = number(bits_stored);
        }
        self.float |= set.get(tags::FLOAT_PIXEL_DATA).is_some()
            || set.get(tags::DOUBLE_FLOAT_PIXEL_DATA).is_some();
        // PS3.3 §C.7.6.16.2.9: the Pixel Value Transformation is the Modality LUT of a frame. It is
        // in one of the two sequences, not both (§C.7.6.16.1.1); if it is in both, the frame's counts.
        let (grouped, elsewhere) = match self.sequence {
            Some(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE) => {
                (pixel_value_transformation(set), self.shared)
            }
            Some(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE) => {
                (pixel_value_transformation(set), self.frames)
            }
            _ => (None, None),
        };
        if let Some(input) = grouped.or_else(|| rescaling(set)).or(elsewhere) {
            self.voi_input = input;
        }
        self
    }

    /// Whether the Variable Modality LUT Sequence (0028,3001) of `set` gives a signed output for any
    /// of the images it is for (PS3.3 §C.11.35), if it has an item that tells. The images each item
    /// references are not matched with those a VOI LUT is for.
    fn variable_modality_lut_is_signed(self, set: &Dataset<'_>) -> Option<bool> {
        items(set, tags::VARIABLE_MODALITY_LUT_SEQUENCE)
            .iter()
            .filter_map(|item| {
                let mut own = self.holding(item);
                own.voi_input = rescaling(item)?;
                own.modality_output_is_signed()
            })
            .reduce(|any, signed| any || signed)
    }

    /// The VR, US or SS, of the element `tag`, one that [`is_us_or_ss`], in the data set or item
    /// last entered.
    pub(in crate::parser) fn vr(&self, tag: Tag) -> Vr {
        let signed = match tag {
            // PS3.3 §C.7.6.16.2.11.1.2: by Pixel Representation "in the case of integer pixel
            // data, or is SS in the case of floating point pixel data".
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED
            | tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED => self.float || self.signed,
            tags::LUT_DESCRIPTOR => match self.sequence {
                // PS3.3 §C.11.4.1, §C.11.6.1.1: "always US".
                Some(tags::PRESENTATION_LUT_SEQUENCE) => false,
                Some(tags::VOILUT_SEQUENCE) => self.voi_input_is_signed(),
                // PS3.3 §C.11.1.1.1 for a Modality LUT.
                _ => self.signed,
            },
            // PS3.3 §C.7.6.3.1.5 for the palettes, §C.7.5.1 for Pixel Padding Value, and others.
            _ => self.signed,
        };
        if signed { Vr::Ss } else { Vr::Us }
    }

    /// Whether the input of a VOI LUT is signed (PS3.3 §C.11.2.1.1): as the stored pixel values are
    /// where nothing precedes it, or where what precedes it does not tell.
    fn voi_input_is_signed(&self) -> bool {
        self.modality_output_is_signed().unwrap_or(self.signed)
    }

    /// Whether what precedes a VOI LUT gives signed values (PS3.3 §C.11.2.1.1): "if the possible
    /// output range after application of the Rescale Slope and Intercept may be signed". `None`
    /// where nothing precedes it, or where that range cannot be told.
    fn modality_output_is_signed(&self) -> Option<bool> {
        match self.voi_input {
            VoiInput::Stored => None,
            VoiInput::ModalityLut => Some(false),
            VoiInput::Several { signed } => Some(signed),
            VoiInput::Rescaled {
                hounsfield: true, ..
            } => Some(true),
            VoiInput::Rescaled { by, .. } => {
                let (slope, intercept) = by?;
                match self.stored_range() {
                    Some((min, max)) => Some(
                        goes_below_zero(slope, intercept, min)
                            || goes_below_zero(slope, intercept, max),
                    ),
                    // Whatever Bits Stored would be, 0 can be stored.
                    None => goes_below_zero(slope, intercept, 0.0).then_some(true),
                }
            }
        }
    }

    /// The lowest and highest stored pixel value there can be, "determined by Bits Stored and Pixel
    /// Representation" (PS3.3 §C.11.1.1.1).
    fn stored_range(&self) -> Option<(f64, f64)> {
        let bits = self.bits_stored.filter(|bits| (1..=64).contains(bits))?;
        let values = f64::from(bits).exp2();
        Some(if self.signed {
            (-values / 2.0, values / 2.0 - 1.0)
        } else {
            (0.0, values - 1.0)
        })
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

/// The Pixel Value Transformation Sequence (0028,9145) of a functional group item, "equivalent with
/// the Modality LUT transformation in non Multi-frame IODs" (PS3.3 §C.7.6.16.2.9). It has one item.
fn pixel_value_transformation(group: &Dataset<'_>) -> Option<VoiInput> {
    items(group, tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE)
        .first()
        .and_then(rescaling)
}

/// The Modality LUT or rescaling that `set` itself holds, if any: attributes without a value are
/// none.
fn rescaling(set: &Dataset<'_>) -> Option<VoiInput> {
    let present = |tag| set.get(tag).filter(|element| !is_empty(element));
    if present(tags::MODALITY_LUT_SEQUENCE).is_some() {
        return Some(VoiInput::ModalityLut);
    }
    let slope = present(tags::RESCALE_SLOPE);
    let intercept = present(tags::RESCALE_INTERCEPT);
    (slope.is_some() || intercept.is_some()).then(|| VoiInput::Rescaled {
        by: slope.and_then(decimal).zip(intercept.and_then(decimal)),
        hounsfield: set.get(tags::RESCALE_TYPE).and_then(text) == Some("HU"),
    })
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

/// Gives each `US or SS` element of `set` that was read from an Implicit VR frame the VR its
/// [`Selectors`] say. `implicit` says whether `set` itself was; the items of a UN always were, and
/// everything inside them (PS3.5 §6.2.2). An element of an explicit frame has the VR it was encoded
/// with, and keeps it.
///
/// It is for a whole data set, once it is read: an item ends before attributes of the data sets
/// around it that select the VRs in it. It goes through the elements once, as deep as the token
/// reader let them nest.
pub(in crate::parser) fn refine(set: &mut Dataset<'_>, implicit: bool) {
    refine_in(set, implicit, Selectors::default());
}

/// [`refine`] for `set`, a data set or item that `around` applies to.
fn refine_in(set: &mut Dataset<'_>, implicit: bool, around: Selectors) {
    let selectors = around.entering(set);
    for element in set.elements_mut() {
        if let Value::Sequence(items) = &mut element.value {
            let implicit = implicit || element.vr == Vr::Un;
            let selectors = selectors.within(element.tag);
            for item in items {
                refine_in(item, implicit, selectors);
            }
        } else if implicit && element.vr == Vr::Us && is_us_or_ss(element.tag) {
            element.vr = selectors.vr(element.tag);
        }
    }
}
