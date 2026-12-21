//! The default handler of the Storage SCP: each instance written into a directory as a Part-10
//! file, under a name a naming policy gives.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dcmkit_core::{Uid, Vr};
use dcmkit_dictionary::tags;
use dcmkit_encoding::{EncodeOptions, TransferSyntax};
use dcmkit_net::dimse::{CStoreRq, ErrorComment, Status};
use dcmkit_net::negotiation::{AeTitle, ImplementationIdentity};
use dcmkit_net::server::Connection;
use dcmkit_object::{DataElement, Dataset, DicomFile};
use dcmkit_parser::encode_dataset;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::{OUT_OF_RESOURCES, Received, SafePath, StoreHandler, StoreResponse};

/// The facts of a received C-STORE request a [`Naming`] policy names its file from: those of
/// [`Received`], without the data set, which is written to disk as it arrives and never parsed.
///
/// The AE titles, the peer's implementation and the request, its UIDs and other fields, come
/// from the peer, and are untrusted: a policy makes its path with [`SafePath`], which refuses
/// what would leave the directory. The connection, this SCP's implementation and the transfer
/// syntax, which this SCP chose, are not the peer's to say.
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
}

impl NamingInput<'_> {
    /// The request's Affected SOP Instance UID, or, where it is malformed, the response that
    /// refuses the request with Invalid SOP Instance, 0117H: a UID that violates the UID
    /// construction rules (PS3.7 §C.5.12, §9.1.1.1.9; PS3.5 §9.1). A [`Naming`] policy returns it
    /// with `?`.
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
}

/// How [`Directory`] names the file of a received instance: a path relative to the directory,
/// or the response to send instead, with nothing written.
///
/// It only computes, so it is an ordinary method, not an `async` one (ADR 0007 §6). A closure
/// `Fn(&NamingInput<'_>) -> Result<SafePath, StoreResponse>` is one, as is [`SopInstanceUid`],
/// the default.
///
/// The usual refusals need no mapping: [`NamingInput::sop_instance_uid`] gives the SOP Instance
/// UID or Invalid SOP Instance, 0117H, and a [`SafePathError`](super::SafePathError) converts
/// into Processing failure, 0110H, so both go with `?`.
///
/// ```
/// use dcmkit_net::dimse::Status;
/// use dcmkit_services::storage::{Naming, NamingInput, SafePath, StoreResponse};
///
/// /// `<SOP Class UID>/<SOP Instance UID>.dcm`.
/// struct BySopClass;
///
/// impl Naming for BySopClass {
///     fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
///         let sop_class = input.request.sop_class.uid().ok_or(Status::PROCESSING_FAILURE)?;
///         let file_name = format!("{}.dcm", input.sop_instance_uid()?);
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
/// use dcmkit_services::storage::{Directory, Naming, NamingInput, SafePath, StoreResponse};
///
/// let by_title: Box<dyn Naming> = Box::new(|input: &NamingInput<'_>| {
///     let file_name = format!("{}.dcm", input.sop_instance_uid()?);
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
/// Only a well-formed UID names a file (PS3.5 §9.1): digits and dots, at most 64 characters,
/// each component without a leading zero. A malformed one is refused with Invalid SOP Instance,
/// 0117H (PS3.7 §C.5.12), and nothing is written.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct SopInstanceUid;

impl Naming for SopInstanceUid {
    fn name(&self, input: &NamingInput<'_>) -> Result<SafePath, StoreResponse> {
        // A well-formed UID and `.dcm` always make a safe path: the conversion of the error is
        // never used.
        Ok(SafePath::new(&format!(
            "{}.dcm",
            input.sop_instance_uid()?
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
/// The file is the File Preamble (zeros), `DICM`, the File Meta Information (PS3.10 §7.1), and
/// the data set as it arrived, byte for byte, never decoded nor encoded again: a deflated one
/// stays deflated, one that is not conformant stays as it is. The File Meta Information has:
///
/// - File Meta Information Group Length (0002,0000) and Version (0002,0001), `00H 01H`;
/// - Media Storage SOP Class and Instance UID (0002,0002), (0002,0003): the request's Affected
///   SOP Class and Instance UIDs, as received;
/// - Transfer Syntax UID (0002,0010): that of the presentation context;
/// - Implementation Class UID (0002,0012) and Version Name (0002,0013): this SCP's, the writer's,
///   as the acceptance of the association announced it ([`Received::own_implementation`]);
/// - Source and Sending Application Entity Title (0002,0016), (0002,0017): the peer's AE title
///   ([`Received::peer_ae_title`]), the calling one where the peer requested the association,
///   the called one on the SCU of a C-GET; Receiving Application Entity Title (0002,0018): this
///   side's ([`Received::own_ae_title`]).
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
/// use dcmkit_parser::Implementation;
/// use dcmkit_services::scp::Scp;
/// use dcmkit_services::storage::{Collision, Directory, Storage};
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
}

impl Directory {
    /// The handler that writes into `root`, made when the first file is written if it does not
    /// exist, with the naming [`SopInstanceUid`] and [`Collision::Replace`].
    #[must_use]
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            naming: SopInstanceUid,
            collision: Collision::Replace,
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
        }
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
}

impl<N: Naming> Directory<N> {
    /// Writes the instance `received` as [`store`](StoreHandler::store) does, and says where:
    /// for a [`StoreHandler`] of the application that stores as this one does, and then acts on
    /// the file, or answers otherwise. `store` is this, answering Success where it gives `Ok`.
    ///
    /// It waits for the data set to arrive and for the disk, so it is `async` (ADR 0007 §6).
    ///
    /// A handler that writes each instance as `Directory` does, and then hands the file on:
    ///
    /// ```
    /// use dcmkit_net::dimse::Status;
    /// use dcmkit_services::storage::{Directory, Received, StoreHandler, StoreResponse};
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
    ///   Error Comment that says so, or where the File Meta Information cannot be encoded, or the
    ///   data set cannot be read to its end, as the association ended;
    /// - Refused: Out of resources, A700H, where the file cannot be written, or moved to its name,
    ///   or every name [`Collision::Unique`] tries is taken (PS3.4 Table B.2-1).
    pub async fn write(&self, received: &mut Received<'_>) -> Result<Stored, StoreResponse> {
        let name = self.naming.name(&received.naming_input())?;
        let header =
            file_header(received).map_err(|_| StoreResponse::from(Status::PROCESSING_FAILURE))?;
        self.write_file(&name, &header, received.data())
            .await
            .map_err(|failure| match failure {
                Failure::Peer => Status::PROCESSING_FAILURE.into(),
                Failure::Disk => out_of_resources(),
                Failure::TemporaryName => with_comment(
                    Status::PROCESSING_FAILURE,
                    "the name is that of a temporary file",
                ),
            })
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
    /// Writes the file `name`: `header`, then the data set read from `data`; says where it is.
    async fn write_file(
        &self,
        name: &SafePath,
        header: &[u8],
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
        Ok(Stored { path, placement })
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

/// The File Preamble, `DICM`, and the File Meta Information of the file of `received`
/// (PS3.10 §7.1, Table 7.1-1), in Explicit VR Little Endian.
fn file_header(received: &Received<'_>) -> Result<Vec<u8>, dcmkit_encoding::EncodeError> {
    let request = received.request();
    let own = received.own_implementation();
    // The peer sent the instance, whichever side requested the association: on the SCU of a
    // C-GET, it is the called AE.
    let calling = received.peer_ae_title();
    let called = received.own_ae_title();
    let transfer_syntax = received.transfer_syntax();
    let mut meta = Dataset::new();
    let elements = [
        (
            tags::FILE_META_INFORMATION_VERSION,
            Vr::Ob,
            &[0x00, 0x01][..],
        ),
        (
            tags::MEDIA_STORAGE_SOP_CLASS_UID,
            Vr::Ui,
            request.sop_class.as_bytes(),
        ),
        (
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
            Vr::Ui,
            request.sop_instance.as_bytes(),
        ),
        (
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            transfer_syntax.as_bytes(),
        ),
        (
            tags::IMPLEMENTATION_CLASS_UID,
            Vr::Ui,
            own.class_uid.as_bytes(),
        ),
        (
            tags::SOURCE_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            calling.as_str().as_bytes(),
        ),
        (
            tags::SENDING_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            calling.as_str().as_bytes(),
        ),
        (
            tags::RECEIVING_APPLICATION_ENTITY_TITLE,
            Vr::Ae,
            called.as_str().as_bytes(),
        ),
    ];
    for (tag, vr, value) in elements {
        meta.insert(DataElement::bytes(tag, vr, value));
    }
    if let Some(version_name) = own.version_name.as_deref() {
        meta.insert(DataElement::bytes(
            tags::IMPLEMENTATION_VERSION_NAME,
            Vr::Sh,
            version_name,
        ));
    }
    let mut group = Vec::new();
    encode_dataset(
        &meta,
        TransferSyntax::ExplicitVrLittleEndian,
        EncodeOptions::new(),
        &mut group,
    )?;
    let group_length = u32::try_from(group.len()).unwrap_or(u32::MAX);
    let mut header = vec![0; DicomFile::PREAMBLE_LEN];
    header.extend_from_slice(b"DICM");
    let tag = tags::FILE_META_INFORMATION_GROUP_LENGTH;
    header.extend_from_slice(&tag.group.to_le_bytes());
    header.extend_from_slice(&tag.element.to_le_bytes());
    header.extend_from_slice(Vr::Ul.code().as_bytes());
    header.extend_from_slice(&4_u16.to_le_bytes());
    header.extend_from_slice(&group_length.to_le_bytes());
    header.extend_from_slice(&group);
    Ok(header)
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use dcmkit_core::Uid;
    use dcmkit_dictionary::uids;
    use dcmkit_net::dimse::{CStoreRq, Priority, Status, StatusDetail};
    use dcmkit_net::negotiation::{ImplementationIdentity, Name};
    use dcmkit_net::server::Connection;
    use dcmkit_parser::Implementation;

    use super::{Naming, NamingInput, SafePath, SopInstanceUid, is_temporary_name, numbered};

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
            for refused in [
                input(&request, &implementation)
                    .sop_instance_uid()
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
