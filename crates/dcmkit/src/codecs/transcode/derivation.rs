//! What a data set says of a lossy compression of its image (PS3.3 §C.7.6.1.1.5, §C.12.4).

use std::iter;

use crate::codecs::ImageTranscodeError;
use crate::core::{Tag, Uid, Vr};
use crate::dictionary::cid::Code;
use crate::dictionary::{tags, uids};
use crate::iod::{Iod, iod_for_sop_class};
use crate::object::{DataElement, Dataset, Value, format_decimal_string, trim_padding};

use super::view::take;

/// "Lossy Compression", of CID 7203 "Image Derivation" (PS3.16).
const LOSSY_COMPRESSION: Code = Code::new("DCM", "113040", "Lossy Compression");
/// Of CID 7202 "Source Image Purpose of Reference" (PS3.16): an image never compressed with a loss.
const UNCOMPRESSED: Code = Code::new("DCM", "121320", "Uncompressed predecessor");
/// Of the same: one that was.
const LOSSY_COMPRESSED: Code = Code::new("DCM", "121330", "Lossy compressed predecessor");

/// The Value of Lossy Image Compression (0028,2110) that says the image was compressed with a loss.
const LOSSY: &[u8] = b"01";

/// The most characters of an ST (PS3.5 Table 6.2-1).
const ST_MAX_CHARS: usize = 1024;

/// The transfer syntaxes whose compression always loses something, and the Defined Term for their
/// method (PS3.3 §C.7.6.1.1.5.1).
const ALWAYS_LOSSY: [(&str, &str); 3] = [
    (uids::JPEG_BASELINE8_BIT, "ISO_10918_1"),
    (uids::JPEG_EXTENDED12_BIT, "ISO_10918_1"),
    // A JPEG file with no further loss (PS3.5 §8.2.15), so the loss is that of JPEG.
    (uids::JPEGXLJPEG_RECOMPRESSION, "ISO_10918_1"),
];

/// The method of the transfer syntax `uid`, if it always loses something.
pub(in crate::codecs) fn method_of(uid: &str) -> Option<&'static str> {
    ALWAYS_LOSSY
        .iter()
        .find_map(|(lossy, method)| (*lossy == uid).then_some(*method))
}

/// The SOP Class and Instance UIDs of the image before it is converted, as they are but for their
/// padding.
#[derive(Debug, Clone, Default)]
pub(super) struct Original {
    class: Option<Vec<u8>>,
    instance: Option<Vec<u8>>,
    ultrasound: bool,
}

impl Original {
    /// Those of `dataset`, or else of the File Meta Information, `meta`.
    pub(super) fn of(dataset: &Dataset<'_>, meta: Option<&Dataset<'_>>) -> Self {
        let uid = |tag, meta_tag| {
            bare(dataset, tag)
                .or_else(|| bare(meta?, meta_tag))
                .map(<[u8]>::to_vec)
        };
        Self {
            class: uid(tags::SOP_CLASS_UID, tags::MEDIA_STORAGE_SOP_CLASS_UID),
            instance: uid(tags::SOP_INSTANCE_UID, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
            ultrasound: is_ultrasound(dataset, meta),
        }
    }

    /// Whether the image is an ultrasound image of more than one sample per pixel: one whose Planar
    /// Configuration depends on the transfer syntax (PS3.3 Table C.8-23).
    pub(super) const fn is_ultrasound(&self) -> bool {
        self.ultrasound
    }

    /// Whether there is an instance that a new one would be another than.
    pub(super) const fn is_instance(&self) -> bool {
        self.instance.is_some()
    }
}

/// Whether `dataset` is an ultrasound image of more than one sample per pixel, as the validator's
/// rule `V0404` decides it (`validate::photometric`, which the layering keeps this module from
/// using): the IOD of its SOP Class has the US Image Module (PS3.3 §C.8.5.6), and Samples per Pixel
/// (0028,0002) of the top level is more than 1.
///
/// The SOP Class is that of SOP Class UID (0008,0016), without its padding. Only where that is absent
/// is it the Media Storage SOP Class UID (0002,0002) of `meta`, if there is one: an element that is
/// there but empty, not text or not a value, names none, and neither does a retired SOP Class that
/// has no IOD.
fn is_ultrasound(dataset: &Dataset<'_>, meta: Option<&Dataset<'_>>) -> bool {
    let samples = dataset
        .get(tags::SAMPLES_PER_PIXEL)
        .and_then(|element| element.as_u16s().ok())
        .and_then(|values| values.first().copied());
    if samples.is_none_or(|samples| samples <= 1) {
        return false;
    }
    let class = match dataset.get(tags::SOP_CLASS_UID) {
        Some(_) => uid_of(dataset, tags::SOP_CLASS_UID),
        None => meta.and_then(|meta| uid_of(meta, tags::MEDIA_STORAGE_SOP_CLASS_UID)),
    };
    class
        .and_then(iod_for_sop_class)
        .is_some_and(has_us_image_module)
}

/// The UID `tag` of `dataset` holds, its padding removed; `None` if it is empty, not text, or not a
/// value.
fn uid_of<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Option<&'d str> {
    let bytes = dataset.get(tag)?.value_bytes()?;
    let bytes = trim_padding(Vr::Ui, bytes).unwrap_or(bytes);
    std::str::from_utf8(bytes)
        .ok()
        .filter(|uid| !uid.is_empty())
}

/// The section of the US Image Module (PS3.3 §C.8.5.6).
const US_IMAGE: &str = "C.8.5.6";

fn has_us_image_module(iod: &'static Iod) -> bool {
    iod.modules
        .iter()
        .any(|used| used.module.section == US_IMAGE)
}

/// The value of `tag` without its padding, `None` if there is none.
fn bare<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Option<&'d [u8]> {
    let value = dataset.get(tag)?.value_bytes()?;
    Some(trimmed(value)).filter(|value| !value.is_empty())
}

fn trimmed(value: &[u8]) -> &[u8] {
    let end = value
        .iter()
        .rposition(|byte| !matches!(byte, b' ' | 0))
        .map_or(0, |last| last + 1);
    value.get(..end).unwrap_or_default()
}

/// Whether `dataset` says that its image was compressed with a loss.
pub(in crate::codecs) fn is_marked(dataset: &Dataset<'_>) -> bool {
    bare(dataset, tags::LOSSY_IMAGE_COMPRESSION).is_some_and(|value| {
        value
            .iter()
            .skip_while(|byte| **byte == b' ')
            .eq(LOSSY.iter())
    })
}

fn mark(dataset: &mut Dataset<'_>) {
    if !is_marked(dataset) {
        dataset.insert(DataElement::bytes(
            tags::LOSSY_IMAGE_COMPRESSION,
            Vr::Cs,
            LOSSY,
        ));
    }
}

/// Makes a data set whose image was compressed by `method` say so, which it did not, with the
/// measured `ratio`. A method or a ratio it has stays, and only one that is missing for the one
/// compression is added.
pub(in crate::codecs) fn state_loss(dataset: &mut Dataset<'_>, method: &str, ratio: f64) {
    mark(dataset);
    let methods = values(dataset, tags::LOSSY_IMAGE_COMPRESSION_METHOD).len();
    let ratios = values(dataset, tags::LOSSY_IMAGE_COMPRESSION_RATIO).len();
    if methods == 0 && ratios <= 1 {
        let tag = tags::LOSSY_IMAGE_COMPRESSION_METHOD;
        dataset.insert(DataElement::bytes(tag, Vr::Cs, method.as_bytes().to_vec()));
    }
    if ratios == 0 && methods <= 1 {
        let tag = tags::LOSSY_IMAGE_COMPRESSION_RATIO;
        dataset.insert(DataElement::bytes(tag, Vr::Ds, decimal(ratio).into_bytes()));
    }
}

/// A lossy compression to describe.
#[derive(Debug)]
pub(super) struct Loss<'l> {
    /// Its method, a value for Lossy Image Compression Method (0028,2114).
    pub(super) method: &'l str,
    /// How many times larger the native image was.
    pub(super) ratio: f64,
    /// The image that was compressed.
    pub(super) original: &'l Original,
    /// Whether that one had been compressed with a loss before.
    pub(super) again: bool,
    /// The SOP Instance UID of the result, if it is another than that of the original.
    pub(super) instance: Option<&'l Uid>,
}

impl Loss<'_> {
    /// Makes `dataset` describe the result of this compression. Gives the attributes that could not
    /// take it.
    pub(super) fn describe(
        &self,
        dataset: &mut Dataset<'_>,
    ) -> Result<Vec<Tag>, ImageTranscodeError> {
        check_method(self.method)?;
        let ratio = decimal(self.ratio);

        mark(dataset);
        self.append_values(dataset, &ratio);
        derived(dataset);
        if let Some(uid) = self.instance {
            dataset.insert(DataElement::bytes(
                tags::SOP_INSTANCE_UID,
                Vr::Ui,
                uid.as_bytes().to_vec(),
            ));
        }

        let text = format!("Lossy compression {}, ratio {ratio}", self.method);
        let mut left = Vec::new();
        if !append_text(dataset, tags::DERIVATION_DESCRIPTION, &text) {
            left.push(tags::DERIVATION_DESCRIPTION);
        }
        let derivation = coded(&LOSSY_COMPRESSION);
        if !append_item(dataset, tags::DERIVATION_CODE_SEQUENCE, derivation) {
            left.push(tags::DERIVATION_CODE_SEQUENCE);
        }
        if let Some(source) = self.source_image()
            && !append_item(dataset, tags::SOURCE_IMAGE_SEQUENCE, source)
        {
            left.push(tags::SOURCE_IMAGE_SEQUENCE);
        }
        Ok(left)
    }

    /// Appends the ratio and the method, each to the values there are. The first value of one belongs
    /// to the first of the other, and so on, so they are filled up to the same number first.
    fn append_values(&self, dataset: &mut Dataset<'_>, ratio: &str) {
        let attributes = [
            (tags::LOSSY_IMAGE_COMPRESSION_RATIO, Vr::Ds, ratio),
            (tags::LOSSY_IMAGE_COMPRESSION_METHOD, Vr::Cs, self.method),
        ];
        let before = attributes.map(|(tag, _, _)| {
            let values = values(dataset, tag);
            values.into_iter().map(<[u8]>::to_vec).collect::<Vec<_>>()
        });
        let most = before.iter().map(Vec::len).max().unwrap_or(0);
        for ((tag, vr, new), mut values) in attributes.into_iter().zip(before) {
            values.resize(most, Vec::new());
            values.push(new.as_bytes().to_vec());
            dataset.insert(DataElement::bytes(tag, vr, values.join(&b'\\')));
        }
    }

    /// The item of Source Image Sequence (0008,2112) that names the original, if it has a name.
    fn source_image(&self) -> Option<Dataset<'static>> {
        let class = self.original.class.clone()?;
        let instance = self.original.instance.clone()?;
        let purpose = if self.again {
            &LOSSY_COMPRESSED
        } else {
            &UNCOMPRESSED
        };
        let mut item = Dataset::new();
        for (tag, uid) in [
            (tags::REFERENCED_SOP_CLASS_UID, class),
            (tags::REFERENCED_SOP_INSTANCE_UID, instance),
        ] {
            item.insert(DataElement::bytes(tag, Vr::Ui, uid));
        }
        item.insert(DataElement::sequence(
            tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE,
            vec![coded(purpose)],
        ));
        Some(item)
    }
}

/// The values of `tag`, as they are, none if it is empty.
fn values<'d>(dataset: &'d Dataset<'_>, tag: Tag) -> Vec<&'d [u8]> {
    bare(dataset, tag).map_or_else(Vec::new, |value| {
        value.split(|byte| *byte == b'\\').collect()
    })
}

/// `ratio` with 4 digits, which fit the 16 characters of a DS.
fn decimal(ratio: f64) -> String {
    let rounded = format!("{ratio:.3e}").parse().unwrap_or(ratio);
    // A ratio of two lengths, neither of them 0, is finite.
    format_decimal_string(rounded).unwrap_or_default()
}

/// Whether a value of VR CS can be `method` (PS3.5 Table 6.2-1).
pub(super) fn check_method(method: &str) -> Result<(), ImageTranscodeError> {
    let allowed = |byte: u8| {
        byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b' ' | b'_')
    };
    if method.trim().is_empty() || method.len() > 16 || !method.bytes().all(allowed) {
        return Err(ImageTranscodeError::LossyMethod {
            method: method.to_owned(),
        });
    }
    Ok(())
}

/// Makes Value 1 of Image Type (0008,0008) `DERIVED` (PS3.3 §C.7.6.1.1.2), and leaves the others. One
/// that is missing gets the two it has to have; that the image is not one acquired of the patient is
/// what is certain of it.
fn derived(dataset: &mut Dataset<'_>) {
    const DERIVED: &[u8] = b"DERIVED";
    let mut values = values(dataset, tags::IMAGE_TYPE);
    match values.first_mut() {
        Some(first) if trimmed(first) == DERIVED => return,
        Some(first) => *first = DERIVED,
        None => values = vec![DERIVED, b"SECONDARY"],
    }
    let value = values.join(&b'\\');
    dataset.insert(DataElement::bytes(tags::IMAGE_TYPE, Vr::Cs, value));
}

/// Appends `text`, which is ASCII, to the ST `tag`. `false`, with nothing changed, if it would be too
/// long, or if what is there cannot be read or would read otherwise with more after it.
fn append_text(dataset: &mut Dataset<'_>, tag: Tag, text: &str) -> bool {
    let charset = dataset.character_set();
    let element = |bytes: Vec<u8>| DataElement::bytes(tag, Vr::St, bytes);
    let joined = match dataset.get(tag) {
        None => element(text.as_bytes().to_vec()),
        Some(before) => {
            let Some(bytes) = before.value_bytes().map(trimmed) else {
                return false;
            };
            if bytes.is_empty() {
                element(text.as_bytes().to_vec())
            } else {
                let joined = [bytes, b"; ", text.as_bytes()].concat();
                let (before, joined) = (element(bytes.to_vec()), element(joined));
                let expected = before
                    .text_in(charset)
                    .map(|before| format!("{before}; {text}"));
                let fits = matches!(
                    (&expected, joined.text_in(charset)),
                    (Ok(expected), Ok(joined))
                        if *expected == joined && joined.chars().count() <= ST_MAX_CHARS
                );
                if !fits {
                    return false;
                }
                joined
            }
        }
    };
    dataset.insert(joined);
    true
}

/// Appends `item` to the sequence `tag`, after the items it has. `false`, with nothing changed, if its
/// value is something else than items.
fn append_item<'v>(dataset: &mut Dataset<'v>, tag: Tag, item: Dataset<'v>) -> bool {
    let is_sequence = dataset.get(tag).is_none_or(|element| {
        element.items().is_some() || element.value_bytes().is_some_and(<[u8]>::is_empty)
    });
    if !is_sequence {
        return false;
    }
    let before = take(dataset, tag);
    let form = before.as_ref().and_then(DataElement::sequence_length);
    let element = match before {
        Some(DataElement {
            vr,
            value: Value::Sequence(items),
            ..
        }) => {
            let items = items.into_iter().chain(iter::once(item)).collect();
            DataElement::new(tag, vr, Value::Sequence(items)).with_sequence_length(form)
        }
        _ => DataElement::sequence(tag, vec![item]),
    };
    dataset.insert(element);
    true
}

/// An item that is `code` (PS3.3 Table 8.8-1). Its text is ASCII, which is the same in every character
/// set.
fn coded(code: &Code) -> Dataset<'static> {
    let mut item = Dataset::new();
    for (tag, vr, value) in [
        (tags::CODE_VALUE, Vr::Sh, code.value),
        (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, code.scheme),
        (tags::CODE_MEANING, Vr::Lo, code.meaning),
    ] {
        item.insert(DataElement::bytes(tag, vr, value.as_bytes()));
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(samples: u16, class: Option<&str>) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        dataset
            .set_u16s(tags::SAMPLES_PER_PIXEL, &[samples])
            .unwrap();
        if let Some(class) = class {
            dataset.set_str(tags::SOP_CLASS_UID, class).unwrap();
        }
        dataset
    }

    fn meta(class: &str) -> Dataset<'static> {
        let mut meta = Dataset::new();
        meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, class)
            .unwrap();
        meta
    }

    /// The rule the validator's `V0404` applies (`validate::photometric`): the IOD of the SOP Class
    /// has the US Image Module, and Samples per Pixel is more than 1; the SOP Class UID is that of
    /// the data set, and only where there is none, the Media Storage SOP Class UID of the File Meta
    /// Information.
    // Covers: REQ-CODEC-0011
    #[test]
    fn an_ultrasound_image_is_decided_as_the_validator_does() {
        let us = uids::ULTRASOUND_IMAGE_STORAGE;
        let sc = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
        let multi = uids::ULTRASOUND_MULTI_FRAME_IMAGE_STORAGE;
        assert!(is_ultrasound(&image(3, Some(us)), None));
        assert!(is_ultrasound(&image(3, Some(multi)), None));
        assert!(is_ultrasound(&image(3, Some(us)), Some(&meta(sc))));
        assert!(is_ultrasound(&image(3, None), Some(&meta(us))));
        assert!(!is_ultrasound(&image(1, Some(us)), None), "one sample");
        assert!(!is_ultrasound(&image(3, Some(sc)), None));
        assert!(
            !is_ultrasound(&image(3, Some(sc)), Some(&meta(us))),
            "the data set's wins"
        );
        assert!(!is_ultrasound(&image(3, None), None), "no SOP Class");
        assert!(!is_ultrasound(&image(3, None), Some(&meta(sc))));
        // The retired SOP Classes have no IOD in the edition, and the validator finds none for them.
        let retired = uids::ULTRASOUND_IMAGE_STORAGE_RETIRED;
        assert!(!is_ultrasound(&image(3, Some(retired)), None));
        assert!(!is_ultrasound(&image(3, Some(retired)), Some(&meta(us))));
        // An empty value is a SOP Class of the data set that names none: no fallback.
        assert!(!is_ultrasound(&image(3, Some("")), Some(&meta(us))));
        // Padding does not matter.
        let mut padded = image(3, None);
        let value = format!("{us}\0").into_bytes();
        padded.insert(DataElement::bytes(tags::SOP_CLASS_UID, Vr::Ui, value));
        assert!(is_ultrasound(&padded, None));
        // Without Samples per Pixel, nothing is known of more than one.
        let mut none = image(3, Some(us));
        none.remove(tags::SAMPLES_PER_PIXEL);
        assert!(!is_ultrasound(&none, None));
    }
}
