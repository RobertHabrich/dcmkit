//! The layouts of `dcmkit listen --naming`: where under `--output-dir` a received instance is
//! written, as a [`Naming`] policy of `dcmkit_services::storage::Directory`.
//!
//! The values a layout names a directory from come from the peer and are untrusted. Every path
//! is made with [`SafePath`], which refuses what would leave the directory. An AE title is
//! printable ASCII without a backslash (PS3.8 §9.3.2), so it may still hold a separator, a `:`,
//! a space or a dot, none of which a directory name may; it is escaped, deterministically (see
//! [`ae_component`]). A SOP Class or SOP Instance UID that is malformed is refused with a
//! response, and nothing is written.

use std::fmt::Write as _;

use dcmkit_net::dimse::Status;
use dcmkit_net::negotiation::AeTitle;
use dcmkit_services::storage::{Naming, NamingInput, SafePath, SopInstanceUid, StoreResponse};

/// How `--naming` lays the files out under the output directory. An open set: a layout is added
/// as a variant and a name, without changing those that exist.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub(crate) enum Layout {
    /// `<SOP Instance UID>.dcm`: the library's default.
    #[default]
    Flat,
    /// `<SOP Class UID>/<SOP Instance UID>.dcm`.
    SopClass,
    /// `<calling AE title>/<SOP Instance UID>.dcm`.
    CallingAe,
    /// `<called AE title>/<SOP Instance UID>.dcm`.
    CalledAe,
    /// `<calling AE title>/<SOP Class UID>/<SOP Instance UID>.dcm`.
    CallingAeSopClass,
}

impl Layout {
    /// Every layout, with the name `--naming` knows it by.
    pub(crate) const ALL: [(&'static str, Layout); 5] = [
        ("flat", Layout::Flat),
        ("sop-class", Layout::SopClass),
        ("calling-ae", Layout::CallingAe),
        ("called-ae", Layout::CalledAe),
        ("calling-ae-sop-class", Layout::CallingAeSopClass),
    ];

    /// The layout `name` names, or the message of the usage error.
    pub(crate) fn parse(name: &str) -> Result<Self, String> {
        if let Some((_, layout)) = Self::ALL.iter().find(|(known, _)| *known == name) {
            return Ok(*layout);
        }
        let known = Self::ALL.map(|(known, _)| known).join(", ");
        if name.is_empty() {
            Err(format!("--naming needs one of {known}"))
        } else {
            Err(format!("unknown naming layout {name} (one of {known})"))
        }
    }

    /// The name `--naming` knows the layout by.
    pub(crate) fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(_, layout)| *layout == self)
            .map_or("flat", |(name, _)| name)
    }
}

/// The directory name of an AE title.
///
/// Letters, digits, `_` and `-` are kept; every other byte, a space, a dot, a separator, a `:`,
/// any character a file system may not take in a name, becomes `%` and its two hexadecimal
/// digits (upper case). So the result is never `.` or `..`, never ends with a dot or a space,
/// and no two titles give the same name: the escape is reversible. If the result is a name
/// Windows reserves for a device, such as `CON` or `COM1`, its first character is escaped as
/// well (`%43ON`), which no title can give otherwise, as a `%` is always followed by two digits
/// of a byte that was escaped. Titles that differ only in case are different titles (PS3.8
/// §9.3.2), but on a case-insensitive file system they share a directory: the files in it are
/// named by their SOP Instance UIDs, so only the grouping is affected.
///
/// `None` if no safe name results, which cannot happen for an [`AeTitle`] but is not assumed.
fn ae_component(title: &AeTitle) -> Option<String> {
    let mut name = String::new();
    for byte in title.as_str().bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-' {
            name.push(char::from(byte));
        } else {
            // Writing to a String does not fail.
            let _ = write!(name, "%{byte:02X}");
        }
    }
    if SafePath::from_components([name.as_str()]).is_ok() {
        return Some(name);
    }
    let first = name.chars().next()?;
    let escaped = format!("%{:02X}{}", u32::from(first), &name[first.len_utf8()..]);
    SafePath::from_components([escaped.as_str()])
        .is_ok()
        .then_some(escaped)
}

impl Naming for Layout {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        if *self == Layout::Flat {
            return SopInstanceUid.name(input);
        }
        let refused = |status: Status| StoreResponse::from(status);
        let instance = input
            .request
            .sop_instance
            .uid()
            .ok_or_else(|| refused(Status::INVALID_SOP_INSTANCE))?;
        let file_name = format!("{instance}.dcm");
        let ae = |title: &AeTitle| {
            ae_component(title).ok_or_else(|| refused(Status::PROCESSING_FAILURE))
        };
        let sop_class = || {
            input
                .request
                .sop_class
                .uid()
                .map(|uid| uid.as_str().to_owned())
                .ok_or_else(|| refused(Status::PROCESSING_FAILURE))
        };
        let directories = match self {
            Layout::Flat => Vec::new(),
            Layout::SopClass => vec![sop_class()?],
            Layout::CallingAe => vec![ae(&input.calling_ae_title)?],
            Layout::CalledAe => vec![ae(&input.called_ae_title)?],
            Layout::CallingAeSopClass => vec![ae(&input.calling_ae_title)?, sop_class()?],
        };
        SafePath::from_components(
            directories
                .iter()
                .map(String::as_str)
                .chain([file_name.as_str()]),
        )
        .map_err(|_| refused(Status::INVALID_SOP_INSTANCE))
    }
}

#[cfg(test)]
mod tests {
    use super::{AeTitle, Layout, ae_component};

    fn title(text: &str) -> AeTitle {
        AeTitle::new(text).expect("a title")
    }

    #[test]
    fn the_names_round_trip() {
        for (name, layout) in Layout::ALL {
            assert_eq!(Layout::parse(name), Ok(layout));
            assert_eq!(layout.name(), name);
        }
        assert!(Layout::parse("study-series").is_err());
        assert!(Layout::parse("").is_err());
    }

    #[test]
    fn an_ae_title_becomes_a_safe_directory_name() {
        // Covers: REQ-TOOL-0006
        for (given, expected) in [
            ("STORE_SCU", "STORE_SCU"),
            ("my-scu", "my-scu"),
            ("A B", "A%20B"),
            ("..", "%2E%2E"),
            (".", "%2E"),
            ("a/b", "a%2Fb"),
            ("../x", "%2E%2E%2Fx"),
            ("a:b", "a%3Ab"),
            ("a.", "a%2E"),
            ("CON", "%43ON"),
            ("nul", "%6Eul"),
            ("COM1", "%43OM1"),
            ("%41", "%2541"),
            ("a<>|?*\"b", "a%3C%3E%7C%3F%2A%22b"),
        ] {
            assert_eq!(
                ae_component(&title(given)).as_deref(),
                Some(expected),
                "{given}"
            );
        }
    }

    #[test]
    fn titles_give_different_names() {
        // `%41` is the escape of `A`, which is kept, so the title `%41` must not equal `A`.
        let names: Vec<_> = ["A", "%41", "a b", "a%20b", "CON", "%43ON", "a.b", "a%2Eb"]
            .iter()
            .filter_map(|given| ae_component(&title(given)))
            .collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "{names:?}");
    }
}
