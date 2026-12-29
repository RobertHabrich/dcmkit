//! What is reported of a conversion, kept short whatever the input.

use std::mem::discriminant;

use crate::codecs::{Contradiction, TranscodeIssue};
use crate::object::TagPath;

/// The issues found so far.
#[derive(Debug, Default)]
pub(super) struct Issues {
    all: Vec<TranscodeIssue>,
    /// How many contradictions are in `all`.
    listed: usize,
    more: usize,
}

impl Issues {
    /// The most contradictions that are listed one by one. An image has one of each kind, but a data
    /// set can have any number of images, and a codec any number of kinds.
    const MAX_CONTRADICTIONS: usize = 64;

    /// Adds an issue that a conversion has once.
    pub(super) fn add(&mut self, issue: TranscodeIssue) {
        self.all.push(issue);
    }

    /// Adds the contradictions of frame `frame` of the Pixel Data at `path`, each to the one of its
    /// kind.
    pub(super) fn contradictions(&mut self, path: &TagPath, frame: usize, found: &[Contradiction]) {
        for (index, new) in found.iter().enumerate() {
            let repeated = found
                .iter()
                .take(index)
                .any(|before| same_kind(before, new));
            if repeated {
                continue;
            }
            let known = self.all.iter_mut().find_map(|issue| match issue {
                TranscodeIssue::Contradiction {
                    path: at,
                    contradiction,
                    frames,
                    ..
                } if same_kind(contradiction, new) && at == path => Some(frames),
                _ => None,
            });
            if let Some(frames) = known {
                *frames += 1;
            } else if self.listed < Self::MAX_CONTRADICTIONS {
                self.listed += 1;
                self.all.push(TranscodeIssue::Contradiction {
                    path: path.clone(),
                    contradiction: new.clone(),
                    first_frame: frame,
                    frames: 1,
                });
            } else {
                self.more = self.more.saturating_add(1);
            }
        }
    }

    /// Notes that frame `frame` had something in the bits that are dropped.
    pub(super) fn unused_bits(&mut self, frame: usize) {
        for issue in &mut self.all {
            if let TranscodeIssue::UnusedBitsDropped { frames, .. } = issue {
                *frames += 1;
                return;
            }
        }
        self.all.push(TranscodeIssue::UnusedBitsDropped {
            first_frame: frame,
            frames: 1,
        });
    }

    /// All of them.
    pub(super) fn finish(mut self) -> Vec<TranscodeIssue> {
        if self.more > 0 {
            self.all
                .push(TranscodeIssue::MoreContradictions { count: self.more });
        }
        self.all
    }
}

/// Whether one can stand for the other: they are about the same, or are the same text.
fn same_kind(one: &Contradiction, other: &Contradiction) -> bool {
    match (one, other) {
        (Contradiction::Other(one), Contradiction::Other(other)) => one == other,
        _ => discriminant(one) == discriminant(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::tags;

    // Covers: REQ-CODEC-0011
    #[test]
    fn equal_ones_are_one_and_there_is_an_end_to_them() {
        let path = TagPath::element(tags::PIXEL_DATA);
        let mut issues = Issues::default();
        for frame in 0..1000 {
            let found = [
                Contradiction::Missing {
                    len: u64::try_from(frame).unwrap() + 1,
                },
                Contradiction::Other("the same".to_owned()),
                Contradiction::Other(format!("frame {frame}")),
            ];
            issues.contradictions(&path, frame, &found);
        }
        let issues = issues.finish();
        assert_eq!(issues.len(), Issues::MAX_CONTRADICTIONS + 1);
        assert_eq!(
            issues[0],
            TranscodeIssue::Contradiction {
                path,
                contradiction: Contradiction::Missing { len: 1 },
                first_frame: 0,
                frames: 1000,
            }
        );
        assert_eq!(
            issues.last(),
            Some(&TranscodeIssue::MoreContradictions { count: 1000 - 62 })
        );
    }
}
