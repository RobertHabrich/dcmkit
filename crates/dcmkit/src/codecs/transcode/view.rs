//! A data set to change, that borrows its values from the one it was made from.

use std::borrow::Cow;
use std::io::{self, Read, Seek};

use crate::core::Tag;
use crate::dictionary::tags;
use crate::object::{DataElement, Dataset, EncapsulatedPixelData, Value};

/// What becomes of the Pixel Data (7FE0,0010) at the top level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PixelData {
    /// It is there, read from the source if it was left unread.
    Read,
    /// It is there as it was, also if it was left unread.
    AsItIs,
    /// It is left out.
    LeftOut,
}

/// `dataset` without a copy of any value that is in memory. What was left unread is read from
/// `source`, if there is one, with the exception `pixel_data` states.
pub(super) fn view<'v, S: Read + Seek>(
    dataset: &'v Dataset<'_>,
    source: &mut Option<&mut S>,
    pixel_data: PixelData,
) -> io::Result<Dataset<'v>> {
    let mut view = Dataset::inheriting(dataset.character_set());
    view.set_item_length(dataset.item_length());
    view.set_item_offset(dataset.item_offset());
    view.set_unread_from(dataset.unread_from());
    for element in dataset {
        let is_pixel_data = element.tag == tags::PIXEL_DATA;
        if is_pixel_data && pixel_data == PixelData::LeftOut {
            continue;
        }
        let keep = is_pixel_data && pixel_data == PixelData::AsItIs;
        view.insert_as_read(borrowed(element, source, keep)?);
    }
    // A character set that was left unread said nothing to the items; now it can.
    let character_set = tags::SPECIFIC_CHARACTER_SET;
    if dataset
        .get(character_set)
        .is_some_and(DataElement::is_deferred)
        && let Some(element) = view.get(character_set).cloned()
    {
        view.insert(element);
    }
    Ok(view)
}

fn borrowed<'v, S: Read + Seek>(
    element: &'v DataElement<'_>,
    source: &mut Option<&mut S>,
    keep: bool,
) -> io::Result<DataElement<'v>> {
    let value = match &element.value {
        Value::Bytes(bytes) => Value::Bytes(Cow::Borrowed(&**bytes)),
        Value::Encapsulated(data) => Value::Encapsulated(EncapsulatedPixelData::new(
            data.offset_table.clone(),
            data.fragments.iter().map(|fragment| &**fragment),
        )),
        Value::Sequence(items) => Value::Sequence(
            items
                .iter()
                .map(|item| view(item, source, PixelData::Read))
                .collect::<io::Result<_>>()?,
        ),
        Value::Deferred(_) | Value::DeferredEncapsulated(_) => match source {
            Some(source) if !keep => return element.load(source),
            _ => element.value.clone().into_owned(),
        },
    };
    Ok(DataElement::new(element.tag, element.vr, value)
        .with_sequence_length(element.sequence_length()))
}

/// Takes `tag` out of `dataset`, and leaves the Group Length of its group, which the writer computes
/// anew where there is one.
pub(super) fn take<'v>(dataset: &mut Dataset<'v>, tag: Tag) -> Option<DataElement<'v>> {
    let group_length = dataset.get(Tag::new(tag.group, 0)).cloned();
    let taken = dataset.remove(tag);
    if let Some(group_length) = group_length {
        dataset.insert(group_length);
    }
    taken
}
