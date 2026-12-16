//! Bytes to PDUs.

use super::{
    ASSOCIATE_FIXED_LEN, Abort, AssociateAc, AssociateRj, AssociateRq, HEADER_LEN, PData, Pdu,
    PduError, PduLimits, PduType, RawItem, RawPdv, RejectResult, RejectSource, SHORT_PDU_LEN,
};

/// What [`decode`] found at the front of a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub enum Decoded<'a> {
    /// A whole PDU.
    Pdu {
        /// The PDU.
        pdu: Pdu<'a>,
        /// Its length in the buffer, header included: the next PDU starts here.
        len: usize,
    },
    /// The start of a PDU, with nothing wrong so far.
    Incomplete {
        /// How many more bytes decoding needs, at least. It is never 0 and never reaches beyond
        /// the end of this PDU: until the 6-byte header is there it counts up to the end of the
        /// header, after that up to the end of the PDU.
        needed: usize,
    },
}

/// Decodes the PDU at the front of `buf`. Bytes after it are not looked at.
///
/// After [`Decoded::Incomplete`], call it again with more bytes, from the same start. That repeats
/// no work: the content of a PDU is looked at only when all of it is there.
///
/// Nothing is allocated for a length the peer merely claims. Once the whole PDU is in `buf`, the
/// list of its items is allocated, and for an associate PDU a copy of their values. The data of
/// a P-DATA-TF PDU is borrowed from `buf`.
///
/// # Errors
///
/// [`PduError`] if the bytes are no PDU, or it is longer than `limits` allow. A fault in the
/// header is reported as soon as the header shows it: an unrecognized type at the first byte, a
/// length at the sixth. The result does not depend on the pieces in which the bytes arrived.
pub fn decode<'a>(buf: &'a [u8], limits: &PduLimits) -> Result<Decoded<'a>, PduError> {
    let (pdu_type, body) = match frame(buf, *limits)? {
        Frame::Whole { pdu_type, body } => (pdu_type, body),
        Frame::Incomplete { needed } => return Ok(Decoded::Incomplete { needed }),
    };
    let pdu = match pdu_type {
        PduType::AssociateRq => Pdu::AssociateRq(associate_rq(body)?),
        PduType::AssociateAc => Pdu::AssociateAc(associate_ac(body)?),
        PduType::AssociateRj => {
            let [_, result, source, reason] = short(pdu_type, body)?;
            Pdu::AssociateRj(AssociateRj {
                result: RejectResult::from_code(result),
                source: RejectSource::from_codes(source, reason),
            })
        }
        PduType::PData => Pdu::PData(p_data(body)?),
        PduType::ReleaseRq => Pdu::ReleaseRq,
        PduType::ReleaseRp => Pdu::ReleaseRp,
        PduType::Abort => {
            let [_, _, source, reason] = short(pdu_type, body)?;
            Pdu::Abort(Abort::from_codes(source, reason))
        }
    };
    Ok(Decoded::Pdu {
        pdu,
        len: HEADER_LEN + body.len(),
    })
}

/// A PDU as its header delimits it.
#[derive(Debug, PartialEq, Eq)]
enum Frame<'a> {
    Whole { pdu_type: PduType, body: &'a [u8] },
    Incomplete { needed: usize },
}

/// Reads and checks the header. Nothing else runs before the whole PDU is there, and a `const fn`
/// cannot allocate: that a claimed length allocates nothing is checked by the compiler.
const fn frame(buf: &[u8], limits: PduLimits) -> Result<Frame<'_>, PduError> {
    let Some(&code) = buf.first() else {
        return Ok(Frame::Incomplete { needed: HEADER_LEN });
    };
    let Some(pdu_type) = PduType::from_code(code) else {
        return Err(PduError::UnrecognizedType { code });
    };
    let Some((&[_, _, l0, l1, l2, l3], rest)) = buf.split_first_chunk::<HEADER_LEN>() else {
        return Ok(Frame::Incomplete {
            needed: HEADER_LEN - buf.len(),
        });
    };
    let length = u32::from_be_bytes([l0, l1, l2, l3]);
    if let Err(error) = check_length(pdu_type, length, limits) {
        return Err(error);
    }
    // Compared without the header's 6 bytes: added to a length of 4 GiB, they would overflow the
    // `usize` of a 32-bit target.
    let length = length as usize;
    match rest.split_at_checked(length) {
        Some((body, _)) => Ok(Frame::Whole { pdu_type, body }),
        None => Ok(Frame::Incomplete {
            needed: length - rest.len(),
        }),
    }
}

/// Checks a PDU-length against what the type can have and the limits allow.
const fn check_length(pdu_type: PduType, length: u32, limits: PduLimits) -> Result<(), PduError> {
    let max = match pdu_type {
        PduType::AssociateRq | PduType::AssociateAc => {
            if length < ASSOCIATE_FIXED_LEN {
                return Err(PduError::InvalidLength {
                    pdu_type,
                    length,
                    required: ASSOCIATE_FIXED_LEN,
                });
            }
            limits.max_associate_len
        }
        PduType::PData => {
            if length == 0 {
                return Err(PduError::NoPresentationData);
            }
            limits.max_data_len
        }
        PduType::AssociateRj | PduType::ReleaseRq | PduType::ReleaseRp | PduType::Abort => {
            if length != SHORT_PDU_LEN {
                return Err(PduError::InvalidLength {
                    pdu_type,
                    length,
                    required: SHORT_PDU_LEN,
                });
            }
            return Ok(());
        }
    };
    if length > max {
        return Err(PduError::TooLong {
            pdu_type,
            length,
            max,
        });
    }
    Ok(())
}

/// [`PduError::InvalidLength`] for a body shorter than [`check_length`] lets through. It does not
/// occur, and stands where a slice access would otherwise have to be able to panic.
fn invalid_length(pdu_type: PduType, body: &[u8], required: u32) -> PduError {
    PduError::InvalidLength {
        pdu_type,
        length: u32::try_from(body.len()).unwrap_or(u32::MAX),
        required,
    }
}

/// The four bytes of a PDU of fixed length.
fn short(pdu_type: PduType, body: &[u8]) -> Result<[u8; 4], PduError> {
    <[u8; 4]>::try_from(body).map_err(|_| invalid_length(pdu_type, body, SHORT_PDU_LEN))
}

fn associate_rq(body: &[u8]) -> Result<AssociateRq, PduError> {
    let (protocol_version, names, items) = associate(PduType::AssociateRq, body)?;
    let mut request = AssociateRq {
        protocol_version,
        called_ae_title: [0; 16],
        calling_ae_title: [0; 16],
        items,
        reserved: [0; 32],
    };
    let (called, rest) = names.split_at(16);
    let (calling, reserved) = rest.split_at(16);
    request.called_ae_title.copy_from_slice(called);
    request.calling_ae_title.copy_from_slice(calling);
    request.reserved.copy_from_slice(reserved);
    Ok(request)
}

fn associate_ac(body: &[u8]) -> Result<AssociateAc, PduError> {
    let (protocol_version, echoed, items) = associate(PduType::AssociateAc, body)?;
    Ok(AssociateAc {
        protocol_version,
        items,
        echoed,
    })
}

/// The parts of an associate PDU: Protocol-version, bytes 11 to 74, and the items.
fn associate(pdu_type: PduType, body: &[u8]) -> Result<(u16, [u8; 64], Vec<RawItem>), PduError> {
    const FIXED: usize = ASSOCIATE_FIXED_LEN as usize;
    let Some((&[v0, v1, _, _, ref names @ ..], variable)) = body.split_first_chunk::<FIXED>()
    else {
        return Err(invalid_length(pdu_type, body, ASSOCIATE_FIXED_LEN));
    };
    let mut items = Vec::new();
    let mut reader = ItemReader {
        pdu_type,
        offset: HEADER_LEN + FIXED,
        rest: variable,
    };
    while let Some(item) = reader.next(|[_, _, l0, l1]| u32::from(u16::from_be_bytes([l0, l1])))? {
        let [item_type, ..] = item.header;
        items.push(RawItem {
            item_type,
            value: item.value.to_vec(),
        });
    }
    Ok((u16::from_be_bytes([v0, v1]), *names, items))
}

fn p_data(body: &[u8]) -> Result<PData<'_>, PduError> {
    let mut pdvs = Vec::new();
    let mut reader = ItemReader {
        pdu_type: PduType::PData,
        offset: HEADER_LEN,
        rest: body,
    };
    while let Some(item) = reader.next(u32::from_be_bytes)? {
        let Some((&context_id, data)) = item.value.split_first() else {
            return Err(PduError::EmptyItem {
                offset: item.offset,
            });
        };
        pdvs.push(RawPdv { context_id, data });
    }
    Ok(PData { pdvs })
}

/// Walks the items of a PDU's variable field, which all have a header of four bytes.
struct ItemReader<'a> {
    pdu_type: PduType,
    /// Where `rest` starts in the PDU.
    offset: usize,
    rest: &'a [u8],
}

/// An item as its header delimits it.
struct ItemFrame<'a> {
    /// Where the item starts in the PDU.
    offset: u64,
    header: [u8; 4],
    value: &'a [u8],
}

impl<'a> ItemReader<'a> {
    /// The next item, or `None` at the end of the PDU. `value_len` reads the length of the value
    /// from the item's header.
    fn next(
        &mut self,
        value_len: impl Fn([u8; 4]) -> u32,
    ) -> Result<Option<ItemFrame<'a>>, PduError> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let offset = self.offset as u64;
        let overrun = |needed| PduError::ItemOverrun {
            pdu_type: self.pdu_type,
            offset,
            needed,
            remaining: self.rest.len() as u64,
        };
        let (&header, rest) = self.rest.split_first_chunk().ok_or(overrun(4))?;
        let len = value_len(header);
        let (value, rest) = rest
            .split_at_checked(len as usize)
            .ok_or(overrun(4 + u64::from(len)))?;
        self.offset += 4 + value.len();
        self.rest = rest;
        Ok(Some(ItemFrame {
            offset,
            header,
            value,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: REQ-NET-0001
    // The results are constants, computed by the compiler, which has no heap to allocate from.
    #[test]
    fn a_claimed_length_of_4_gib_allocates_nothing() {
        const UNLIMITED: PduLimits = PduLimits::new()
            .with_max_associate_len(u32::MAX)
            .with_max_data_len(u32::MAX);
        const ASSOCIATE: Result<Frame<'_>, PduError> =
            frame(&[0x01, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0, 1], UNLIMITED);
        const DATA: Result<Frame<'_>, PduError> =
            frame(&[0x04, 0, 0xFF, 0xFF, 0xFF, 0xFF], UNLIMITED);
        const REFUSED: Result<Frame<'_>, PduError> =
            frame(&[0x04, 0, 0xFF, 0xFF, 0xFF, 0xFF], PduLimits::new());

        let claimed = u32::MAX as usize;
        assert_eq!(
            ASSOCIATE,
            Ok(Frame::Incomplete {
                needed: claimed - 2
            })
        );
        assert_eq!(DATA, Ok(Frame::Incomplete { needed: claimed }));
        assert_eq!(
            REFUSED,
            Err(PduError::TooLong {
                pdu_type: PduType::PData,
                length: u32::MAX,
                max: PduLimits::DEFAULT_MAX_DATA_LEN,
            })
        );
    }
}
