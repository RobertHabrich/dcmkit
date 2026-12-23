//! Messages to P-DATA-TF PDUs.

use std::fmt;
use std::num::NonZeroU32;

use super::{COMMAND, FragmentError, LAST};
use crate::net::dimse::CommandSet;
use crate::net::pdu::PduType;

/// What PDU-length counts besides the fragment: Item-length, presentation context ID, and Message
/// Control Header.
const OVERHEAD: u32 = 4 + 1 + 1;

/// Writes messages as the P-DATA-TF PDUs of one association.
///
/// [`start`](Self::start) writes the command set. If that says a data set follows,
/// [`data`](Self::data) takes it in pieces of any length, and [`finish`](Self::finish) ends it.
///
/// No PDU is longer than the peer's Maximum Length allows, nor than a maximum of our own, which
/// bounds the memory used where the peer allows much or everything. Each PDU has one fragment.
///
/// The end of the data set is known only in `finish`, but the last fragment must be marked and
/// must not be empty. So up to one fragment is held back until more bytes follow.
///
/// # A message given up
///
/// There is no way to take back a message that has been started, and nothing else can be sent in
/// between. While [`is_idle`](Self::is_idle) is `false`, the peer has half a message: if the rest
/// will not come, because its source has failed for example, the association can only be aborted.
/// Its connection must not be used again.
pub struct Fragmenter {
    peer_maximum: Option<NonZeroU32>,
    /// The longest fragment: even, at least 2.
    fragment_len: usize,
    state: State,
    /// Bytes of the data set that are not sent yet, at most `fragment_len`.
    held: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Idle,
    /// A data set is due, of which `length` bytes have been taken.
    DataSet {
        context_id: u8,
        length: u64,
    },
}

impl Fragmenter {
    /// The default maximum of our own for the PDU-length: 128 KiB.
    pub const DEFAULT_MAX_PDU_LEN: u32 = 128 * 1024;

    /// For a peer that has announced `peer_maximum` as its Maximum Length, `None` if it has no
    /// maximum: the `maximum_length` in the user information of its
    /// [`AssociationRequest`](crate::net::negotiation::AssociationRequest) or
    /// [`AssociationAccept`](crate::net::negotiation::AssociationAccept).
    ///
    /// # Errors
    ///
    /// [`FragmentError::MaximumTooShort`] if the maximum is less than 8. Nothing can be sent to
    /// such a peer.
    pub fn new(peer_maximum: Option<NonZeroU32>) -> Result<Self, FragmentError> {
        Ok(Self {
            peer_maximum,
            fragment_len: fragment_len(peer_maximum, Self::DEFAULT_MAX_PDU_LEN)?,
            state: State::Idle,
            held: Vec::new(),
        })
    }

    /// The same with `max_pdu_len` as our own maximum for the PDU-length, instead of
    /// [`DEFAULT_MAX_PDU_LEN`](Self::DEFAULT_MAX_PDU_LEN). The peer's still holds.
    ///
    /// Like the peer's, it does not count the 6 bytes of the PDU header.
    ///
    /// # Errors
    ///
    /// [`FragmentError::MaximumTooShort`] if it is less than 8, and [`FragmentError::Unfinished`]
    /// within a message.
    pub fn with_max_pdu_len(mut self, max_pdu_len: u32) -> Result<Self, FragmentError> {
        if !self.is_idle() {
            return Err(FragmentError::Unfinished);
        }
        self.fragment_len = fragment_len(self.peer_maximum, max_pdu_len)?;
        Ok(self)
    }

    /// Whether the last message is finished, or none was started. See
    /// [above](Self#a-message-given-up) for what follows if not.
    #[must_use]
    pub const fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Forgets a message that was begun, so that nothing of it went out: the fragmenter is idle
    /// again, with the lengths it was made with. It cannot fail, for a sender that has taken a
    /// message back before any of it was written.
    #[cfg(feature = "tokio")]
    pub(in crate::net) fn reset(&mut self) {
        self.state = State::Idle;
        self.held.clear();
    }

    /// Starts a message in the presentation context `context_id`: appends all PDUs of its command
    /// set to `out`.
    ///
    /// The message is finished with that, unless the command set
    /// [says](CommandSet::has_data_set) that a data set follows. Whether the context was accepted
    /// is not checked.
    ///
    /// # Errors
    ///
    /// [`FragmentError::Unfinished`] if the data set of the message before is not finished.
    /// Nothing is changed then, `out` included.
    pub fn start(
        &mut self,
        context_id: u8,
        command: &CommandSet,
        out: &mut Vec<u8>,
    ) -> Result<(), FragmentError> {
        self.start_encoded(context_id, command.as_bytes(), command.has_data_set(), out)
    }

    /// [`start`](Self::start) with the bytes of a command set, and whether a data set follows
    /// it: for a sender that encodes every command set into the same buffer.
    pub(in crate::net) fn start_encoded(
        &mut self,
        context_id: u8,
        command: &[u8],
        has_data_set: bool,
        out: &mut Vec<u8>,
    ) -> Result<(), FragmentError> {
        if !self.is_idle() {
            return Err(FragmentError::Unfinished);
        }
        let mut rest = command;
        while rest.len() > self.fragment_len {
            let (fragment, after) = rest.split_at(self.fragment_len);
            write_pdu(context_id, COMMAND, &[fragment], out);
            rest = after;
        }
        write_pdu(context_id, COMMAND | LAST, &[rest], out);
        if has_data_set {
            self.state = State::DataSet {
                context_id,
                length: 0,
            };
        }
        Ok(())
    }

    /// Takes bytes of the data set from the front of `input`, and appends at most one PDU to
    /// `out`.
    ///
    /// `true` says that it has appended one, and that there is more input: send it, clear `out`,
    /// and call again. `false` says that `input` is used up, and nothing was appended. So this
    /// sends a piece of the data set, whatever its length:
    ///
    /// ```
    /// # use dcmkit::net::pdv::{FragmentError, Fragmenter};
    /// # fn send(fragmenter: &mut Fragmenter, mut piece: &[u8]) -> Result<(), FragmentError> {
    /// let mut pdu = Vec::new();
    /// while fragmenter.data(&mut piece, &mut pdu)? {
    ///     // … send `pdu`
    ///     pdu.clear();
    /// }
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// # Errors
    ///
    /// [`FragmentError::NoDataSet`] if none is due. Nothing is changed then, `input` and `out`
    /// included.
    pub fn data(&mut self, input: &mut &[u8], out: &mut Vec<u8>) -> Result<bool, FragmentError> {
        let State::DataSet { context_id, length } = &mut self.state else {
            return Err(FragmentError::NoDataSet);
        };
        // At most one fragment is held, so nothing saturates.
        let room = self.fragment_len.saturating_sub(self.held.len());
        let more_follow = input.len() > room;
        let (taken, rest) = input.split_at(room.min(input.len()));
        *input = rest;
        *length += taken.len() as u64;
        if more_follow {
            // The fragment is full, and not the last one.
            write_pdu(*context_id, 0, &[&self.held, taken], out);
            self.held.clear();
        } else {
            self.held.extend_from_slice(taken);
        }
        Ok(more_follow)
    }

    /// Ends the data set, and the message with it: appends the PDU of the last fragment to `out`.
    ///
    /// # Errors
    ///
    /// [`FragmentError::NoDataSet`] if none is due. [`FragmentError::EmptyDataSet`] or
    /// [`FragmentError::OddDataSet`] if what [`data`](Self::data) was given is not a data set that
    /// can be sent. Nothing is changed then, `out` included: the message is still unfinished.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<(), FragmentError> {
        let State::DataSet { context_id, length } = self.state else {
            return Err(FragmentError::NoDataSet);
        };
        if length == 0 {
            return Err(FragmentError::EmptyDataSet);
        }
        if length % 2 != 0 {
            return Err(FragmentError::OddDataSet { length });
        }
        write_pdu(context_id, LAST, &[&self.held], out);
        self.held.clear();
        self.state = State::Idle;
        Ok(())
    }
}

impl fmt::Debug for Fragmenter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Fragmenter")
            .field("peer_maximum", &self.peer_maximum)
            .field("fragment_len", &self.fragment_len)
            .field("state", &self.state)
            .field("held", &format_args!("{} bytes", self.held.len()))
            .finish()
    }
}

/// The longest fragment, of even length, with which a PDU keeps within both maxima.
fn fragment_len(peer_maximum: Option<NonZeroU32>, own: u32) -> Result<usize, FragmentError> {
    let maximum = peer_maximum.map_or(own, |peer| own.min(peer.get()));
    match maximum.saturating_sub(OVERHEAD) / 2 * 2 {
        0 => Err(FragmentError::MaximumTooShort { maximum }),
        length => Ok(length as usize),
    }
}

/// Appends a P-DATA-TF PDU (PS3.8 §9.3.5) with one fragment, given in `pieces`.
///
/// Not by way of [`pdu::encode`](crate::net::pdu::encode): that takes header and fragment as one
/// slice, for which every fragment would have to be copied once more.
fn write_pdu(context_id: u8, control_header: u8, pieces: &[&[u8]], out: &mut Vec<u8>) {
    let fragment_len: usize = pieces.iter().map(|piece| piece.len()).sum();
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a fragment is at least OVERHEAD shorter than a maximum that is a u32"
    )]
    let pdu_len = fragment_len as u32 + OVERHEAD;
    // The Item-length does not count itself.
    let item_len = pdu_len - 4;
    out.reserve(fragment_len.saturating_add(12));
    out.extend_from_slice(&[PduType::PData.code(), 0]);
    out.extend_from_slice(&pdu_len.to_be_bytes());
    out.extend_from_slice(&item_len.to_be_bytes());
    out.extend_from_slice(&[context_id, control_header]);
    for piece in pieces {
        out.extend_from_slice(piece);
    }
}

#[cfg(test)]
mod tests {
    use crate::core::Uid;

    use super::*;
    use crate::net::dimse::{CFindRq, Command, Priority};

    // Covers: REQ-NET-0005
    #[test]
    fn holds_no_more_than_it_must() {
        let find = CFindRq::new(1, Uid::new("1.2.3").unwrap(), Priority::Medium);
        let find = Command::from(find).to_set().unwrap();
        let mut fragmenter = Fragmenter::new(None).unwrap();
        let mut out = Vec::new();
        fragmenter.start(1, &find, &mut out).unwrap();
        assert_eq!(fragmenter.held.capacity(), 0);

        // Where nothing is held, a fragment goes to the output directly.
        let data = vec![0; 2 * fragmenter.fragment_len + 10];
        let mut input = &data[..];
        while fragmenter.data(&mut input, &mut out).unwrap() {
            assert_eq!(fragmenter.held.capacity(), 0);
        }
        assert_eq!(fragmenter.held.len(), 10);
        assert!(fragmenter.held.capacity() < 100);
    }
}
