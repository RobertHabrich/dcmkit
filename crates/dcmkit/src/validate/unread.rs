//! What a data set read in part does not tell: the mark the parser leaves on each data set and
//! item its reading was cut short in ([`Dataset::unread_from`]), as the checks use it
//! (REQ-VAL-0003).

use crate::core::Tag;
use crate::object::{DataElement, Dataset, Value};

/// Whether the attribute `tag` is at or after `from`, the tag from which on content may be unread.
pub(in crate::validate) fn reaches(from: Option<Tag>, tag: Tag) -> bool {
    from.is_some_and(|from| tag >= from)
}

/// The tag from which on the top level of `dataset` may be unread: its mark, or the tag the caller
/// says the reading stopped before, whichever is lower.
pub(in crate::validate) fn top_level(
    dataset: &Dataset<'_>,
    stopped_before: Option<Tag>,
) -> Option<Tag> {
    match (dataset.unread_from(), stopped_before) {
        (Some(mark), Some(stopped)) => Some(mark.min(stopped)),
        (mark, stopped) => mark.or(stopped),
    }
}

/// Whether `dataset` does not hold the attribute `tag`, and by its mark may have it unread.
pub(in crate::validate) fn may_hold(dataset: &Dataset<'_>, tag: Tag) -> bool {
    reaches(dataset.unread_from(), tag) && dataset.get(tag).is_none()
}

/// Whether `element`, which `dataset` holds, may by its mark lack items or fragments at its end: a
/// sequence or encapsulated Pixel Data at or after it. Every other value is read whole.
pub(in crate::validate) fn is_partial(dataset: &Dataset<'_>, element: &DataElement<'_>) -> bool {
    reaches(dataset.unread_from(), element.tag)
        && matches!(
            element.value,
            Value::Sequence(_) | Value::Encapsulated(_) | Value::DeferredEncapsulated(_)
        )
}
