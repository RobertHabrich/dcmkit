use std::borrow::Cow;

/// Encapsulated Pixel Data (7FE0,0010): a Basic Offset Table and the compressed fragments, as
/// read from an undefined-length Pixel Data element (PS3.5 Annex A.4, Tables A.4-1 and A.4-2).
///
/// The fragments are kept as encoded; decoding the compressed bit stream is a codec's job. Frame
/// boundaries are derived from the offset table, or from the fragment layout when the table is
/// empty and the layout is unambiguous (see [`frame_fragments`](Self::frame_fragments)).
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

    /// The number of frames, if it can be determined.
    ///
    /// `number_of_frames` is the value of Number of Frames (0028,0008), if the data set has one;
    /// it is needed only when the offset table is empty. See
    /// [`frame_fragments`](Self::frame_fragments) for the rules.
    #[must_use]
    pub fn frame_count(&self, number_of_frames: Option<usize>) -> Option<usize> {
        self.frame_starts(number_of_frames)
            .map(|starts| starts.len())
    }

    /// The fragments making up frame `index` (zero-based), if the frame boundaries can be
    /// determined; a frame may span several fragments (PS3.5 Annex A.4).
    ///
    /// Boundaries come from the Basic Offset Table when it is populated: each entry names the
    /// fragment a frame starts at, and must fall exactly on a fragment boundary (an inconsistent
    /// table yields `None`). When the table is empty, `number_of_frames` — the value of Number of
    /// Frames (0028,0008), if present — decides:
    ///
    /// - a single fragment is one frame when `number_of_frames` is `None` or `Some(1)`;
    /// - several fragments are one fragment per frame when `number_of_frames` equals the fragment
    ///   count, or a single frame when it is `Some(1)` or `None`;
    /// - anything else is ambiguous and yields `None`.
    #[must_use]
    pub fn frame_fragments(
        &self,
        index: usize,
        number_of_frames: Option<usize>,
    ) -> Option<&[Cow<'a, [u8]>]> {
        let starts = self.frame_starts(number_of_frames)?;
        let start = *starts.get(index)?;
        let end = starts
            .get(index + 1)
            .copied()
            .unwrap_or(self.fragments.len());
        Some(&self.fragments[start..end])
    }

    /// The index of the first fragment of every frame, in order, if determinable.
    fn frame_starts(&self, number_of_frames: Option<usize>) -> Option<Vec<usize>> {
        if self.fragments.is_empty() {
            return None;
        }
        if !self.offset_table.is_empty() {
            return self.frame_starts_from_offset_table();
        }
        match number_of_frames {
            None | Some(1) => Some(vec![0]),
            Some(n) if n == self.fragments.len() => Some((0..n).collect()),
            Some(_) => None,
        }
    }

    /// Maps each offset-table entry to the fragment starting at that byte offset. Offsets count
    /// the 8-byte item header of every fragment (PS3.5 Annex A.4, Table A.4-1).
    fn frame_starts_from_offset_table(&self) -> Option<Vec<usize>> {
        const ITEM_HEADER_LEN: u64 = 8;
        let mut fragment_offsets = Vec::with_capacity(self.fragments.len());
        let mut position = 0_u64;
        for fragment in &self.fragments {
            fragment_offsets.push(position);
            position += ITEM_HEADER_LEN + fragment.len() as u64;
        }

        let mut starts = Vec::with_capacity(self.offset_table.len());
        let mut previous = None;
        for &offset in &self.offset_table {
            let index = fragment_offsets.binary_search(&u64::from(offset)).ok()?;
            // Frames are listed in order; a repeated or decreasing offset is inconsistent.
            if previous.is_some_and(|p| index <= p) {
                return None;
            }
            previous = Some(index);
            starts.push(index);
        }
        Some(starts)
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
