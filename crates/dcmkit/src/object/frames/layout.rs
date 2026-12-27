//! What a data set says of where the frames of its encapsulated Pixel Data are.

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::dataset::Dataset;
use crate::object::element::{DataElement, ValueError};
use crate::object::frames::FrameError;
use crate::object::number::parse_integer_string;

/// What a data set says, beside its encapsulated Pixel Data (7FE0,0010), of where the frames in
/// there are: the Number of Frames (0028,0008), and the Extended Offset Table (7FE0,0001) with its
/// lengths (7FE0,0002).
///
/// [`EncapsulatedPixelData::frames`](crate::object::EncapsulatedPixelData::frames) and
/// [`DeferredPixelData::frames`](crate::object::DeferredPixelData::frames) take it, and
/// [`Frames`](crate::object::Frames) has the rules it is used by. [`of`](Self::of) reads it from
/// the data set; [`new`](Self::new) says nothing, and the `with_*` functions add to that.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{Dataset, FrameLayout};
///
/// let mut dataset = Dataset::new();
/// assert_eq!(FrameLayout::of(&dataset)?, FrameLayout::new());
///
/// dataset.set_str(tags::NUMBER_OF_FRAMES, "2")?;
/// dataset.set_u64s(tags::EXTENDED_OFFSET_TABLE, &[0, 1008])?;
/// dataset.set_u64s(tags::EXTENDED_OFFSET_TABLE_LENGTHS, &[1000, 999])?;
/// let layout = FrameLayout::new()
///     .with_number_of_frames(2)
///     .with_extended_offset_table(vec![0, 1008], vec![1000, 999]);
/// assert_eq!(FrameLayout::of(&dataset)?, layout);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameLayout {
    pub(super) number_of_frames: Option<usize>,
    pub(super) extended_offset_table: Option<ExtendedOffsetTable>,
}

/// The Extended Offset Table (7FE0,0001) and its lengths (7FE0,0002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExtendedOffsetTable {
    pub(super) offsets: Vec<u64>,
    pub(super) lengths: Vec<u64>,
}

impl ExtendedOffsetTable {
    /// Checks that there are entries, and as many lengths (PS3.3 §C.7.6.3).
    pub(super) fn check(&self) -> Result<(), FrameError> {
        if self.offsets.is_empty() {
            return Err(FrameError::ExtendedOffsetTableEmpty);
        }
        if self.offsets.len() != self.lengths.len() {
            return Err(FrameError::ExtendedOffsetTableLengthCount {
                offsets: self.offsets.len(),
                lengths: self.lengths.len(),
            });
        }
        Ok(())
    }
}

impl FrameLayout {
    /// The layout that says nothing: no Number of Frames and no Extended Offset Table.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            number_of_frames: None,
            extended_offset_table: None,
        }
    }

    /// What `dataset` says: the data set, or the item of a sequence, that itself holds the Pixel
    /// Data. Nothing is taken from the data set around an item, whose attributes are about another
    /// image.
    ///
    /// An empty Number of Frames, or one of padding only, is an absent one: none is given. NULs
    /// that end its value are dropped as padding, with the spaces among them: a lenient reading, as
    /// some writers pad with NUL what PS3.5 §6.2 pads with a space.
    ///
    /// The Pixel Data itself is not looked at, so whether the tables fit it is for the `frames`
    /// functions to tell.
    ///
    /// # Errors
    /// A value that cannot be used is never taken for an absent one:
    /// - [`FrameError::Deferred`] for one left unread. A reader that leaves values above 4096 bytes
    ///   unread does so with an Extended Offset Table of more than 512 frames; load it first;
    /// - [`FrameError::NotReached`] where the data set was read only up to before an attribute;
    /// - [`FrameError::Value`] for one that does not read as its VR: IS, or OV for the table and
    ///   its lengths, where UV is read too. An element with VR UN is one of these;
    /// - [`FrameError::SeveralNumbersOfFrames`] and [`FrameError::NumberOfFrames`], for a Number of
    ///   Frames that is not one positive number;
    /// - [`FrameError::ExtendedOffsetTableIncomplete`],
    ///   [`FrameError::ExtendedOffsetTableEmpty`] and
    ///   [`FrameError::ExtendedOffsetTableLengthCount`], for a table and lengths that do not go
    ///   together.
    pub fn of(dataset: &Dataset<'_>) -> Result<Self, FrameError> {
        Ok(Self {
            number_of_frames: number_of_frames(dataset)?,
            extended_offset_table: extended_offset_table(dataset)?,
        })
    }

    /// This layout with a Number of Frames (0028,0008).
    #[must_use]
    pub const fn with_number_of_frames(mut self, number_of_frames: usize) -> Self {
        self.number_of_frames = Some(number_of_frames);
        self
    }

    /// This layout with an Extended Offset Table (7FE0,0001) and its lengths (7FE0,0002), an entry
    /// of each for every frame. Tables that do not go together are an error of the `frames`
    /// functions.
    #[must_use]
    pub fn with_extended_offset_table(mut self, offsets: Vec<u64>, lengths: Vec<u64>) -> Self {
        self.extended_offset_table = Some(ExtendedOffsetTable { offsets, lengths });
        self
    }
}

/// The element `tag` of `dataset`, `None` if it is absent.
fn attribute<'d, 'a>(
    dataset: &'d Dataset<'a>,
    tag: Tag,
) -> Result<Option<&'d DataElement<'a>>, FrameError> {
    match dataset.get(tag) {
        Some(element) if element.is_deferred() => Err(FrameError::Deferred { tag }),
        None if dataset.unread_from().is_some_and(|from| tag >= from) => {
            Err(FrameError::NotReached { tag })
        }
        element => Ok(element),
    }
}

/// Number of Frames (0028,0008), read as `PixelDescription` of the module `codecs` does.
fn number_of_frames(dataset: &Dataset<'_>) -> Result<Option<usize>, FrameError> {
    let tag = tags::NUMBER_OF_FRAMES;
    let unreadable = |source| FrameError::Value { tag, source };
    let Some(element) = attribute(dataset, tag)? else {
        return Ok(None);
    };
    let padded_with_spaces = element.vr.padding() == Some(b' ');
    let is_padding = |byte: &u8| padded_with_spaces && matches!(byte, b' ' | 0);
    if element
        .value_bytes()
        .is_some_and(|bytes| bytes.iter().all(is_padding))
    {
        return Ok(None);
    }
    if element.vr != Vr::Is {
        return Err(unreadable(ValueError::VrMismatch {
            expected: &[Vr::Is],
            actual: element.vr,
        }));
    }
    // The field as a whole, not a list of its values, which could take many times its size.
    let text = element.text().map_err(unreadable)?;
    let text = text.trim_end_matches([' ', '\0']);
    let count = text.split('\\').count();
    if count > 1 {
        return Err(FrameError::SeveralNumbersOfFrames { count });
    }
    let value = parse_integer_string(text).map_err(|source| {
        unreadable(ValueError::Parse {
            index: 0,
            vr: Vr::Is,
            source,
        })
    })?;
    match usize::try_from(value) {
        Ok(frames) if frames > 0 => Ok(Some(frames)),
        _ => Err(FrameError::NumberOfFrames { value }),
    }
}

/// The Extended Offset Table (7FE0,0001) with its lengths (7FE0,0002), `None` without both.
fn extended_offset_table(dataset: &Dataset<'_>) -> Result<Option<ExtendedOffsetTable>, FrameError> {
    const OFFSETS: Tag = tags::EXTENDED_OFFSET_TABLE;
    const LENGTHS: Tag = tags::EXTENDED_OFFSET_TABLE_LENGTHS;
    let incomplete =
        |present, missing| Err(FrameError::ExtendedOffsetTableIncomplete { present, missing });
    let values = |element: &DataElement<'_>| match element.as_u64s() {
        Ok(values) => Ok(values.into_owned()),
        Err(source) => Err(FrameError::Value {
            tag: element.tag,
            source,
        }),
    };
    match (attribute(dataset, OFFSETS)?, attribute(dataset, LENGTHS)?) {
        (None, None) => Ok(None),
        (Some(_), None) => incomplete(OFFSETS, LENGTHS),
        (None, Some(_)) => incomplete(LENGTHS, OFFSETS),
        (Some(offsets), Some(lengths)) => {
            let table = ExtendedOffsetTable {
                offsets: values(offsets)?,
                lengths: values(lengths)?,
            };
            table.check()?;
            Ok(Some(table))
        }
    }
}

#[cfg(test)]
mod tests;
