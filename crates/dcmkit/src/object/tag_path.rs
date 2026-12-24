//! The path to something in a data set's tree of sequences and items: [`TagPath`].

use std::fmt;

use crate::core::Tag;

/// One step of a [`TagPath`]: a data element, and which of its items the path goes on in, if it
/// goes into one. Made with [`element`](Self::element) or [`item`](Self::item).
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::PathStep;
///
/// let into = PathStep::item(tags::CONTENT_SEQUENCE, 2);
/// assert_eq!((into.tag, into.item), (tags::CONTENT_SEQUENCE, Some(2)));
/// assert_eq!(PathStep::element(tags::CODE_VALUE).item, None);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
pub struct PathStep {
    /// The tag of the data element, in the data set or item the steps before lead to.
    pub tag: Tag,
    /// The index, from zero, of the item of the element `tag` — a sequence, or encapsulated Pixel
    /// Data — that the path goes on in. `None` when the step names the data element itself; on
    /// the last step, `Some` names that item as a whole.
    pub item: Option<usize>,
}

impl PathStep {
    /// The step to the data element `tag` itself.
    #[must_use]
    pub const fn element(tag: Tag) -> Self {
        Self { tag, item: None }
    }

    /// The step into item `index` (from zero) of the sequence or encapsulated Pixel Data `tag`.
    #[must_use]
    pub const fn item(tag: Tag, index: usize) -> Self {
        Self {
            tag,
            item: Some(index),
        }
    }
}

/// Where in a data set's tree of sequences and items something is: the steps from the top level
/// down to it, outermost first.
///
/// # Text form
///
/// [`Display`](fmt::Display) writes each step as its tag, `(gggg,eeee)` in upper-case
/// hexadecimal, followed by `[n]` where the step goes into item `n` (from zero), and separates
/// the steps by `.`:
///
/// ```text
/// path = "" / step *("." step)
/// step = "(" 4HEXDIG "," 4HEXDIG ")" [ "[" 1*DIGIT "]" ]
/// ```
///
/// `(0040,A730)[2].(0008,0100)` is Code Value (0008,0100) in the third item of Content Sequence
/// (0040,A730). That is the path syntax of DCMTK, the interop peer (the search keys of `findscu`
/// and the tag paths of `dcmodify`), and PS3.18 §8.3.4.1 likewise separates the attributes of a
/// nested attribute path by `.` in a QIDO-RS search. The empty path, the data set as a whole,
/// writes nothing.
///
/// # What a path names
///
/// A path whose every step but the last goes into an item names a data element when its last
/// step does not go into one, and an item as a whole when it does; [`Dataset::get_path`] looks
/// the former up. A path may also record what a reader met where the standard does not allow
/// it, and then names nothing a data set holds: a data element found directly inside a sequence,
/// without an item (`(0008,1140).(0009,1001)`), or a stray Item or delimitation tag
/// (`(FFFE,E000)`). The items of encapsulated Pixel Data are its Basic Offset Table, item 0, and
/// then its fragments (PS3.5 Annex A.4): `(7FE0,0010)[1]` is the first fragment.
///
/// # Examples
/// ```
/// use dcmkit::dictionary::tags;
/// use dcmkit::object::{PathStep, TagPath};
///
/// let path = TagPath::new(vec![
///     PathStep::item(tags::CONTENT_SEQUENCE, 2),
///     PathStep::element(tags::CODE_VALUE),
/// ]);
/// assert_eq!(path.to_string(), "(0040,A730)[2].(0008,0100)");
/// assert_eq!(
///     path.element_path(),
///     Some((vec![(tags::CONTENT_SEQUENCE, 2)], tags::CODE_VALUE))
/// );
/// assert!(TagPath::root().is_empty());
/// ```
///
/// [`Dataset::get_path`]: crate::object::Dataset::get_path
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, PartialOrd, Ord)]
pub struct TagPath(Vec<PathStep>);

impl TagPath {
    /// The path of `steps`, outermost first.
    #[must_use]
    pub const fn new(steps: Vec<PathStep>) -> Self {
        Self(steps)
    }

    /// The empty path: the data set as a whole.
    #[must_use]
    pub const fn root() -> Self {
        Self(Vec::new())
    }

    /// The path of the top-level data element `tag`.
    #[must_use]
    pub fn element(tag: Tag) -> Self {
        Self(vec![PathStep::element(tag)])
    }

    /// The path of the data element `tag` in the item that `items` lead to: each
    /// `(sequence, index)` step goes into one item of one sequence, outermost first, as
    /// [`Dataset::path_mut`](crate::object::Dataset::path_mut) takes them. The inverse of
    /// [`element_path`](Self::element_path).
    ///
    /// # Examples
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::object::TagPath;
    ///
    /// let path = TagPath::from_element_path(&[(tags::CONTENT_SEQUENCE, 2)], tags::CODE_VALUE);
    /// assert_eq!(path.to_string(), "(0040,A730)[2].(0008,0100)");
    /// ```
    #[must_use]
    pub fn from_element_path(items: &[(Tag, usize)], tag: Tag) -> Self {
        items
            .iter()
            .map(|&(sequence, index)| PathStep::item(sequence, index))
            .chain(std::iter::once(PathStep::element(tag)))
            .collect()
    }

    /// The steps, outermost first.
    #[must_use]
    pub fn steps(&self) -> &[PathStep] {
        &self.0
    }

    /// Whether the path has no steps: the data set as a whole.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Adds `step` at the end, one level further in.
    pub fn push(&mut self, step: PathStep) {
        self.0.push(step);
    }

    /// Removes the last step and returns it, `None` for the empty path.
    pub fn pop(&mut self) -> Option<PathStep> {
        self.0.pop()
    }

    /// The path of the data element it names, split into the `(sequence, item)` steps down to
    /// the item the element is in and the element's tag. `None` for a path that names no data
    /// element: the empty path, a path that names an item as a whole, or one with an inner step
    /// that goes into no item.
    #[must_use]
    pub fn element_path(&self) -> Option<(Vec<(Tag, usize)>, Tag)> {
        let (last, inner) = self.0.split_last()?;
        if last.item.is_some() {
            return None;
        }
        let items = inner
            .iter()
            .map(|step| step.item.map(|index| (step.tag, index)))
            .collect::<Option<Vec<_>>>()?;
        Some((items, last.tag))
    }
}

impl FromIterator<PathStep> for TagPath {
    fn from_iter<I: IntoIterator<Item = PathStep>>(steps: I) -> Self {
        Self(steps.into_iter().collect())
    }
}

impl fmt::Display for TagPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, step) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(".")?;
            }
            write!(f, "{}", step.tag)?;
            if let Some(item) = step.item {
                write!(f, "[{item}]")?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
