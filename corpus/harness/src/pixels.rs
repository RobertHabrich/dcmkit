//! The pixel descriptions of the corpus files (REQ-CODEC-0001): every data set of a file that
//! holds pixel data, at any depth, gives a [`PixelDescription`], from its own attributes, or an
//! error the file's entry states, `expect.pixels = { error = "Missing", why = "…" }`, by the
//! variant of [`PixelDescriptionError`] ([`Failure`]).
//!
//! The key names one variant, so every image of the file that has no description must fail with
//! that one. A file with images that fail in different ways cannot be stated, and fails the run
//! with all of them listed: one hidden behind the other would go unseen when it changes. No file
//! of the public corpus is one.

use std::collections::BTreeMap;

use dcmkit::codecs::{PixelDescription, PixelDescriptionError};
use dcmkit::core::Tag;
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, PathStep, TagPath, Value};

use crate::manifest::{Entry, ParseExpect};

/// The elements that hold pixel data (PS3.5 §8.2).
const PIXEL_DATA: [Tag; 3] = [
    tags::FLOAT_PIXEL_DATA,
    tags::DOUBLE_FLOAT_PIXEL_DATA,
    tags::PIXEL_DATA,
];

/// How many of a file's images a line or a problem lists.
const SHOWN: usize = 5;

/// Why an image has no description: the variant of the [`PixelDescriptionError`], as a manifest
/// entry's `expect.pixels.error` names it ([`Failure::name`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    /// [`PixelDescriptionError::Missing`].
    Missing,
    /// [`PixelDescriptionError::Unread`].
    Unread,
    /// [`PixelDescriptionError::Value`].
    Value,
    /// [`PixelDescriptionError::SeveralPixelData`].
    SeveralPixelData,
    /// [`PixelDescriptionError::BitsAllocated`].
    BitsAllocated,
    /// [`PixelDescriptionError::BitsStored`].
    BitsStored,
    /// [`PixelDescriptionError::HighBit`].
    HighBit,
    /// [`PixelDescriptionError::SamplesPerPixel`].
    SamplesPerPixel,
    /// [`PixelDescriptionError::TooLarge`].
    TooLarge,
}

impl Failure {
    /// Every failure, each once.
    pub const ALL: [Self; 9] = [
        Self::Missing,
        Self::Unread,
        Self::Value,
        Self::SeveralPixelData,
        Self::BitsAllocated,
        Self::BitsStored,
        Self::HighBit,
        Self::SamplesPerPixel,
        Self::TooLarge,
    ];

    /// The name of the failure, as the manifest writes it: the variant of
    /// [`PixelDescriptionError`].
    pub fn name(self) -> &'static str {
        match self {
            Self::Missing => "Missing",
            Self::Unread => "Unread",
            Self::Value => "Value",
            Self::SeveralPixelData => "SeveralPixelData",
            Self::BitsAllocated => "BitsAllocated",
            Self::BitsStored => "BitsStored",
            Self::HighBit => "HighBit",
            Self::SamplesPerPixel => "SamplesPerPixel",
            Self::TooLarge => "TooLarge",
        }
    }

    /// The failure `error` is. `None` for `NoNativeSize`, which is no error of a description, and
    /// for a variant of [`PixelDescriptionError`] added since: the enum is `#[non_exhaustive]`, so
    /// the compiler asks for this arm. A run in which it is met fails, whatever the entry says.
    pub fn of(error: &PixelDescriptionError) -> Option<Self> {
        Some(match error {
            PixelDescriptionError::Missing { .. } => Self::Missing,
            PixelDescriptionError::Unread { .. } => Self::Unread,
            PixelDescriptionError::Value { .. } => Self::Value,
            PixelDescriptionError::SeveralPixelData { .. } => Self::SeveralPixelData,
            PixelDescriptionError::BitsAllocated { .. } => Self::BitsAllocated,
            PixelDescriptionError::BitsStored { .. } => Self::BitsStored,
            PixelDescriptionError::HighBit { .. } => Self::HighBit,
            PixelDescriptionError::SamplesPerPixel { .. } => Self::SamplesPerPixel,
            PixelDescriptionError::TooLarge { .. } => Self::TooLarge,
            _ => return None,
        })
    }
}

impl TryFrom<String> for Failure {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|failure| failure.name() == name)
            .ok_or_else(|| {
                format!(
                    "{name:?} is no error of a pixel description: one of {}",
                    Self::ALL.map(Self::name).join(", ")
                )
            })
    }
}

impl<'de> serde::Deserialize<'de> for Failure {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Self::try_from(name).map_err(serde::de::Error::custom)
    }
}

/// An image without a description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failed {
    /// The path of the item that holds its pixel data; empty for the data set itself.
    path: TagPath,
    error: PixelDescriptionError,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.path.is_empty() {
            f.write_str("data set: ")?;
        } else {
            write!(f, "item {}: ", self.path)?;
        }
        let name = Failure::of(&self.error).map_or("?", Failure::name);
        write!(f, "{name}: {}", self.error)
    }
}

/// What the images of one file came to.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Findings {
    /// The data sets that hold pixel data and have a description.
    described: usize,
    /// Those that have none: the data set itself first, then the items in the order of the file.
    failed: Vec<Failed>,
}

/// Describes every image of the data set of a file, `dataset`, at any depth.
pub fn run(dataset: &Dataset<'_>) -> Findings {
    let mut findings = Findings::default();
    describe(dataset, &mut TagPath::default(), &mut findings);
    findings
}

fn describe(dataset: &Dataset<'_>, path: &mut TagPath, findings: &mut Findings) {
    // Covers: REQ-CODEC-0001
    if PIXEL_DATA.iter().any(|tag| dataset.get(*tag).is_some()) {
        match PixelDescription::of(dataset) {
            Ok(_) => findings.described += 1,
            Err(error) => findings.failed.push(Failed {
                path: path.clone(),
                error,
            }),
        }
    }
    for element in dataset.iter() {
        if let Value::Sequence(items) = &element.value {
            for (index, item) in items.iter().enumerate() {
                path.push(PathStep::item(element.tag, index));
                describe(item, path, findings);
                path.pop();
            }
        }
    }
}

impl Findings {
    /// The failure an entry states for the file, as `scan` drafts it, with the reason: that of the
    /// first image without a description. `None` where every image has one.
    pub fn draft(&self) -> Option<(Failure, String)> {
        let failure = Failure::of(&self.failed.first()?.error)?;
        Some((failure, self.list()))
    }

    /// For `--report`: how many images are described, and each that is not.
    pub fn describe(&self) -> String {
        match (self.described, self.failed.len()) {
            (0, 0) => "no pixel data".to_owned(),
            (described, 0) => format!("{described} described"),
            (described, failed) => {
                format!("{described} described, {failed} not: {}", self.list())
            }
        }
    }

    /// The images without a description, the first few of them.
    fn list(&self) -> String {
        let mut list: Vec<String> = self
            .failed
            .iter()
            .take(SHOWN)
            .map(ToString::to_string)
            .collect();
        if self.failed.len() > SHOWN {
            list.push(format!("... {} more", self.failed.len() - SHOWN));
        }
        list.join("; ")
    }

    /// What is wrong with the findings against the entry's `expect.pixels`.
    fn problem(&self, entry: &Entry) -> Option<String> {
        let Some(expected) = entry.expect.pixels.as_ref().map(|pixels| pixels.error) else {
            return (!self.failed.is_empty()).then(|| {
                format!(
                    "pixels: no description, and expect.pixels states none: {}",
                    self.list()
                )
            });
        };
        if self.failed.is_empty() {
            return Some(format!(
                "pixels: {}, but expect.pixels states {}; remove it",
                self.describe(),
                expected.name()
            ));
        }
        let others: Vec<String> = self
            .failed
            .iter()
            .filter(|failed| Failure::of(&failed.error) != Some(expected))
            .take(SHOWN)
            .map(ToString::to_string)
            .collect();
        (!others.is_empty()).then(|| {
            format!(
                "pixels: not {}, the one error expect.pixels states for the images without a \
                 description: {}",
                expected.name(),
                others.join("; ")
            )
        })
    }
}

/// The counts of a run, for its summary.
#[derive(Default)]
pub struct Tally {
    /// Files that hold pixel data.
    files: usize,
    described: usize,
    /// The files each failure is found in.
    failed: BTreeMap<&'static str, usize>,
}

impl Tally {
    /// Counts what the images of `entry`'s file came to, and returns what is wrong with it.
    pub fn check(&mut self, entry: &Entry, findings: &Findings) -> Option<String> {
        if findings.described > 0 || !findings.failed.is_empty() {
            self.files += 1;
        }
        self.described += findings.described;
        let mut names: Vec<&str> = findings
            .failed
            .iter()
            .map(|failed| Failure::of(&failed.error).map_or("?", Failure::name))
            .collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            *self.failed.entry(name).or_default() += 1;
        }
        findings.problem(entry)
    }

    pub fn print(&self) {
        let failed: Vec<String> = self
            .failed
            .iter()
            .map(|(name, files)| format!("{name} {files}"))
            .collect();
        println!(
            "pixel data (REQ-CODEC-0001): {} image(s) described, items included, in {} file(s) \
             that hold any; files with an image that has no description (expect.pixels): {}",
            self.described,
            self.files,
            if failed.is_empty() {
                "none".to_owned()
            } else {
                failed.join(", ")
            }
        );
    }

    /// What is wrong with a run over the whole corpus: no image described, or none refused, so
    /// that one of the two is checked by nothing.
    pub fn vacuous(&self) -> Vec<String> {
        if self.described == 0 || self.failed.is_empty() {
            vec![format!(
                "pixels: {} image(s) described and {} kind(s) of failure: each needs one",
                self.described,
                self.failed.len()
            )]
        } else {
            Vec::new()
        }
    }
}

/// What is wrong with `entry`'s `expect.pixels` itself, if it has one.
pub fn expectation_problem(entry: &Entry) -> Option<&'static str> {
    let expected = entry.expect.pixels.as_ref()?;
    if expected.why.trim().is_empty() {
        return Some("expect.pixels must say why");
    }
    matches!(entry.expect.parse, ParseExpect::Error { .. })
        .then_some("expect.pixels is for a file that parses")
}

#[cfg(test)]
mod tests {
    use dcmkit::codecs::{PhotometricInterpretation, PixelDescriptionError};
    use dcmkit::core::Vr;
    use dcmkit::dictionary::tags;
    use dcmkit::object::{DataElement, Dataset};

    use super::{Failure, Findings, Tally, run};
    use crate::manifest::{Entry, Manifest};

    /// An image with a description, and its pixel data.
    fn image() -> Dataset<'static> {
        let mut set = Dataset::new();
        for (tag, value) in [
            (tags::SAMPLES_PER_PIXEL, 1),
            (tags::ROWS, 2),
            (tags::COLUMNS, 2),
            (tags::BITS_ALLOCATED, 8),
            (tags::BITS_STORED, 8),
            (tags::HIGH_BIT, 7),
            (tags::PIXEL_REPRESENTATION, 0),
        ] {
            set.set_u16s(tag, &[value]).expect("US");
        }
        set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
            .expect("CS");
        set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 4]));
        set
    }

    fn missing() -> Dataset<'static> {
        let mut set = image();
        set.remove(tags::SAMPLES_PER_PIXEL);
        set
    }

    fn contradiction() -> Dataset<'static> {
        let mut set = image();
        set.set_u16s(tags::BITS_ALLOCATED, &[12]).expect("US");
        set
    }

    /// `set` with `icons` as the items of an Icon Image Sequence, in an item of another sequence.
    fn with_icons(mut set: Dataset<'static>, icons: Vec<Dataset<'static>>) -> Dataset<'static> {
        let mut item = Dataset::new();
        item.set_sequence(tags::ICON_IMAGE_SEQUENCE, icons)
            .expect("SQ");
        set.set_sequence(tags::REFERENCED_IMAGE_SEQUENCE, vec![item])
            .expect("SQ");
        set
    }

    fn entry(expect: &str) -> Entry {
        let text = format!(
            "schema = {}\n[[file]]\nid = \"a\"\npath = \"a\"\nsha256 = \"{}\"\nclass = \"good\"\n\
             transfer_syntax = \"ExplicitVRLittleEndian\"\nexpect = {{ parse = \"ok\"{expect} }}\n",
            crate::manifest::SCHEMA,
            "a".repeat(64)
        );
        Manifest::parse(&text, true).expect("valid").files.remove(0)
    }

    fn problem(expect: &str, findings: &Findings) -> Option<String> {
        Tally::default().check(&entry(expect), findings)
    }

    const MISSING: &str = r#", pixels = { error = "Missing", why = "x" }"#;

    #[test]
    fn every_image_at_any_depth_is_described_by_its_own_attributes() {
        let findings = run(&with_icons(image(), vec![image(), image()]));
        assert_eq!((findings.described, findings.failed.len()), (3, 0));
        assert_eq!(findings.describe(), "3 described");
        assert_eq!(problem("", &findings), None);
        assert_eq!(findings.draft(), None);

        let findings = run(&with_icons(image(), vec![image(), missing()]));
        assert_eq!(
            findings.describe(),
            "2 described, 1 not: item (0008,1140)[0].(0088,0200)[1]: Missing: Samples per Pixel \
             (0028,0002) is missing or empty"
        );

        // Without pixel data there is nothing to describe, whatever the attributes are.
        let mut none = missing();
        none.remove(tags::PIXEL_DATA);
        let findings = run(&none);
        assert_eq!(findings.describe(), "no pixel data");
        assert_eq!(problem("", &findings), None);
    }

    #[test]
    fn a_failure_is_stated_with_its_variant_or_fails_the_run() {
        let failed = run(&missing());
        assert_eq!(problem(MISSING, &failed), None);
        let err = problem("", &failed).expect("not stated");
        assert!(
            err.contains("data set: Missing: Samples per Pixel"),
            "{err}"
        );
        let err = problem(MISSING, &run(&contradiction())).expect("another");
        assert!(err.contains("not Missing"), "{err}");
        assert!(err.contains("BitsAllocated: Bits Allocated"), "{err}");

        // A statement that no longer holds.
        let err = problem(MISSING, &run(&image())).expect("described");
        assert!(
            err.contains("1 described") && err.contains("remove it"),
            "{err}"
        );
        let err = problem(MISSING, &run(&Dataset::new())).expect("nothing to describe");
        assert!(err.contains("no pixel data"), "{err}");
    }

    /// The key names one variant, and every image without a description must fail with it.
    #[test]
    fn a_second_way_to_fail_is_not_hidden_by_the_first() {
        let same = run(&with_icons(missing(), vec![missing(), image()]));
        assert_eq!(problem(MISSING, &same), None);

        let two = run(&with_icons(missing(), vec![contradiction()]));
        let (failure, why) = two.draft().expect("two failures");
        assert_eq!(failure, Failure::Missing, "the data set's own");
        assert!(why.contains("data set: Missing"), "{why}");
        assert!(why.contains("(0088,0200)[0]: BitsAllocated"), "{why}");
        for expect in [
            MISSING,
            r#", pixels = { error = "BitsAllocated", why = "x" }"#,
        ] {
            assert!(problem(expect, &two).is_some(), "{expect}");
        }
    }

    #[test]
    fn each_failure_has_the_name_of_its_variant() {
        let tag = tags::ROWS;
        let errors = [
            PixelDescriptionError::Missing { tag },
            PixelDescriptionError::Unread { tag },
            PixelDescriptionError::Value {
                tag,
                source: dcmkit::codecs::AttributeError::NotAllowed { value: 0 },
            },
            PixelDescriptionError::SeveralPixelData {
                first: tags::FLOAT_PIXEL_DATA,
                second: tags::PIXEL_DATA,
            },
            PixelDescriptionError::BitsAllocated {
                bits_allocated: 12,
                pixel_data: tags::PIXEL_DATA,
            },
            PixelDescriptionError::BitsStored {
                bits_stored: 9,
                bits_allocated: 8,
            },
            PixelDescriptionError::HighBit {
                high_bit: 8,
                bits_stored: 8,
                bits_allocated: 8,
            },
            PixelDescriptionError::SamplesPerPixel {
                samples_per_pixel: 2,
                photometric_interpretation: PhotometricInterpretation::Rgb,
            },
            PixelDescriptionError::TooLarge {
                rows: 1,
                columns: 1,
                samples_per_pixel: 1,
                bits_allocated: 8,
                number_of_frames: 1,
            },
        ];
        assert_eq!(errors.len(), Failure::ALL.len());
        for (error, failure) in errors.iter().zip(Failure::ALL) {
            assert_eq!(Failure::of(error), Some(failure));
            assert!(
                format!("{error:?}").starts_with(failure.name()),
                "{error:?}"
            );
            assert_eq!(Failure::try_from(failure.name().to_owned()), Ok(failure));
        }
        let err = Failure::try_from("NoNativeSize".to_owned()).unwrap_err();
        assert!(err.contains("one of Missing, Unread"), "{err}");
    }

    #[test]
    fn a_run_without_a_described_or_a_failed_image_checks_nothing() {
        let mut tally = Tally::default();
        tally.check(&entry(""), &run(&image()));
        assert_eq!(tally.vacuous().len(), 1);
        tally.check(&entry(MISSING), &run(&missing()));
        assert!(tally.vacuous().is_empty());
    }
}
