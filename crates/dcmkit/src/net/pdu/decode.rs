//! Bytes to PDUs.

use super::{
    ASSOCIATE_FIXED_LEN, Abort, AssociateAc, AssociateRj, AssociateRq, HEADER_LEN, PData, Pdu,
    PduError, PduLimits, PduType, RawItem, RawPdv, RejectResult, RejectSource, SHORT_PDU_LEN,
};
use crate::net::negotiation::item_type;

/// What [`decode`] found at the front of a buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
#[expect(clippy::exhaustive_enums, reason = "the PDU is all there or it is not")]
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
/// list of its items is allocated, and for an associate PDU a copy of their values, once their
/// number has been checked against [`PduLimits::max_associate_items`]. The data of a P-DATA-TF
/// PDU is borrowed from `buf`.
///
/// # Errors
///
/// [`PduError`] if the bytes are no PDU, or it is longer than `limits` allow, or an associate PDU
/// has more items than they allow. A fault in the
/// header is reported as soon as the header shows it: an unrecognized type at the first byte, a
/// length at the sixth. The result does not depend on the pieces in which the bytes arrived.
pub fn decode<'a>(buf: &'a [u8], limits: &PduLimits) -> Result<Decoded<'a>, PduError> {
    let (pdu_type, body) = match frame(buf, *limits)? {
        Frame::Whole { pdu_type, body } => (pdu_type, body),
        Frame::Incomplete { needed } => return Ok(Decoded::Incomplete { needed }),
    };
    Ok(Decoded::Pdu {
        pdu: whole(pdu_type, body, limits)?,
        len: HEADER_LEN + body.len(),
    })
}

/// A whole PDU as [`decode_in_place`] gives it.
#[cfg(any(feature = "tokio", test))]
pub(in crate::net) enum InPlace<'a> {
    /// A P-DATA-TF PDU, its items checked and left where they are.
    PData(Pdvs<'a>),
    /// Any other PDU, as [`decode`] gives it.
    Other(Pdu<'a>),
}

/// [`decode`] for a receiver that takes the items of a P-DATA-TF PDU one after the other: they
/// are checked as `decode` checks them, all before the first is given, but not collected into a
/// list. The PDU and its length, or `None` if it is not whole yet.
#[cfg(any(feature = "tokio", test))]
pub(in crate::net) fn decode_in_place<'a>(
    buf: &'a [u8],
    limits: &PduLimits,
) -> Result<Option<(InPlace<'a>, usize)>, PduError> {
    let (pdu_type, body) = match frame(buf, *limits)? {
        Frame::Whole { pdu_type, body } => (pdu_type, body),
        Frame::Incomplete { .. } => return Ok(None),
    };
    let pdu = match pdu_type {
        PduType::PData => InPlace::PData(Pdvs::new(body)?),
        _ => InPlace::Other(whole(pdu_type, body, limits)?),
    };
    Ok(Some((pdu, HEADER_LEN + body.len())))
}

/// The PDU of `pdu_type` whose variable field is `body`.
fn whole<'a>(pdu_type: PduType, body: &'a [u8], limits: &PduLimits) -> Result<Pdu<'a>, PduError> {
    Ok(match pdu_type {
        PduType::AssociateRq => Pdu::AssociateRq(associate_rq(body, limits)?),
        PduType::AssociateAc => Pdu::AssociateAc(associate_ac(body, limits)?),
        PduType::AssociateRj => {
            let [_, result, source, reason] = short(pdu_type, body)?;
            Pdu::AssociateRj(AssociateRj {
                result: RejectResult::from_code(result),
                source: RejectSource::from_codes(source, reason),
            })
        }
        PduType::PData => Pdu::PData(PData {
            pdvs: Pdvs::new(body)?.collect(),
        }),
        PduType::ReleaseRq => Pdu::ReleaseRq,
        PduType::ReleaseRp => Pdu::ReleaseRp,
        PduType::Abort => {
            let [_, _, source, reason] = short(pdu_type, body)?;
            Pdu::Abort(Abort::from_codes(source, reason))
        }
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

fn associate_rq(body: &[u8], limits: &PduLimits) -> Result<AssociateRq, PduError> {
    let (protocol_version, names, items) = associate(PduType::AssociateRq, body, limits)?;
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

fn associate_ac(body: &[u8], limits: &PduLimits) -> Result<AssociateAc, PduError> {
    let (protocol_version, echoed, items) = associate(PduType::AssociateAc, body, limits)?;
    Ok(AssociateAc {
        protocol_version,
        items,
        echoed,
    })
}

/// The parts of an associate PDU: Protocol-version, bytes 11 to 74, and the items.
fn associate(
    pdu_type: PduType,
    body: &[u8],
    limits: &PduLimits,
) -> Result<(u16, [u8; 64], Vec<RawItem>), PduError> {
    const FIXED: usize = ASSOCIATE_FIXED_LEN as usize;
    let Some((&[v0, v1, _, _, ref names @ ..], variable)) = body.split_first_chunk::<FIXED>()
    else {
        return Err(invalid_length(pdu_type, body, ASSOCIATE_FIXED_LEN));
    };
    let reader = ItemReader {
        pdu_type,
        offset: HEADER_LEN + FIXED,
        rest: variable,
    };
    // Counted first, without allocating anything: what the items cost is bounded before any of
    // them is copied, and the list is allocated once, at its size.
    let count = count_items(reader.clone(), limits.max_associate_items)?;
    let mut items = Vec::with_capacity(count);
    let mut reader = reader;
    while let Some(item) = reader.next(associate_item_len)? {
        let [item_type, ..] = item.header;
        items.push(RawItem {
            item_type,
            value: item.value.to_vec(),
        });
    }
    Ok((u16::from_be_bytes([v0, v1]), *names, items))
}

/// The length of the value of an item of an associate PDU, from its header: Item-length, bytes 3
/// and 4.
fn associate_item_len([_, _, l0, l1]: [u8; 4]) -> u32 {
    u32::from(u16::from_be_bytes([l0, l1]))
}

/// The number of the items of an associate PDU, which `reader` walks, after checking that they
/// have no more items and sub-items than `max` (see [`PduLimits::max_associate_items`]).
///
/// A sub-item is counted if its header and value lie within its item, and is not looked at
/// otherwise: what is wrong in an item is for the reader of the items to find, who knows what to
/// answer. Counted so, the number is never less than that of the values the items are read into.
fn count_items(mut reader: ItemReader<'_>, max: u32) -> Result<usize, PduError> {
    let pdu_type = reader.pdu_type;
    let context_type = if pdu_type == PduType::AssociateRq {
        item_type::PROPOSED_CONTEXT
    } else {
        item_type::ANSWERED_CONTEXT
    };
    let (mut items, mut total) = (0usize, 0u64);
    while let Some(item) = reader.next(associate_item_len)? {
        let [code, ..] = item.header;
        items += 1;
        total += 1;
        if code == context_type {
            // After Presentation-context-ID, a reserved byte, Result/Reason and a reserved byte.
            for _ in SubItems(item.value.get(4..).unwrap_or_default()) {
                total += 1;
            }
        } else if code == item_type::USER_INFORMATION {
            for (sub_type, value) in SubItems(item.value) {
                total += 1;
                if sub_type == item_type::COMMON_EXTENDED_NEGOTIATION
                    && pdu_type == PduType::AssociateRq
                {
                    total += related_general_sop_classes(value);
                }
            }
        }
        if total > u64::from(max) {
            return Err(PduError::TooManyItems {
                pdu_type,
                offset: item.offset,
                max,
            });
        }
    }
    Ok(items)
}

/// The Related-general-sop-class-uids of a SOP Class Common Extended Negotiation sub-item (PS3.7
/// Annex D.3.3.6.1), as many as lie within it, each after its 16-bit length.
fn related_general_sop_classes(value: &[u8]) -> u64 {
    /// A field after its 16-bit length, and what follows it.
    fn counted(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
        let (&[l0, l1], rest) = bytes.split_first_chunk()?;
        rest.split_at_checked(usize::from(u16::from_be_bytes([l0, l1])))
    }
    // The SOP Class UID and the Service Class UID come first.
    let Some((_, rest)) = counted(value) else {
        return 0;
    };
    let Some((_, rest)) = counted(rest) else {
        return 0;
    };
    let Some((mut related, _)) = counted(rest) else {
        return 0;
    };
    let mut count = 0;
    while let Some((_, rest)) = counted(related) {
        count += 1;
        related = rest;
    }
    count
}

/// The sub-items of an item of an associate PDU, by their type and value, as long as each lies
/// within the item.
struct SubItems<'a>(&'a [u8]);

impl<'a> Iterator for SubItems<'a> {
    type Item = (u8, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        let (&header, rest) = self.0.split_first_chunk::<4>()?;
        let (value, rest) = rest.split_at_checked(associate_item_len(header) as usize)?;
        self.0 = rest;
        let [code, ..] = header;
        Some((code, value))
    }
}

/// The Presentation Data Value Items of a P-DATA-TF PDU (PS3.8 §9.3.5), all of them checked, in
/// order.
#[derive(Clone)]
pub(in crate::net) struct Pdvs<'a> {
    reader: ItemReader<'a>,
}

impl<'a> Pdvs<'a> {
    /// The items of the P-DATA-TF PDU whose variable field is `body`, once every one of them is
    /// whole and has a presentation context ID.
    fn new(body: &'a [u8]) -> Result<Self, PduError> {
        let reader = ItemReader {
            pdu_type: PduType::PData,
            offset: HEADER_LEN,
            rest: body,
        };
        let mut check = reader.clone();
        while let Some(item) = check.next(u32::from_be_bytes)? {
            if item.value.is_empty() {
                return Err(PduError::EmptyItem {
                    offset: item.offset,
                });
            }
        }
        Ok(Self { reader })
    }
}

impl<'a> Iterator for Pdvs<'a> {
    type Item = RawPdv<'a>;

    fn next(&mut self) -> Option<RawPdv<'a>> {
        // `new` has checked every item.
        let item = self.reader.next(u32::from_be_bytes).ok().flatten()?;
        let (&context_id, data) = item.value.split_first()?;
        Some(RawPdv { context_id, data })
    }
}

/// Walks the items of a PDU's variable field, which all have a header of four bytes.
#[derive(Clone)]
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
    use dcmkit_test_support::proptest_config;
    use proptest::collection::vec;
    use proptest::prelude::*;

    use super::*;

    /// A P-DATA-TF PDU of items with any lengths, which may claim more than there is, and any
    /// bytes after them.
    fn p_data() -> impl Strategy<Value = Vec<u8>> {
        let item = (0..12_u32, vec(any::<u8>(), 0..10));
        (vec(item, 0..5), vec(any::<u8>(), 0..3)).prop_map(|(items, tail)| {
            let mut body = Vec::new();
            for (length, value) in items {
                body.extend_from_slice(&length.to_be_bytes());
                body.extend_from_slice(&value);
            }
            body.extend_from_slice(&tail);
            let mut pdu = vec![PduType::PData.code(), 0];
            let length = u32::try_from(body.len()).expect("a short PDU");
            pdu.extend_from_slice(&length.to_be_bytes());
            pdu.extend_from_slice(&body);
            pdu
        })
    }

    proptest! {
        #![proptest_config(proptest_config(256, 8))]

        // Covers: REQ-NET-0001
        #[test]
        fn in_place_decoding_agrees_with_decoding(pdu in p_data()) {
            let limits = PduLimits::new();
            let in_place = decode_in_place(&pdu, &limits).map(|whole| {
                whole.map(|(pdu, len)| match pdu {
                    InPlace::PData(pdvs) => (Pdu::PData(PData { pdvs: pdvs.collect() }), len),
                    InPlace::Other(pdu) => (pdu, len),
                })
            });
            match decode(&pdu, &limits) {
                Ok(Decoded::Pdu { pdu, len }) => prop_assert_eq!(in_place, Ok(Some((pdu, len)))),
                Ok(Decoded::Incomplete { .. }) => prop_assert_eq!(in_place, Ok(None)),
                Err(error) => prop_assert_eq!(in_place, Err(error)),
            }
        }
    }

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
