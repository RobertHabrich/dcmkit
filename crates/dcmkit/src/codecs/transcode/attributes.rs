//! The attributes that describe pixel data, corrected to what a conversion made of it (PS3.3
//! §C.7.6.3), and overlays that lie in the pixel data.

use std::borrow::Cow;

use crate::codecs::description::is_empty;
use crate::codecs::{ImageTranscodeError, PixelDescription, PlanarConfiguration, SampleType};
use crate::core::{Tag, Vr};
use crate::dictionary::{self, tags};
use crate::object::{DataElement, Dataset, EncapsulatedPixelData, PathStep, TagPath};

use super::budget::{Excess, reserve};
use super::tables::{Tables, total_length};
use super::view::take;

/// Corrects the attributes of `dataset`, which describe `declared`, to `now` and `frames` frames.
/// One that is right already stays byte for byte. `items` leads to `dataset`.
pub(super) fn describe(
    dataset: &mut Dataset<'_>,
    declared: &PixelDescription,
    now: &PixelDescription,
    frames: usize,
    items: &[PathStep],
) -> Result<(), ImageTranscodeError> {
    let signed = |description: &PixelDescription| description.sample_type() == SampleType::Signed;
    if signed(declared) != signed(now) {
        check_sign(dataset, items)?;
    }

    for (tag, before, after) in [
        (
            tags::SAMPLES_PER_PIXEL,
            declared.samples_per_pixel(),
            now.samples_per_pixel(),
        ),
        (tags::ROWS, declared.rows(), now.rows()),
        (tags::COLUMNS, declared.columns(), now.columns()),
        (
            tags::BITS_ALLOCATED,
            declared.bits_allocated(),
            now.bits_allocated(),
        ),
        (tags::BITS_STORED, declared.bits_stored(), now.bits_stored()),
        (tags::HIGH_BIT, declared.high_bit(), now.high_bit()),
        (
            tags::PIXEL_REPRESENTATION,
            signed(declared).into(),
            signed(now).into(),
        ),
    ] {
        if before != after {
            set_us(dataset, tag, after);
        }
    }
    if declared.photometric_interpretation() != now.photometric_interpretation() {
        dataset.insert(DataElement::bytes(
            tags::PHOTOMETRIC_INTERPRETATION,
            Vr::Cs,
            now.photometric_interpretation()
                .as_str()
                .as_bytes()
                .to_vec(),
        ));
    }
    let planar = now.planar_configuration();
    match planar {
        Some(order) if declared.planar_configuration() != planar => {
            let by_plane = order == PlanarConfiguration::ColorByPlane;
            set_us(dataset, tags::PLANAR_CONFIGURATION, by_plane.into());
        }
        Some(_) => {}
        // It is for more than one sample per pixel alone (PS3.3 §C.7.6.3.1.3).
        None => {
            take(dataset, tags::PLANAR_CONFIGURATION);
        }
    }
    if usize::try_from(declared.number_of_frames()) != Ok(frames) {
        dataset.insert(DataElement::bytes(
            tags::NUMBER_OF_FRAMES,
            Vr::Is,
            frames.to_string().into_bytes(),
        ));
    }
    Ok(())
}

fn set_us(dataset: &mut Dataset<'_>, tag: Tag, value: u16) {
    dataset.insert(DataElement::bytes(
        tag,
        Vr::Us,
        value.to_le_bytes().to_vec(),
    ));
}

/// Refuses a change of the sign of the samples where an attribute has values that are signed if the
/// samples are: of VR US or SS, as the dictionary has it, by Pixel Representation (0028,0103). An
/// item with a Pixel Representation of its own describes other samples.
fn check_sign(dataset: &Dataset<'_>, items: &[PathStep]) -> Result<(), ImageTranscodeError> {
    for element in dataset {
        if let Some(inner) = element.items() {
            for (index, item) in inner.iter().enumerate() {
                if item.get(tags::PIXEL_REPRESENTATION).is_none() {
                    let items = [items, &[PathStep::item(element.tag, index)]].concat();
                    check_sign(item, &items)?;
                }
            }
            continue;
        }
        let by_sign = dictionary::get(element.tag)
            .is_some_and(|entry| entry.vrs.contains(&Vr::Us) && entry.vrs.contains(&Vr::Ss));
        if by_sign && !is_empty(element) {
            let path = path_to(items, element.tag);
            return Err(ImageTranscodeError::SampleSign { path });
        }
    }
    Ok(())
}

/// The path to the element `tag` of the data set that `items` lead to.
pub(super) fn path_to(items: &[PathStep], tag: Tag) -> TagPath {
    TagPath::new([items, &[PathStep::element(tag)]].concat())
}

/// Puts native Pixel Data into `dataset`, whose attributes describe `description`, in place of what
/// was there.
///
/// Up to 8 bits the VR is OB, which has no byte order, and beyond that OW (PS3.5 §8.2, Annex A.2). In
/// Implicit VR neither is written, and it is OW.
pub(super) fn set_native(
    dataset: &mut Dataset<'_>,
    description: &PixelDescription,
    value: Vec<u8>,
) {
    let vr = if description.bits_allocated() > 8 {
        Vr::Ow
    } else {
        Vr::Ob
    };
    for tag in [
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
        tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH,
    ] {
        take(dataset, tag);
    }
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, vr, value));
}

/// Puts the compressed frames `fragments`, one for each frame, with their `lengths` without padding,
/// into `dataset`, and the offset tables for them.
pub(super) fn set_encapsulated(
    dataset: &mut Dataset<'_>,
    fragments: Vec<Cow<'static, [u8]>>,
    lengths: &[u64],
) -> Result<(), Excess> {
    let of_numbers = |tag, vr, numbers: &[u64]| {
        let mut bytes = Vec::new();
        reserve(&mut bytes, size_of_val(numbers))?;
        bytes.extend(numbers.iter().flat_map(|n| n.to_le_bytes()));
        Ok(DataElement::bytes(tag, vr, bytes))
    };
    take(dataset, tags::EXTENDED_OFFSET_TABLE);
    take(dataset, tags::EXTENDED_OFFSET_TABLE_LENGTHS);
    let total = tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH;
    if dataset.get(total).is_some() {
        let length = total_length(&fragments, lengths);
        dataset.insert(of_numbers(total, Vr::Uv, &[length])?);
    }
    let offset_table = match Tables::for_fragments(&fragments)? {
        Tables::Basic(offsets) => offsets,
        Tables::Extended(offsets) => {
            dataset.insert(of_numbers(tags::EXTENDED_OFFSET_TABLE, Vr::Ov, &offsets)?);
            let tag = tags::EXTENDED_OFFSET_TABLE_LENGTHS;
            dataset.insert(of_numbers(tag, Vr::Ov, lengths)?);
            Vec::new()
        }
    };
    dataset.insert(DataElement::encapsulated_pixel_data(
        EncapsulatedPixelData {
            offset_table,
            fragments,
        },
    ));
    Ok(())
}

/// Refuses an overlay of `dataset` that lies in cells of the pixel data (PS3.3 §C.9.2) and is not
/// there, or is no longer where it says, once a frame of `native` is one of `encoded`. `keeps` says
/// whether the encoder keeps the bits that are not part of the samples, `lossless` whether it keeps
/// the samples.
pub(super) fn check_overlays(
    dataset: &Dataset<'_>,
    native: &PixelDescription,
    encoded: &PixelDescription,
    keeps: bool,
    lossless: bool,
) -> Result<(), ImageTranscodeError> {
    let stays = lossless
        && native.bits_allocated() == encoded.bits_allocated()
        && native.high_bit() == encoded.high_bit();
    for group in (0..16).map(|index| 2 * index) {
        let of_group = |tag: Tag| Tag::new(tag.group + group, tag.element);
        let position = of_group(tags::OVERLAY_BIT_POSITION);
        let number = |tag, default| match dataset.get(tag) {
            Some(element) if !is_empty(element) => element
                .as_u16s()
                .ok()
                .and_then(|values| values.first().copied()),
            _ => Some(default),
        };
        let has_data = dataset
            .get(of_group(tags::OVERLAY_DATA))
            .is_some_and(|element| !is_empty(element));
        // The values of an overlay in Overlay Data, which are those of one that says nothing.
        let allocated = number(of_group(tags::OVERLAY_BITS_ALLOCATED), 1);
        let Some(bit) = number(position, 0) else {
            continue;
        };
        if has_data
            || (bit == 0 && allocated == Some(1))
            || bit >= native.bits_allocated()
            || dataset.get(position).is_none()
        {
            continue;
        }
        let lowest = native.high_bit() + 1 - native.bits_stored();
        let in_sample = (lowest..=native.high_bit()).contains(&bit);
        if !(stays && (keeps || in_sample)) {
            return Err(ImageTranscodeError::Overlay { position, bit });
        }
    }
    Ok(())
}
