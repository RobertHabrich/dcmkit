use std::borrow::Cow;

use crate::object::frames::{FrameError, Frames};

/// Encapsulated Pixel Data (7FE0,0010): a Basic Offset Table and the compressed fragments, as
/// read from an undefined-length Pixel Data element (PS3.5 Annex A.4, Tables A.4-1 and A.4-2).
///
/// The fragments are kept as encoded; decoding the compressed bit stream is a codec's job. Frame
/// boundaries are derived from the offset table, or from the fragment layout when the table is
/// empty and the layout is unambiguous (see [`frames`](Self::frames)).
///
/// Fragments borrow from the buffer the data set was read from (`'a`) where the parser can
/// arrange it; [`into_owned`](Self::into_owned) copies them out of it. [`new`](Self::new) makes
/// one from either.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EncapsulatedPixelData<'a> {
    /// The Basic Offset Table: for each frame, the byte offset of the item tag of its first
    /// fragment, measured from the first byte of the first fragment's item tag. Empty when the
    /// table was empty.
    pub offset_table: Vec<u32>,
    /// The fragments, in order, each exactly as encoded.
    pub fragments: Vec<Cow<'a, [u8]>>,
}

impl<'a> EncapsulatedPixelData<'a> {
    /// Creates encapsulated pixel data from an offset table and fragments, each borrowed
    /// (`&[u8]`) or owned (`Vec<u8>`).
    #[must_use]
    pub fn new<F>(offset_table: Vec<u32>, fragments: impl IntoIterator<Item = F>) -> Self
    where
        F: Into<Cow<'a, [u8]>>,
    {
        Self {
            offset_table,
            fragments: fragments.into_iter().map(Into::into).collect(),
        }
    }

    /// Detaches the fragments from the buffer they borrow from, copying whatever was borrowed.
    #[must_use]
    pub fn into_owned(self) -> EncapsulatedPixelData<'static> {
        EncapsulatedPixelData {
            offset_table: self.offset_table,
            fragments: self
                .fragments
                .into_iter()
                .map(|fragment| Cow::Owned(fragment.into_owned()))
                .collect(),
        }
    }

    /// The fragments of every frame, by the rules [`Frames`] states.
    ///
    /// `number_of_frames` is the value of Number of Frames (0028,0008), which counts only when the
    /// offset table is empty. `None` means that the data set has none, not that its value cannot
    /// be read: without a table, all fragments are then one frame.
    ///
    /// # Errors
    /// [`FrameError`] when the frame boundaries cannot be determined.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{EncapsulatedPixelData, FrameError};
    ///
    /// // Three fragments: the first frame has two, the second starts 20 bytes after the first.
    /// let fragments = [&[1, 2][..], &[3, 4], &[5, 6]];
    /// let pixels = EncapsulatedPixelData::new(vec![0, 20], fragments);
    /// let frames = pixels.frames(None)?;
    /// assert_eq!(frames.len(), 2);
    /// assert_eq!(frames.get(0).map(<[_]>::concat), Some(vec![1, 2, 3, 4]));
    ///
    /// // Without the table, three fragments do not tell where two frames start.
    /// let pixels = EncapsulatedPixelData::new(vec![], fragments);
    /// let error = FrameError::Unsettled { fragments: 3, number_of_frames: 2 };
    /// assert_eq!(pixels.frames(Some(2)), Err(error));
    /// # Ok::<(), FrameError>(())
    /// ```
    pub fn frames(
        &self,
        number_of_frames: Option<usize>,
    ) -> Result<Frames<'_, Cow<'a, [u8]>>, FrameError> {
        Frames::find(
            &self.fragments,
            |fragment| fragment.len() as u64,
            &self.offset_table,
            number_of_frames,
        )
    }

    /// The number of frames, if it can be determined: that of [`frames`](Self::frames), which
    /// tells why where it cannot.
    ///
    /// `number_of_frames` is the value of Number of Frames (0028,0008), which counts only when the
    /// offset table is empty. `None` means that the data set has none, not that its value cannot
    /// be read: without a table, all fragments are then one frame.
    #[must_use]
    pub fn frame_count(&self, number_of_frames: Option<usize>) -> Option<usize> {
        self.frames(number_of_frames)
            .ok()
            .map(|frames| frames.len())
    }

    /// The fragments making up frame `index` (zero-based), if there is such a frame and the frame
    /// boundaries can be determined; a frame may span several fragments (PS3.5 Annex A.4).
    ///
    /// `number_of_frames` is as for [`frames`](Self::frames). This works out all frames to give
    /// one, by the rules [`Frames`] states. For more than one,
    /// use [`frames`](Self::frames), which also tells why the boundaries cannot be determined.
    #[must_use]
    pub fn frame_fragments(
        &self,
        index: usize,
        number_of_frames: Option<usize>,
    ) -> Option<&[Cow<'a, [u8]>]> {
        self.frames(number_of_frames).ok()?.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::EncapsulatedPixelData;
    use std::borrow::Cow;

    fn fragments(lens: &[usize]) -> Vec<Cow<'static, [u8]>> {
        lens.iter()
            .enumerate()
            .map(|(i, &len)| Cow::Owned(vec![u8::try_from(i).unwrap(); len]))
            .collect()
    }

    #[test]
    fn offset_table_defines_the_frames() {
        // Covers: REQ-OBJ-0010
        // Fragments of 6, 4, 2 bytes: item offsets 0, 14, 26. Frame 0 = fragments 0-1, frame 1 = 2.
        let data = EncapsulatedPixelData::new(vec![0, 26], fragments(&[6, 4, 2]));
        assert_eq!(data.frame_count(None), Some(2));
        assert_eq!(
            data.frame_count(Some(7)),
            Some(2),
            "table wins over (0028,0008)"
        );
        assert_eq!(data.frame_fragments(0, None).map(<[_]>::len), Some(2));
        assert_eq!(
            data.frame_fragments(1, None),
            Some(&fragments(&[0, 0, 2])[2..])
        );
        assert_eq!(data.frame_fragments(2, None), None);
    }

    #[test]
    fn inconsistent_offset_table_is_indeterminate() {
        // Covers: REQ-OBJ-0010
        let not_on_boundary = EncapsulatedPixelData::new(vec![0, 15], fragments(&[6, 4]));
        assert_eq!(not_on_boundary.frame_count(None), None);
        let out_of_order = EncapsulatedPixelData::new(vec![14, 0], fragments(&[6, 4]));
        assert_eq!(out_of_order.frame_count(None), None);
        let repeated = EncapsulatedPixelData::new(vec![0, 0], fragments(&[6, 4]));
        assert_eq!(repeated.frame_count(None), None);
        let past_the_end = EncapsulatedPixelData::new(vec![0, 26], fragments(&[6, 4]));
        assert_eq!(past_the_end.frame_count(None), None);
    }

    #[test]
    fn empty_table_uses_number_of_frames() {
        // Covers: REQ-OBJ-0010
        let single = EncapsulatedPixelData::new(vec![], fragments(&[8]));
        assert_eq!(single.frame_count(None), Some(1));
        assert_eq!(single.frame_count(Some(1)), Some(1));
        assert_eq!(
            single.frame_count(Some(3)),
            None,
            "multi-frame in one fragment"
        );

        let three = EncapsulatedPixelData::new(vec![], fragments(&[8, 8, 8]));
        assert_eq!(
            three.frame_count(Some(3)),
            Some(3),
            "one fragment per frame"
        );
        assert_eq!(
            three.frame_fragments(2, Some(3)),
            Some(&fragments(&[0, 0, 8])[2..])
        );
        assert_eq!(
            three.frame_count(Some(1)),
            Some(1),
            "one frame in three fragments"
        );
        assert_eq!(three.frame_fragments(0, Some(1)).map(<[_]>::len), Some(3));
        assert_eq!(three.frame_count(None), Some(1));
        assert_eq!(three.frame_count(Some(2)), None, "ambiguous");
    }

    #[test]
    fn no_fragments_means_no_frames() {
        // Covers: REQ-OBJ-0010
        let empty = EncapsulatedPixelData::default();
        assert_eq!(empty.frame_count(None), None);
        assert_eq!(empty.frame_fragments(0, Some(1)), None);
    }
}
