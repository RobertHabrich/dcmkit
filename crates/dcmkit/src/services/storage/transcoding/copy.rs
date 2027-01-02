//! Making the copy of an instance, on a blocking thread.

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::sync::Arc;

use crate::codecs::{ImageFrameError, ImageTranscodeError};
use crate::core::{Uid, Vr};
use crate::dictionary::tags;
use crate::encoding::EncodeError;
use crate::object::{DataElement, Dataset, DicomFile};
use crate::parser::{ParseError, ReadOptions, TranscodeError, WriteError, read_file_from};

use super::{Job, TranscodeFailure, TranscodeRefusal, TranscodedCopy};
use crate::services::query_retrieve::part10_prefix;
use crate::services::storage::instance::{Encoded, InstanceError, check_len, uid_in};
use crate::services::storage::{Instance, NotSent, StoreError};

/// The longest value read with the data set, in bytes. Longer ones are read where they are needed,
/// which for Pixel Data to decode is a frame at a time.
const MAX_READ_AT_ONCE: u32 = 64 * 1024;

/// A transcoded copy of an instance, to send.
pub(in crate::services::storage) struct Copy {
    /// The transfer syntax it is in.
    pub(in crate::services::storage) transfer_syntax: Uid,
    /// The encoded data set, of even length.
    pub(in crate::services::storage) data: Vec<u8>,
    pub(in crate::services::storage) made: TranscodedCopy,
}

/// Transcodes the instance of `job` into the first of its targets that can hold it. It blocks.
pub(in crate::services::storage) fn make(job: &Job) -> Result<Copy, Box<NotSent>> {
    let open = |error| Box::new(NotSent::Store(StoreError::Open(error)));
    match job.instance.encoded().map_err(open)? {
        Encoded::Part10(file) => transcode(job, &mut BufReader::new(file), true),
        Encoded::Bare { file, start, len } => transcode(
            job,
            &mut Prefixed::file(&job.instance, file, start, len),
            false,
        ),
        Encoded::Memory(bytes) => {
            transcode(job, &mut Prefixed::memory(&job.instance, bytes), false)
        }
    }
}

/// [`make`] from `source`, a Part-10 file: that of the instance if `stored`, or one made around its data
/// set.
fn transcode(
    job: &Job,
    source: &mut (impl Read + Seek),
    stored: bool,
) -> Result<Copy, Box<NotSent>> {
    let failed = |to, source| Box::new(NotSent::Transcode(TranscodeRefusal::Failed { to, source }));
    let open = |error| Box::new(NotSent::Store(StoreError::Open(error)));
    let invalid = |error: InstanceError| open(io::Error::new(io::ErrorKind::InvalidData, error));

    let first = job.first();
    let options = ReadOptions::new()
        .with_allow_raw(stored)
        .with_defer_values_above(MAX_READ_AT_ONCE);
    let file = read_file_from(source, options).map_err(|error| match error {
        ParseError::Io { kind, message, .. } => open(io::Error::new(kind, message)),
        error => failed(first, TranscodeFailure::Decode(error)),
    })?;
    if stored {
        check_syntax(&file, &job.instance).map_err(open)?;
    }

    let meta = names(&job.instance);
    let mut cannot_hold = None;
    for target in &job.targets {
        let syntaxes = (job.from, target.syntax);
        let made = job
            .transcoder
            .transcode_instance(&file.dataset, &meta, syntaxes, source);
        match made {
            Ok(made) => {
                check_len(made.bytes.len() as u64).map_err(invalid)?;
                return Ok(Copy {
                    transfer_syntax: target.uid,
                    data: made.bytes,
                    made: TranscodedCopy {
                        sop_instance: made.sop_instance_uid,
                        issues: made.issues,
                        warnings: made.warnings,
                    },
                });
            }
            Err(
                ImageTranscodeError::Read(error)
                | ImageTranscodeError::Image {
                    source: ImageFrameError::Read(error),
                    ..
                },
            ) => return Err(open(error)),
            Err(error) if gives_way(&error) => {
                cannot_hold.get_or_insert((target.uid, error));
            }
            Err(error) => return Err(failed(target.uid, TranscodeFailure::Image(error))),
        }
    }
    Err(match cannot_hold {
        Some((to, error)) => failed(to, TranscodeFailure::Image(error)),
        // Not possible: there is at least one target.
        None => Box::new(NotSent::Transcode(TranscodeRefusal::NoTargetAccepted {
            sop_class: job.instance.sop_class(),
            transfer_syntax: job.instance.transfer_syntax(),
        })),
    })
}

/// Whether `error` depends on the target, so that another may do: what the target cannot hold, and
/// what its encoder failed at or gave.
///
/// What is wrong with the source is no such error. Frames that are not alike
/// ([`FramesDiffer`](ImageTranscodeError::FramesDiffer)) count as that, although an encoder that treats
/// like frames differently gives the same error. Nor is a limit of the caller
/// ([`TooLarge`](ImageTranscodeError::TooLarge)) or a lack of memory: a smaller result might pass, but
/// the caller's limit is not a property of the target.
///
/// A loss that is not allowed ([`LossyNotAllowed`](ImageTranscodeError::LossyNotAllowed)) depends on the
/// target, but is not met here: a [`Job`] has no target that adds one then.
const fn gives_way(error: &ImageTranscodeError) -> bool {
    match error {
        ImageTranscodeError::NoPixelData
        | ImageTranscodeError::FloatingPoint { .. }
        | ImageTranscodeError::Encode { .. }
        | ImageTranscodeError::Overlay { .. }
        | ImageTranscodeError::LossyNotAllowed { .. }
        // What an encoder made of the image.
        | ImageTranscodeError::SampleSign { .. }
        | ImageTranscodeError::LossyMethod { .. } => true,
        ImageTranscodeError::Write(error) => cannot_carry(error),
        _ => false,
    }
}

/// Whether `error` is about an element that the target cannot carry and another may. In an item of a UN
/// sequence, which is in Implicit VR whatever the target is, no target can carry a
/// [`ValueUnderSequenceTag`](EncodeError::ValueUnderSequenceTag): the others are tried in vain then.
///
/// [`EncapsulatedPixelData`](TranscodeError::EncapsulatedPixelData) is none: only Pixel Data is read as
/// fragments, and that is decoded for an uncompressed target, in items too. So it says that the
/// source has fragments in an uncompressed transfer syntax.
const fn cannot_carry(error: &TranscodeError) -> bool {
    match error {
        // Implicit VR has no VR to say that it is a sequence.
        TranscodeError::SequenceUnderValueTag { .. } => true,
        TranscodeError::Write(error) => matches!(
            error,
            // A Media Storage Directory is written in Explicit VR Little Endian only.
            WriteError::DirectoryTransferSyntax { .. }
                // The first is about Implicit VR, the second about the 16-bit lengths of Explicit VR.
                | WriteError::Encode(
                    EncodeError::ValueUnderSequenceTag { .. } | EncodeError::ValueTooLong { .. }
                )
        ),
        _ => false,
    }
}

/// Whether `file` is still in the transfer syntax of `instance`, which was opened before.
fn check_syntax(file: &DicomFile<'_>, instance: &Instance) -> io::Result<()> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let stored = uid_in(file.meta.elements(), tags::TRANSFER_SYNTAX_UID).map_err(invalid)?;
    if stored == instance.transfer_syntax() {
        return Ok(());
    }
    let known = instance.transfer_syntax();
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        format!("the file's transfer syntax is {stored}, not {known}"),
    ))
}

/// The UIDs of `instance`, as a File Meta Information has them.
fn names(instance: &Instance) -> Dataset<'static> {
    let mut meta = Dataset::new();
    for (tag, value) in [
        (
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            instance.sop_class().as_bytes(),
        ),
        (
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            instance.sop_instance().as_bytes(),
        ),
    ] {
        meta.insert(DataElement::bytes(tag, Vr::Ui, value.to_vec()));
    }
    meta
}

/// A Part-10 file that names the transfer syntax of a data set, made around it without copying it: so it
/// is decoded in exactly that one.
struct Prefixed<B> {
    prefix: Vec<u8>,
    body: B,
    /// Where the data set starts in `body`, and its length.
    start: u64,
    len: u64,
    /// Where the next byte is read, in the whole.
    position: u64,
}

impl Prefixed<File> {
    fn file(instance: &Instance, file: File, start: u64, len: u64) -> BufReader<Self> {
        BufReader::new(Self::new(instance, file, start, len))
    }
}

impl Prefixed<Cursor<Arc<[u8]>>> {
    fn memory(instance: &Instance, bytes: Arc<[u8]>) -> BufReader<Self> {
        let len = bytes.len() as u64;
        BufReader::new(Self::new(instance, Cursor::new(bytes), 0, len))
    }
}

impl<B> Prefixed<B> {
    fn new(instance: &Instance, body: B, start: u64, len: u64) -> Self {
        Self {
            prefix: part10_prefix(instance.transfer_syntax(), 0),
            body,
            start,
            len,
            position: 0,
        }
    }
}

impl<B: Read + Seek> Read for Prefixed<B> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let prefix_len = self.prefix.len() as u64;
        let read = if let Some(offset) = self.position.checked_sub(prefix_len) {
            let left = self.len.saturating_sub(offset);
            if left == 0 || buf.is_empty() {
                return Ok(0);
            }
            self.body
                .seek(SeekFrom::Start(self.start.saturating_add(offset)))?;
            self.body.by_ref().take(left).read(buf)?
        } else {
            let at = usize::try_from(self.position).unwrap_or(usize::MAX);
            self.prefix.get(at..).unwrap_or_default().read(buf)?
        };
        self.position = self.position.saturating_add(read as u64);
        Ok(read)
    }
}

impl<B> Seek for Prefixed<B> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let end = (self.prefix.len() as u64).saturating_add(self.len);
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(offset) => end.checked_add_signed(offset),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset),
        };
        self.position = position.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::uids;
    use proptest::prelude::*;

    fn whole(start: usize, len: usize) -> (Vec<u8>, Prefixed<Cursor<Vec<u8>>>) {
        let uid = |text| Uid::new(text).expect("a UID");
        let explicit = uid(uids::EXPLICIT_VR_LITTLE_ENDIAN);
        let ct = uid(uids::CT_IMAGE_STORAGE);
        let instance = Instance::from_encoded(ct, uid("1.2.3"), explicit, vec![0; 2]);
        let instance = instance.expect("an instance");
        // More than the data set, on both sides of it.
        let body: Vec<u8> = (0..start + len + 9).map(|n| n.to_le_bytes()[0]).collect();
        let expected = [&part10_prefix(explicit, 0), &body[start..start + len]].concat();
        let source = Prefixed::new(&instance, Cursor::new(body), start as u64, len as u64);
        (expected, source)
    }

    proptest! {
        // Covers: REQ-SVC-0008
        /// It reads and seeks as the bytes of the whole do.
        #[test]
        fn a_data_set_with_a_prefix_is_one_source(
            start in 0..50_usize,
            len in 0..300_usize,
            steps in proptest::collection::vec((0..3_u8, -400..600_i64, 0..200_usize), 0..20),
        ) {
            let (expected, mut source) = whole(start, len);
            let mut model = Cursor::new(expected);
            for (whence, offset, count) in steps {
                let to = match whence {
                    0 => SeekFrom::Start(offset.unsigned_abs()),
                    1 => SeekFrom::End(offset),
                    _ => SeekFrom::Current(offset),
                };
                prop_assert_eq!(source.seek(to).ok(), model.seek(to).ok());
                let (mut one, mut other) = (Vec::new(), Vec::new());
                source.by_ref().take(count as u64).read_to_end(&mut one)?;
                model.by_ref().take(count as u64).read_to_end(&mut other)?;
                prop_assert_eq!(one, other);
            }
        }
    }
}
