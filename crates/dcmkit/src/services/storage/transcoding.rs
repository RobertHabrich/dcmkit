//! Transcoding while sending, as the caller of a [`StoreScu`](super::StoreScu) opts in
//! (REQ-SVC-0008): what to transcode into, and what became of it.

use std::io;

use crate::codecs::{ImageTranscodeError, TranscodeIssue, Transcoder};
use crate::core::{Uid, UidError};
use crate::encoding::TransferSyntax;
use crate::net::association::Association;
use crate::parser::{ParseError, WriteWarning};

use super::Instance;
use super::scu::context_in;

mod copy;
mod listen;
mod plan;

pub(super) use copy::make;
pub(super) use listen::while_listening;
pub(super) use plan::plan;

/// The option of a [`StoreScu`](super::StoreScu) to transcode while it sends
/// ([`with_transcoding`](super::StoreScu::with_transcoding)): the transfer syntaxes to transcode an
/// instance into whose own the peer does not accept, in order of preference, and the [`Transcoder`]
/// that does it, with its encoders and limits.
///
/// ```no_run
/// use dcmkit::codecs::Transcoder;
/// use dcmkit::encoding::TransferSyntax;
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::storage::{Instance, StoreScu, Transcoding};
///
/// # async fn send() -> Result<(), Box<dyn std::error::Error>> {
/// let lossless = TransferSyntax::JPEG_LOSSLESS_SV1;
/// let explicit = TransferSyntax::ExplicitVrLittleEndian;
/// let transcoding = Transcoding::new(Transcoder::default(), [lossless, explicit])?;
///
/// let identity = Implementation::new("1.2.826.0.1.3680043.9.9999", "ACME_2.1")?;
/// let scu = StoreScu::new(identity, "ACME".parse()?, "ARCHIVE".parse()?)
///     .with_transcoding(transcoding);
/// let mut run = scu.run("archive.example:104", [Instance::open("rle.dcm").await?]);
/// while let Some(outcome) = run.next().await {
///     let original = outcome.instance.sop_instance();
///     if let (Some(copy), Some(syntax)) = (&outcome.transcoded, outcome.transfer_syntax) {
///         println!("{original}: transcoded into {syntax}");
///         if let Some(new) = copy.sop_instance {
///             println!("{original}: the lossy copy is {new}");
///         }
///     }
///     if let Err(why) = &outcome.result {
///         println!("{original}: not sent: {why}");
///     }
/// }
/// # Ok(())
/// # }
/// ```
///
/// # What is proposed
/// For each SOP Class, one presentation context for each transfer syntax its instances are stored in,
/// and one for each of the option, the lossy ones too where loss is not allowed, so that
/// [`TranscodeRefusal::LossyNotAllowed`] can tell. All contexts of a SOP Class are on the same
/// association, and what does not fit into the 128 of one (PS3.8 §9.3.2.2) opens another. Only a SOP
/// Class with more transfer syntaxes than that is split: each instance then goes on an association that
/// proposes its own transfer syntax and those of the option, of which the first 127 count.
///
/// # What is sent
/// An instance whose own transfer syntax is accepted for its SOP Class is sent unchanged, byte for byte
/// (REQ-SVC-0007), wherever its transfer syntax is in the option. For any other, a copy goes in the
/// first transfer syntax of the option that is accepted for its SOP Class, that takes no compression
/// with a loss unless [`with_lossy`](Self::with_lossy) allows it ([`Transcoder::adds_loss`]), and that
/// can hold the image. One that cannot, such as JPEG Baseline for an image of 16 bits, or a compressed
/// one for a structured report, which has no image, gives way to the next, and so does one whose
/// VR encoding cannot carry an element of the data set. A damaged data set ends it at once, and so does
/// an image over the limit of the [`Transcoder`]
/// ([`ImageTranscodeError::TooLarge`]): the limit is the caller's, not a property of the transfer syntax.
/// An uncompressed transfer syntax at the end of the list takes nearly everything.
///
/// The file is never changed. Without loss, the copy keeps the SOP Instance UID, a malformed one that
/// is sent as it is stored too. A copy compressed with a loss is a new instance (PS3.3 §C.7.6.1.1.5):
/// it has a new SOP Instance UID, under which it is sent, says `DERIVED` and how it was compressed, and
/// names the original as its source, as [`Transcoder`] describes. **What else refers to the original,
/// such as a structured report, a presentation state or a key object selection, is not changed**: sent
/// to the same peer, it names an instance the peer does not have.
///
/// # Time, and a peer that does not wait
/// What the peer accepts is known only once the association is open, so an instance is transcoded while
/// the peer waits: one at a time, when its turn comes, on a blocking thread of the runtime. This side's
/// [idle timeout](crate::net::association::AssociationOptions::idle_timeout) does not run meanwhile. The
/// peer's may: DCMTK's `storescp` ends an association after 60 seconds of silence, unless told
/// otherwise. If the association has ended, for that or any other reason, when the copy is ready, it is
/// opened once more, with the same contexts, and the copy and the instances after it are sent there.
///
/// That happens at most once for each transcoded instance, and only before its C-STORE request begins.
/// The next instance that loses the association while it is transcoded has it opened again too. A copy
/// whose sending has begun is never sent twice: when the association ends then, that is its
/// [`Outcome`](super::Outcome), as for any instance. The association opened again is negotiated anew:
/// where it does not have the transfer syntax of the copy, the copy is not sent
/// ([`StoreError::NotAccepted`](super::StoreError::NotAccepted), which names that transfer syntax).
/// Where the transcoding failed and the association has ended, the instances after it go on a new one.
///
/// # Memory
/// Unlike an instance that is sent unchanged, a copy is held whole until it is sent. The [`Transcoder`]
/// limits the Pixel Data of one result, to 2 GiB unless
/// [`with_max_pixel_data_len`](Transcoder::with_max_pixel_data_len) says otherwise, and takes up to
/// twice that while it writes. **That limit does not count Pixel Data that is not decoded or encoded**,
/// which is all of it where both transfer syntaxes are uncompressed: such a copy takes what the source
/// has, however large. The Pixel Data of the source is read a frame at a time, unless both
/// transfer syntaxes are uncompressed, or the source is deflated: such a data set is inflated whole,
/// within the default [`Limits`](crate::parser::Limits).
#[derive(Debug, Clone)]
pub struct Transcoding {
    /// Its switch says whether a copy may be compressed with a loss ([`Transcoding::with_lossy`]).
    transcoder: Transcoder,
    /// In order of preference, each once.
    targets: Vec<Target>,
}

/// A transfer syntax to transcode into, with its UID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    pub(super) uid: Uid,
    pub(super) syntax: TransferSyntax,
}

/// Why there is no [`Transcoding`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum TranscodingError {
    /// No transfer syntax is given to transcode into. To send every instance unchanged or not at all,
    /// leave out the option.
    #[error("no transfer syntax is given to transcode into")]
    NoTransferSyntax,

    /// The [`Transcoder`] cannot write this one: it is a compressed transfer syntax without an encoder
    /// in its [`CodecRegistry`](crate::codecs::CodecRegistry).
    #[error("there is no encoder for the transfer syntax {uid}")]
    NoEncoder {
        /// The UID of the transfer syntax.
        uid: Uid,
    },

    /// The UID of an [`Encapsulated`](TransferSyntax::Encapsulated) transfer syntax is malformed,
    /// and cannot be proposed. A value of [`EncapsulatedSyntax`](crate::encoding::EncapsulatedSyntax)
    /// always holds a valid UID, so this never happens; the check stays as a guard.
    #[error("the transfer syntax UID {uid:?} is malformed: {source}")]
    InvalidUid {
        /// The UID as given.
        uid: &'static str,
        /// What is wrong with it.
        source: UidError,
    },

    /// The [`Transcoder`] gives a copy compressed with a loss the SOP Instance UID of the original
    /// ([`LossyUid::Keep`](crate::codecs::LossyUid::Keep)). That is for a copy that never leaves the
    /// system; one that is sent needs a UID of its own (PS3.3 §C.7.6.1.1.5).
    #[error(
        "a lossy copy that is sent needs a new SOP Instance UID, and the transcoder keeps the old"
    )]
    KeepsLossyUid,
}

impl Transcoding {
    /// Transcoding with `transcoder` into one of `transfer_syntaxes`, the preferred one first. One that
    /// is given twice counts where it is first.
    ///
    /// Loss is not allowed, even if `transcoder` allows it ([`Transcoder::with_lossy`]): what is sent to
    /// a peer is for [`with_lossy`](Self::with_lossy) of this option to say.
    ///
    /// # Errors
    /// - [`TranscodingError::NoTransferSyntax`] for none;
    /// - [`TranscodingError::NoEncoder`] for a compressed one that `transcoder` has no encoder for;
    /// - [`TranscodingError::InvalidUid`] for one with a malformed UID;
    /// - [`TranscodingError::KeepsLossyUid`] for a `transcoder` with
    ///   [`LossyUid::Keep`](crate::codecs::LossyUid::Keep).
    ///
    /// ```
    /// use dcmkit::codecs::Transcoder;
    /// use dcmkit::core::Uid;
    /// use dcmkit::dictionary::uids;
    /// use dcmkit::encoding::TransferSyntax;
    /// use dcmkit::services::storage::{Transcoding, TranscodingError};
    ///
    /// let jpeg2000 = TransferSyntax::JPEG2000;
    /// let refused = Transcoding::new(Transcoder::default(), [jpeg2000]).unwrap_err();
    /// assert_eq!(refused, TranscodingError::NoEncoder { uid: Uid::new(uids::JPEG2000)? });
    /// # Ok::<(), dcmkit::core::UidError>(())
    /// ```
    pub fn new(
        transcoder: Transcoder,
        transfer_syntaxes: impl IntoIterator<Item = TransferSyntax>,
    ) -> Result<Self, TranscodingError> {
        if transcoder.keeps_lossy_uid() {
            return Err(TranscodingError::KeepsLossyUid);
        }
        let mut targets: Vec<Target> = Vec::new();
        for syntax in transfer_syntaxes {
            let uid = syntax.uid();
            let uid =
                Uid::new(uid).map_err(|source| TranscodingError::InvalidUid { uid, source })?;
            if transcoder.adds_loss(None, syntax).is_none() {
                return Err(TranscodingError::NoEncoder { uid });
            }
            if targets.iter().all(|target| target.uid != uid) {
                targets.push(Target { uid, syntax });
            }
        }
        if targets.is_empty() {
            return Err(TranscodingError::NoTransferSyntax);
        }
        Ok(Self {
            transcoder: transcoder.with_lossy(false),
            targets,
        })
    }

    /// This transcoding, compressing with a loss too if `lossy`, where that is what the first transfer
    /// syntax accepted takes. The copy is then another instance, with a UID of its own. Not allowed by
    /// default, whatever the [`Transcoder`] given to [`new`](Self::new) allows: this sets its
    /// [`with_lossy`](Transcoder::with_lossy).
    #[must_use]
    pub const fn with_lossy(mut self, lossy: bool) -> Self {
        self.transcoder.set_lossy(lossy);
        self
    }

    /// The UIDs of the transfer syntaxes to propose, the preferred one first.
    pub(super) fn uids(&self) -> impl Iterator<Item = Uid> {
        self.targets.iter().map(|target| target.uid)
    }

    /// What `instance`, whose own transfer syntax `association` does not have for its SOP Class, may be
    /// transcoded into on it: at least one, the preferred one first.
    pub(super) fn job<S>(
        &self,
        association: &Association<S>,
        instance: &Instance,
    ) -> Result<Job, Box<TranscodeRefusal>> {
        let (sop_class, own) = (instance.sop_class(), instance.transfer_syntax());
        let from = TransferSyntax::from_uid(own.as_str())
            .filter(|from| self.transcoder.decodes(*from))
            .ok_or(TranscodeRefusal::NotDecodable {
                transfer_syntax: own,
            })?;
        let (refused, targets): (Vec<Target>, Vec<Target>) = self
            .targets
            .iter()
            .filter(|target| context_in(association, sop_class, target.uid).is_some())
            .partition(|target| {
                !self.transcoder.allows_loss()
                    && self.transcoder.adds_loss(from, target.syntax) != Some(false)
            });
        if !targets.is_empty() {
            return Ok(Job {
                instance: instance.clone(),
                transcoder: self.transcoder.clone(),
                from,
                targets,
            });
        }
        if refused.is_empty() {
            return Err(Box::new(TranscodeRefusal::NoTargetAccepted {
                sop_class,
                transfer_syntax: own,
            }));
        }
        Err(Box::new(TranscodeRefusal::LossyNotAllowed {
            sop_class,
            accepted: refused.into_iter().map(|target| target.uid).collect(),
        }))
    }
}

/// An instance to transcode, on a blocking thread.
#[derive(Debug)]
pub(super) struct Job {
    instance: Instance,
    transcoder: Transcoder,
    from: TransferSyntax,
    /// At least one, the preferred one first.
    targets: Vec<Target>,
}

impl Job {
    /// The transfer syntax it is to be in, if that can hold it.
    pub(super) fn first(&self) -> Uid {
        self.targets
            .first()
            .map_or(self.instance.transfer_syntax(), |target| target.uid)
    }
}

/// What a [`Transcoding`] made of an instance that was sent as a copy
/// ([`Outcome::transcoded`](super::Outcome::transcoded)). The transfer syntax of the copy is the
/// [`Outcome::transfer_syntax`](super::Outcome::transfer_syntax).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TranscodedCopy {
    /// The new SOP Instance UID of a copy compressed with a loss, which it was sent under and has in
    /// its data set. `None` for a copy without loss, which is the same instance as the original.
    pub sop_instance: Option<Uid>,
    /// What the conversion of the image found.
    pub issues: Vec<TranscodeIssue>,
    /// What the writer did that the caller may want to know, such as an element it left out, as a
    /// stored data set shall not hold it.
    pub warnings: Vec<WriteWarning>,
}

/// Why an instance whose own transfer syntax the peer did not accept was not transcoded, or could not
/// be ([`NotSent::Transcode`](super::NotSent::Transcode)). Nothing was sent for it, and the run goes
/// on with the next.
///
/// Where several are true, the first of these is given: [`NotDecodable`](Self::NotDecodable), as
/// nothing the peer accepts would help; [`NoTargetAccepted`](Self::NoTargetAccepted);
/// [`LossyNotAllowed`](Self::LossyNotAllowed); [`Failed`](Self::Failed).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TranscodeRefusal {
    /// The peer accepted neither the transfer syntax of the instance for its SOP Class, nor one of the
    /// [`Transcoding`]'s.
    #[error(
        "no presentation context was accepted for {sop_class} in {transfer_syntax}, nor in a \
         transfer syntax to transcode into"
    )]
    NoTargetAccepted {
        /// The SOP Class of the instance.
        sop_class: Uid,
        /// The transfer syntax it is stored in.
        transfer_syntax: Uid,
    },

    /// Of the transfer syntaxes of the [`Transcoding`], the peer accepted only ones that take a
    /// compression with a loss, which is not allowed ([`Transcoding::with_lossy`]).
    #[error(
        "for {sop_class}, of the transfer syntaxes to transcode into only lossy ones were accepted \
         ({}), and lossy compression is not allowed",
        listed(accepted)
    )]
    LossyNotAllowed {
        /// The SOP Class of the instance.
        sop_class: Uid,
        /// The lossy transfer syntaxes accepted for it, the preferred one first.
        accepted: Vec<Uid>,
    },

    /// The peer did not accept the transfer syntax of the instance, and it cannot be transcoded into
    /// any other: the library does not know that transfer syntax, or the [`Transcoder`] has no decoder
    /// for it.
    #[error(
        "its transfer syntax {transfer_syntax} was not accepted, and cannot be decoded to transcode \
         it into another"
    )]
    NotDecodable {
        /// The transfer syntax it is stored in.
        transfer_syntax: Uid,
    },

    /// The instance could not be transcoded: its data set is damaged, or none of the transfer syntaxes
    /// accepted can hold it.
    #[error("cannot transcode it into {to}: {source}")]
    Failed {
        /// The transfer syntax it was to be sent in. Where none of several can hold it, the first of
        /// them; `source` is about that one.
        to: Uid,
        /// Why it could not be.
        source: TranscodeFailure,
    },
}

/// Why an instance could not be transcoded ([`TranscodeRefusal::Failed`]). A file that cannot be read is
/// not among these: it is [`StoreError::Open`](super::StoreError::Open).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TranscodeFailure {
    /// The data set does not decode in the transfer syntax of the instance (PS3.5 §7).
    ///
    /// The byte offsets of the error are those in the file. For a data set in memory, and for a file
    /// that does not name its transfer syntax, they are in a Part-10 file made around the data set, as
    /// [`ConvertError::Decode`](super::ConvertError::Decode) describes: subtract 152 and the length of
    /// the Transfer Syntax UID, padded to an even one, in all 172 for Explicit VR Little Endian.
    #[error("the data set does not decode in its transfer syntax: {0}")]
    Decode(#[source] ParseError),

    /// The data set decodes, and the [`Transcoder`] cannot convert it: the image is damaged, over a
    /// limit, or not one the transfer syntax can hold.
    #[error(transparent)]
    Image(ImageTranscodeError),

    /// The conversion ended without a result: a codec panicked, or the runtime is shutting down.
    #[error("the conversion ended without a result: {0}")]
    Ended(#[source] io::Error),
}

/// `uids`, separated by commas.
fn listed(uids: &[Uid]) -> String {
    let uids: Vec<&str> = uids.iter().map(Uid::as_str).collect();
    uids.join(", ")
}
