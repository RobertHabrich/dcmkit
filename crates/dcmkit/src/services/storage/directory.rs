//! The default handler of the Storage SCP: each instance written into a directory as a Part-10
//! file, under a name a naming policy gives.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::core::{Tag, Uid, UidError};
use crate::net::dimse::{CStoreRq, ErrorComment, Status};
use crate::net::negotiation::{AeTitle, ImplementationIdentity};
use crate::net::server::Connection;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::attributes::{Prefix, read_prefix};
use super::instance::malformed;
use super::{Attributes, OUT_OF_RESOURCES, Received, SafePath, StoreHandler, StoreResponse};

/// The facts of a received C-STORE request a [`Naming`] policy names its file from: those of
/// [`Received`], and the [`attributes`](Self::attributes) read from the start of the data set
/// where the [`Directory`] asked for some ([`Directory::with_attributes`]). Of the data set, no
/// more is read: it is written to disk as it arrives.
///
/// The AE titles, the peer's implementation, the request, its UIDs and other fields, and the
/// attributes come from the peer, and are untrusted: a policy makes its path with [`SafePath`],
/// which refuses what would leave the directory. The connection, this SCP's implementation and
/// the transfer syntax, which this SCP chose, are not the peer's to say.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct NamingInput<'a> {
    /// The connection the association is on.
    pub connection: Connection,
    /// The Calling AE Title of the association: the peer's, the Storage SCU's, where it
    /// requested the association; this side's on the SCU of a C-GET
    /// ([`Received::calling_ae_title`]).
    pub calling_ae_title: AeTitle,
    /// The Called AE Title of the association: this SCP's where the peer requested it; the
    /// peer's on the SCU of a C-GET ([`Received::called_ae_title`]).
    pub called_ae_title: AeTitle,
    /// The AE title of the peer, the Storage SCU, whichever side requested the association
    /// ([`Received::peer_ae_title`]).
    pub peer_ae_title: AeTitle,
    /// This side's AE title, the Storage SCP's, whichever side requested the association
    /// ([`Received::own_ae_title`]).
    pub own_ae_title: AeTitle,
    /// The peer's implementation, as the association announced it
    /// ([`Received::peer_implementation`]).
    pub peer_implementation: &'a ImplementationIdentity,
    /// This side's implementation, as the association announced it
    /// ([`Received::own_implementation`]).
    pub own_implementation: &'a ImplementationIdentity,
    /// The request, with its Affected SOP Class and Instance UIDs as received; the SOP Instance
    /// UID may be malformed.
    pub request: &'a CStoreRq,
    /// The transfer syntax of the data set.
    pub transfer_syntax: Uid,
    /// The top-level attributes of the data set the [`Directory`] asked for
    /// ([`Directory::with_attributes`]), as far as they were read; none where it asked for none,
    /// and from [`Received::naming_input`].
    ///
    /// A sort by study, `<Study Instance UID>/<SOP Instance UID>.dcm`, as storescp's
    /// `--sort-on-study-uid` has it, with a folder for the instances whose Study Instance UID is
    /// missing or malformed, or was not reached:
    ///
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::services::storage::{Directory, NamingInput, SafePath, StoreResponse};
    ///
    /// let by_study = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
    ///     let file_name = format!("{}.dcm", input.sop_instance_text()?);
    ///     let study = input.attributes.uid(tags::STUDY_INSTANCE_UID);
    ///     let folder = study.as_ref().map_or("unsorted", |uid| uid.as_str());
    ///     Ok(SafePath::from_components([folder, &file_name])?)
    /// };
    /// let directory = Directory::new("incoming")
    ///     .with_attributes([tags::STUDY_INSTANCE_UID])
    ///     .with_naming(by_study);
    /// # let _ = directory;
    /// ```
    ///
    /// A UID always makes a safe component; a Patient's Name (0010,0010) need not, as `..` or
    /// `CON` or `A/B`: [`SafePath`] refuses those, and the policy takes a folder of its own for
    /// them, as here, or refuses the instance with `?`:
    ///
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::services::storage::{Directory, NamingInput, SafePath, StoreResponse};
    ///
    /// let by_patient = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
    ///     let file_name = format!("{}.dcm", input.sop_instance_text()?);
    ///     let patient = input.attributes.text(tags::PATIENT_NAME).unwrap_or_default();
    ///     SafePath::from_components([patient.as_ref(), &file_name])
    ///         .or_else(|_| SafePath::from_components(["unsorted", &file_name]))
    ///         .map_err(StoreResponse::from)
    /// };
    /// let directory = Directory::new("incoming")
    ///     .with_attributes([tags::PATIENT_NAME])
    ///     .with_naming(by_patient);
    /// # let _ = directory;
    /// ```
    pub attributes: &'a Attributes,
}

impl<'a> NamingInput<'a> {
    /// The request's Affected SOP Instance UID, or, where it is malformed, the response that
    /// refuses the request with Invalid SOP Instance, 0117H: a UID that violates the UID
    /// construction rules (PS3.7 §C.5.12, §9.1.1.1.9; PS3.5 §9.1). A [`Naming`] policy returns it
    /// with `?`.
    ///
    /// For a policy that needs a valid UID, or is to store no instance without one. To name a
    /// file, take [`sop_instance_text`](Self::sop_instance_text): it stores what the default
    /// naming stores, where this refuses some of it.
    ///
    /// # Errors
    ///
    /// The response with the status Invalid SOP Instance, 0117H, and no detail, where the UID is
    /// malformed.
    pub fn sop_instance_uid(&self) -> Result<Uid, StoreResponse> {
        self.request
            .sop_instance
            .uid()
            .ok_or_else(|| Status::INVALID_SOP_INSTANCE.into())
    }

    /// The request's Affected SOP Instance UID as text, as received: a UID, or one that is
    /// malformed (PS3.5 §9.1) but still UI text, 1 to 64 digits and periods (PS3.5 Table 6.2-1,
    /// [`Name::is_ui_text`](crate::net::negotiation::Name::is_ui_text)), such as one with an
    /// empty component or a leading zero, which a Storage SCU may send as its file has it
    /// (REQ-SVC-0007). Where it is neither, the response that refuses the request with Invalid
    /// SOP Instance, 0117H, as [`sop_instance_uid`](Self::sop_instance_uid) gives. What the
    /// default naming, [`SopInstanceUid`], names a file from, and the one to choose for a
    /// [`Naming`] policy that is to store the same instances.
    ///
    /// Such text is no safe name of a file on its own: a malformed one may be `.`, `..`, or end
    /// with a period, which Windows drops. With `.dcm` after it, it is always one.
    ///
    /// ```
    /// use dcmkit::services::storage::{NamingInput, SafePath, StoreResponse};
    ///
    /// let flat = |input: &NamingInput<'_>| -> Result<SafePath, StoreResponse> {
    ///     Ok(SafePath::new(&format!("{}.dcm", input.sop_instance_text()?))?)
    /// };
    /// # let _ = flat;
    /// ```
    ///
    /// # Errors
    ///
    /// The response with the status Invalid SOP Instance, 0117H, and no detail, where the UID is
    /// malformed and no UI text.
    pub fn sop_instance_text(&self) -> Result<&'a str, StoreResponse> {
        let name = &self.request.sop_instance;
        if !name.is_ui_text() {
            return Err(Status::INVALID_SOP_INSTANCE.into());
        }
        // UI text is ASCII; a UID is too.
        std::str::from_utf8(name.as_bytes()).map_err(|_| Status::INVALID_SOP_INSTANCE.into())
    }
}

/// How [`Directory`] names the file of a received instance: a path relative to the directory,
/// or the response to send instead, with nothing written.
///
/// It only computes, so it is an ordinary method, not an `async` one. A closure
/// `Fn(&NamingInput<'_>) -> Result<SafePath, StoreResponse>` is one, as is [`SopInstanceUid`],
/// the default.
///
/// The usual refusals need no mapping: [`NamingInput::sop_instance_text`] gives the SOP Instance
/// UID as the default names a file from it, or Invalid SOP Instance, 0117H, and a
/// [`SafePathError`](super::SafePathError) converts into Processing failure, 0110H, so both go
/// with `?`. [`NamingInput::sop_instance_uid`] is stricter: it refuses every malformed UID.
///
/// ```
/// use dcmkit::net::dimse::Status;
/// use dcmkit::services::storage::{Naming, NamingInput, SafePath, StoreResponse};
///
/// /// `<SOP Class UID>/<SOP Instance UID>.dcm`.
/// struct BySopClass;
///
/// impl Naming for BySopClass {
///     fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
///         let sop_class = input.request.sop_class.uid().ok_or(Status::PROCESSING_FAILURE)?;
///         let file_name = format!("{}.dcm", input.sop_instance_text()?);
///         Ok(SafePath::from_components([sop_class.as_str(), &file_name])?)
///     }
/// }
/// ```
pub trait Naming: Send + Sync + 'static {
    /// The path of the file of the instance `input` describes, relative to the directory; or the
    /// response to the request, if it is not to be stored.
    ///
    /// # Errors
    ///
    /// The response to send in place of storing the instance, such as Invalid SOP Instance,
    /// 0117H, for a UID that cannot name a file. Nothing is written then.
    ///
    /// A path whose file name has the form of [`Directory`]'s temporary files, beginning with
    /// `.` and ending with `.part` in any case, is refused by [`Directory`] with Processing
    /// failure, 0110H: it could name another transfer's temporary file.
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse>;
}

impl<F> Naming for F
where
    F: Fn(&NamingInput<'_>) -> Result<SafePath, StoreResponse> + Send + Sync + 'static,
{
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        self(input)
    }
}

/// A policy chosen at run time, such as a closure boxed so that a [`Directory`] of it has a type
/// that can be named: `Directory<Box<dyn Naming>>`. [`Naming`] requires `Send + Sync`, so the
/// box is too, and such a [`Directory`] is a [`StoreHandler`].
///
/// ```
/// use dcmkit::services::storage::{Directory, Naming, NamingInput, SafePath, StoreResponse};
///
/// let by_title: Box<dyn Naming> = Box::new(|input: &NamingInput<'_>| {
///     let file_name = format!("{}.dcm", input.sop_instance_text()?);
///     Ok::<_, StoreResponse>(SafePath::from_components([input.peer_ae_title.as_str(), &file_name])?)
/// });
/// let directory: Directory<Box<dyn Naming>> = Directory::new("incoming").with_naming(by_title);
/// # let _ = directory;
/// ```
impl Naming for Box<dyn Naming> {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        (**self).name(input)
    }
}

/// A policy chosen at run time and shared, such as by the [`Directory`] handlers of several
/// services: as `Box<dyn Naming>`, a `Directory<Arc<dyn Naming>>` is a [`StoreHandler`].
impl Naming for std::sync::Arc<dyn Naming> {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        (**self).name(input)
    }
}

/// The default [`Naming`] of [`Directory`]: `<SOP Instance UID>.dcm`, flat in the directory.
///
/// A UID names a file (PS3.5 §9.1), and so does one that is malformed but still UI text: 1 to 64
/// digits and periods (PS3.5 Table 6.2-1), such as one with an empty component, which a Storage
/// SCU may send as its file has it (REQ-SVC-0007). Its file is named by its bytes as received,
/// with `.dcm` after them ([`NamingInput::sop_instance_text`]), so that `.` gives `..dcm` and
/// `1.2.` gives `1.2..dcm`: never a component `.` or `..`, nor one that ends with a period.
/// [`Stored::malformed_sop_instance`] reports it. Any other malformed UID is refused with
/// Invalid SOP Instance, 0117H (PS3.7 §C.5.12), and nothing is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "it has nothing to configure, and is named as a value"
)]
pub struct SopInstanceUid;

impl Naming for SopInstanceUid {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        // Digits and periods, at most 64, and `.dcm` always make a safe path: the conversion of
        // the error is never used.
        Ok(SafePath::new(&format!(
            "{}.dcm",
            input.sop_instance_text()?
        ))?)
    }
}

/// What [`Directory`] does when the file it is to write exists already.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Collision {
    /// The new file replaces the old one, at once: a reader sees the one or the other, whole.
    /// The default: under the default naming, a collision is the same SOP Instance sent again.
    #[default]
    Replace,
    /// The old file stays as it is, and the instance received is dropped; the response is
    /// Success all the same, as the instance is stored. [`Directory::write`] reports the old
    /// file, as [`Placement::Kept`].
    Keep,
    /// The new file takes the first free name of `name-1.dcm`, `name-2.dcm`, and so on, the
    /// number before the extension, up to [`MAX_UNIQUE`](Self::MAX_UNIQUE); no existing file is
    /// replaced. Where every one is taken, the response is Refused: Out of resources, A700H.
    /// [`Directory::write`] reports the number as [`Placement::Numbered`].
    Unique,
}

impl Collision {
    /// The highest number [`Collision::Unique`] tries.
    pub const MAX_UNIQUE: u32 = 1000;
}

/// The default [`StoreHandler`]: writes each instance into a directory, as a Part-10 file, under
/// the path its [`Naming`] policy gives, [`SopInstanceUid`] by default.
///
/// The file is the File Preamble (zeros), `DICM`, the File Meta Information (PS3.10 §7.1), as
/// [`Received::file_header`] has them, and the data set as it arrived, byte for byte, never
/// decoded nor encoded again: a deflated one stays deflated, one that is not conformant stays as
/// it is.
///
/// # Attributes of the data set
///
/// By default, nothing of the data set is read before the file is named: the policy names it
/// from the request and the association. [`with_attributes`](Self::with_attributes) asks for
/// top-level attributes of the data set, such as the Study Instance UID (0020,000D), which the
/// policy is then given as [`NamingInput::attributes`]: the start of the data set is read, up to
/// the last tag asked for, or the first top-level element past it (PS3.5 §7.1, §7.5), and held,
/// at most [`attribute_limit`](Self::attribute_limit) bytes of it parsed, then written to the file as it arrived
/// with the rest of the data set. A deflated data set (PS3.5 Annex A.5) is inflated to be read,
/// as many bytes inflated at most, and its file still gets the deflated bytes.
///
/// What cannot be read, a start that is malformed or a tag past the limit, is no failure:
/// [`Attributes::cut_short`] says so, and the policy decides, giving the file a folder of its
/// own or refusing the instance. The association ending before the start of the data set has
/// arrived is the failure it is when the file is written: Processing failure, 0110H.
///
/// # Writing
///
/// The file is written as the data set arrives, never held whole, into a temporary file beside
/// it, in the same directory: `.<name>.<n>.part`. The directories the path names are made as
/// needed. Once the data set has arrived, the file is flushed to disk before the response, since
/// Success says the instance is stored (PS3.4 §B.2.2), and then moved to its name, as
/// [`Collision`] says. If anything fails, or the association ends before the data set does, the
/// temporary file is removed; a crash can leave one behind, but never a file under the name that
/// looks complete. So can a handler dropped while the temporary file is being created, on
/// tokio's blocking pool: that one is empty. A file that cannot be written is answered with
/// Refused: Out of resources, A700H (PS3.4 Table B.2-1), whose Error Comment names no path.
///
/// A name of the form of the temporary files, a file name that begins with `.` and ends with
/// `.part` in any case, is never written: the [`Naming`] policy could otherwise name another
/// transfer's temporary file, and have its instance moved over the other's. It is answered with
/// Processing failure, 0110H, whose Error Comment names no path.
///
/// ```
/// use dcmkit::parser::Implementation;
/// use dcmkit::services::scp::Scp;
/// use dcmkit::services::storage::{Collision, Directory, Storage};
///
/// # let identity = Implementation::LIBRARY;
/// let storage = Storage::new(Directory::new("incoming").with_collision(Collision::Keep));
/// let scp = Scp::new(identity).with_service(storage);
/// # let _ = scp;
/// ```
#[derive(Debug, Clone)]
pub struct Directory<N = SopInstanceUid> {
    root: PathBuf,
    naming: N,
    collision: Collision,
    /// The top-level tags to read before naming, ascending, without repeats.
    attributes: Vec<Tag>,
    attribute_limit: usize,
}

impl Directory {
    /// How many bytes of a data set are read at most to find the attributes asked for, by
    /// default ([`with_attribute_limit`](Self::with_attribute_limit)): 1 MiB.
    pub const DEFAULT_ATTRIBUTE_LIMIT: usize = 1024 * 1024;

    /// The handler that writes into `root`, made when the first file is written if it does not
    /// exist, with the naming [`SopInstanceUid`] and [`Collision::Replace`], reading no attributes
    /// of the data set.
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            naming: SopInstanceUid,
            collision: Collision::Replace,
            attributes: Vec::new(),
            attribute_limit: Self::DEFAULT_ATTRIBUTE_LIMIT,
        }
    }
}

impl<N> Directory<N> {
    /// This handler, naming the files with `naming`.
    #[must_use]
    pub fn with_naming<N2: Naming>(self, naming: N2) -> Directory<N2> {
        Directory {
            root: self.root,
            naming,
            collision: self.collision,
            attributes: self.attributes,
            attribute_limit: self.attribute_limit,
        }
    }

    /// This handler, reading the top-level attributes `tags` of each data set before naming its
    /// file, in place of those it read: what the [`Naming`] policy is given as
    /// [`NamingInput::attributes`] (see [Attributes of the data
    /// set](Directory#attributes-of-the-data-set)). None, the default, reads nothing.
    ///
    /// Only top-level elements are read, not those inside a sequence; the read ends with the
    /// highest tag of `tags`, or at the first element past it, so a low tag costs little, and the
    /// data set's Specific Character Set (0008,0005) is read with them to decode their text. The
    /// read relies on the ascending order of tags that PS3.5 §7.1 requires: in a data set out of
    /// order, an attribute that comes after a higher tag is reported absent.
    ///
    /// ```
    /// use dcmkit::dictionary::tags;
    /// use dcmkit::services::storage::Directory;
    ///
    /// let directory = Directory::new("incoming")
    ///     .with_attributes([tags::STUDY_INSTANCE_UID, tags::PATIENT_NAME]);
    /// assert_eq!(directory.attributes(), [tags::PATIENT_NAME, tags::STUDY_INSTANCE_UID]);
    /// ```
    ///
    /// [`NamingInput::attributes`] has a sort by study as a policy.
    #[must_use]
    pub fn with_attributes(mut self, tags: impl IntoIterator<Item = Tag>) -> Self {
        self.attributes = tags.into_iter().collect();
        self.attributes.sort_unstable();
        self.attributes.dedup();
        self
    }

    /// This handler, parsing at most `bytes` bytes of a data set to find the attributes asked
    /// for, and inflating at most as many of a deflated one, in place of
    /// [`DEFAULT_ATTRIBUTE_LIMIT`](Directory::DEFAULT_ATTRIBUTE_LIMIT). One byte more is read, to
    /// tell a data set that ends at the limit, which is read whole, from one that runs past it.
    /// What is read is held in memory until the file is named, for each association that sends
    /// an instance at the time.
    #[must_use]
    pub const fn with_attribute_limit(mut self, bytes: usize) -> Self {
        self.attribute_limit = bytes;
        self
    }

    /// This handler, doing as `collision` says where a file exists already.
    #[must_use]
    pub const fn with_collision(mut self, collision: Collision) -> Self {
        self.collision = collision;
        self
    }

    /// The directory the files are written into.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The naming policy.
    #[must_use]
    pub const fn naming(&self) -> &N {
        &self.naming
    }

    /// What is done where a file exists already.
    #[must_use]
    pub const fn collision(&self) -> Collision {
        self.collision
    }

    /// The top-level attributes read before naming, ascending; none by default.
    #[must_use]
    pub fn attributes(&self) -> &[Tag] {
        &self.attributes
    }

    /// How many bytes of a data set are read at most to find the attributes.
    #[must_use]
    pub const fn attribute_limit(&self) -> usize {
        self.attribute_limit
    }
}

impl<N: Naming> Directory<N> {
    /// Writes the instance `received` as [`store`](StoreHandler::store) does, and says where:
    /// for a [`StoreHandler`] of the application that stores as this one does, and then acts on
    /// the file, or answers otherwise. `store` is this, answering Success where it gives `Ok`.
    ///
    /// It waits for the data set to arrive and for the disk, so it is `async`.
    ///
    /// A handler that writes each instance as `Directory` does, and then hands the file on:
    ///
    /// ```
    /// use dcmkit::net::dimse::Status;
    /// use dcmkit::services::storage::{Directory, Received, StoreHandler, StoreResponse};
    ///
    /// struct Archive(Directory);
    ///
    /// impl StoreHandler for Archive {
    ///     async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
    ///         match self.0.write(received).await {
    ///             Ok(stored) => println!("stored {}", stored.path.display()),
    ///             Err(response) => return response,
    ///         }
    ///         Status::SUCCESS.into()
    ///     }
    /// }
    /// ```
    ///
    /// # Errors
    ///
    /// The response that refuses the request, where the instance is not stored; nothing is
    /// left under a name then (see [Writing](Directory#writing)):
    ///
    /// - the [`Naming`] policy's own, where it refuses to name the file;
    /// - Processing failure, 0110H, where the name has the form of a temporary file's, with an
    ///   Error Comment that says so, or where the File Meta Information cannot be encoded
    ///   ([`Received::file_header`]), or the data set cannot be read to its end, or to the end of
    ///   the attributes asked for, as the association ended;
    /// - Refused: Out of resources, A700H, where the file cannot be written, or moved to its name,
    ///   or every name [`Collision::Unique`] tries is taken (PS3.4 Table B.2-1).
    pub async fn write(&self, received: &mut Received<'_>) -> Result<Stored, StoreResponse> {
        let prefix = if self.attributes.is_empty() {
            Prefix {
                bytes: Vec::new(),
                attributes: Attributes::NONE,
            }
        } else {
            let transfer_syntax = received.transfer_syntax();
            read_prefix(
                received.data(),
                transfer_syntax,
                &self.attributes,
                self.attribute_limit,
            )
            .await
            .map_err(|_| StoreResponse::from(Status::PROCESSING_FAILURE))?
        };
        let mut input = received.naming_input();
        input.attributes = &prefix.attributes;
        let name = self.naming.name(&input)?;
        let header = received
            .file_header()
            .map_err(|_| StoreResponse::from(Status::PROCESSING_FAILURE))?;
        let malformed_sop_instance = malformed(&received.request().sop_instance);
        let mut stored = self
            .write_file(&name, &header, &prefix.bytes, received.data())
            .await
            .map_err(|failure| match failure {
                Failure::Peer => StoreResponse::from(Status::PROCESSING_FAILURE),
                Failure::Disk => out_of_resources(),
                Failure::TemporaryName => with_comment(
                    Status::PROCESSING_FAILURE,
                    "the name is that of a temporary file",
                ),
            })?;
        stored.malformed_sop_instance = malformed_sop_instance;
        Ok(stored)
    }
}

impl<N: Naming> StoreHandler for Directory<N> {
    async fn store(&self, received: &mut Received<'_>) -> StoreResponse {
        match self.write(received).await {
            Ok(_) => Status::SUCCESS.into(),
            Err(response) => response,
        }
    }
}

/// Where [`Directory::write`] stored an instance.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Stored {
    /// The file: the directory ([`Directory::root`], as it was given) joined with the name the
    /// [`Naming`] policy gave, or, under [`Collision::Unique`], the numbered name the file took.
    pub path: PathBuf,
    /// How the file came to be at [`path`](Self::path): written, kept, or numbered.
    pub placement: Placement,
    /// Why the request's Affected SOP Instance UID (0000,1000) is malformed (PS3.5 §9.1), where
    /// it is: the instance was stored all the same, with it in its File Meta Information as
    /// received. The default naming, [`SopInstanceUid`], stores one that is still UI text
    /// ([`NamingInput::sop_instance_text`]); a policy of the application may store others.
    /// `None` for a UID.
    pub malformed_sop_instance: Option<UidError>,
}

/// How [`Directory::write`] placed the file of an instance, as [`Collision`] says: what
/// [`Stored::placement`] tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Placement {
    /// The file is the instance received, under the name the [`Naming`] policy gave: a new file,
    /// one that replaced the file there under [`Collision::Replace`], or, under
    /// [`Collision::Keep`] and [`Collision::Unique`], one whose name was free.
    Written,
    /// The file was there already and kept, under [`Collision::Keep`]: the instance received was
    /// dropped, and the file is the one stored before it. Under the default naming, that is the
    /// same SOP Instance received again.
    Kept,
    /// The file is the instance received, under [`Collision::Unique`], whose name was taken: it
    /// took the numbered name `name-n.ext` instead, `n` from 1 to [`Collision::MAX_UNIQUE`], the
    /// number before the extension.
    Numbered(u32),
}

/// Why [`Directory`] has not stored an instance.
enum Failure {
    /// The data set could not be read: the association ended.
    Peer,
    /// The file could not be written, or moved to its name.
    Disk,
    /// The name has the form of a temporary file's.
    TemporaryName,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Self::Disk
    }
}

/// Refused: Out of resources, A700H, with a comment that names no path.
fn out_of_resources() -> StoreResponse {
    with_comment(OUT_OF_RESOURCES, "the instance could not be written")
}

/// The response with `status` and the Error Comment `comment`.
fn with_comment(status: Status, comment: &str) -> StoreResponse {
    let response = StoreResponse::new(status);
    match ErrorComment::new(comment) {
        Ok(comment) => response.with_error_comment(comment),
        Err(_) => response,
    }
}

/// Whether `file_name` has the form of a temporary file's: `.<name>.<n>.part`, as far as the
/// beginning and the end tell, the end in any case, as a file system may ignore it.
fn is_temporary_name(file_name: &str) -> bool {
    let end = file_name.len().saturating_sub(PART_EXTENSION.len());
    file_name.starts_with('.')
        && file_name
            .get(end..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(PART_EXTENSION))
}

/// The end of the name of a temporary file.
const PART_EXTENSION: &str = ".part";

impl<N> Directory<N> {
    /// Writes the file `name`: `header`, then the data set, `start` and what follows it read
    /// from `data`; says where it is.
    async fn write_file(
        &self,
        name: &SafePath,
        header: &[u8],
        start: &[u8],
        data: &mut (impl AsyncRead + Unpin),
    ) -> Result<Stored, Failure> {
        if is_temporary_name(name.file_name()) {
            return Err(Failure::TemporaryName);
        }
        let target = self.root.join(name.to_path_buf());
        let directory = target.parent().unwrap_or(&self.root).to_path_buf();
        tokio::fs::create_dir_all(&directory).await?;
        let mut partial = Partial::create(&directory, name.file_name()).await?;
        let file = partial.file.as_mut().ok_or(Failure::Disk)?;
        file.write_all(header).await?;
        file.write_all(start).await?;
        let mut buf = vec![0; COPY_BUFFER];
        loop {
            let read = data.read(&mut buf).await.map_err(|_| Failure::Peer)?;
            let Some(chunk) = buf.get(..read).filter(|chunk| !chunk.is_empty()) else {
                break;
            };
            file.write_all(chunk).await?;
        }
        file.flush().await?;
        file.sync_all().await?;
        // Closed before it is moved, which Windows may otherwise refuse.
        drop(partial.file.take());
        let (path, placement) = match self.collision {
            Collision::Replace => {
                tokio::fs::rename(&partial.path, &target).await?;
                partial.moved = true;
                sync_directory(&directory).await?;
                (target, Placement::Written)
            }
            Collision::Keep => {
                if link_no_clobber(&partial.path, &target).await? {
                    sync_directory(&directory).await?;
                    (target, Placement::Written)
                } else {
                    (target, Placement::Kept)
                }
            }
            Collision::Unique => {
                let mut placed = link_no_clobber(&partial.path, &target)
                    .await?
                    .then_some((target, Placement::Written));
                let mut n = 1;
                while placed.is_none() && n <= Collision::MAX_UNIQUE {
                    let numbered = name
                        .with_file_name(&numbered(name.file_name(), n))
                        .map_err(|_| Failure::Disk)?;
                    let path = self.root.join(numbered.to_path_buf());
                    placed = link_no_clobber(&partial.path, &path)
                        .await?
                        .then_some((path, Placement::Numbered(n)));
                    n += 1;
                }
                let placed = placed.ok_or(Failure::Disk)?;
                sync_directory(&directory).await?;
                placed
            }
        };
        Ok(Stored {
            path,
            placement,
            malformed_sop_instance: None,
        })
    }
}

/// How much of the data set is read at a time.
const COPY_BUFFER: usize = 64 * 1024;

/// `file_name` with `-n` before its extension: `x.dcm` → `x-1.dcm`, `x` → `x-1`.
fn numbered(file_name: &str, n: u32) -> String {
    match file_name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => format!("{stem}-{n}.{extension}"),
        _ => format!("{file_name}-{n}"),
    }
}

/// Puts the file `from` under the name `to` too, unless something has that name already:
/// whether it did. A hard link, which never replaces a file; where the file system has none, the
/// name is checked, then the file moved, which a file made between the two would lose to.
async fn link_no_clobber(from: &Path, to: &Path) -> io::Result<bool> {
    match tokio::fs::hard_link(from, to).await {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => {
            if tokio::fs::try_exists(to).await? {
                return Ok(false);
            }
            // No hard links here: moved, which leaves no temporary file behind.
            tokio::fs::rename(from, to).await.map_err(|_| error)?;
            Ok(true)
        }
    }
}

/// Flushes the entries of `directory` to disk, so that a name a file was moved to survives a
/// crash: where the platform can open a directory for it, on Unix.
async fn sync_directory(directory: &Path) -> io::Result<()> {
    if cfg!(unix) {
        tokio::fs::File::open(directory).await?.sync_all().await?;
    }
    Ok(())
}

/// The number of the next temporary file of this process.
static PARTS: AtomicU64 = AtomicU64::new(0);

/// How many names a temporary file tries before it gives up: another file of the name exists.
const PART_ATTEMPTS: u32 = 16;

/// A temporary file, removed when dropped unless it was moved to its name: what is left of an
/// instance whose transfer failed, or whose handler was dropped while it wrote, is never a file
/// under the name.
struct Partial {
    path: PathBuf,
    file: Option<tokio::fs::File>,
    /// Whether it has been moved to its name, and is no temporary file any more.
    moved: bool,
}

impl Partial {
    /// A new temporary file for `file_name`, in `directory`: `.<file_name>.<pid>-<n>.part`, with
    /// `file_name` cut short where the name would be too long.
    async fn create(directory: &Path, file_name: &str) -> io::Result<Self> {
        let mut last = io::Error::from(io::ErrorKind::AlreadyExists);
        for _ in 0..PART_ATTEMPTS {
            let n = PARTS.fetch_add(1, Ordering::Relaxed);
            let suffix = format!(".{}-{n}{PART_EXTENSION}", std::process::id());
            let room = SafePath::MAX_COMPONENT_LEN - 1 - suffix.len();
            let mut end = file_name.len().min(room);
            while !file_name.is_char_boundary(end) {
                end -= 1;
            }
            let stem = file_name.get(..end).unwrap_or_default();
            let path = directory.join(format!(".{stem}{suffix}"));
            match tokio::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .await
            {
                Ok(file) => {
                    return Ok(Self {
                        path,
                        file: Some(file),
                        moved: false,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => last = error,
                Err(error) => return Err(error),
            }
        }
        Err(last)
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        // Closed first, then removed: synchronously, as a drop cannot wait, and the removal of
        // one name is short.
        drop(self.file.take());
        if !self.moved {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use crate::core::Uid;
    use crate::dictionary::uids;
    use crate::net::dimse::{CStoreRq, Priority, Status, StatusDetail};
    use crate::net::negotiation::{ImplementationIdentity, Name};
    use crate::net::server::Connection;
    use crate::parser::Implementation;

    use super::{Naming, NamingInput, SafePath, SopInstanceUid, is_temporary_name, numbered};
    use crate::services::storage::attributes::NO_ATTRIBUTES;

    fn uid(text: &str) -> Uid {
        Uid::new(text).expect("a UID")
    }

    /// What a policy is given for `request`.
    fn input<'a>(
        request: &'a CStoreRq,
        implementation: &'a ImplementationIdentity,
    ) -> NamingInput<'a> {
        let title = "STORE_SCU".parse().expect("a title");
        NamingInput {
            connection: Connection::new(1, SocketAddr::from(([127, 0, 0, 1], 104))),
            calling_ae_title: title,
            called_ae_title: title,
            peer_ae_title: title,
            own_ae_title: title,
            peer_implementation: implementation,
            own_implementation: implementation,
            request,
            transfer_syntax: uid(uids::EXPLICIT_VR_LITTLE_ENDIAN),
            attributes: &NO_ATTRIBUTES,
        }
    }

    // Covers: REQ-SVC-0006
    #[test]
    fn the_sop_instance_uid_or_invalid_sop_instance() {
        let implementation = ImplementationIdentity::from(Implementation::LIBRARY);
        let instance = uid("1.2.826.0.1.3680043.9.9999.759.1");
        let mut request = CStoreRq::new(1, uid(uids::CT_IMAGE_STORAGE), instance, Priority::Medium);
        assert_eq!(
            input(&request, &implementation).sop_instance_uid(),
            Ok(instance)
        );
        assert_eq!(
            SopInstanceUid.name(&input(&request, &implementation)).ok(),
            SafePath::new("1.2.826.0.1.3680043.9.9999.759.1.dcm").ok()
        );
        for malformed in [&b"../x"[..], b"1.02", b"", b"1.2.\0"] {
            request.sop_instance = Name::Invalid(malformed.to_vec());
            let response = input(&request, &implementation)
                .sop_instance_uid()
                .expect_err("refused");
            assert_eq!(response.status, Status::INVALID_SOP_INSTANCE);
            assert_eq!(response.detail, StatusDetail::new());
        }
    }

    // Covers: REQ-SVC-0006, REQ-SVC-0002
    // A malformed UID that is UI text names its file by its bytes (#807): the name is
    // safe, and peers send such legacy UIDs as they are.
    #[test]
    fn the_default_naming_names_a_malformed_uid_that_is_ui_text_by_its_bytes() {
        let implementation = ImplementationIdentity::from(Implementation::LIBRARY);
        let mut request = CStoreRq::new(
            1,
            uid(uids::CT_IMAGE_STORAGE),
            uid("1.2.3"),
            Priority::Medium,
        );
        let longest = format!("1..{}", "2".repeat(61));
        assert_eq!(longest.len(), Uid::MAX_LEN);
        for (malformed, file_name) in [
            (".", "..dcm"),
            ("..", "...dcm"),
            ("1..2", "1..2.dcm"),
            (".1.2", ".1.2.dcm"),
            ("1.2.", "1.2..dcm"),
            ("1.02", "1.02.dcm"),
            ("3.4", "3.4.dcm"),
            (longest.as_str(), format!("{longest}.dcm").as_str()),
        ] {
            request.sop_instance = Name::Invalid(malformed.as_bytes().to_vec());
            let input = input(&request, &implementation);
            assert_eq!(input.sop_instance_text(), Ok(malformed), "{malformed}");
            let path = SopInstanceUid.name(&input).expect("named");
            assert_eq!(path.as_str(), file_name, "{malformed}");
            assert_eq!(path.components().count(), 1, "{malformed}");
            // `sop_instance_uid` still refuses it, for the policies that need a UID.
            assert!(input.sop_instance_uid().is_err(), "{malformed}");
        }
        // A UID is its own text.
        request.sop_instance = Name::Valid(uid("1.2.3"));
        assert_eq!(
            input(&request, &implementation).sop_instance_text(),
            Ok("1.2.3")
        );

        // No UI text: refused with Invalid SOP Instance, 0117H, as before.
        let too_long = format!("1..{}", "2".repeat(62));
        assert_eq!(too_long.len(), Uid::MAX_LEN + 1);
        for malformed in [
            too_long.as_bytes(),
            b"../x",
            b"",
            b"1.2.\0",
            b"1.2 3",
            b"1/2",
            b"CON",
            b"1.2\xff",
        ] {
            request.sop_instance = Name::Invalid(malformed.to_vec());
            for refused in [
                input(&request, &implementation)
                    .sop_instance_text()
                    .map(|_| ()),
                SopInstanceUid
                    .name(&input(&request, &implementation))
                    .map(|_| ()),
            ] {
                let response = refused.expect_err("refused");
                assert_eq!(response.status, Status::INVALID_SOP_INSTANCE);
                assert_eq!(response.detail, StatusDetail::new());
            }
        }
    }

    #[test]
    fn the_names_of_temporary_files_are_known() {
        assert!(is_temporary_name(".1.2.3.dcm.7-0.part"));
        assert!(is_temporary_name(".x.PART"));
        assert!(!is_temporary_name("x.part"));
        assert!(!is_temporary_name(".part.dcm"));
        assert!(!is_temporary_name(".x"));
    }

    #[test]
    fn a_unique_name_numbers_the_stem() {
        assert_eq!(numbered("1.2.3.dcm", 1), "1.2.3-1.dcm");
        assert_eq!(numbered("x", 12), "x-12");
        assert_eq!(numbered(".hidden", 2), ".hidden-2");
    }
}
