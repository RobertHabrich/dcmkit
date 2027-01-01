//! Number of Frames (0028,0008), read once for every part of the library that needs it.

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::dataset::Dataset;
use crate::object::element::ValueError;
use crate::object::number::parse_integer_string;

/// Why Number of Frames (0028,0008) cannot be read ([`number_of_frames`]). Each reader of it says
/// so in an error of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NumberOfFramesError {
    /// Its value was left unread.
    Deferred,
    /// The data set was read in part and does not hold it, which may be in the rest
    /// ([`Dataset::unread_from`]).
    NotReached,
    /// Its value does not read as an IS: the element has another VR, or its text is no IS.
    Value(ValueError),
    /// It has more than one value.
    Several {
        /// How many.
        count: usize,
    },
    /// It is 0 or negative.
    NotPositive {
        /// The value.
        value: i32,
    },
}

/// Number of Frames (0028,0008) of `dataset`: `None` if none is given, which is so where the
/// element is absent, has no value ([`DataElement::has_no_value`], whatever its VR), or is a field
/// of padding only. A value is read as an IS (PS3.5 §6.2), with the NULs that end it dropped as
/// padding, with the spaces among them: a lenient reading, as some writers pad with NUL what
/// PS3.5 §6.2 pads with a space. It is checked to be one positive number (PS3.3 §C.7.6.6).
///
/// The VR is asked of a value only: an element without one is taken for absent.
///
/// [`DataElement::has_no_value`]: crate::object::DataElement
pub(crate) fn number_of_frames(dataset: &Dataset<'_>) -> Result<Option<u32>, NumberOfFramesError> {
    let tag: Tag = tags::NUMBER_OF_FRAMES;
    let element = match dataset.get(tag) {
        Some(element) if element.is_deferred() => return Err(NumberOfFramesError::Deferred),
        Some(element) => element,
        None if dataset.unread_from().is_some_and(|from| tag >= from) => {
            return Err(NumberOfFramesError::NotReached);
        }
        None => return Ok(None),
    };
    if element.has_no_value() {
        return Ok(None);
    }
    if element.vr != Vr::Is {
        return Err(NumberOfFramesError::Value(ValueError::VrMismatch {
            expected: &[Vr::Is],
            actual: element.vr,
        }));
    }
    // The field as a whole, not a list of its values, which could take many times its size.
    let text = element.text().map_err(NumberOfFramesError::Value)?;
    let text = text.trim_end_matches([' ', '\0']);
    let count = text.split('\\').count();
    if count > 1 {
        return Err(NumberOfFramesError::Several { count });
    }
    let value = parse_integer_string(text).map_err(|source| {
        NumberOfFramesError::Value(ValueError::Parse {
            index: 0,
            vr: Vr::Is,
            source,
        })
    })?;
    u32::try_from(value)
        .ok()
        .filter(|frames| *frames > 0)
        .map(Some)
        .ok_or(NumberOfFramesError::NotPositive { value })
}
