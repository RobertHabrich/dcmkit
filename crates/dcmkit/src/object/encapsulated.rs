use std::borrow::Cow;

use crate::object::frames::{FrameError, FrameLayout, Frames};

/// Encapsulated Pixel Data (7FE0,0010): a Basic Offset Table and the compressed fragments, as
/// read from an undefined-length Pixel Data element (PS3.5 Annex A.4, Tables A.4-1 and A.4-2).
///
/// The fragments are kept as encoded; decoding the compressed bit stream is a codec's job. Frame
/// boundaries are derived from the offset table, from the Extended Offset Table beside the Pixel
/// Data, or, without either, from the number of fragments and the Number of Frames where those leave
/// no doubt (see [`frames`](Self::frames)). [`ImageFrames`](crate::codecs::ImageFrames) also finds
/// them by where the compressed frames start in the fragments.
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
    /// `layout` is what the data set that holds this Pixel Data says of its frames:
    /// [`FrameLayout::of`] reads it.
    ///
    /// # Errors
    /// [`FrameError`] when the frame boundaries cannot be determined, or the offset tables
    /// contradict the standard, the fragments, the Number of Frames or each other.
    ///
    /// # Examples
    /// ```
    /// use dcmkit::object::{EncapsulatedPixelData, FrameError, FrameLayout};
    ///
    /// // Three fragments: the first frame has two, the second starts 20 bytes after the first.
    /// let fragments = [&[1, 2][..], &[3, 4], &[5, 6]];
    /// let pixels = EncapsulatedPixelData::new(vec![0, 20], fragments);
    /// let layout = FrameLayout::new().with_number_of_frames(2);
    /// let frames = pixels.frames(&layout)?;
    /// assert_eq!(frames.len(), 2);
    /// assert_eq!(frames.get(0).map(<[_]>::concat), Some(vec![1, 2, 3, 4]));
    ///
    /// // Without the table, the number of fragments does not tell where two frames start.
    /// let pixels = EncapsulatedPixelData::new(vec![], fragments);
    /// let error = FrameError::Unsettled { fragments: 3, number_of_frames: 2 };
    /// assert_eq!(pixels.frames(&layout), Err(error));
    /// # Ok::<(), FrameError>(())
    /// ```
    pub fn frames(&self, layout: &FrameLayout) -> Result<Frames<'_, Cow<'a, [u8]>>, FrameError> {
        Frames::find(
            &self.fragments,
            |fragment| fragment.len() as u64,
            &self.offset_table,
            layout,
        )
    }

    /// The number of frames, if it can be determined: that of [`frames`](Self::frames), which
    /// tells why where it cannot.
    ///
    /// `layout` is as for [`frames`](Self::frames).
    #[must_use]
    pub fn frame_count(&self, layout: &FrameLayout) -> Option<usize> {
        self.frames(layout).ok().map(|frames| frames.len())
    }

    /// The fragments making up frame `index` (zero-based), if there is such a frame and the frame
    /// boundaries can be determined; a frame may span several fragments (PS3.5 Annex A.4).
    ///
    /// `layout` is as for [`frames`](Self::frames). This works out all frames to give one, by the
    /// rules [`Frames`] states. For more than one, use [`frames`](Self::frames), which also tells
    /// why the boundaries cannot be determined.
    #[must_use]
    pub fn frame_fragments(&self, index: usize, layout: &FrameLayout) -> Option<&[Cow<'a, [u8]>]> {
        self.frames(layout).ok()?.get(index)
    }
}

#[cfg(test)]
mod tests {
    use super::EncapsulatedPixelData;
    use crate::object::FrameLayout;
    use std::borrow::Cow;

    fn fragments(lens: &[usize]) -> Vec<Cow<'static, [u8]>> {
        lens.iter()
            .enumerate()
            .map(|(i, &len)| Cow::Owned(vec![u8::try_from(i).unwrap(); len]))
            .collect()
    }

    /// The layout that gives a Number of Frames, or nothing.
    fn layout(number_of_frames: Option<usize>) -> FrameLayout {
        number_of_frames.map_or_else(FrameLayout::new, |number| {
            FrameLayout::new().with_number_of_frames(number)
        })
    }

    #[test]
    fn offset_table_defines_the_frames() {
        // Covers: REQ-OBJ-0010
        // Fragments of 6, 4, 2 bytes: item offsets 0, 14, 26. Frame 0 = fragments 0-1, frame 1 = 2.
        let data = EncapsulatedPixelData::new(vec![0, 26], fragments(&[6, 4, 2]));
        assert_eq!(data.frame_count(&layout(None)), Some(2));
        assert_eq!(
            data.frame_count(&layout(Some(7))),
            None,
            "the table contradicts (0028,0008)"
        );
        assert_eq!(data.frame_count(&layout(Some(2))), Some(2));
        assert_eq!(
            data.frame_fragments(0, &layout(None)).map(<[_]>::len),
            Some(2)
        );
        assert_eq!(
            data.frame_fragments(1, &layout(None)),
            Some(&fragments(&[0, 0, 2])[2..])
        );
        assert_eq!(data.frame_fragments(2, &layout(None)), None);
    }

    #[test]
    fn inconsistent_offset_table_is_indeterminate() {
        // Covers: REQ-OBJ-0010
        let not_from_0 = EncapsulatedPixelData::new(vec![14], fragments(&[6, 4]));
        assert_eq!(not_from_0.frame_count(&layout(None)), None);
        assert_eq!(not_from_0.frame_fragments(0, &layout(None)), None);
        let not_on_boundary = EncapsulatedPixelData::new(vec![0, 15], fragments(&[6, 4]));
        assert_eq!(not_on_boundary.frame_count(&layout(None)), None);
        let out_of_order = EncapsulatedPixelData::new(vec![14, 0], fragments(&[6, 4]));
        assert_eq!(out_of_order.frame_count(&layout(None)), None);
        let repeated = EncapsulatedPixelData::new(vec![0, 0], fragments(&[6, 4]));
        assert_eq!(repeated.frame_count(&layout(None)), None);
        let past_the_end = EncapsulatedPixelData::new(vec![0, 26], fragments(&[6, 4]));
        assert_eq!(past_the_end.frame_count(&layout(None)), None);
    }

    #[test]
    fn empty_table_uses_number_of_frames() {
        // Covers: REQ-OBJ-0010
        let single = EncapsulatedPixelData::new(vec![], fragments(&[8]));
        assert_eq!(single.frame_count(&layout(None)), Some(1));
        assert_eq!(single.frame_count(&layout(Some(1))), Some(1));
        assert_eq!(
            single.frame_count(&layout(Some(3))),
            None,
            "multi-frame in one fragment"
        );

        let three = EncapsulatedPixelData::new(vec![], fragments(&[8, 8, 8]));
        assert_eq!(
            three.frame_count(&layout(Some(3))),
            Some(3),
            "one fragment per frame"
        );
        assert_eq!(
            three.frame_fragments(2, &layout(Some(3))),
            Some(&fragments(&[0, 0, 8])[2..])
        );
        assert_eq!(
            three.frame_count(&layout(Some(1))),
            Some(1),
            "one frame in three fragments"
        );
        assert_eq!(
            three.frame_fragments(0, &layout(Some(1))).map(<[_]>::len),
            Some(3)
        );
        assert_eq!(three.frame_count(&layout(None)), Some(1));
        assert_eq!(three.frame_count(&layout(Some(2))), None, "ambiguous");
    }

    #[test]
    fn no_fragments_means_no_frames() {
        // Covers: REQ-OBJ-0010
        let empty = EncapsulatedPixelData::default();
        assert_eq!(empty.frame_count(&layout(None)), None);
        assert_eq!(empty.frame_fragments(0, &layout(Some(1))), None);
    }
}
