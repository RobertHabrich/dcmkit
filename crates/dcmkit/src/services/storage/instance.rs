//! An instance to send: its UIDs, its transfer syntax, and where its encoded data set is.

use std::fmt;
use std::io::{self, BufReader, SeekFrom};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};

use crate::core::{Tag, Uid, UidError, Vr};
use crate::dictionary::tags;
use crate::encoding::{EncodeError, EncodeOptions, TransferSyntax, deflate};
use crate::net::dimse::{CStoreRq, Priority};
use crate::net::negotiation::Name;
use crate::object::{Dataset, Origin, trim_padding};
use crate::parser::{ParseError, ReadOptions, encode_dataset, read_file_header_from};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, ReadBuf, Take};

/// Why an [`Instance`] cannot be made.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum InstanceError {
    /// The file cannot be opened or read.
    #[error("cannot read the file: {0}")]
    Io(#[source] io::Error),

    /// The file's header cannot be read: it is no DICOM file, or its File Meta Information has
    /// no end that can be found ([`read_file_header_from`]).
    #[error("cannot read the file's header: {0}")]
    Read(#[source] ParseError),

    /// The file is a bare data set without File Meta Information, which names no UIDs to send it
    /// with.
    #[error("the file has no File Meta Information")]
    NoFileMeta,

    /// The UID that names what is sent is not there, or is empty: in the File Meta Information of
    /// a file, Media Storage SOP Class UID (0002,0002), Media Storage SOP Instance UID (0002,0003)
    /// or Transfer Syntax UID (0002,0010); in a data set, SOP Class UID (0008,0016) or SOP
    /// Instance UID (0008,0018).
    #[error("no {tag} UID")]
    MissingUid {
        /// The element the UID is missing from.
        tag: Tag,
    },

    /// A UID that names what is sent is malformed (PS3.5 §9.1), so it cannot be sent in a
    /// command (PS3.7 §6.3.1).
    ///
    /// A SOP Instance UID is this only if it is no UI text either ([`Name::is_ui_text`]): one
    /// that is, such as one with an empty component, is kept as it is stored or given, and sent
    /// so ([`Instance::malformed_sop_instance`]). That is the Media Storage SOP Instance UID
    /// (0002,0003) of a file [`open`](Instance::open)ed, and the SOP Instance given to
    /// [`from_file`](Instance::from_file) or [`from_encoded`](Instance::from_encoded), whose tag
    /// here is Affected SOP Instance UID (0000,1000), the field it would be sent in.
    #[error("the {tag} UID {value:?} is malformed: {source}")]
    InvalidUid {
        /// The element.
        tag: Tag,
        /// Its value, without its padding, any bytes that are no UTF-8 replaced.
        value: String,
        /// What is wrong with it.
        #[source]
        source: UidError,
    },

    /// The data set is empty, or of odd length: it cannot be sent (PS3.5 §7.1, PS3.8 Annex E.1),
    /// and a peer could not read it.
    #[error("the data set is {len} bytes long: it is empty, or of odd length")]
    DataSetLength {
        /// Its length in bytes.
        len: u64,
    },

    /// The data set cannot be encoded in the transfer syntax asked for ([`encode_dataset`]).
    #[error("cannot encode the data set: {0}")]
    Encode(#[source] EncodeError),
}

/// An instance for the Storage SCU to send: its SOP Class, its SOP Instance, the transfer syntax
/// its data set is encoded in, and where that encoded data set is.
///
/// The data set is sent as it is encoded, byte for byte: it is not decoded, nor converted into
/// another transfer syntax (REQ-SVC-0007), unless you ask for it. So the transfer syntax is a
/// [`Uid`], which can name one the library cannot decode, such as a private one, and a file whose
/// data set is not conformant is sent as it is. There are two exceptions, both for a peer that
/// accepted no context in the instance's transfer syntax. A [`StoreScu`](super::StoreScu) with a
/// [`Transcoding`](super::Transcoding) sends a transcoded copy (REQ-SVC-0008), and a C-GET SCP
/// ([`Get`](crate::services::query_retrieve::Get)) converts a data set between Explicit and
/// Implicit VR Little Endian, as its [`Conversion`](crate::services::query_retrieve::Conversion)
/// says.
///
/// - [`open`](Self::open) takes a file: the data set is the rest of the file after its File Meta
///   Information, which names the UIDs. It stays on disk, and is read from there as it is sent.
/// - [`from_file`](Self::from_file) takes a file whose UIDs the caller knows, a database's, say,
///   and reads nothing of it until it is sent.
/// - [`from_dataset`](Self::from_dataset) encodes a data set built in memory, once.
/// - [`from_encoded`](Self::from_encoded) takes a data set already encoded, with its UIDs.
///
/// The SOP Instance UID of an instance is a [`Name`]: a UID, or one that is malformed but still
/// UI text, the bytes a file is stored with or the caller gives, which are sent as they are
/// ([`malformed_sop_instance`](Self::malformed_sop_instance)).
///
/// An instance is cheap to clone: a file's is a path, and an offset, an encoded data set is
/// shared.
#[derive(Clone)]
pub struct Instance {
    sop_class_uid: Uid,
    /// A UID, or a malformed name that is UI text ([`Name::is_ui_text`]).
    sop_instance_uid: Name,
    transfer_syntax_uid: Uid,
    data: Data,
}

/// Where the encoded data set of an [`Instance`] is.
#[derive(Clone)]
enum Data {
    /// In a file, `len` bytes from `start`.
    File { path: PathBuf, start: u64, len: u64 },
    /// In a file, after its File Meta Information, which is found only when it is sent.
    Lazy { path: PathBuf },
    /// In memory.
    Memory(Arc<[u8]>),
}

impl fmt::Debug for Instance {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("Instance");
        debug
            .field("sop_class", &self.sop_class_uid)
            .field("sop_instance", &self.sop_instance_uid)
            .field("transfer_syntax", &self.transfer_syntax_uid);
        match &self.data {
            Data::File { path, start, len } => debug
                .field("path", path)
                .field("start", start)
                .field("len", len),
            Data::Lazy { path } => debug.field("path", path),
            Data::Memory(bytes) => debug.field("len", &bytes.len()),
        };
        debug.finish()
    }
}

impl Instance {
    /// The instance stored in the file at `path`: its UIDs from the File Meta Information, Media
    /// Storage SOP Class UID (0002,0002), Media Storage SOP Instance UID (0002,0003) and Transfer
    /// Syntax UID (0002,0010) (PS3.10 §7.1), and its data set the rest of the file after the File
    /// Meta Information, as it is stored (REQ-SVC-0007).
    ///
    /// A Media Storage SOP Instance UID that is malformed (PS3.5 §9.1) but still UI text, digits
    /// and periods, 64 at most (PS3.5 Table 6.2-1), such as one with an empty component, is kept
    /// as it is stored, without its padding, and sent so: a peer can still read it.
    /// [`malformed_sop_instance`](Self::malformed_sop_instance) says why it is malformed, and
    /// the [`Outcome`](super::Outcome) of a run reports it. Any other malformed UID, and a
    /// malformed SOP Class UID, which has to match the abstract syntax of a presentation context
    /// (PS3.7 §9.1.1.1), is [`InstanceError::InvalidUid`].
    ///
    /// Only the header is read, with [`read_file_header_from`] on a blocking thread of the
    /// runtime (it needs one: [`spawn_blocking`](tokio::task::spawn_blocking)), as
    /// [`read_file_from`](crate::parser::read_file_from) reads it: a damaged File Meta
    /// Information (REQ-PARSE-0017) is found all the same, and so is a bare data set led by one
    /// (REQ-PARSE-0007). The data set is not read: whether it is conformant, or in a transfer
    /// syntax the library can decode, does not matter. It is read from the file as it is sent,
    /// as long as it was when the file was opened.
    ///
    /// # Errors
    ///
    /// [`InstanceError::Io`] if the file cannot be read, [`InstanceError::Read`] if its header
    /// cannot, [`InstanceError::NoFileMeta`] for a bare data set without File Meta Information,
    /// [`InstanceError::MissingUid`] and [`InstanceError::InvalidUid`] for a UID that is not
    /// there or malformed (for a bare data set, a Transfer Syntax UID the reader inferred is not
    /// there: a leading group 0002 that names none is [`InstanceError::MissingUid`] if the data
    /// set's encoding infers, and [`InstanceError::Read`] with
    /// [`ParseError::UnrecognizedEncoding`] if it does not), but for a malformed SOP Instance UID
    /// that is UI text, which is kept, and [`InstanceError::DataSetLength`] for a data set that
    /// is empty or of odd length.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, InstanceError> {
        let path = path.as_ref().to_path_buf();
        let (header, file_len, path) = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::open(&path).map_err(InstanceError::Io)?;
            let file_len = file.metadata().map_err(InstanceError::Io)?.len();
            let options = ReadOptions::new().with_allow_raw(true);
            let header = read_file_header_from(&mut BufReader::new(file), options)
                .map_err(InstanceError::Read)?;
            Ok::<_, InstanceError>((header, file_len, path))
        })
        .await
        .map_err(|error| InstanceError::Io(io::Error::other(error)))??;
        match header.origin {
            Origin::Raw {
                meta_group: false, ..
            } => return Err(InstanceError::NoFileMeta),
            Origin::Raw {
                transfer_syntax_declared: false,
                ..
            } => {
                return Err(InstanceError::MissingUid {
                    tag: tags::TRANSFER_SYNTAX_UID,
                });
            }
            _ => {}
        }
        let meta = header.meta.elements();
        let sop_class = uid_in(meta, tags::MEDIA_STORAGE_SOP_CLASS_UID)?;
        let sop_instance = ui_text_in(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID)?;
        let transfer_syntax = uid_in(meta, tags::TRANSFER_SYNTAX_UID)?;
        let len = file_len.saturating_sub(header.dataset_start);
        check_len(len)?;
        Ok(Self {
            sop_class_uid: sop_class,
            sop_instance_uid: sop_instance,
            transfer_syntax_uid: transfer_syntax,
            data: Data::File {
                path,
                start: header.dataset_start,
                len,
            },
        })
    }

    /// The instance of SOP Class `sop_class` and SOP Instance `sop_instance` stored in the file at
    /// `path`, its data set encoded in `transfer_syntax`: for an application that knows what its
    /// files hold, from a database say, and has many of them to send, as a C-MOVE SCP has.
    ///
    /// Nothing is read here, and the file need not exist yet. When the instance is sent,
    /// [`data`](Self::data) reads the file's header, as [`open`](Self::open) does, and sends the
    /// rest of the file after it, as it is stored (REQ-SVC-0007). What goes wrong then, a file
    /// that cannot be read, a header that cannot, a data set that is empty or of odd length, or a
    /// File Meta Information that declares another transfer syntax than `transfer_syntax`, is an
    /// error of [`data`](Self::data), for which [`store`](super::store) sends nothing and the
    /// association goes on ([`StoreError::Open`](super::StoreError::Open)). The UIDs are not
    /// compared with the file's: they are the caller's word.
    ///
    /// Unlike [`open`](Self::open), which needs the UIDs of a File Meta Information, this also
    /// sends a bare data set without one, from its first byte, and one led by a group 0002 that
    /// declares no Transfer Syntax UID (0002,0010), from its end: in `transfer_syntax`, which
    /// nothing in the file contradicts then. Whether that is the encoding the data set is in is
    /// the caller's word too.
    ///
    /// `sop_instance` is a [`Uid`], or a [`Name`]: one that is malformed (PS3.5 §9.1) but UI text
    /// without its padding ([`Name::is_ui_text`]), such as a database holds for a file that is
    /// stored with it, is kept so, and sent as [`open`](Self::open) sends it. Any other malformed
    /// one is an error of [`data`](Self::data) too, [`InstanceError::InvalidUid`], and nothing is
    /// sent.
    #[must_use]
    pub fn from_file(
        path: impl Into<PathBuf>,
        sop_class: Uid,
        sop_instance: impl Into<Name>,
        transfer_syntax: Uid,
    ) -> Self {
        Self {
            sop_class_uid: sop_class,
            sop_instance_uid: unpadded(sop_instance.into()),
            transfer_syntax_uid: transfer_syntax,
            data: Data::Lazy { path: path.into() },
        }
    }

    /// The instance of `dataset`, a data set built in memory, encoded once in `transfer_syntax`
    /// with [`encode_dataset`] and its default options, and kept so: its UIDs are its SOP Class
    /// UID (0008,0016) and SOP Instance UID (0008,0018). Every element of the data set is
    /// encoded, as [`encode_dataset`] encodes it. A deflated transfer syntax has the encoded data
    /// set deflated, and padded to an even length, as PS3.5 Annex A.5 says.
    ///
    /// # Errors
    ///
    /// [`InstanceError::MissingUid`] and [`InstanceError::InvalidUid`] for a UID that is not
    /// there or malformed, [`InstanceError::Encode`] if the data set cannot be encoded, and
    /// [`InstanceError::DataSetLength`] if it is empty.
    pub fn from_dataset(
        dataset: &Dataset<'_>,
        transfer_syntax: TransferSyntax,
    ) -> Result<Self, InstanceError> {
        let sop_class = uid_in(dataset, tags::SOP_CLASS_UID)?;
        let sop_instance = uid_in(dataset, tags::SOP_INSTANCE_UID)?;
        let mut encoded = Vec::new();
        encode_dataset(dataset, transfer_syntax, EncodeOptions::new(), &mut encoded)
            .map_err(InstanceError::Encode)?;
        if transfer_syntax.is_deflated() {
            encoded = deflate(&encoded);
            if encoded.len() % 2 == 1 {
                encoded.push(0);
            }
        }
        // Every transfer syntax the library knows has a well-formed UID.
        let uid = Uid::new(transfer_syntax.uid()).map_err(|source| InstanceError::InvalidUid {
            tag: tags::TRANSFER_SYNTAX_UID,
            value: transfer_syntax.uid().to_owned(),
            source,
        })?;
        Self::from_encoded(sop_class, sop_instance, uid, encoded)
    }

    /// The instance of SOP Class `sop_class` and SOP Instance `sop_instance` whose data set is
    /// `data`, encoded in `transfer_syntax`, and sent as it is.
    ///
    /// `sop_instance` is a [`Uid`], or a [`Name`]: one that is malformed (PS3.5 §9.1) but UI text
    /// without its padding ([`Name::is_ui_text`]) is kept so, and sent as [`open`](Self::open)
    /// sends it.
    ///
    /// # Errors
    ///
    /// [`InstanceError::InvalidUid`] for a malformed `sop_instance` that is no UI text, and
    /// [`InstanceError::DataSetLength`] if `data` is empty or of odd length.
    pub fn from_encoded(
        sop_class: Uid,
        sop_instance: impl Into<Name>,
        transfer_syntax: Uid,
        data: impl Into<Arc<[u8]>>,
    ) -> Result<Self, InstanceError> {
        let sop_instance = unpadded(sop_instance.into());
        check_ui_text(&sop_instance)?;
        let data = data.into();
        check_len(data.len() as u64)?;
        Ok(Self {
            sop_class_uid: sop_class,
            sop_instance_uid: sop_instance,
            transfer_syntax_uid: transfer_syntax,
            data: Data::Memory(data),
        })
    }

    /// The SOP Class, the Affected SOP Class UID (0000,0002) of the C-STORE request.
    #[must_use]
    pub const fn sop_class(&self) -> Uid {
        self.sop_class_uid
    }

    /// The SOP Instance, the Affected SOP Instance UID (0000,1000) of the C-STORE request: a
    /// UID, or the malformed one a file is stored with
    /// ([`malformed_sop_instance`](Self::malformed_sop_instance)).
    #[must_use]
    pub const fn sop_instance(&self) -> &Name {
        &self.sop_instance_uid
    }

    /// Why the SOP Instance UID is malformed (PS3.5 §9.1), if it is: one that is UI text, which is
    /// sent as it is all the same; or, for an instance [`from_file`](Self::from_file), one that is
    /// not, which is not sent. `None` for a UID.
    #[must_use]
    pub fn malformed_sop_instance(&self) -> Option<UidError> {
        self.sop_instance_uid.malformed()
    }

    /// The C-STORE request of the instance, with these fields: its Affected SOP Instance UID
    /// sent as it is, if it is malformed, as the instance holds only UI text.
    pub(in crate::services) fn request(&self, message_id: u16, priority: Priority) -> CStoreRq {
        CStoreRq {
            message_id,
            sop_class: Name::Valid(self.sop_class_uid),
            sop_instance: self.sop_instance_uid.clone(),
            priority,
            move_originator_ae_title: None,
            move_originator_message_id: None,
            allow_malformed_sop_instance: true,
        }
    }

    /// The transfer syntax the data set is encoded in, and sent in.
    #[must_use]
    pub const fn transfer_syntax(&self) -> Uid {
        self.transfer_syntax_uid
    }

    /// The length of the encoded data set in bytes; `None` for an instance
    /// [`from_file`](Self::from_file), whose data set is found only when it is sent.
    #[must_use]
    pub fn data_len(&self) -> Option<u64> {
        match &self.data {
            Data::File { len, .. } => Some(*len),
            Data::Lazy { .. } => None,
            Data::Memory(bytes) => Some(bytes.len() as u64),
        }
    }

    /// The file the data set is in, if it is in one: an instance [`open`](Self::open)ed, or
    /// made [`from_file`](Self::from_file).
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match &self.data {
            Data::File { path, .. } | Data::Lazy { path } => Some(path),
            Data::Memory(_) => None,
        }
    }

    /// The encoded data set, to read as it is sent: from the file, which this opens again, and
    /// in which it seeks to where the data set starts, or from memory. Nothing is read ahead of
    /// the reader: the data set is never held whole.
    ///
    /// For an instance [`from_file`](Self::from_file), this first reads the file's header, on a
    /// blocking thread of the runtime, to find where the data set starts.
    ///
    /// # Errors
    ///
    /// The [`io::Error`] of opening the file, or of seeking in it. For an instance
    /// [`from_file`](Self::from_file), one of kind [`io::ErrorKind::InvalidData`] too if its
    /// header cannot be read, its data set is empty or of odd length, or its File Meta
    /// Information declares another transfer syntax than the instance's, or its SOP Instance UID
    /// is malformed and no UI text ([`InstanceError::InvalidUid`]).
    pub async fn data(&self) -> io::Result<InstanceData> {
        let inner = match &self.data {
            Data::File { path, start, len } => {
                let mut file = tokio::fs::File::open(path).await?;
                file.seek(SeekFrom::Start(*start)).await?;
                Inner::File(file.take(*len))
            }
            Data::Lazy { path } => {
                check_ui_text(&self.sop_instance_uid)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                let path = path.clone();
                let transfer_syntax = self.transfer_syntax_uid;
                let found = tokio::task::spawn_blocking(move || locate(&path, transfer_syntax))
                    .await
                    .map_err(io::Error::other)??;
                let mut file = tokio::fs::File::from_std(found.file);
                file.seek(SeekFrom::Start(found.start)).await?;
                Inner::File(file.take(found.len))
            }
            Data::Memory(bytes) => Inner::Memory(io::Cursor::new(Arc::clone(bytes))),
        };
        Ok(InstanceData { inner })
    }

    /// Where the encoded data set is, found as [`data`](Self::data) finds it, with its errors. It
    /// blocks.
    pub(super) fn encoded(&self) -> io::Result<Encoded> {
        match &self.data {
            Data::File { path, start, len } => {
                let file = std::fs::File::open(path)?;
                if file.metadata()?.len() < start.saturating_add(*len) {
                    return Err(cut_short());
                }
                Ok(Encoded::Part10(file))
            }
            Data::Lazy { path } => {
                check_ui_text(&self.sop_instance_uid)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
                let found = locate(path, self.transfer_syntax_uid)?;
                Ok(if found.declared {
                    Encoded::Part10(found.file)
                } else {
                    Encoded::Bare {
                        file: found.file,
                        start: found.start,
                        len: found.len,
                    }
                })
            }
            Data::Memory(bytes) => Ok(Encoded::Memory(Arc::clone(bytes))),
        }
    }
}

/// Where the encoded data set of an [`Instance`] is, to read it on a blocking thread, wherever in
/// it.
pub(super) enum Encoded {
    /// In a file whose File Meta Information names the transfer syntax of the instance.
    Part10(std::fs::File),
    /// In a file that names none, `len` bytes from `start`.
    Bare {
        file: std::fs::File,
        start: u64,
        len: u64,
    },
    /// In memory.
    Memory(Arc<[u8]>),
}

/// The encoded data set of an [`Instance`], read as it is sent: what [`Instance::data`] gives.
///
/// Reading a file that has become shorter since the instance was opened fails with an error of
/// kind [`io::ErrorKind::UnexpectedEof`] where it ends, rather than giving a data set cut short.
pub struct InstanceData {
    inner: Inner,
}

enum Inner {
    File(Take<tokio::fs::File>),
    Memory(io::Cursor<Arc<[u8]>>),
}

impl fmt::Debug for InstanceData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstanceData").finish_non_exhaustive()
    }
}

impl AsyncRead for InstanceData {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().inner {
            Inner::Memory(bytes) => Pin::new(bytes).poll_read(cx, buf),
            Inner::File(file) => {
                let before = buf.filled().len();
                ready!(Pin::new(&mut *file).poll_read(cx, buf))?;
                if buf.filled().len() == before && buf.remaining() > 0 && file.limit() > 0 {
                    return Poll::Ready(Err(cut_short()));
                }
                Poll::Ready(Ok(()))
            }
        }
    }
}

/// The error of a file that ends before the data set it had when the instance was opened.
fn cut_short() -> io::Error {
    io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "the file has become shorter than its data set was",
    )
}

/// The data set in a file, as [`locate`] finds it.
struct Located {
    file: std::fs::File,
    /// Where the data set starts.
    start: u64,
    /// Its length.
    len: u64,
    /// Whether the file names the transfer syntax.
    declared: bool,
}

/// Opens the file at `path`, an instance's whose data set is in `transfer_syntax`, and finds its
/// data set.
fn locate(path: &Path, transfer_syntax: Uid) -> io::Result<Located> {
    let invalid = |error: InstanceError| io::Error::new(io::ErrorKind::InvalidData, error);
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    let options = ReadOptions::new().with_allow_raw(true);
    let header = read_file_header_from(&mut BufReader::new(&mut file), options)
        .map_err(|error| invalid(InstanceError::Read(error)))?;
    let declared = !matches!(
        header.origin,
        Origin::Raw {
            transfer_syntax_declared: false,
            ..
        }
    );
    if declared {
        let stored = uid_in(header.meta.elements(), tags::TRANSFER_SYNTAX_UID).map_err(invalid)?;
        if stored != transfer_syntax {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("the file's transfer syntax is {stored}, not {transfer_syntax}"),
            ));
        }
    }
    let len = file_len.saturating_sub(header.dataset_start);
    check_len(len).map_err(invalid)?;
    Ok(Located {
        file,
        start: header.dataset_start,
        len,
        declared,
    })
}

/// The UID value of `tag` in `dataset`, without its padding.
pub(super) fn uid_in(dataset: &Dataset<'_>, tag: Tag) -> Result<Uid, InstanceError> {
    to_uid(tag, value_in(dataset, tag)?)
}

/// The UID value of `tag` in `dataset`, without its padding, or the value as it is stored if it
/// is malformed but UI text (PS3.5 Table 6.2-1).
fn ui_text_in(dataset: &Dataset<'_>, tag: Tag) -> Result<Name, InstanceError> {
    let value = value_in(dataset, tag)?;
    match Name::from_bytes(value) {
        name if name.is_ui_text() => Ok(name),
        _ => to_uid(tag, value).map(Name::Valid),
    }
}

/// `name` without the padding of a UI value (PS3.5 §9.1), if it is malformed: a UID, if it is
/// one without it, even if it was given as malformed.
fn unpadded(name: Name) -> Name {
    match name {
        Name::Invalid(bytes) => Name::from_bytes(trim_padding(Vr::Ui, &bytes).unwrap_or(&bytes)),
        valid @ Name::Valid(_) => valid,
    }
}

/// Whether `name`, a SOP Instance given by the caller, can be sent: it is a UID, or UI text.
fn check_ui_text(name: &Name) -> Result<(), InstanceError> {
    match name {
        Name::Invalid(bytes) if !name.is_ui_text() => {
            to_uid(tags::AFFECTED_SOP_INSTANCE_UID, bytes).map(drop)
        }
        _ => Ok(()),
    }
}

/// The value of `tag` in `dataset`, without its padding: not empty.
fn value_in<'a>(dataset: &'a Dataset<'_>, tag: Tag) -> Result<&'a [u8], InstanceError> {
    dataset
        .get(tag)
        .and_then(|element| element.value_bytes())
        .and_then(|bytes| trim_padding(Vr::Ui, bytes))
        .filter(|value| !value.is_empty())
        .ok_or(InstanceError::MissingUid { tag })
}

/// `value`, that of `tag`, as a UID.
fn to_uid(tag: Tag, value: &[u8]) -> Result<Uid, InstanceError> {
    Uid::from_bytes(value).map_err(|source| InstanceError::InvalidUid {
        tag,
        value: String::from_utf8_lossy(value).into_owned(),
        source,
    })
}

/// Whether a data set of `len` bytes can be sent: it is not empty, and of even length.
pub(super) const fn check_len(len: u64) -> Result<(), InstanceError> {
    if len == 0 || len % 2 == 1 {
        Err(InstanceError::DataSetLength { len })
    } else {
        Ok(())
    }
}
