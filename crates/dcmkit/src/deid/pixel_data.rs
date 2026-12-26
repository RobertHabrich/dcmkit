//! What a data set says of its pixel data (REQ-DEID-0004, ADR 0012), which this library does not
//! examine.

use crate::core::Tag;
use crate::dictionary::tags;
use crate::object::{Dataset, Value};

/// The elements that hold pixel data (PS3.3 §C.7.6.3, §C.7.6.24, §C.7.6.25).
const PIXEL_DATA: [Tag; 3] = [
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::PIXEL_DATA,
];

/// Whether a data set holds pixel data, and what it declares of the content that can identify the
/// patient there: text burned into the image, and features a person can be recognized by, such as
/// a face.
///
/// The library does not look at pixel data, so [`Deidentifier`](crate::deid::Deidentifier) leaves
/// both in, and neither warns nor fails. This tells which images to look at: those with pixel data
/// that do not declare both `NO`. It repeats what the data set claims, and checks none of it.
///
/// Each of the two declarations has three answers, and **`None` is not "no"**: the attributes are
/// Type 3 in most images, and where one is absent the image "may or may not" have such content
/// (PS3.3 §C.7.6.1). Most files declare nothing.
///
/// De-identification changes neither attribute, so an original and its copy declare the same.
/// [`present`](Self::present) can differ: a preview image in an Icon Image Sequence (0088,0200) is
/// removed.
///
/// # Examples
/// ```
/// use dcmkit::core::Vr;
/// use dcmkit::deid::PixelDataDeclaration;
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{DataElement, Dataset};
///
/// let mut dataset = Dataset::new();
/// dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 8]));
/// dataset.set_str(tags::BURNED_IN_ANNOTATION, "NO")?;
///
/// let declared = PixelDataDeclaration::of(&dataset);
/// assert!(declared.present);
/// assert_eq!(declared.burned_in_annotation, Some(false));
/// assert_eq!(declared.recognizable_visual_features, None, "it does not say");
/// # Ok::<(), dcmkit::object::SetError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PixelDataDeclaration {
    /// Whether the data set holds pixel data: an element Pixel Data (7FE0,0010), Float Pixel Data
    /// (7FE0,0008) or Double Float Pixel Data (7FE0,0009), at the top level or in an item at any
    /// depth, whatever its value: native or encapsulated, loaded or left unread, or empty.
    ///
    /// Also `true` for a data set read in part ([`Dataset::unread_from`]), it or an item in it,
    /// whether pixel data was found or not: what was not read may be some.
    ///
    /// **`false` does not say that there is no image data.** Only those three elements count, not:
    /// - a private element, such as Frame Pixel Data (2001,xx7D) of `Philips Imaging DD 001` or
    ///   Acoustic Image and Footer Data (7FD1,xx01) of `SIEMENS Ultrasound SC2000`, which the
    ///   Retain Safe Private Option keeps;
    /// - the retired Variable Pixel Data (7Fxx,0010), which de-identification keeps under every
    ///   profile, except inside a sequence that gets dummies (`D`);
    /// - whatever is in a value that was not read as items, such as a sequence encoded as UN and
    ///   kept as bytes.
    pub present: bool,
    /// What Burned In Annotation (0028,0301) at the top level says of text in the image that
    /// identifies the patient: `Some(true)` for `YES`, `Some(false)` for `NO`, and `None` for
    /// anything else: the attribute is absent, empty, left unread or not readable as text, or has
    /// several values or another one.
    pub burned_in_annotation: Option<bool>,
    /// What Recognizable Visual Features (0028,0302) at the top level says of features in the
    /// image, or in one reconstructed from the images, by which the patient can be recognized: as
    /// [`burned_in_annotation`](Self::burned_in_annotation).
    pub recognizable_visual_features: Option<bool>,
}

impl PixelDataDeclaration {
    /// What `dataset`, the data set of an instance rather than an item of one, says of its pixel
    /// data. No value left unread is loaded.
    #[must_use]
    pub fn of(dataset: &Dataset<'_>) -> Self {
        Self {
            present: may_hold_pixel_data(dataset),
            burned_in_annotation: yes_or_no(dataset, tags::BURNED_IN_ANNOTATION),
            recognizable_visual_features: yes_or_no(dataset, tags::RECOGNIZABLE_VISUAL_FEATURES),
        }
    }
}

/// Whether `dataset` holds pixel data at any depth, or was read in part and so may:
/// [`PixelDataDeclaration::present`].
pub(in crate::deid) fn may_hold_pixel_data(dataset: &Dataset<'_>) -> bool {
    dataset.unread_from().is_some()
        || dataset.iter().any(|element| {
            PIXEL_DATA.contains(&element.tag)
                || matches!(&element.value, Value::Sequence(items)
                    if items.iter().any(may_hold_pixel_data))
        })
}

/// The one value `YES` or `NO` of the element `tag`; `None` for anything else.
fn yes_or_no(dataset: &Dataset<'_>, tag: Tag) -> Option<bool> {
    let values = dataset.get(tag)?.strings().ok()?;
    let [value] = values.as_slice() else {
        return None;
    };
    // The spaces before a CS value are as insignificant as those after it (PS3.5 Table 6.2-1).
    match value.trim_matches(' ') {
        "YES" => Some(true),
        "NO" => Some(false),
        _ => None,
    }
}
