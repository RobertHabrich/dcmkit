//! The Photometric Interpretation (0028,0004) the transfer syntax allows (REQ-VAL-0009; PS3.5 §8.2),
//! and the one the US Image Module does (PS3.3 §C.8.5.6.1.2).
//!
//! [`Rule::PhotometricNotForTransferSyntax`], with or without an IOD, in the data set and in its
//! sequence items, as an icon is one:
//! - of encapsulated Pixel Data, a value none of those that §8.2 gives for the transfer syntax. For
//!   JPEG, RLE, JPEG-LS, JPEG 2000, High-Throughput JPEG 2000 and JPEG XL it has a table each, which
//!   the dictionary holds as generated from the standard; for video it says so in sentences,
//!   [`VIDEO`]. Under any other transfer syntax nothing is checked: Deflated Image Frame Compression
//!   has "no restrictions" (§8.2.16), and of the retired JPEG processes, JPEG 2000 Part 2 and
//!   Encapsulated Uncompressed Explicit VR Little Endian §8.2 gives no values;
//! - of native Pixel Data, one of [`NOT_NATIVE`] (§8.2).
//!
//! The tables speak of "Standard Photometric Interpretations", the Defined Terms of PS3.3
//! §C.7.6.3.1.2, the retired ones among them. Any other value, a private one or a misspelled one, is
//! not judged here: [`Rule::NotDefinedTerm`] is about it.
//!
//! Which of the two a data set's Pixel Data is, its transfer syntax says (PS3.5 §A.4: "It shall be
//! Encapsulated Format if present in the top-level Data Set"), so that a header read without its
//! Pixel Data is judged too. Where the transfer syntax is not known, the form of the Pixel Data says,
//! and only native Pixel Data is judged: what fragments may be depends on the transfer syntax. An
//! item's Pixel Data may be either under an encapsulated transfer syntax (§A.4), so there its own form
//! says, whether the transfer syntax is known or not.
//!
//! [`Rule::PhotometricNotForUltrasound`], at the top level of a data set whose IOD has the US Image
//! Module, where Samples per Pixel (0028,0002) is above 1 and the transfer syntax is known. §C.8.5.6.1.2 says what the value "shall
//! be" by the kind of transfer syntax. Of `YBR_FULL` the standard contradicts itself: the sentence
//! has it for RLE alone, but Table C.8-23 (§C.8.5.6.1.16) gives its Planar Configuration "if
//! uncompressed", "if lossless JPEG, lossless JPEG-LS or reversible JPEG 2000" and "if RLE". What
//! either passage allows is not reported ([`ultrasound`]).

use crate::core::{Tag, Vr};
use crate::dictionary::{pixel_data_constraints, tags, uids};
use crate::encoding::TransferSyntax;
use crate::iod::{Iod, Module, module_by_section};
use crate::object::{Dataset, PathStep, TagPath, Value};

use crate::validate::collect::Collector;
use crate::validate::finding::{Finding, Rule};
use crate::validate::unread;

/// How deep in sequence items the walk goes, as the VR and VM checks do
/// ([`vr_vm`](crate::validate::vr_vm)): items nested deeper are not checked.
const MAX_DEPTH: usize = 256;

/// The values native Pixel Data shall not have, "because they are not encodable in an uncompressed
/// form" (PS3.5 §8.2).
const NOT_NATIVE: [&str; 3] = ["YBR_RCT", "YBR_ICT", "YBR_PARTIAL_420"];

/// The section of the US Image Module.
const US_IMAGE: &str = "C.8.5.6";

/// The transfer syntaxes of a video codec, the section of PS3.5 that says what Photometric
/// Interpretation it has, and the values. §8.2.6 refers to Table 8.2.5-1, and §8.2.9 to the
/// properties of §8.2.8.
const VIDEO: [(&[&str], &str, &[&str]); 7] = [
    (
        &[uids::MPEG2MPML, uids::MPEG2MPMLF],
        "8.2.5",
        &["YBR_PARTIAL_420", "MONOCHROME2"],
    ),
    (
        &[uids::MPEG2MPHL, uids::MPEG2MPHLF],
        "8.2.6",
        &["YBR_PARTIAL_420", "MONOCHROME2"],
    ),
    (
        &[
            uids::MPEG4HP41,
            uids::MPEG4HP41F,
            uids::MPEG4HP41BD,
            uids::MPEG4HP41BDF,
        ],
        "8.2.7",
        &["YBR_PARTIAL_420"],
    ),
    (
        &[
            uids::MPEG4HP422D,
            uids::MPEG4HP422DF,
            uids::MPEG4HP423D,
            uids::MPEG4HP423DF,
        ],
        "8.2.8",
        &["YBR_PARTIAL_420"],
    ),
    (
        &[uids::MPEG4HP42STEREO, uids::MPEG4HP42STEREOF],
        "8.2.9",
        &["YBR_PARTIAL_420"],
    ),
    (&[uids::HEVCMP51], "8.2.10", &["YBR_PARTIAL_420"]),
    (&[uids::HEVCM10P51], "8.2.11", &["YBR_PARTIAL_420"]),
];

/// Collects the findings about the Photometric Interpretation of `dataset`, whose IOD is `iod` if it
/// has one, and of its items, until `found` is full.
pub(in crate::validate) fn check(
    dataset: &Dataset<'_>,
    iod: Option<&'static Iod>,
    found: &mut Collector<'_>,
) {
    let syntax = found.transfer_syntax();
    if let Some(form) = top_level_form(dataset, syntax, found)
        && let Some(value) = standard_value(dataset)
    {
        if let Some(message) = breach(value, form, syntax) {
            found.push(Finding::new(
                Rule::PhotometricNotForTransferSyntax,
                TagPath::element(tags::PHOTOMETRIC_INTERPRETATION),
                message,
            ));
        }
        if let Some(syntax) = syntax
            && let Some(module) = iod.and_then(us_image_module)
            && let Some(message) = ultrasound_breach(dataset, value, syntax)
        {
            found.push(
                Finding::new(
                    Rule::PhotometricNotForUltrasound,
                    TagPath::element(tags::PHOTOMETRIC_INTERPRETATION),
                    message,
                )
                .in_module(module),
            );
        }
    }
    items(dataset, &mut Vec::new(), found);
}

/// The format of the Pixel Data (7FE0,0010) of the data set whose top level `dataset` is, if it has
/// any. Its transfer syntax `syntax` says, of Pixel Data that its reading stopped before too; where
/// that is not known, the Pixel Data it holds does.
fn top_level_form(
    dataset: &Dataset<'_>,
    syntax: Option<TransferSyntax>,
    found: &Collector<'_>,
) -> Option<Form> {
    let Some(syntax) = syntax else {
        return form_of_pixel_data(dataset);
    };
    let has_pixel_data = dataset.get(tags::PIXEL_DATA).is_some()
        || unread::reaches(found.unread_from(dataset), tags::PIXEL_DATA);
    has_pixel_data.then(|| {
        if syntax.is_encapsulated() {
            Form::Fragments
        } else {
            Form::Bytes
        }
    })
}

/// The format of the Pixel Data (7FE0,0010) that `dataset`, a data set or an item, holds, by its own
/// form.
fn form_of_pixel_data(dataset: &Dataset<'_>) -> Option<Form> {
    match &dataset.get(tags::PIXEL_DATA)?.value {
        Value::Encapsulated(_) | Value::DeferredEncapsulated(_) => Some(Form::Fragments),
        Value::Bytes(_) | Value::Deferred(_) => Some(Form::Bytes),
        Value::Sequence(_) => None,
    }
}

/// Checks the items of the sequences of `dataset`, the data set or the item `path` leads to.
fn items(dataset: &Dataset<'_>, path: &mut Vec<PathStep>, found: &mut Collector<'_>) {
    if path.len() >= MAX_DEPTH {
        return;
    }
    for element in dataset {
        for (index, item) in element.items().unwrap_or_default().iter().enumerate() {
            if found.is_truncated() {
                return;
            }
            path.push(PathStep::item(element.tag, index));
            check_item(item, path, found);
            items(item, path, found);
            path.pop();
        }
    }
}

/// Checks `item`, which `path` leads to, by the form of its own Pixel Data.
fn check_item(item: &Dataset<'_>, path: &[PathStep], found: &mut Collector<'_>) {
    let Some(form) = form_of_pixel_data(item) else {
        return;
    };
    let Some(value) = standard_value(item) else {
        return;
    };
    let Some(message) = breach(value, form, found.transfer_syntax()) else {
        return;
    };
    let path: TagPath = path
        .iter()
        .copied()
        .chain([PathStep::element(tags::PHOTOMETRIC_INTERPRETATION)])
        .collect();
    found.push(Finding::new(
        Rule::PhotometricNotForTransferSyntax,
        path,
        message,
    ));
}

/// The two formats of Pixel Data (PS3.5 §8.2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    /// Native: the samples as they are.
    Bytes,
    /// Encapsulated: fragments of what the transfer syntax encodes.
    Fragments,
}

/// What is wrong with the standard Photometric Interpretation `value` of Pixel Data of the format
/// `form` in a data set of the transfer syntax `syntax`, if anything is.
fn breach(value: &str, form: Form, syntax: Option<TransferSyntax>) -> Option<String> {
    if form == Form::Bytes {
        return NOT_NATIVE.contains(&value).then(|| {
            format!(
                "Photometric Interpretation (0028,0004) \"{value}\" is not allowed for native Pixel \
                 Data{}: PS3.5 §8.2 allows any value but {}",
                syntax
                    .filter(|syntax| !syntax.is_encapsulated())
                    .map_or_else(String::new, |syntax| format!(" ({})", name(syntax))),
                NOT_NATIVE.join(", ")
            )
        });
    }
    let syntax = syntax?;
    let (allowed, clause) = encapsulated(syntax)?;
    (!allowed.contains(&value)).then(|| {
        format!(
            "Photometric Interpretation (0028,0004) \"{value}\" is not allowed under {}: {clause} \
             allows {}",
            name(syntax),
            allowed.join(", ")
        )
    })
}

/// The standard Photometric Interpretations PS3.5 §8.2 allows under the encapsulated transfer syntax
/// `syntax`, and where it says so; `None` where it does not say.
fn encapsulated(syntax: TransferSyntax) -> Option<(&'static [&'static str], String)> {
    let uid = syntax.uid();
    if let Some(constraints) = pixel_data_constraints(uid) {
        return Some((
            constraints.photometric_interpretations,
            format!("PS3.5 Table {}", constraints.table),
        ));
    }
    VIDEO
        .iter()
        .find(|(syntaxes, ..)| syntaxes.contains(&uid))
        .map(|(_, section, values)| (*values, format!("PS3.5 §{section}")))
}

/// What is wrong with the standard Photometric Interpretation `value` of `dataset`, an ultrasound
/// image, under `syntax`, if anything is.
fn ultrasound_breach(dataset: &Dataset<'_>, value: &str, syntax: TransferSyntax) -> Option<String> {
    let samples = dataset
        .get(tags::SAMPLES_PER_PIXEL)
        .and_then(|element| element.as_u16s().ok())
        .and_then(|values| values.first().copied())
        .filter(|&samples| samples > 1)?;
    let (allowed, clause) = ultrasound(syntax)?;
    (!allowed.contains(&value)).then(|| {
        format!(
            "Photometric Interpretation (0028,0004) \"{value}\" is not allowed in an ultrasound image \
             of {samples} Samples per Pixel (0028,0002) under {}: {clause} allows {}",
            name(syntax),
            allowed.join(", ")
        )
    })
}

/// The Photometric Interpretations an ultrasound image of more than one sample per pixel may have
/// under `syntax`, by PS3.3 §C.8.5.6.1.2 or, for `YBR_FULL`, Table C.8-23, and where the standard
/// says so.
///
/// `None` where neither speaks of the transfer syntax: near-lossless JPEG-LS and JPEG XL (neither
/// lossless without a color transformation nor any of those named), the retired JPEG processes, and
/// JPEG 2000 Part 2. High-Throughput JPEG 2000 counts as JPEG 2000, a part of whose standard it is. A JPEG 2000
/// transfer syntax that is not lossless only may be reversible or not, so either's value is allowed.
fn ultrasound(syntax: TransferSyntax) -> Option<(&'static [&'static str], &'static str)> {
    const SENTENCE: &str = "PS3.3 §C.8.5.6.1.2";
    const BOTH: &str = "PS3.3 §C.8.5.6.1.2 with Table C.8-23";
    if !syntax.is_encapsulated() {
        return Some((&["RGB", "YBR_FULL"], BOTH));
    }
    match syntax.uid() {
        uids::JPEG_LOSSLESS
        | uids::JPEG_LOSSLESS_SV1
        | uids::JPEGLS_LOSSLESS
        | uids::DEFLATED_IMAGE_FRAME_COMPRESSION
        | uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN => {
            Some((&["RGB", "YBR_FULL"], BOTH))
        }
        uids::RLE_LOSSLESS => Some((&["YBR_FULL", "RGB"], SENTENCE)),
        uids::JPEG_BASELINE8_BIT | uids::JPEG_EXTENDED12_BIT => Some((&["YBR_FULL_422"], SENTENCE)),
        uids::JPEG2000_LOSSLESS | uids::HTJ2K_LOSSLESS | uids::HTJ2K_LOSSLESS_RPCL => {
            Some((&["YBR_RCT", "YBR_FULL"], BOTH))
        }
        uids::JPEG2000 | uids::HTJ2K => Some((&["YBR_RCT", "YBR_ICT", "YBR_FULL"], BOTH)),
        uid if VIDEO.iter().any(|(syntaxes, ..)| syntaxes.contains(&uid)) => {
            Some((&["YBR_PARTIAL_420"], SENTENCE))
        }
        _ => None,
    }
}

/// The US Image Module of `iod`, if it has it.
fn us_image_module(iod: &'static Iod) -> Option<&'static Module> {
    iod.modules
        .iter()
        .map(|used| used.module)
        .find(|module| module.section == US_IMAGE)
}

/// The Photometric Interpretation of `dataset` where it is a Defined Term of the standard: read as
/// the value lists are ([`enumerated`](crate::validate::enumerated)), without its padding. `None` for
/// an absent or empty value, one left unread, one of another VR, and any other value.
fn standard_value<'d>(dataset: &'d Dataset<'_>) -> Option<&'d str> {
    let element = dataset.get(tags::PHOTOMETRIC_INTERPRETATION)?;
    if element.vr != Vr::Cs {
        return None;
    }
    let value = std::str::from_utf8(element.value_bytes()?).ok()?;
    let value = value.trim_end_matches(['\0', ' ']).trim_start_matches(' ');
    is_defined_term(value).then_some(value)
}

/// Whether `value` is a Defined Term of Photometric Interpretation (PS3.3 §C.7.6.3.1.2), retired or
/// not, as the Image Pixel Module lists them.
fn is_defined_term(value: &str) -> bool {
    defined_terms(tags::PHOTOMETRIC_INTERPRETATION).any(|term| term == value)
}

/// The terms the Image Pixel Module (PS3.3 §C.7.6.3) lists for the attribute `tag`.
fn defined_terms(tag: Tag) -> impl Iterator<Item = &'static str> {
    module_by_section("C.7.6.3")
        .and_then(|module| module.attribute(tag))
        .into_iter()
        .flat_map(|attribute| attribute.values)
        .flat_map(|list| list.terms.iter().copied())
}

/// The name of `syntax` for a message: PS3.6 Table A-1's, up to the colon after which some say what
/// the transfer syntax is the default for.
fn name(syntax: TransferSyntax) -> String {
    let uid = syntax.uid();
    match crate::dictionary::uid(uid) {
        Some(entry) => match entry.name.split_once(':') {
            Some((name, _)) => name.to_owned(),
            None => entry.name.to_owned(),
        },
        None => format!("the private transfer syntax {uid}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{NOT_NATIVE, VIDEO, defined_terms, encapsulated, is_defined_term, ultrasound};
    use crate::dictionary::{tags, transfer_syntaxes, uids};
    use crate::encoding::{ENCAPSULATED, TransferSyntax};

    #[test]
    fn the_standard_terms_are_those_of_ps3_3() {
        // Covers: REQ-VAL-0009
        let terms: Vec<&str> = defined_terms(tags::PHOTOMETRIC_INTERPRETATION).collect();
        assert_eq!(terms.len(), 14, "{terms:?}");
        for retired in ["HSV", "ARGB", "CMYK", "YBR_PARTIAL_422"] {
            assert!(terms.contains(&retired), "{retired}");
        }
        assert!(NOT_NATIVE.iter().all(|value| terms.contains(value)));
    }

    #[test]
    fn every_value_allowed_is_a_standard_term() {
        // Covers: REQ-VAL-0009
        for uid in ENCAPSULATED {
            let syntax = TransferSyntax::from_uid(uid).expect("known");
            let of_codec = encapsulated(syntax);
            let of_ultrasound = ultrasound(syntax);
            let values = of_codec
                .iter()
                .flat_map(|(values, _)| values.iter())
                .chain(of_ultrasound.iter().flat_map(|(values, _)| values.iter()));
            for value in values {
                assert!(is_defined_term(value), "{uid}: {value}");
            }
            // What ultrasound allows, the transfer syntax does, but for JPEG Extended: §8.2.1 has
            // no color there.
            if let (Some((codec, _)), Some((us, _))) = (of_codec, of_ultrasound)
                && *uid != uids::JPEG_EXTENDED12_BIT
            {
                assert!(us.iter().all(|value| codec.contains(value)), "{uid}");
            }
        }
    }

    #[test]
    fn every_video_transfer_syntax_of_the_registry_is_covered() {
        // Covers: REQ-VAL-0009
        let mut listed: Vec<&str> = VIDEO.iter().flat_map(|(uids, ..)| *uids).copied().collect();
        let mut registered: Vec<&str> = transfer_syntaxes()
            .filter(|entry| {
                ["MPEG", "HEVC"]
                    .iter()
                    .any(|codec| entry.keyword.starts_with(codec))
            })
            .map(|entry| entry.value)
            .collect();
        listed.sort_unstable();
        registered.sort_unstable();
        assert_eq!(listed, registered);
        assert_eq!(listed.len(), 16);
    }

    #[test]
    fn the_transfer_syntaxes_not_checked_are_these() {
        // Covers: REQ-VAL-0009
        let unchecked: Vec<&str> = ENCAPSULATED
            .iter()
            .copied()
            .filter(|uid| {
                encapsulated(TransferSyntax::from_uid(uid).expect("known")).is_none()
                    && !crate::dictionary::uid(uid).is_some_and(|entry| entry.retired)
            })
            .collect();
        assert_eq!(
            unchecked,
            [
                uids::JPEG2000MC_LOSSLESS,
                uids::JPEG2000MC,
                uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
                uids::DEFLATED_IMAGE_FRAME_COMPRESSION,
            ]
        );
    }
}
