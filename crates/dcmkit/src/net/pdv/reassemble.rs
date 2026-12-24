//! P-DATA-TF PDUs to messages.

use std::collections::BTreeSet;
use std::fmt;

use super::{COMMAND, LAST, PdvError};
use crate::net::dimse::CommandSet;
use crate::net::pdu::{PData, RawPdv};

/// The bytes of a PDU before its first item: PDU-type, a reserved byte, PDU-length.
const PDU_HEADER_LEN: u64 = 6;

/// The bytes of an item before its presentation data value: Item-length, presentation context ID.
const ITEM_HEADER_LEN: u64 = 5;

/// A part of a message, as [`Reassembler::receive`] gives it.
///
/// Every message is one `Command`, any number of `Data` (none if it has no data set), and one
/// `End`. `Debug` output shows the length of the data, not its bytes.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a message is a command set, then a data set or none (PS3.7 §6.3), then its end"
)]
pub enum Part<'a> {
    /// The whole command set, which starts a message.
    Command {
        /// The presentation context of the message.
        context_id: u8,
        /// The command set. Its [`has_data_set`](CommandSet::has_data_set) says whether a data
        /// set follows.
        set: CommandSet,
    },
    /// The next bytes of the data set, at least 2, borrowed from the PDU. Where they are cut has
    /// no meaning.
    Data(&'a [u8]),
    /// The message is complete.
    End,
}

impl fmt::Debug for Part<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Command { context_id, set } => f
                .debug_struct("Command")
                .field("context_id", context_id)
                .field("set", set)
                .finish(),
            Self::Data(data) => write!(f, "Data({} bytes)", data.len()),
            Self::End => f.write_str("End"),
        }
    }
}

/// Puts the messages of a peer together from the P-DATA-TF PDUs of one association.
///
/// The command set is collected, up to a limit. The data set is not: its bytes are handed on as
/// they come.
pub struct Reassembler {
    /// The IDs of the accepted presentation contexts.
    accepted: BTreeSet<u8>,
    max_command_len: u32,
    state: State,
    /// The fragments of an unfinished command set.
    command: Vec<u8>,
    /// What ended the association.
    error: Option<PdvError>,
}

/// What is due next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// The first fragment of a message.
    Idle,
    /// More of the command set.
    Command { context_id: u8 },
    /// The data set, or more of it.
    DataSet { context_id: u8 },
}

impl Reassembler {
    /// The default limit on the length of a command set: 64 KiB. The UIDs, titles and comments of
    /// a command have at most 64 characters each. The rest is room for a long list of Offending
    /// Elements.
    pub const DEFAULT_MAX_COMMAND_LEN: u32 = 64 * 1024;

    /// For an association with these presentation contexts accepted, by their IDs.
    #[must_use]
    pub fn new(accepted: impl IntoIterator<Item = u8>) -> Self {
        Self {
            accepted: accepted.into_iter().collect(),
            max_command_len: Self::DEFAULT_MAX_COMMAND_LEN,
            state: State::Idle,
            command: Vec::new(),
            error: None,
        }
    }

    /// The same with `max_command_len` as the longest command set accepted, in bytes.
    #[must_use]
    pub const fn with_max_command_len(mut self, max_command_len: u32) -> Self {
        self.max_command_len = max_command_len;
        self
    }

    /// Whether the peer is between two messages: none has begun, or the last one is complete.
    ///
    /// `false` after an error.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle) && self.error.is_none()
    }

    /// The parts of messages that `pdu` brings, in order. The PDU must be whole, as
    /// [`pdu::decode`](crate::net::pdu::decode) gives it.
    ///
    /// There may be none: part of a command set gives nothing yet, nor does an empty fragment that
    /// is not the last one. For a PDU full of the shortest fragments, the list takes up to about 15
    /// times its length while it grows.
    ///
    /// # Errors
    ///
    /// [`PdvError`] if the fragments break the rules of PS3.8 Annex E, or the command set is
    /// malformed or too long. Nothing of this PDU is given then, not even what comes before the
    /// fault. A message that has begun stays without its [`Part::End`].
    ///
    /// The association is over then, and is to be aborted with [`PdvError::abort_reason`]. Every
    /// later call fails with the same error.
    pub fn receive<'a>(&mut self, pdu: &PData<'a>) -> Result<Vec<Part<'a>>, PdvError> {
        let mut parts = Vec::new();
        self.receive_into(pdu.pdvs.iter().copied(), |part| parts.push(part))?;
        Ok(parts)
    }

    /// [`receive`](Self::receive) without a list: gives each part to `push` as it comes, for a
    /// receiver that queues them itself. On an error, the parts given for this PDU are to be
    /// dropped, as `receive` gives none.
    pub(in crate::net) fn receive_into<'a>(
        &mut self,
        pdvs: impl IntoIterator<Item = RawPdv<'a>>,
        mut push: impl FnMut(Part<'a>),
    ) -> Result<(), PdvError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let parts = self.parts(pdvs, &mut push);
        if let Err(error) = parts {
            self.error = Some(error);
            self.command = Vec::new();
        }
        parts
    }

    fn parts<'a>(
        &mut self,
        pdvs: impl IntoIterator<Item = RawPdv<'a>>,
        push: &mut impl FnMut(Part<'a>),
    ) -> Result<(), PdvError> {
        let mut offset = PDU_HEADER_LEN;
        let mut ended = false;
        for pdv in pdvs {
            if ended {
                return Err(PdvError::AfterEnd { offset });
            }
            ended = self.fragment(&pdv, offset, push)?;
            offset += ITEM_HEADER_LEN + pdv.data.len() as u64;
        }
        Ok(())
    }

    /// Takes the fragment in `pdv`, which starts at `offset` of its PDU. Whether it ends a
    /// message.
    fn fragment<'a>(
        &mut self,
        pdv: &RawPdv<'a>,
        offset: u64,
        push: &mut impl FnMut(Part<'a>),
    ) -> Result<bool, PdvError> {
        let context_id = pdv.context_id;
        self.check_context(context_id, offset)?;
        let Some((&header, fragment)) = pdv.data.split_first() else {
            return Err(PdvError::NoControlHeader { offset });
        };
        let is_command = header & COMMAND != 0;
        let is_last = header & LAST != 0;
        match (self.state, is_command) {
            (State::DataSet { .. }, true) => return Err(PdvError::UnexpectedCommand { offset }),
            (State::Idle | State::Command { .. }, false) => {
                return Err(PdvError::UnexpectedData { offset });
            }
            _ => {}
        }
        if fragment.len() % 2 != 0 {
            return Err(PdvError::OddLength {
                offset,
                length: fragment.len() as u64,
            });
        }

        if is_command {
            self.state = State::Command { context_id };
            let Some(set) = self.command(fragment, is_last, offset)? else {
                return Ok(false);
            };
            let has_data_set = set.has_data_set();
            push(Part::Command { context_id, set });
            if has_data_set {
                self.state = State::DataSet { context_id };
                return Ok(false);
            }
        } else {
            if !fragment.is_empty() {
                push(Part::Data(fragment));
            }
            if !is_last {
                return Ok(false);
            }
        }
        self.state = State::Idle;
        push(Part::End);
        Ok(true)
    }

    /// Whether a fragment in this presentation context can come now.
    fn check_context(&self, context_id: u8, offset: u64) -> Result<(), PdvError> {
        if !self.accepted.contains(&context_id) {
            return Err(PdvError::ContextNotAccepted { offset, context_id });
        }
        match self.state {
            State::Command {
                context_id: expected,
            }
            | State::DataSet {
                context_id: expected,
            } if context_id != expected => Err(PdvError::ContextChanged {
                offset,
                context_id,
                expected,
            }),
            _ => Ok(()),
        }
    }

    /// The command set that `fragment` completes, if it is the last one.
    fn command(
        &mut self,
        fragment: &[u8],
        is_last: bool,
        offset: u64,
    ) -> Result<Option<CommandSet>, PdvError> {
        let length = self.command.len() as u64 + fragment.len() as u64;
        if length > u64::from(self.max_command_len) {
            return Err(PdvError::CommandTooLong {
                offset,
                length,
                max: self.max_command_len,
            });
        }
        let set = if !is_last {
            self.command.extend_from_slice(fragment);
            return Ok(None);
        } else if self.command.is_empty() {
            // The usual case: nothing to collect.
            CommandSet::decode(fragment)
        } else {
            let mut command = std::mem::take(&mut self.command);
            command.extend_from_slice(fragment);
            CommandSet::decode(&command)
        };
        set.map(Some).map_err(PdvError::CommandSet)
    }
}

impl fmt::Debug for Reassembler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reassembler")
            .field("accepted", &self.accepted)
            .field("max_command_len", &self.max_command_len)
            .field("state", &self.state)
            .field("command", &format_args!("{} bytes", self.command.len()))
            .field("error", &self.error)
            .finish()
    }
}
