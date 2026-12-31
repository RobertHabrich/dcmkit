//! The images of the corpus rendered for display (REQ-CODEC-0012).
//!
//! Each data set of a file that holds pixel data, items included, whose frames the library decodes
//! is rendered: its first frame, the one in the middle and the last. One of grayscale is as it comes
//! ([`Voi::Default`]), with every window and VOI LUT the data set has for the frame, and over the
//! values of the frame; one of color is once, as none of these has an effect on it. None may give an
//! error, and what is wrong with the attributes is counted. What the pixels should be is for the unit
//! tests, which work it out from the standard. A frame that cannot be had is not for this check
//! either: `pixels` compares that with the manifest.
//!
//! The one exception is an image of `PALETTE COLOR` whose tables are segmented, which the library does
//! not read. The files of the public corpus with one are [`SEGMENTED`]: it is a problem if one of them
//! has no such image, and if another file has.

use std::collections::BTreeMap;

use dcmkit::codecs::{
    AppliedVoi, CodecRegistry, ImageFrames, PhotometricInterpretation, RenderError, RenderIssue,
    Rendered, Renderer, Voi,
};
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, DicomFile, Value};

/// The files of the public corpus with an image that has segmented palettes and no others.
const SEGMENTED: [&str; 3] = [
    "gdcm/gdcm-US-ALOKA-16.dcm",
    "pydicom-data/gdcm-US-ALOKA-16.dcm",
    "pydicom-data/gdcm-US-ALOKA-16_big.dcm",
];

/// What rendering the images of a file came to.
#[derive(Debug, Default)]
pub struct Findings {
    /// The images rendered, icons included.
    images: usize,
    /// Their pictures, one for each frame, and for grayscale for each VOI LUT step.
    pictures: usize,
    /// The images of color among them, by the Photometric Interpretation of the first frame.
    color: BTreeMap<String, usize>,
    /// The images with segmented palettes, which are not rendered.
    segmented: usize,
    /// What the default came to for the first frame of each grayscale image.
    defaults: BTreeMap<&'static str, usize>,
    /// What is wrong with the attributes of the first frame of each image, each text once.
    issues: Vec<String>,
    pub problems: Vec<String>,
}

/// What a run over several files came to.
#[derive(Debug, Default)]
pub struct Tally {
    images: usize,
    pictures: usize,
    color: BTreeMap<String, usize>,
    segmented: usize,
    defaults: BTreeMap<&'static str, usize>,
    /// The files with an image that has something wrong with it.
    with_issues: usize,
}

/// Renders the images of `file`, which is the file `id` of the public corpus, or one of a local
/// collection.
pub fn run(file: &DicomFile<'_>, id: Option<&str>) -> Findings {
    let mut findings = Findings::default();
    let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    let codecs = CodecRegistry::new();
    walk(&file.dataset, &mut |dataset| {
        findings.add(dataset, syntax, &codecs);
    });
    // No entry can state this of a file in a local collection.
    if let Some(id) = id {
        let expected = SEGMENTED.contains(&id);
        if expected && findings.segmented == 0 {
            let problem = "no image of it has segmented palettes only, as `render::SEGMENTED` says";
            findings.problems.push(problem.to_owned());
        } else if !expected && findings.segmented > 0 {
            let problem = "it has an image with segmented palettes, which are not read, and is not \
                           in `render::SEGMENTED`";
            findings.problems.push(problem.to_owned());
        }
    }
    findings
}

/// Calls `with` with `dataset` and each item in it, at any depth.
fn walk(dataset: &Dataset<'_>, with: &mut impl FnMut(&Dataset<'_>)) {
    with(dataset);
    for element in dataset.iter() {
        if let Value::Sequence(items) = &element.value {
            for item in items {
                walk(item, with);
            }
        }
    }
}

impl Findings {
    fn add(&mut self, dataset: &Dataset<'_>, syntax: &str, codecs: &CodecRegistry) {
        let held = [
            tags::PIXEL_DATA,
            tags::FLOAT_PIXEL_DATA,
            tags::DOUBLE_FLOAT_PIXEL_DATA,
        ];
        if !held.iter().any(|tag| dataset.get(*tag).is_some()) {
            return;
        }
        let Ok(frames) = ImageFrames::of_item(dataset, syntax, codecs) else {
            return;
        };
        let renderer = Renderer::of(dataset);
        let mut shown = vec![0, frames.len() / 2, frames.len() - 1];
        shown.dedup();
        for index in shown {
            let Ok(frame) = frames.get(index) else {
                continue;
            };
            let windows = renderer.windows(index);
            let luts = renderer.voi_luts(index);
            // Of color, there is one picture.
            let interpretation = frame.description().photometric_interpretation();
            let over_values = Some(Voi::Values).filter(|_| is_gray(interpretation));
            let steps = [Voi::Default]
                .into_iter()
                .chain(over_values)
                .chain(windows.map(|window| Voi::WindowAt(window.index())))
                .chain(luts.map(|lut| Voi::LutAt(lut.index())));
            for voi in steps {
                match renderer.render(&frame, &voi) {
                    Ok(picture) => {
                        let first = index == 0 && voi == Voi::Default;
                        self.count(&picture, interpretation, first);
                    }
                    Err(RenderError::NoPalette {
                        segmented: true, ..
                    }) => {
                        // It is so for all frames.
                        self.segmented += 1;
                        return;
                    }
                    Err(error) => {
                        let problem = format!("frame {index} is not rendered by {voi:?}: {error}");
                        self.problems.push(problem);
                    }
                }
            }
        }
    }

    /// Counts a picture, and the image if it is the first of it.
    fn count(
        &mut self,
        picture: &Rendered,
        interpretation: &PhotometricInterpretation,
        first: bool,
    ) {
        self.pictures += 1;
        if !first {
            return;
        }
        self.images += 1;
        if let Some(voi) = picture.applied().voi() {
            let step = match voi {
                AppliedVoi::WindowAt { .. } => "a window of the data set",
                AppliedVoi::LutAt { .. } => "a VOI LUT",
                AppliedVoi::Values(Some(_)) => "the values of the frame",
                AppliedVoi::Values(None) => "no value at all",
                AppliedVoi::FullRange(_) => "the full range",
                _ => "something else",
            };
            *self.defaults.entry(step).or_default() += 1;
        } else {
            let color = self.color.entry(interpretation.to_string());
            *color.or_default() += 1;
        }
        for issue in picture
            .applied()
            .issues()
            .iter()
            .map(RenderIssue::to_string)
        {
            if !self.issues.contains(&issue) {
                self.issues.push(issue);
            }
        }
    }

    /// For `--report`.
    pub fn describe(&self) -> String {
        let mut parts = vec![format!(
            "{} image(s) in {} picture(s)",
            self.images, self.pictures
        )];
        parts.extend(self.defaults.keys().map(|step| format!("by {step}")));
        parts.extend(self.color.keys().cloned());
        if self.segmented > 0 {
            parts.push(format!(
                "{} with segmented palettes not rendered",
                self.segmented
            ));
        }
        parts.extend(self.issues.iter().cloned());
        parts.extend(self.problems.iter().cloned());
        parts.join(", ")
    }
}

impl Tally {
    pub fn count(&mut self, findings: &Findings) {
        self.images += findings.images;
        self.pictures += findings.pictures;
        self.segmented += findings.segmented;
        for (interpretation, count) in &findings.color {
            *self.color.entry(interpretation.clone()).or_default() += count;
        }
        for (step, count) in &findings.defaults {
            *self.defaults.entry(step).or_default() += count;
        }
        self.with_issues += usize::from(!findings.issues.is_empty());
    }

    pub fn print(&self) {
        let defaults: Vec<String> = self
            .defaults
            .iter()
            .map(|(step, count)| format!("{count} by {step}"))
            .collect();
        let color: Vec<String> = self
            .color
            .iter()
            .map(|(interpretation, count)| format!("{count} of {interpretation}"))
            .collect();
        println!(
            "corpus: {} image(s) rendered in {} picture(s): {} of grayscale, by default {}; {} of \
             color, {}; {} file(s) with an attribute that contradicts another or cannot be used; {} \
             image(s) with segmented palettes not rendered",
            self.images,
            self.pictures,
            self.defaults.values().sum::<usize>(),
            defaults.join(", "),
            self.color.values().sum::<usize>(),
            color.join(", "),
            self.with_issues,
            self.segmented
        );
    }

    /// What a run over the whole corpus did not meet, so that it checked nothing of it.
    pub fn vacuous(&self) -> Vec<String> {
        let steps = [
            "a window of the data set",
            "a VOI LUT",
            "the values of the frame",
            "the full range",
        ]
        .into_iter()
        .filter(|step| !self.defaults.contains_key(step))
        .map(|step| format!("no image was rendered by {step}"));
        let color = ["PALETTE COLOR", "RGB", "YBR_FULL", "YBR_FULL_422"]
            .into_iter()
            .filter(|interpretation| !self.color.contains_key(*interpretation))
            .map(|interpretation| format!("no image of {interpretation} was rendered"));
        steps.chain(color).collect()
    }
}

/// Whether a frame that is rendered is one of grayscale: it has one sample per pixel, and no palette.
fn is_gray(interpretation: &PhotometricInterpretation) -> bool {
    use PhotometricInterpretation::{Monochrome1, Monochrome2, Other};
    matches!(interpretation, Monochrome1 | Monochrome2 | Other(_))
}
