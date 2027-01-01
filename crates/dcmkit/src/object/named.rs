//! How messages name an attribute.

use std::fmt;

use crate::core::Tag;
use crate::dictionary;

/// An attribute as messages name it: `Number of Frames (0028,0008)`, or just the tag where the
/// dictionary has no name for it.
pub(crate) struct Named(pub(crate) Tag);

impl fmt::Display for Named {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(entry) = dictionary::get(self.0) {
            write!(f, "{} ", entry.name)?;
        }
        write!(f, "{}", self.0)
    }
}
