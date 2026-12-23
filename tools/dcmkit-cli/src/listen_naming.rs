//! The layouts of `dcmkit listen --naming`: where under `--output-dir` a received instance is
//! written, as a [`Naming`] policy of `dcmkit::services::storage::Directory`.
//!
//! The values a layout names a directory from come from the peer and are untrusted. Every path
//! is made with [`SafePath`], which refuses what would leave the directory. An AE title is
//! printable ASCII without a backslash (PS3.8 §9.3.2), so it may still hold a separator, a `:`,
//! a space or a dot, none of which a directory name may; it is escaped, deterministically (see
//! [`ae_component`]). Every layout names the file `<SOP Instance UID>.dcm`, as the library's
//! default does: a SOP Instance UID that is malformed (PS3.5 §9.1) but still digits and periods,
//! 64 at most, by its bytes as received (`NamingInput::sop_instance_text`); any other malformed
//! one is refused with Invalid SOP Instance, 0117H. A malformed SOP Class UID is refused with
//! Processing failure, 0110H. Nothing is written then.
//!
//! The layouts `study` and `patient` name a directory from an attribute of the data set, read
//! from its start before the file is named (`Directory::with_attributes`, at most 1 MiB): the
//! Study Instance UID (0020,000D), or the Patient's Name (0010,0010), escaped by
//! [`patient_component`]. Where the attribute is absent, the read was cut short, or the value
//! gives no safe name, the file goes into the directory [`UNSORTED`].

use std::fmt::Write as _;

use dcmkit::core::Tag;
use dcmkit::dictionary::tags;
use dcmkit::net::dimse::Status;
use dcmkit::net::negotiation::AeTitle;
use dcmkit::services::storage::{
    Attributes, Naming, NamingInput, SafePath, SopInstanceUid, StoreResponse,
};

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
    /// `<Study Instance UID>/<SOP Instance UID>.dcm`; `unsorted/` where the study is unknown.
    Study,
    /// `<Patient's Name, escaped>/<SOP Instance UID>.dcm`; `unsorted/` where the name is unknown.
    Patient,
}

/// The directory of an instance whose study or patient is not known: the attribute is absent,
/// the read of the data set's start was cut short, or the value gives no safe name. The name
/// of a patient that would equal it is escaped (see [`patient_component`]); a Study Instance
/// UID is digits and dots.
const UNSORTED: &str = "unsorted";

impl Layout {
    /// Every layout, with the name `--naming` knows it by.
    pub(crate) const ALL: [(&'static str, Layout); 7] = [
        ("flat", Layout::Flat),
        ("sop-class", Layout::SopClass),
        ("calling-ae", Layout::CallingAe),
        ("called-ae", Layout::CalledAe),
        ("calling-ae-sop-class", Layout::CallingAeSopClass),
        ("study", Layout::Study),
        ("patient", Layout::Patient),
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

    /// The top-level tags of the data set the layout names a directory from: none for the layouts
    /// of the request and the association, so that they read nothing of the data set.
    pub(crate) fn attributes(self) -> &'static [Tag] {
        match self {
            Layout::Study => &[tags::STUDY_INSTANCE_UID],
            Layout::Patient => &[tags::PATIENT_NAME],
            _ => &[],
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
    safe_component(escape(title.as_str(), |character| {
        character.is_ascii_alphanumeric()
    }))
}

/// `text` with every character `keep` rejects, and `_` and `-` kept, written as `%` and the two
/// hexadecimal digits (upper case) of each of its UTF-8 bytes.
fn escape(text: &str, keep: impl Fn(char) -> bool) -> String {
    let mut name = String::new();
    for character in text.chars() {
        if keep(character) || character == '_' || character == '-' {
            name.push(character);
        } else {
            let mut buffer = [0; 4];
            for byte in character.encode_utf8(&mut buffer).bytes() {
                // Writing to a String does not fail.
                let _ = write!(name, "%{byte:02X}");
            }
        }
    }
    name
}

/// `name` as a directory name, with its first character escaped if it is not safe as it is
/// (`CON`, which Windows reserves for a device); `None` where it is empty, too long, or still
/// not safe.
fn safe_component(name: String) -> Option<String> {
    if SafePath::from_components([name.as_str()]).is_ok() {
        return Some(name);
    }
    // Only an ASCII first character is escaped as one byte; a name that is unsafe for another
    // reason, too long, has none.
    let first = name.chars().next().filter(char::is_ascii)?;
    let escaped = escape_first(&name, first);
    SafePath::from_components([escaped.as_str()])
        .is_ok()
        .then_some(escaped)
}

/// `name`, which starts with the ASCII character `first`, with it written as `%XX`.
fn escape_first(name: &str, first: char) -> String {
    debug_assert!(first.is_ascii());
    format!("%{:02X}{}", u32::from(first), &name[first.len_utf8()..])
}

/// The directory name of a Patient's Name (0010,0010), as the value arrived (PS3.5 §6.2, the
/// value representation PN: up to three component groups separated by `=`, each of components
/// separated by `^`), decoded by the data set's character set.
///
/// The trailing spaces and NULs (the padding) are cut. Of the rest, the whole value, letters and
/// digits of any script, `_` and `-` are kept; every other character, the `^` and `=` of the
/// value, a space, a dot, a separator, becomes `%` and the two hexadecimal digits (upper case) of
/// each of its UTF-8 bytes. So no two values (padding apart) give the same name: the escape is reversible. That holds on a
/// case-sensitive file system; on one that ignores case, names that differ only in case share a
/// directory. The
/// result is never `.` or `..`, and never ends with a dot or a space. A name Windows reserves for
/// a device (`CON`) has its first character escaped as well (`%43ON`), and so has `unsorted`, in
/// any case (`%75nsorted`): no value gives these names otherwise, as a `%` is always followed by
/// the two digits of a byte that was escaped.
///
/// `None` where the value is blank, or the name is longer than a component may be: the caller
/// uses [`UNSORTED`].
fn patient_component(value: &str) -> Option<String> {
    let value = value.trim_end_matches([' ', '\0']);
    let name = escape(value, char::is_alphanumeric);
    if name.eq_ignore_ascii_case(UNSORTED) {
        let first = name.chars().next()?;
        return safe_component(escape_first(&name, first));
    }
    safe_component(name)
}

impl Naming for Layout {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        if *self == Layout::Flat {
            return SopInstanceUid.name(input);
        }
        let refused = || StoreResponse::from(Status::PROCESSING_FAILURE);
        // The file name of the default naming, `SopInstanceUid`: digits and periods and `.dcm`.
        let file_name = format!("{}.dcm", input.sop_instance_text()?);
        let ae = |title: &AeTitle| ae_component(title).ok_or_else(refused);
        let sop_class = || {
            input
                .request
                .sop_class
                .uid()
                .map(|uid| uid.as_str().to_owned())
                .ok_or_else(refused)
        };
        let directories = match self {
            Layout::Flat => Vec::new(),
            Layout::SopClass => vec![sop_class()?],
            Layout::CallingAe => vec![ae(&input.calling_ae_title)?],
            Layout::CalledAe => vec![ae(&input.called_ae_title)?],
            Layout::CallingAeSopClass => vec![ae(&input.calling_ae_title)?, sop_class()?],
            Layout::Study => vec![study_component(input.attributes)],
            Layout::Patient => vec![
                patient_directory(input.attributes, &file_name)
                    .unwrap_or_else(|| UNSORTED.to_owned()),
            ],
        };
        // Each component is safe, and the whole is shorter than `SafePath::MAX_LEN`: the
        // conversion of the error is never used.
        Ok(SafePath::from_components(
            directories
                .iter()
                .map(String::as_str)
                .chain([file_name.as_str()]),
        )?)
    }
}

/// The directory of the Study Instance UID, [`UNSORTED`] where the read was cut short or the
/// UID is absent or not well-formed (PS3.5 §9.1), which a path cannot be made of.
fn study_component(attributes: &Attributes) -> String {
    if attributes.cut_short().is_some() {
        return UNSORTED.to_owned();
    }
    attributes
        .uid(tags::STUDY_INSTANCE_UID)
        .map_or_else(|| UNSORTED.to_owned(), |uid| uid.as_str().to_owned())
}

/// The directory of the Patient's Name, if there is one that makes a safe path with `file_name`.
fn patient_directory(attributes: &Attributes, file_name: &str) -> Option<String> {
    if attributes.cut_short().is_some() {
        return None;
    }
    let directory = patient_component(&attributes.text(tags::PATIENT_NAME)?)?;
    // The whole path is bounded, too.
    SafePath::from_components([directory.as_str(), file_name])
        .is_ok()
        .then_some(directory)
}

#[cfg(test)]
mod tests {
    use super::{AeTitle, Layout, ae_component, patient_component};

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

    #[test]
    fn a_patient_name_becomes_a_safe_directory_name() {
        // Covers: REQ-TOOL-0006
        for (given, expected) in [
            ("Doe^John", Some("Doe%5EJohn")),
            ("Doe^John  ", Some("Doe%5EJohn")),
            ("Doe^John\0", Some("Doe%5EJohn")),
            (
                "Doe^John=\u{5c71}\u{7530}^\u{592a}\u{90ce}",
                Some("Doe%5EJohn%3D\u{5c71}\u{7530}%5E\u{592a}\u{90ce}"),
            ),
            ("M\u{fc}ller^J\u{f6}rg", Some("M\u{fc}ller%5EJ\u{f6}rg")),
            ("a b", Some("a%20b")),
            ("..", Some("%2E%2E")),
            (".", Some("%2E")),
            ("../x", Some("%2E%2E%2Fx")),
            ("a\\b", Some("a%5Cb")),
            ("a.", Some("a%2E")),
            ("CON", Some("%43ON")),
            ("com1", Some("%63om1")),
            ("unsorted", Some("%75nsorted")),
            ("Unsorted", Some("%55nsorted")),
            ("%75nsorted", Some("%2575nsorted")),
            ("\u{1f600}", Some("%F0%9F%98%80")),
            ("", None),
            ("   ", None),
        ] {
            assert_eq!(patient_component(given).as_deref(), expected, "{given:?}");
        }
        // Too long for a component: the fallback folder.
        assert_eq!(patient_component(&"\u{5c71}".repeat(100)), None);
    }

    #[test]
    fn patient_names_give_different_directories() {
        let names: Vec<_> = [
            "A",
            "%41",
            "a b",
            "a%20b",
            "CON",
            "%43ON",
            "a^b",
            "a%5Eb",
            "a=b",
            "unsorted",
            "%75nsorted",
            "\u{e9}",
            "e\u{301}",
        ]
        .iter()
        .filter_map(|given| patient_component(given))
        .collect();
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "{names:?}");
        assert!(
            names
                .iter()
                .all(|name| !name.eq_ignore_ascii_case("unsorted"))
        );
    }

    #[test]
    fn the_layouts_ask_for_the_attributes_they_name_from() {
        use dcmkit::dictionary::tags;
        assert_eq!(Layout::Study.attributes(), [tags::STUDY_INSTANCE_UID]);
        assert_eq!(Layout::Patient.attributes(), [tags::PATIENT_NAME]);
        for layout in [
            Layout::Flat,
            Layout::SopClass,
            Layout::CallingAe,
            Layout::CalledAe,
            Layout::CallingAeSopClass,
        ] {
            assert!(layout.attributes().is_empty());
        }
    }
}
