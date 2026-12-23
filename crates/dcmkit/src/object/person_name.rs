//! Person Name (PN) values (PS3.5 Table 6.2-1, §6.2.1).

use core::fmt;
use std::borrow::Cow;

use crate::object::text::TextError;

/// A Person Name (PN) value: up to three component groups — alphabetic, ideographic, phonetic —
/// delimited by `=`, each of up to five components delimited by `^` (PS3.5 §6.2.1).
///
/// A group or component that is absent is empty; trailing empty components and groups and their
/// delimiters may be omitted in the text, so `Doe^John` and `Doe^John^^^==` are the same name,
/// and [`Display`] writes the short form.
///
/// The text is expected already decoded from its character set (Specific Character Set decides
/// the repertoire of each group; the delimiters are always ASCII). Borrows from the text when
/// given a `&str`, owns its components when given a `String` — as a value decoded from a
/// single-byte repertoire is — and [`into_owned`](Self::into_owned) converts the former.
///
/// # Examples
/// ```
/// use dcmkit::object::PersonName;
///
/// let name = PersonName::parse("Adams^John Robert Quincy^^Rev.^B.A. M.Div.")?;
/// assert_eq!(name.alphabetic().family(), "Adams");
/// assert_eq!(name.alphabetic().given(), "John Robert Quincy");
/// assert_eq!(name.alphabetic().prefix(), "Rev.");
/// assert!(name.ideographic().is_empty());
///
/// let name = PersonName::parse("Yamada^Tarou=山田^太郎=やまだ^たろう")?;
/// assert_eq!(name.ideographic().family(), "山田");
/// assert_eq!(name.phonetic().given(), "たろう");
/// assert_eq!(name.to_string(), "Yamada^Tarou=山田^太郎=やまだ^たろう");
///
/// assert_eq!(PersonName::parse("Doe^John^^^")?.to_string(), "Doe^John");
/// assert!(PersonName::parse("a^b^c^d^e^f").is_err(), "six components");
/// # Ok::<(), dcmkit::object::TextError>(())
/// ```
///
/// [`Display`]: core::fmt::Display
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct PersonName<'a> {
    alphabetic: NameComponents<'a>,
    ideographic: NameComponents<'a>,
    phonetic: NameComponents<'a>,
}

impl<'a> PersonName<'a> {
    /// Parses the text of a PN value (padding already stripped): a `&str` to borrow from, or an
    /// owned `String`/`Cow` whose components the name then owns.
    ///
    /// Fails with [`TextError::TooManyComponents`] on more than three groups or more than five
    /// components in a group.
    pub fn parse(text: impl Into<Cow<'a, str>>) -> Result<Self, TextError> {
        match text.into() {
            Cow::Borrowed(text) => Self::parse_borrowed(text),
            Cow::Owned(text) => Ok(PersonName::parse_borrowed(&text)?.into_owned()),
        }
    }

    fn parse_borrowed(text: &'a str) -> Result<Self, TextError> {
        let mut groups = text.split('=');
        let alphabetic = NameComponents::parse_group(groups.next().unwrap_or_default())?;
        let ideographic = NameComponents::parse_group(groups.next().unwrap_or_default())?;
        let phonetic = NameComponents::parse_group(groups.next().unwrap_or_default())?;
        if groups.next().is_some() {
            return Err(TextError::TooManyComponents { max: 3 });
        }
        Ok(Self {
            alphabetic,
            ideographic,
            phonetic,
        })
    }

    /// Detaches the name from the text it borrows from, copying its components.
    #[must_use]
    pub fn into_owned(self) -> PersonName<'static> {
        PersonName {
            alphabetic: self.alphabetic.into_owned(),
            ideographic: self.ideographic.into_owned(),
            phonetic: self.phonetic.into_owned(),
        }
    }

    /// Assembles a name from its three component groups; any may be empty.
    #[must_use]
    pub const fn new(
        alphabetic: NameComponents<'a>,
        ideographic: NameComponents<'a>,
        phonetic: NameComponents<'a>,
    ) -> Self {
        Self {
            alphabetic,
            ideographic,
            phonetic,
        }
    }

    /// The first component group: the alphabetic representation.
    #[must_use]
    pub const fn alphabetic(&self) -> &NameComponents<'a> {
        &self.alphabetic
    }

    /// The second component group: the ideographic representation.
    #[must_use]
    pub const fn ideographic(&self) -> &NameComponents<'a> {
        &self.ideographic
    }

    /// The third component group: the phonetic representation.
    #[must_use]
    pub const fn phonetic(&self) -> &NameComponents<'a> {
        &self.phonetic
    }

    /// Returns `true` if every group is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.alphabetic.is_empty() && self.ideographic.is_empty() && self.phonetic.is_empty()
    }
}

impl fmt::Display for PersonName<'_> {
    /// Writes the groups delimited by `=`, omitting trailing empty groups.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let groups = [&self.alphabetic, &self.ideographic, &self.phonetic];
        let present = groups
            .iter()
            .rposition(|g| !g.is_empty())
            .map_or(0, |i| i + 1);
        for (index, group) in groups[..present].iter().enumerate() {
            if index > 0 {
                f.write_str("=")?;
            }
            write!(f, "{group}")?;
        }
        Ok(())
    }
}

/// One component group of a [`PersonName`]: the five components in their standard order
/// (PS3.5 §6.2.1). For veterinary use the first two hold the responsible party and the
/// patient's name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct NameComponents<'a> {
    family: Cow<'a, str>,
    given: Cow<'a, str>,
    middle: Cow<'a, str>,
    prefix: Cow<'a, str>,
    suffix: Cow<'a, str>,
}

impl<'a> NameComponents<'a> {
    /// Assembles a group from its components (`&str` or `String`); any may be empty. Fails with
    /// [`TextError::InvalidCharacter`] if a component contains a delimiter (`^`, `=`, `\`).
    pub fn new(
        family: impl Into<Cow<'a, str>>,
        given: impl Into<Cow<'a, str>>,
        middle: impl Into<Cow<'a, str>>,
        prefix: impl Into<Cow<'a, str>>,
        suffix: impl Into<Cow<'a, str>>,
    ) -> Result<Self, TextError> {
        let group = Self {
            family: family.into(),
            given: given.into(),
            middle: middle.into(),
            prefix: prefix.into(),
            suffix: suffix.into(),
        };
        let mut offset = 0;
        for component in group.components() {
            if let Some(at) = component.find(['^', '=', '\\']) {
                return Err(TextError::InvalidCharacter {
                    offset: offset + at,
                });
            }
            offset += component.len() + 1;
        }
        Ok(group)
    }

    fn parse_group(text: &'a str) -> Result<Self, TextError> {
        let mut components = text.split('^');
        let mut next = || Cow::Borrowed(components.next().unwrap_or_default());
        let group = Self {
            family: next(),
            given: next(),
            middle: next(),
            prefix: next(),
            suffix: next(),
        };
        if components.next().is_some() {
            return Err(TextError::TooManyComponents { max: 5 });
        }
        Ok(group)
    }

    /// Detaches the group from the text it borrows from, copying its components.
    #[must_use]
    pub fn into_owned(self) -> NameComponents<'static> {
        NameComponents {
            family: Cow::Owned(self.family.into_owned()),
            given: Cow::Owned(self.given.into_owned()),
            middle: Cow::Owned(self.middle.into_owned()),
            prefix: Cow::Owned(self.prefix.into_owned()),
            suffix: Cow::Owned(self.suffix.into_owned()),
        }
    }

    /// The family name complex.
    #[must_use]
    pub fn family(&self) -> &str {
        &self.family
    }

    /// The given name complex.
    #[must_use]
    pub fn given(&self) -> &str {
        &self.given
    }

    /// The middle name.
    #[must_use]
    pub fn middle(&self) -> &str {
        &self.middle
    }

    /// The name prefix.
    #[must_use]
    pub fn prefix(&self) -> &str {
        &self.prefix
    }

    /// The name suffix.
    #[must_use]
    pub fn suffix(&self) -> &str {
        &self.suffix
    }

    /// The components in order: family, given, middle, prefix, suffix.
    #[must_use]
    pub fn components(&self) -> [&str; 5] {
        [
            &self.family,
            &self.given,
            &self.middle,
            &self.prefix,
            &self.suffix,
        ]
    }

    /// Returns `true` if every component is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.components().iter().all(|c| c.is_empty())
    }
}

impl fmt::Display for NameComponents<'_> {
    /// Writes the components delimited by `^`, omitting trailing empty components.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let components = self.components();
        let present = components
            .iter()
            .rposition(|c| !c.is_empty())
            .map_or(0, |i| i + 1);
        f.write_str(&components[..present].join("^"))
    }
}

#[cfg(test)]
mod tests {
    use super::{NameComponents, PersonName};
    use crate::object::text::TextError;
    use proptest::prelude::*;

    #[test]
    fn examples_from_the_standard() {
        // Covers: REQ-OBJ-0006 — PS3.5 §6.2.1.1
        let adams = PersonName::parse("Adams^John Robert Quincy^^Rev.^B.A. M.Div.").unwrap();
        assert_eq!(
            adams.alphabetic().components(),
            ["Adams", "John Robert Quincy", "", "Rev.", "B.A. M.Div."]
        );
        let jones =
            PersonName::parse("Morrison-Jones^Susan^^^Ph.D., Chief Executive Officer").unwrap();
        assert_eq!(jones.alphabetic().family(), "Morrison-Jones");
        assert_eq!(
            jones.alphabetic().suffix(),
            "Ph.D., Chief Executive Officer"
        );
        let doe = PersonName::parse("Doe^John").unwrap();
        assert_eq!(doe.alphabetic().components(), ["Doe", "John", "", "", ""]);
        let cat = PersonName::parse("Smith^Fluffy").unwrap();
        assert_eq!(
            (cat.alphabetic().family(), cat.alphabetic().given()),
            ("Smith", "Fluffy")
        );
    }

    #[test]
    fn single_component_is_the_family_name() {
        // Covers: REQ-OBJ-0006
        let name = PersonName::parse("ANONYMOUS").unwrap();
        assert_eq!(name.alphabetic().family(), "ANONYMOUS");
        assert_eq!(name.alphabetic().given(), "");
        assert_eq!(name.to_string(), "ANONYMOUS");
    }

    #[test]
    fn three_component_groups() {
        // Covers: REQ-OBJ-0006
        let name = PersonName::parse("Yamada^Tarou=山田^太郎=やまだ^たろう").unwrap();
        assert_eq!(
            name.alphabetic().components(),
            ["Yamada", "Tarou", "", "", ""]
        );
        assert_eq!(
            name.ideographic().components(),
            ["山田", "太郎", "", "", ""]
        );
        assert_eq!(
            name.phonetic().components(),
            ["やまだ", "たろう", "", "", ""]
        );
    }

    #[test]
    fn absent_and_interior_null_groups() {
        // Covers: REQ-OBJ-0006
        let leading = PersonName::parse("=山田^太郎").unwrap();
        assert!(leading.alphabetic().is_empty());
        assert_eq!(leading.ideographic().family(), "山田");
        assert_eq!(leading.to_string(), "=山田^太郎");

        let interior = PersonName::parse("Yamada==やまだ").unwrap();
        assert!(interior.ideographic().is_empty());
        assert_eq!(interior.phonetic().family(), "やまだ");
        assert_eq!(interior.to_string(), "Yamada==やまだ");

        let trailing = PersonName::parse("Yamada^Tarou==").unwrap();
        assert_eq!(trailing, PersonName::parse("Yamada^Tarou").unwrap());
        assert_eq!(trailing.to_string(), "Yamada^Tarou");
    }

    #[test]
    fn trailing_null_components_are_equivalent_to_omitted_ones() {
        // Covers: REQ-OBJ-0006
        let full = PersonName::parse("Doe^John^^^").unwrap();
        let short = PersonName::parse("Doe^John").unwrap();
        assert_eq!(full, short);
        assert_eq!(full.to_string(), "Doe^John");
        let interior = PersonName::parse("Doe^^Q").unwrap();
        assert_eq!(interior.alphabetic().middle(), "Q");
        assert_eq!(interior.to_string(), "Doe^^Q");
    }

    #[test]
    fn empty_name() {
        // Covers: REQ-OBJ-0006
        let empty = PersonName::parse("").unwrap();
        assert!(empty.is_empty());
        assert_eq!(empty, PersonName::default());
        assert_eq!(empty.to_string(), "");
        assert!(PersonName::parse("^^^^==").unwrap().is_empty());
    }

    #[test]
    fn too_many_components_or_groups() {
        // Covers: REQ-OBJ-0006
        assert_eq!(
            PersonName::parse("a^b^c^d^e^f"),
            Err(TextError::TooManyComponents { max: 5 })
        );
        assert_eq!(
            PersonName::parse("a=b=c=d"),
            Err(TextError::TooManyComponents { max: 3 })
        );
        assert_eq!(
            PersonName::parse("a=b^c^d^e^f^g"),
            Err(TextError::TooManyComponents { max: 5 })
        );
    }

    #[test]
    fn components_may_not_contain_delimiters() {
        // Covers: REQ-OBJ-0006
        assert_eq!(
            NameComponents::new("Doe", "Jo^hn", "", "", ""),
            Err(TextError::InvalidCharacter { offset: 6 })
        );
        assert_eq!(
            NameComponents::new("A=B", "", "", "", ""),
            Err(TextError::InvalidCharacter { offset: 1 })
        );
        assert_eq!(
            NameComponents::new("", "", "", "", "a\\b"),
            Err(TextError::InvalidCharacter { offset: 5 })
        );
        let group = NameComponents::new("Doe", "John", "", "Dr.", "").unwrap();
        assert_eq!(group.to_string(), "Doe^John^^Dr.");
        assert_eq!(
            PersonName::new(group.clone(), NameComponents::default(), group).to_string(),
            "Doe^John^^Dr.==Doe^John^^Dr."
        );
    }

    #[test]
    fn owned_text_gives_an_owned_name() {
        // Covers: REQ-OBJ-0006
        let owned: PersonName<'static> = {
            let decoded = String::from("Müller^Hans=山田^太郎");
            PersonName::parse(decoded).unwrap()
        };
        assert_eq!(owned.alphabetic().family(), "Müller");
        assert_eq!(owned.ideographic().given(), "太郎");
        let borrowed = PersonName::parse("Müller^Hans=山田^太郎").unwrap();
        assert_eq!(owned, borrowed, "ownership does not affect equality");
        assert_eq!(borrowed.clone().into_owned(), owned);
    }

    /// A component: any text without the delimiters, including spaces and non-ASCII.
    fn component() -> impl Strategy<Value = String> {
        prop_oneof![
            2 => Just(String::new()),
            5 => "[^^=\\\\]{1,12}",
        ]
    }

    fn group() -> impl Strategy<Value = [String; 5]> {
        [
            component(),
            component(),
            component(),
            component(),
            component(),
        ]
    }

    fn name() -> impl Strategy<Value = [[String; 5]; 3]> {
        [group(), group(), group()]
    }

    proptest! {
        #[test]
        fn names_round_trip_through_their_canonical_text(parts in name()) {
            // Covers: REQ-OBJ-0006
            let mut groups = parts
                .iter()
                .map(|g| NameComponents::new(&*g[0], &*g[1], &*g[2], &*g[3], &*g[4]).unwrap());
            let name = PersonName::new(
                groups.next().unwrap(),
                groups.next().unwrap(),
                groups.next().unwrap(),
            );
            let text = name.to_string();
            prop_assert!(!text.ends_with(['^', '=']), "canonical text has no trailing delimiters: {}", text);
            let parsed = PersonName::parse(&*text).unwrap();
            prop_assert_eq!(&parsed.to_string(), &text);
            prop_assert_eq!(parsed, name);
        }

        #[test]
        fn any_text_with_few_enough_delimiters_parses(text in "[^\\\\]{0,40}") {
            // Covers: REQ-OBJ-0006
            let groups = text.matches('=').count();
            let carets_ok = text.split('=').all(|g| g.matches('^').count() <= 4);
            let result = PersonName::parse(&*text);
            prop_assert_eq!(result.is_ok(), groups <= 2 && carets_ok, "{}", text);
            if let Ok(name) = result {
                // Re-parsing the canonical form gives the same name.
                let canonical = name.to_string();
                prop_assert_eq!(PersonName::parse(&canonical), Ok(name));
            }
        }
    }
}
