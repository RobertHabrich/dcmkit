//! The grayscale images of the corpus rendered for display (REQ-CODEC-0012).
//!
//! Each data set of a file that holds pixel data, items included, whose frames the library decodes
//! and that is one of grayscale is rendered: its first frame, the one in the middle and the last,
//! as it comes ([`Voi::Default`]), with every window and VOI LUT the data set has for the frame, and
//! over the values of the frame. None may give an error, and what is wrong with the attributes is
//! counted. What the pixels should be is for the unit tests, which work it out from the standard. A
//! frame that cannot be had is not for this check either: `pixels` compares that with the manifest.

use std::collections::BTreeMap;

use dcmkit::codecs::{
    AppliedVoi, CodecRegistry, ImageFrames, RenderError, RenderIssue, Rendered, Renderer, Voi,
};
use dcmkit::dictionary::tags;
use dcmkit::object::{Dataset, DicomFile, Value};

/// What rendering the images of a file came to.
#[derive(Debug, Default)]
pub struct Findings {
    /// The grayscale images rendered, icons included.
    images: usize,
    /// Their pictures, one for each frame and VOI LUT step.
    pictures: usize,
    /// The images of color, which are left out.
    color: usize,
    /// What the default came to for the first frame of each image.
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
    color: usize,
    defaults: BTreeMap<&'static str, usize>,
    /// The files with an image that has something wrong with it.
    with_issues: usize,
}

/// Renders the images of `file`.
pub fn run(file: &DicomFile<'_>) -> Findings {
    let mut findings = Findings::default();
    let syntax = file.meta.transfer_syntax_uid().unwrap_or_default();
    let codecs = CodecRegistry::new();
    walk(&file.dataset, &mut |dataset| {
        findings.add(dataset, syntax, &codecs);
    });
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
        let Ok(frames) = ImageFrames::of(dataset, syntax, codecs) else {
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
            let steps = [Voi::Default, Voi::Values]
                .into_iter()
                .chain(windows.map(|window| Voi::WindowAt(window.index())))
                .chain(luts.map(|lut| Voi::LutAt(lut.index())));
            for voi in steps {
                match renderer.render(&frame, &voi) {
                    Ok(picture) if picture.applied().voi().is_some() => {
                        self.count(&picture, index == 0 && voi == Voi::Default);
                    }
                    Ok(_) | Err(RenderError::NoPalette { .. }) => {
                        self.color += usize::from(index == 0);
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
    fn count(&mut self, picture: &Rendered, first: bool) {
        self.pictures += 1;
        if !first {
            return;
        }
        self.images += 1;
        let step = match picture.applied().voi() {
            Some(AppliedVoi::WindowAt { .. }) => "a window of the data set",
            Some(AppliedVoi::LutAt { .. }) => "a VOI LUT",
            Some(AppliedVoi::Values(Some(_))) => "the values of the frame",
            Some(AppliedVoi::Values(None)) => "no value at all",
            Some(AppliedVoi::FullRange(_)) => "the full range",
            _ => "something else",
        };
        *self.defaults.entry(step).or_default() += 1;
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
            "{} grayscale in {} picture(s)",
            self.images, self.pictures
        )];
        parts.extend(self.defaults.keys().map(|step| format!("by {step}")));
        if self.color > 0 {
            parts.push(format!("{} of color left out", self.color));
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
        self.color += findings.color;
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
        println!(
            "corpus: {} grayscale image(s) rendered in {} picture(s), by default {}; {} file(s) \
             with an attribute that contradicts another or cannot be used; {} image(s) of color \
             left out",
            self.images,
            self.pictures,
            defaults.join(", "),
            self.with_issues,
            self.color
        );
    }

    /// What a run over the whole corpus did not meet, so that it checked nothing of it.
    pub fn vacuous(&self) -> Vec<String> {
        [
            "a window of the data set",
            "a VOI LUT",
            "the values of the frame",
            "the full range",
        ]
        .into_iter()
        .filter(|step| !self.defaults.contains_key(step))
        .map(|step| format!("no image was rendered by {step}"))
        .collect()
    }
}
