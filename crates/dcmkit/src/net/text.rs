//! What a peer sends as text, for messages.

use std::fmt;

/// Received bytes that should be text, for a message: quoted, escaped, and cut off, as a peer can
/// send any number of them.
pub(in crate::net) struct Text<'a>(pub(in crate::net) &'a [u8]);

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.split_at_checked(64) {
            Some((shown, rest)) if !rest.is_empty() => {
                write!(
                    f,
                    "\"{}\"... ({} bytes)",
                    shown.escape_ascii(),
                    self.0.len()
                )
            }
            _ => write!(f, "\"{}\"", self.0.escape_ascii()),
        }
    }
}
