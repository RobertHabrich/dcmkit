//! PDUs to bytes.

use super::{
    ASSOCIATE_FIXED_LEN, EncodeError, HEADER_LEN, Pdu, PduType, RawItem, RawPdv, SHORT_PDU_LEN,
};

/// Appends `pdu` to `out`. Reserved fields are written as the standard says.
///
/// The content is sent as it is: an even presentation context ID, or an invalid application
/// entity title, is no error here.
///
/// # Errors
///
/// [`EncodeError`] if a length does not fit its field, or a P-DATA-TF PDU has no presentation
/// data value. `out` is unchanged then.
pub fn encode(pdu: &Pdu<'_>, out: &mut Vec<u8>) -> Result<(), EncodeError> {
    // Everything that can fail does so here, before the first byte is written.
    let length = body_len(pdu)?;
    out.reserve(HEADER_LEN.saturating_add(length as usize));
    out.extend_from_slice(&[pdu.pdu_type().code(), 0]);
    out.extend_from_slice(&length.to_be_bytes());
    match pdu {
        Pdu::AssociateRq(request) => {
            out.extend_from_slice(&request.protocol_version.to_be_bytes());
            out.extend_from_slice(&[0; 2]);
            out.extend_from_slice(&request.called_ae_title);
            out.extend_from_slice(&request.calling_ae_title);
            out.extend_from_slice(&[0; 32]);
            write_items(&request.items, out)?;
        }
        Pdu::AssociateAc(accept) => {
            out.extend_from_slice(&accept.protocol_version.to_be_bytes());
            out.extend_from_slice(&[0; 2]);
            out.extend_from_slice(&accept.echoed);
            write_items(&accept.items, out)?;
        }
        Pdu::AssociateRj(reject) => {
            let (source, reason) = reject.source.codes();
            out.extend_from_slice(&[0, reject.result.code(), source, reason]);
        }
        Pdu::PData(data) => {
            for pdv in &data.pdvs {
                out.extend_from_slice(&pdv_len(pdv)?.to_be_bytes());
                out.push(pdv.context_id);
                out.extend_from_slice(pdv.data);
            }
        }
        Pdu::ReleaseRq | Pdu::ReleaseRp => out.extend_from_slice(&[0; 4]),
        Pdu::Abort(abort) => {
            let (source, reason) = abort.codes();
            out.extend_from_slice(&[0, 0, source, reason]);
        }
    }
    Ok(())
}

/// The PDU-length of `pdu`, or what keeps it from being encoded.
fn body_len(pdu: &Pdu<'_>) -> Result<u32, EncodeError> {
    let length = match pdu {
        Pdu::AssociateRq(request) => associate_len(&request.items)?,
        Pdu::AssociateAc(accept) => associate_len(&accept.items)?,
        Pdu::PData(data) if data.pdvs.is_empty() => return Err(EncodeError::NoPresentationData),
        // Each item has 4 bytes of length and the context ID. Saturating, as many of them can
        // borrow the same data.
        Pdu::PData(data) => data.pdvs.iter().fold(0, |sum: u64, pdv| {
            sum.saturating_add(5).saturating_add(pdv.data.len() as u64)
        }),
        Pdu::AssociateRj(_) | Pdu::ReleaseRq | Pdu::ReleaseRp | Pdu::Abort(_) => {
            u64::from(SHORT_PDU_LEN)
        }
    };
    fit(pdu.pdu_type(), length)
}

/// The length of an associate PDU with `items`.
fn associate_len(items: &[RawItem]) -> Result<u64, EncodeError> {
    let mut length = u64::from(ASSOCIATE_FIXED_LEN);
    for item in items {
        length += 4 + u64::from(item_len(item)?);
    }
    Ok(length)
}

/// `length` as a PDU-length.
fn fit(pdu_type: PduType, length: u64) -> Result<u32, EncodeError> {
    u32::try_from(length).map_err(|_| EncodeError::PduTooLong { pdu_type, length })
}

/// The Item-length of `item`.
fn item_len(item: &RawItem) -> Result<u16, EncodeError> {
    u16::try_from(item.value.len()).map_err(|_| EncodeError::ItemTooLong {
        item_type: item.item_type,
        length: item.value.len() as u64,
    })
}

/// The Item-length of `pdv`, which counts the context ID. It fits where the PDU-length does.
fn pdv_len(pdv: &RawPdv<'_>) -> Result<u32, EncodeError> {
    fit(PduType::PData, pdv.data.len() as u64 + 1)
}

fn write_items(items: &[RawItem], out: &mut Vec<u8>) -> Result<(), EncodeError> {
    for item in items {
        let length = item_len(item)?;
        out.extend_from_slice(&[item.item_type, 0]);
        out.extend_from_slice(&length.to_be_bytes());
        out.extend_from_slice(&item.value);
    }
    Ok(())
}
