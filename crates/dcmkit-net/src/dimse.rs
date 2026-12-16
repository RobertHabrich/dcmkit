//! The command sets of the DIMSE-C messages (PS3.7 §9.3), to and from bytes.
//!
//! A DIMSE message is a command set, and for some messages a data set after it (PS3.7 §6.3).
//! [`decode`] reads a whole command set into a [`Command`], which has a type for each message:
//! the requests and responses of C-ECHO, C-STORE, C-FIND, C-GET and C-MOVE, and the C-CANCEL
//! request. [`encode`] writes one. The data set is not looked at; [`Command::has_data_set`] says
//! whether one follows. Neither does any I/O.
//!
//! ```
//! use dcmkit_core::Uid;
//! use dcmkit_dictionary::uids;
//! use dcmkit_net::dimse::{self, CStoreRq, CStoreRsp, Command, Priority, Status};
//!
//! let ct = Uid::new(uids::CT_IMAGE_STORAGE)?;
//! let request = CStoreRq::new(7, ct, Uid::new("1.2.3.4")?, Priority::Medium);
//! let sent = dimse::encode(&request.into())?;
//!
//! let received = dimse::decode(&sent)?;
//! assert!(received.has_data_set());
//! let Command::CStoreRq(request) = received else {
//!     panic!("a C-STORE-RQ was sent");
//! };
//! let response = CStoreRsp::answering(&request, Status::SUCCESS);
//! assert_eq!(response.message_id_being_responded_to, 7);
//! let sent = dimse::encode(&response.into())?;
//! # assert!(matches!(dimse::decode(&sent)?, Command::CStoreRsp(_)));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # A faulty request
//!
//! Decoding has two steps: [`CommandSet::decode`] checks the structure, and
//! [`Command::from_set`] the fields of the message. If the second one fails, the first has given
//! what is needed to refuse the operation and to keep the association: the Message ID, and
//! whether a data set follows, which has to be skipped. The same refusal answers a command that
//! is not known. That one is no error, but a [`Command::Other`].
//!
//! Only a request with a Message ID can be refused. For any other command set, such as a response,
//! a C-CANCEL request, or a request whose faulty field is the Message ID, there is nothing to
//! answer, and [`CommandSet::refusal`] gives `None`.
//!
//! ```
//! use dcmkit_net::dimse::{Command, CommandSet, Status};
//!
//! // A C-ECHO-RQ without its Affected SOP Class UID.
//! let received = b"\x00\x00\x00\x00\x04\x00\x00\x00\x1E\x00\x00\x00\
//!                  \x00\x00\x00\x01\x02\x00\x00\x00\x30\x00\
//!                  \x00\x00\x10\x01\x02\x00\x00\x00\x07\x00\
//!                  \x00\x00\x00\x08\x02\x00\x00\x00\x01\x01";
//! let set = CommandSet::decode(received)?; // an error here leaves only an abort
//! let refusal = match Command::from_set(&set) {
//!     Ok(Command::Other(_)) => set.refusal(Status::UNRECOGNIZED_OPERATION),
//!     Ok(_) => None, // …to be performed
//!     Err(error) => {
//!         assert_eq!(error.to_string(), "C-ECHO-RQ without Affected SOP Class UID (0000,0002)");
//!         set.refusal(Status::PROCESSING_FAILURE)
//!     }
//! };
//! # assert!(refusal.is_some());
//! if let Some(refusal) = refusal {
//!     assert_eq!(refusal.message_id_being_responded_to(), Some(7));
//!     let to_send = refusal.as_bytes();
//! #   assert_eq!(CommandSet::decode(to_send)?, refusal);
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is checked
//!
//! The structure is to be as PS3.7 §6.3.1 says, and every field a message must have is to be
//! there with a value of its type. Some things are kept as received instead, for the caller to
//! judge:
//!
//! - A malformed UID is a [`Name::Invalid`](crate::negotiation::Name::Invalid).
//! - A malformed field of a [`StatusDetail`] is a [`Detail::Invalid`]: what explains a failure
//!   must not hide it.
//! - A [`Priority`], a [`Status`] and a [`CommandField`] can have any code.
//! - A response can have an Identifier, or numbers of sub-operations, that do not go with its
//!   status.
//! - Elements that are not part of the message are no fault, such as retired ones, or the Message
//!   ID that a response could once have. Only the [`CommandSet`] has them.
//!
//! [`encode`] is strict: it refuses a [`Command`] with any of these that the standard forbids. An
//! unknown command is sent as it is.

mod command_field;
mod command_set;
mod decode;
mod encode;
mod error;
mod messages;
mod status;

use std::fmt;

pub use command_field::CommandField;
pub use command_set::CommandSet;
pub use error::{CommandEncodeError, CommandError, CommandSetError, FieldError};
pub use messages::{
    CCancelRq, CEchoRq, CEchoRsp, CFindRq, CFindRsp, CGetRq, CGetRsp, CMoveRq, CMoveRsp, CStoreRq,
    CStoreRsp, Priority, SubOperations,
};
pub use status::{Detail, ErrorComment, ErrorCommentError, Status, StatusClass, StatusDetail};

/// The Command Data Set Type that says that no data set follows (PS3.7 Table E.1-1).
const NO_DATA_SET: u16 = 0x0101;

/// The Command Data Set Type sent where a data set follows. Any value but 0101H says so, but
/// previous versions of the standard need this one (PS3.7 §9.3.2.1).
const DATA_SET: u16 = 0x0102;

/// The variants of [`Command`] that have a type, and what follows from them.
macro_rules! messages {
    ($($message:ident = $constant:ident, $doc:literal;)+) => {
        /// The command of a DIMSE message.
        ///
        /// Decoding gives [`Other`](Self::Other) only for a command that has no variant here. An
        /// `Other` built by hand with the command set of one that has cannot be sent.
        #[derive(Debug, Clone, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum Command {
            $(#[doc = $doc] $message($message),)+
            /// A command without a type of its own, with everything received: one of DIMSE-N, or
            /// one the standard does not define. [`CommandSet::refusal`] answers it.
            Other(CommandSet),
        }

        impl Command {
            /// What command this is.
            #[must_use]
            pub const fn command_field(&self) -> CommandField {
                match self {
                    $(Self::$message(_) => CommandField::$constant,)+
                    Self::Other(set) => set.command_field(),
                }
            }
        }

        impl CommandField {
            /// Whether the command has a variant of its own in [`Command`].
            const fn is_typed(self) -> bool {
                matches!(self, $(Self::$constant)|+)
            }
        }

        $(
            impl From<$message> for Command {
                fn from(message: $message) -> Self {
                    Self::$message(message)
                }
            }
        )+
    };
}

messages! {
    CEchoRq = C_ECHO_RQ, "C-ECHO-RQ: are you there?";
    CEchoRsp = C_ECHO_RSP, "C-ECHO-RSP.";
    CStoreRq = C_STORE_RQ, "C-STORE-RQ: store this SOP Instance.";
    CStoreRsp = C_STORE_RSP, "C-STORE-RSP.";
    CFindRq = C_FIND_RQ, "C-FIND-RQ: what matches this Identifier?";
    CFindRsp = C_FIND_RSP, "C-FIND-RSP: one match, or the end.";
    CGetRq = C_GET_RQ, "C-GET-RQ: send me what matches, on this association.";
    CGetRsp = C_GET_RSP, "C-GET-RSP.";
    CMoveRq = C_MOVE_RQ, "C-MOVE-RQ: send what matches to this destination.";
    CMoveRsp = C_MOVE_RSP, "C-MOVE-RSP.";
    CCancelRq = C_CANCEL_RQ, "C-CANCEL-RQ: end a C-FIND, C-GET or C-MOVE operation early.";
}

impl Command {
    /// The message that `set` is: the second step of [`decode`].
    ///
    /// # Errors
    ///
    /// [`FieldError`] if the command has a type here, and a field of its message is missing or
    /// malformed.
    pub fn from_set(set: &CommandSet) -> Result<Self, FieldError> {
        decode::command(set)
    }

    /// The command set of this message, whose bytes [`encode`] gives.
    ///
    /// # Errors
    ///
    /// [`CommandEncodeError`] if the standard has no sender send it.
    pub fn to_set(&self) -> Result<CommandSet, CommandEncodeError> {
        encode::command_set(self)
    }

    /// Whether a data set follows the command set.
    #[must_use]
    pub const fn has_data_set(&self) -> bool {
        match self {
            Self::CStoreRq(_) | Self::CFindRq(_) | Self::CGetRq(_) | Self::CMoveRq(_) => true,
            Self::CFindRsp(response) => response.has_identifier,
            Self::CGetRsp(response) => response.has_identifier,
            Self::CMoveRsp(response) => response.has_identifier,
            Self::CEchoRq(_) | Self::CEchoRsp(_) | Self::CStoreRsp(_) | Self::CCancelRq(_) => false,
            Self::Other(set) => set.has_data_set(),
        }
    }
}

/// Reads the command set that `bytes` are, all of them, in Implicit VR Little Endian.
///
/// What it allocates is proportional to the input, whose length is for the caller to limit.
///
/// # Errors
///
/// [`CommandError`] if `bytes` are no command set, or a field of a message that has a type here
/// is missing or malformed. The [module documentation](self#a-faulty-request) says how to answer
/// the latter.
pub fn decode(bytes: &[u8]) -> Result<Command, CommandError> {
    Ok(Command::from_set(&CommandSet::decode(bytes)?)?)
}

/// The command set of `command` in Implicit VR Little Endian, with its Command Group Length.
///
/// # Errors
///
/// [`CommandEncodeError`] if the standard has no sender send it.
pub fn encode(command: &Command) -> Result<Vec<u8>, CommandEncodeError> {
    command.to_set().map(CommandSet::into_bytes)
}

/// Received bytes that should be text, for a message: quoted, escaped, and cut off, as a peer can
/// send any number of them.
struct Text<'a>(&'a [u8]);

impl fmt::Debug for Text<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.split_at_checked(64) {
            Some((shown, rest)) if !rest.is_empty() => {
                write!(
                    f,
                    "\"{}\"... ({} bytes)",
                    shown.escape_ascii(),
                    self.0.len()
                )
            }
            _ => write!(f, "\"{}\"", self.0.escape_ascii()),
        }
    }
}
