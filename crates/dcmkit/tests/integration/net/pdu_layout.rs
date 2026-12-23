//! The PDUs byte for byte, written by hand from the tables of PS3.8 §9.3.2 to §9.3.8, and what is
//! refused.

use dcmkit::net::pdu::{
    Abort, AbortReason, AcseRejectReason, AssociateAc, AssociateRj, AssociateRq, Decoded,
    EncodeError, PData, PROTOCOL_VERSION, Pdu, PduError, PduLimits, PduType,
    PresentationRejectReason, RawItem, RawPdv, RejectResult, RejectSource, UserRejectReason,
    decode, encode,
};

/// An A-ASSOCIATE-RQ PDU (PS3.8 §9.3.2) as it is sent: reserved fields zero.
#[rustfmt::skip]
const ASSOCIATE_RQ: &[u8] = &[
    0x01,                   // 1: PDU-type
    0x00,                   // 2: reserved
    0x00, 0x00, 0x00, 0x52, // 3-6: PDU-length, 68 + 5 + 9
    0x00, 0x01,             // 7-8: Protocol-version
    0x00, 0x00,             // 9-10: reserved
    // 11-26: Called-AE-title
    b'S', b'T', b'O', b'R', b'E', b'_', b'S', b'C', b'P', b' ', b' ', b' ', b' ', b' ', b' ', b' ',
    // 27-42: Calling-AE-title
    b'E', b'C', b'H', b'O', b'S', b'C', b'U', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ',
    // 43-74: reserved
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    // 75-: an item of type 10H (§9.3.2.1): type, reserved, Item-length, value
    0x10, 0x00, 0x00, 0x01, b'1',
    // an item of a type the standard does not define
    0xEE, 0x00, 0x00, 0x05, 0x01, 0x02, 0x03, 0x04, 0x05,
];

fn associate_rq() -> AssociateRq {
    AssociateRq::new(*b"STORE_SCP       ", *b"ECHOSCU         ", items())
}

fn items() -> Vec<RawItem> {
    vec![
        RawItem {
            item_type: 0x10,
            value: b"1".to_vec(),
        },
        RawItem {
            item_type: 0xEE,
            value: vec![1, 2, 3, 4, 5],
        },
    ]
}

#[track_caller]
fn decode_whole(bytes: &[u8]) -> Pdu<'_> {
    match decode(bytes, &PduLimits::new()) {
        Ok(Decoded::Pdu { pdu, len }) => {
            assert_eq!(len, bytes.len());
            pdu
        }
        other => panic!("{bytes:02X?}: {other:?}"),
    }
}

#[track_caller]
fn refused(bytes: &[u8]) -> PduError {
    decode(bytes, &PduLimits::new()).expect_err("must be refused")
}

fn encoded(pdu: &Pdu<'_>) -> Vec<u8> {
    let mut out = Vec::new();
    encode(pdu, &mut out).expect("encodes");
    out
}

/// Both directions: `bytes` decode to `pdu`, and `pdu` encodes to `bytes`.
#[track_caller]
fn both_ways(bytes: &[u8], pdu: &Pdu<'_>) {
    assert_eq!(&decode_whole(bytes), pdu);
    assert_eq!(encoded(pdu), bytes);
}

// Covers: REQ-NET-0001
#[test]
fn associate_rq_layout() {
    both_ways(ASSOCIATE_RQ, &Pdu::AssociateRq(associate_rq()));
}

// Covers: REQ-NET-0001
// The reserved fields are not tested, and the answer returns bytes 11 to 74 as they came.
#[test]
fn associate_ac_returns_the_requests_bytes_as_received() {
    let mut request_bytes = ASSOCIATE_RQ.to_vec();
    request_bytes[1] = 0xFF; // byte 2
    request_bytes[8..10].fill(0xFF); // bytes 9-10
    for (byte, value) in request_bytes[42..74].iter_mut().zip(0xA0..) {
        *byte = value; // bytes 43-74
    }
    request_bytes[75] = 0xFF; // the reserved byte of the first item
    let Pdu::AssociateRq(request) = decode_whole(&request_bytes) else {
        panic!("an A-ASSOCIATE-RQ");
    };
    assert_eq!(request.items, items());
    assert_eq!(request.called_ae_title, *b"STORE_SCP       ");
    assert_eq!(request.calling_ae_title, *b"ECHOSCU         ");

    let accept = AssociateAc::answering(&request, items());
    assert_eq!(accept.protocol_version, PROTOCOL_VERSION);
    assert_eq!(accept.echoed()[..], request_bytes[10..74]);

    // PS3.8 §9.3.3: the layout of the request, with PDU-type 02H.
    let mut accept_bytes = ASSOCIATE_RQ.to_vec();
    accept_bytes[0] = 0x02;
    accept_bytes[10..74].copy_from_slice(&request_bytes[10..74]);
    both_ways(&accept_bytes, &Pdu::AssociateAc(accept));

    // The reserved fields of a request are zeros however it was made.
    assert_eq!(encoded(&Pdu::AssociateRq(request)), ASSOCIATE_RQ);
}

// Covers: REQ-NET-0001
#[test]
fn associate_pdus_keep_what_they_carry() {
    let mut bytes = ASSOCIATE_RQ[..74].to_vec();
    bytes[5] = 68; // no items
    bytes[6..8].copy_from_slice(&[0x80, 0x02]); // no version 1
    bytes[10..26].fill(0xFF); // no valid title
    bytes[26..42].fill(b' ');
    let Pdu::AssociateRq(request) = decode_whole(&bytes) else {
        panic!("an A-ASSOCIATE-RQ");
    };
    assert_eq!(request.protocol_version, 0x8002);
    assert_eq!(request.called_ae_title, [0xFF; 16]);
    assert_eq!(request.calling_ae_title, [b' '; 16]);
    assert_eq!(request.items, []);
    assert_eq!(encoded(&Pdu::AssociateRq(request)), bytes);
}

// Covers: REQ-NET-0001
// Every Source and Reason/Diag. of PS3.8 §9.3.4, with reserved and undefined codes.
#[test]
fn associate_rj_layout_and_codes() {
    use AcseRejectReason as Acse;
    use PresentationRejectReason as Presentation;
    use RejectSource::{Other, ProviderAcse, ProviderPresentation, ServiceUser};
    use UserRejectReason as User;

    let sources = [
        (1, 0, ServiceUser(User::Other(0))),
        (1, 1, ServiceUser(User::NoReasonGiven)),
        (1, 2, ServiceUser(User::ApplicationContextNameNotSupported)),
        (1, 3, ServiceUser(User::CallingAeTitleNotRecognized)),
        (1, 4, ServiceUser(User::Other(4))),
        (1, 7, ServiceUser(User::CalledAeTitleNotRecognized)),
        (1, 8, ServiceUser(User::Other(8))),
        (2, 0, ProviderAcse(Acse::Other(0))),
        (2, 1, ProviderAcse(Acse::NoReasonGiven)),
        (2, 2, ProviderAcse(Acse::ProtocolVersionNotSupported)),
        (2, 3, ProviderAcse(Acse::Other(3))),
        (3, 0, ProviderPresentation(Presentation::Other(0))),
        (
            3,
            1,
            ProviderPresentation(Presentation::TemporaryCongestion),
        ),
        (3, 2, ProviderPresentation(Presentation::LocalLimitExceeded)),
        (3, 7, ProviderPresentation(Presentation::Other(7))),
        (
            0,
            1,
            Other {
                source: 0,
                reason: 1,
            },
        ),
        (
            4,
            255,
            Other {
                source: 4,
                reason: 255,
            },
        ),
    ];
    let results = [
        (1, RejectResult::Permanent),
        (2, RejectResult::Transient),
        (0, RejectResult::Other(0)),
        (3, RejectResult::Other(3)),
    ];
    for (result_code, result) in results {
        for (source_code, reason_code, source) in sources {
            // Type, reserved, length 4; reserved, Result, Source, Reason/Diag.
            let bytes = [3, 0, 0, 0, 0, 4, 0, result_code, source_code, reason_code];
            both_ways(&bytes, &Pdu::AssociateRj(AssociateRj { result, source }));
        }
    }
}

// Covers: REQ-NET-0001
// Every Source and Reason/Diag. of PS3.8 §9.3.8, with reserved and undefined codes.
#[test]
fn abort_layout_and_codes() {
    use Abort::{Other, ServiceProvider, ServiceUser};

    for (source_code, reason_code, abort) in [
        (0, 0, ServiceUser),
        (2, 0, ServiceProvider(AbortReason::NotSpecified)),
        (2, 1, ServiceProvider(AbortReason::UnrecognizedPdu)),
        (2, 2, ServiceProvider(AbortReason::UnexpectedPdu)),
        (2, 3, ServiceProvider(AbortReason::Other(3))),
        (2, 4, ServiceProvider(AbortReason::UnrecognizedPduParameter)),
        (2, 5, ServiceProvider(AbortReason::UnexpectedPduParameter)),
        (2, 6, ServiceProvider(AbortReason::InvalidPduParameterValue)),
        (2, 7, ServiceProvider(AbortReason::Other(7))),
        (
            1,
            1,
            Other {
                source: 1,
                reason: 1,
            },
        ),
        (
            255,
            0,
            Other {
                source: 255,
                reason: 0,
            },
        ),
    ] {
        // Type, reserved, length 4; reserved, reserved, Source, Reason/Diag.
        let bytes = [7, 0, 0, 0, 0, 4, 0, 0, source_code, reason_code];
        both_ways(&bytes, &Pdu::Abort(abort));
    }
    // The reason of the service-user is not tested when received.
    assert_eq!(
        decode_whole(&[7, 0, 0, 0, 0, 4, 0, 0, 0, 6]),
        Pdu::Abort(ServiceUser)
    );
}

// Covers: REQ-NET-0001
// `Other` with the code of a named variant is sent as that code, so it comes back named.
#[test]
fn other_with_a_known_code_comes_back_named() {
    for (sent, received) in [
        (
            Abort::ServiceProvider(AbortReason::Other(2)),
            Abort::ServiceProvider(AbortReason::UnexpectedPdu),
        ),
        (
            Abort::Other {
                source: 2,
                reason: 2,
            },
            Abort::ServiceProvider(AbortReason::UnexpectedPdu),
        ),
        (
            Abort::Other {
                source: 0,
                reason: 2,
            },
            Abort::ServiceUser,
        ),
    ] {
        let bytes = encoded(&Pdu::Abort(sent));
        assert_eq!(decode_whole(&bytes), Pdu::Abort(received));
        assert_ne!(sent, received);
    }
    // PS3.8 §9.3.8: the reason of source 0 "shall be sent with a value 00H".
    assert_eq!(
        Abort::Other {
            source: 0,
            reason: 2
        }
        .codes(),
        (0, 0)
    );
    let sent = RejectSource::Other {
        source: 1,
        reason: 7,
    };
    let (source, reason) = sent.codes();
    assert_eq!(
        RejectSource::from_codes(source, reason),
        RejectSource::ServiceUser(UserRejectReason::CalledAeTitleNotRecognized)
    );
}

// Covers: REQ-NET-0001
// PS3.8 §9.3.6 and §9.3.7.
#[test]
fn release_layout() {
    both_ways(&[5, 0, 0, 0, 0, 4, 0, 0, 0, 0], &Pdu::ReleaseRq);
    both_ways(&[6, 0, 0, 0, 0, 4, 0, 0, 0, 0], &Pdu::ReleaseRp);
}

// Covers: REQ-NET-0001
#[test]
fn reserved_fields_of_the_short_pdus_are_not_tested() {
    for (bytes, pdu) in [
        (
            [3, 9, 0, 0, 0, 4, 9, 1, 2, 2],
            Pdu::AssociateRj(AssociateRj {
                result: RejectResult::Permanent,
                source: RejectSource::ProviderAcse(AcseRejectReason::ProtocolVersionNotSupported),
            }),
        ),
        ([5, 9, 0, 0, 0, 4, 9, 9, 9, 9], Pdu::ReleaseRq),
        ([6, 9, 0, 0, 0, 4, 9, 9, 9, 9], Pdu::ReleaseRp),
        (
            [7, 9, 0, 0, 0, 4, 9, 9, 2, 1],
            Pdu::Abort(Abort::ServiceProvider(AbortReason::UnrecognizedPdu)),
        ),
    ] {
        assert_eq!(decode_whole(&bytes), pdu);
    }
}

/// A P-DATA-TF PDU (PS3.8 §9.3.5) with two Presentation Data Value Items (§9.3.5.1).
#[rustfmt::skip]
const P_DATA: &[u8] = &[
    0x04,                   // 1: PDU-type
    0x00,                   // 2: reserved
    0x00, 0x00, 0x00, 0x0D, // 3-6: PDU-length, 8 + 5
    0x00, 0x00, 0x00, 0x04, // Item-length: context ID and value
    0x03,                   // Presentation-context-ID
    0x02, 0xAB, 0xCD,       // Presentation-data-value
    0x00, 0x00, 0x00, 0x01, // a second item, its value empty
    0xFE,                   // an even context ID, kept as it is
];

// Covers: REQ-NET-0001
#[test]
fn p_data_layout_and_its_data_is_borrowed() {
    let data = PData {
        pdvs: vec![
            RawPdv {
                context_id: 3,
                data: &[0x02, 0xAB, 0xCD],
            },
            RawPdv {
                context_id: 0xFE,
                data: &[],
            },
        ],
    };
    both_ways(P_DATA, &Pdu::PData(data));

    let mut with_reserved = P_DATA.to_vec();
    with_reserved[1] = 0xFF;
    let Pdu::PData(data) = decode_whole(&with_reserved) else {
        panic!("a P-DATA-TF");
    };
    assert_eq!(data.pdvs[0].data.as_ptr(), with_reserved[11..].as_ptr());
}

// Covers: REQ-NET-0001
#[test]
fn pdus_back_to_back_come_one_by_one() {
    let mut stream = [ASSOCIATE_RQ, P_DATA].concat();
    stream.extend([5, 0, 0, 0, 0, 4, 0, 0, 0, 0, 4]);

    let (mut rest, mut types) = (&stream[..], Vec::new());
    while let Decoded::Pdu { pdu, len } = decode(rest, &PduLimits::new()).expect("decodes") {
        types.push(pdu.pdu_type());
        rest = &rest[len..];
    }
    assert_eq!(
        types,
        [PduType::AssociateRq, PduType::PData, PduType::ReleaseRq]
    );
    assert_eq!(rest, [4], "the start of the next");
}

// Covers: REQ-NET-0001
// A fault in the header shows before the body is there.
#[test]
fn header_faults_are_reported_from_the_header() {
    for code in (0..=u8::MAX).filter(|code| !(1..=7).contains(code)) {
        let error = refused(&[code]);
        assert_eq!(error, PduError::UnrecognizedType { code });
        assert_eq!(error.abort_reason(), AbortReason::UnrecognizedPdu);
        assert_eq!(PduType::from_code(code), None);
    }
    for (code, pdu_type) in [
        (3, PduType::AssociateRj),
        (5, PduType::ReleaseRq),
        (6, PduType::ReleaseRp),
        (7, PduType::Abort),
    ] {
        for length in [0, 3, 5, u32::MAX] {
            let error = refused(&header(code, length));
            let required = 4;
            assert_eq!(
                error,
                PduError::InvalidLength {
                    pdu_type,
                    length,
                    required
                }
            );
            assert_eq!(error.abort_reason(), AbortReason::InvalidPduParameterValue);
        }
    }
    for (code, pdu_type) in [(1, PduType::AssociateRq), (2, PduType::AssociateAc)] {
        for length in [0, 4, 67] {
            assert_eq!(
                refused(&header(code, length)),
                PduError::InvalidLength {
                    pdu_type,
                    length,
                    required: 68
                }
            );
        }
    }
    assert_eq!(refused(&header(4, 0)), PduError::NoPresentationData);
    // The length is there only with its last byte.
    for code in 1..=7 {
        assert_eq!(
            decode(&[code, 0, 0xFF, 0xFF, 0xFF], &PduLimits::new()),
            Ok(Decoded::Incomplete { needed: 1 })
        );
    }
}

fn header(code: u8, length: u32) -> [u8; 6] {
    let [a, b, c, d] = length.to_be_bytes();
    [code, 0, a, b, c, d]
}

// Covers: REQ-NET-0001
#[test]
fn a_pdu_of_exactly_the_limit_is_accepted() {
    let limits = PduLimits::new()
        .with_max_associate_len(82)
        .with_max_data_len(13);
    assert_eq!(limits.max_associate_len, 82);
    let mut accept = ASSOCIATE_RQ.to_vec();
    accept[0] = 2;
    for (pdu_type, bytes) in [
        (PduType::AssociateRq, ASSOCIATE_RQ),
        (PduType::AssociateAc, &accept),
        (PduType::PData, P_DATA),
    ] {
        let whole = decode(bytes, &limits);
        assert!(matches!(whole, Ok(Decoded::Pdu { .. })), "{whole:?}");

        let max = u32::try_from(bytes.len() - 6).unwrap();
        let tighter = PduLimits::new()
            .with_max_associate_len(max - 1)
            .with_max_data_len(max - 1);
        // The header alone is enough.
        for bytes in [bytes, &bytes[..6]] {
            assert_eq!(
                decode(bytes, &tighter),
                Err(PduError::TooLong {
                    pdu_type,
                    length: max,
                    max: max - 1
                })
            );
        }
    }
    // Each limit is for its own PDUs, and neither for the short ones.
    let only_associate = PduLimits::new().with_max_data_len(0);
    let only_data = PduLimits::new().with_max_associate_len(0);
    assert!(decode(ASSOCIATE_RQ, &only_associate).is_ok());
    assert!(decode(P_DATA, &only_data).is_ok());
    let release = [5, 0, 0, 0, 0, 4, 0, 0, 0, 0];
    for limits in [only_associate, only_data] {
        assert!(decode(&release, &limits).is_ok());
    }
}

// Covers: REQ-NET-0001
#[test]
fn the_default_limits_are_1_mib() {
    const MIB: u32 = 1024 * 1024;
    assert_eq!(PduLimits::default(), PduLimits::new());
    for code in [1, 2, 4] {
        assert_eq!(
            decode(&header(code, MIB), &PduLimits::new()),
            Ok(Decoded::Incomplete {
                needed: MIB as usize
            })
        );
        let error = refused(&header(code, MIB + 1));
        assert_eq!(
            error,
            PduError::TooLong {
                pdu_type: PduType::from_code(code).unwrap(),
                length: MIB + 1,
                max: MIB
            }
        );
        assert_eq!(error.abort_reason(), AbortReason::InvalidPduParameterValue);
    }
}

// Covers: REQ-NET-0001
#[test]
fn items_stay_within_their_pdu() {
    // The last item claims one byte more than there is.
    let mut value_cut = ASSOCIATE_RQ.to_vec();
    value_cut[82] = 6;
    // Three bytes after the first item, too few for a header.
    let mut header_cut = ASSOCIATE_RQ[..82].to_vec();
    header_cut[5] = 76;
    for (bytes, needed, remaining) in [(value_cut, 10, 9), (header_cut, 4, 3)] {
        for (code, pdu_type) in [(1, PduType::AssociateRq), (2, PduType::AssociateAc)] {
            let mut bytes = bytes.clone();
            bytes[0] = code;
            let error = refused(&bytes);
            assert_eq!(
                error,
                PduError::ItemOverrun {
                    pdu_type,
                    offset: 79,
                    needed,
                    remaining
                }
            );
            assert_eq!(error.abort_reason(), AbortReason::InvalidPduParameterValue);
        }
    }

    // A P-DATA-TF, whose items claim up to 4 GiB; the bytes after the PDU are not its own.
    let mut claims_all = P_DATA.to_vec();
    claims_all[14..18].fill(0xFF);
    claims_all.extend([0; 32]);
    let mut header_cut = P_DATA[..15].to_vec();
    header_cut[5] = 9;
    for (bytes, needed, remaining) in [(claims_all, 4 + 0xFFFF_FFFF, 5), (header_cut, 4, 1)] {
        assert_eq!(
            refused(&bytes),
            PduError::ItemOverrun {
                pdu_type: PduType::PData,
                offset: 14,
                needed,
                remaining
            }
        );
    }
}

// Covers: REQ-NET-0001
#[test]
fn a_presentation_data_value_item_has_a_context_id() {
    let error = refused(&[4, 0, 0, 0, 0, 9, 0, 0, 0, 1, 1, 0, 0, 0, 0]);
    assert_eq!(error, PduError::EmptyItem { offset: 11 });
    assert_eq!(error.abort_reason(), AbortReason::InvalidPduParameterValue);
}

// Covers: REQ-NET-0001
#[test]
fn what_cannot_be_encoded_leaves_the_buffer_as_it_was() {
    let mut out = vec![0xAA];
    let fits = RawItem {
        item_type: 0x50,
        value: vec![0; 65535],
    };
    let too_long = RawItem {
        item_type: 0x50,
        value: vec![0; 65536],
    };
    let refused = Pdu::AssociateRq(AssociateRq::new(
        [b' '; 16],
        [b' '; 16],
        vec![fits.clone(), too_long.clone()],
    ));
    let error = EncodeError::ItemTooLong {
        item_type: 0x50,
        length: 65536,
    };
    assert_eq!(encode(&refused, &mut out), Err(error));
    let refused = Pdu::AssociateAc(AssociateAc::answering(&associate_rq(), vec![too_long]));
    assert_eq!(encode(&refused, &mut out), Err(error));

    let refused = Pdu::PData(PData { pdvs: Vec::new() });
    assert_eq!(
        encode(&refused, &mut out),
        Err(EncodeError::NoPresentationData)
    );

    // 4 GiB and more from one shared MiB.
    let data = vec![0; 1024 * 1024];
    let pdv = RawPdv {
        context_id: 1,
        data: &data,
    };
    let refused = Pdu::PData(PData {
        pdvs: vec![pdv; 4096],
    });
    assert_eq!(
        encode(&refused, &mut out),
        Err(EncodeError::PduTooLong {
            pdu_type: PduType::PData,
            length: 4096 * (1024 * 1024 + 5)
        })
    );
    assert_eq!(out, [0xAA]);

    // The longest item there is, after what the buffer already holds.
    let longest = Pdu::AssociateRq(AssociateRq::new([b' '; 16], [b' '; 16], vec![fits]));
    encode(&longest, &mut out).expect("encodes");
    // A User Information item of 65535 zeros: 16383 empty sub-items, over the default limit.
    let unlimited = PduLimits::new().with_max_associate_items(u32::MAX);
    let Ok(Decoded::Pdu { pdu, .. }) = decode(&out[1..], &unlimited) else {
        panic!("does not decode");
    };
    assert_eq!(pdu, longest);
}

// Covers: REQ-NET-0001
#[test]
fn errors_say_where_and_what() {
    let invalid = |pdu_type, length, required| PduError::InvalidLength {
        pdu_type,
        length,
        required,
    };
    for (error, text) in [
        (
            PduError::UnrecognizedType { code: 0x47 },
            "unrecognized PDU type 0x47 at byte offset 0 of the PDU",
        ),
        (
            invalid(PduType::ReleaseRp, 5, 4),
            "A-RELEASE-RP PDU with length 5 at byte offset 2, must be 4",
        ),
        (
            invalid(PduType::AssociateAc, 5, 68),
            "A-ASSOCIATE-AC PDU with length 5 at byte offset 2, must be at least 68",
        ),
        (
            PduError::ItemOverrun {
                pdu_type: PduType::PData,
                offset: 14,
                needed: 9,
                remaining: 5,
            },
            "item at byte offset 14 of the P-DATA-TF PDU takes 9 bytes, 5 are left",
        ),
    ] {
        assert_eq!(error.to_string(), text);
    }
    let names = (1..=7).map(|code| PduType::from_code(code).unwrap().to_string());
    assert_eq!(
        names.collect::<Vec<_>>(),
        [
            "A-ASSOCIATE-RQ",
            "A-ASSOCIATE-AC",
            "A-ASSOCIATE-RJ",
            "P-DATA-TF",
            "A-RELEASE-RQ",
            "A-RELEASE-RP",
            "A-ABORT"
        ]
    );
}

// Covers: REQ-NET-0001
// A User Identity holds a password, and fragments hold patient data: neither belongs in a log.
#[test]
fn debug_output_has_no_content() {
    let item = RawItem {
        item_type: 0x50,
        value: vec![77; 3],
    };
    assert_eq!(
        format!("{item:?}"),
        "RawItem { item_type: 0x50, value: 3 bytes }"
    );
    let pdv = RawPdv {
        context_id: 1,
        data: &[77; 2],
    };
    assert_eq!(
        format!("{pdv:?}"),
        "RawPdv { context_id: 1, data: 2 bytes }"
    );
}

/// An item or sub-item of an associate PDU: type, reserved, Item-length, value.
fn item(item_type: u8, value: &[u8]) -> Vec<u8> {
    let length = u16::try_from(value.len()).unwrap().to_be_bytes();
    [&[item_type, 0][..], &length, value].concat()
}

/// A field after its 16-bit length, as in a SOP Class Common Extended Negotiation.
fn counted(field: &[u8]) -> Vec<u8> {
    [
        &u16::try_from(field.len()).unwrap().to_be_bytes()[..],
        field,
    ]
    .concat()
}

/// The bytes of an A-ASSOCIATE-RQ PDU with `items`, and the offset of each item in it.
fn associate_with(items: &[(u8, Vec<u8>)]) -> (Vec<u8>, Vec<u64>) {
    let raw = items
        .iter()
        .map(|(item_type, value)| RawItem {
            item_type: *item_type,
            value: value.clone(),
        })
        .collect();
    let mut bytes = Vec::new();
    encode(
        &Pdu::AssociateRq(AssociateRq::new([b' '; 16], [b' '; 16], raw)),
        &mut bytes,
    )
    .unwrap();
    let mut offsets = Vec::new();
    let mut offset = 74;
    for (_, value) in items {
        offsets.push(offset);
        offset += 4 + value.len() as u64;
    }
    (bytes, offsets)
}

// Covers: REQ-NET-0001
// #632: what an associate PDU costs is bounded by the number of its items and sub-items, which
// are counted before anything is copied: the items, the sub-items of the presentation contexts
// and of the User Information, and in a request the related general SOP Classes of a SOP Class
// Common Extended Negotiation (PS3.8 §9.3.2, §9.3.3, PS3.7 Annex D.3.3.6).
#[test]
fn the_items_and_sub_items_of_an_associate_pdu_are_counted() {
    let context = [
        &[1, 0, 0, 0][..],
        &item(0x30, b"1"),
        &item(0x40, b"1"),
        &item(0x40, b"1.2"),
    ]
    .concat();
    let related = counted(&[counted(b"1"), counted(b""), counted(b"2")].concat());
    let common_extended = [counted(b"1.2.3"), counted(b"1.2"), related].concat();
    let user_information = [
        item(0x51, &[0, 0, 0x40, 0]),
        item(0x52, b"1.2"),
        item(0x57, &common_extended),
    ]
    .concat();
    // An item of a type the standard does not define: its value is not looked at.
    let unknown = [item(0x51, b""), item(0x52, b"")].concat();
    let (bytes, offsets) = associate_with(&[
        (0x10, b"1".to_vec()),
        (0x20, context),
        (0x50, user_information),
        (0xEE, unknown),
    ]);
    // 1 + (1 + 3) + (1 + 3 + 3) + 1.
    let limits = |max| PduLimits::new().with_max_associate_items(max);
    assert!(decode(&bytes, &limits(13)).is_ok());
    // Each item is checked with its sub-items, before the next one.
    for (max, offset) in [
        (12, offsets[3]),
        (11, offsets[2]),
        (5, offsets[2]),
        (4, offsets[1]),
    ] {
        let refused = decode(&bytes, &limits(max));
        assert_eq!(
            refused,
            Err(PduError::TooManyItems {
                pdu_type: PduType::AssociateRq,
                offset,
                max
            }),
            "{max}"
        );
        let error = refused.unwrap_err();
        assert_eq!(error.abort_reason(), AbortReason::InvalidPduParameterValue);
        assert!(
            error
                .to_string()
                .contains(&format!("more than {max} items"))
        );
    }
    // In an acceptance, an item of type 20H is not a presentation context, and a SOP Class
    // Common Extended Negotiation is not read: 1 + 1 + (1 + 3) + 1.
    let mut accept = bytes.clone();
    accept[0] = 2;
    assert!(decode(&accept, &limits(7)).is_ok());
    assert_eq!(
        decode(&accept, &limits(6)),
        Err(PduError::TooManyItems {
            pdu_type: PduType::AssociateAc,
            offset: offsets[3],
            max: 6
        })
    );
}

// Covers: REQ-NET-0001
// A sub-item that goes past its item is the reader's of the items to refuse: decoding counts the
// sub-items before it, and refuses nothing for it.
#[test]
fn a_faulty_sub_item_is_left_to_the_reader_of_the_items() {
    let cut = [item(0x51, &[0, 0, 0x40, 0]), vec![0x52, 0, 0, 9, b'1']].concat();
    let (bytes, _) = associate_with(&[(0x50, cut)]);
    let limits = |max| PduLimits::new().with_max_associate_items(max);
    assert!(decode(&bytes, &limits(2)).is_ok());
    assert!(matches!(
        decode(&bytes, &limits(1)),
        Err(PduError::TooManyItems { .. })
    ));
}

// Covers: REQ-NET-0001
#[test]
fn the_default_limit_is_4096_items() {
    assert_eq!(PduLimits::new().max_associate_items, 4096);
    for (count, accepted) in [(4096, true), (4097, false)] {
        let items = vec![(0xEE, Vec::new()); count];
        let (bytes, offsets) = associate_with(&items);
        let decoded = decode(&bytes, &PduLimits::new());
        if accepted {
            assert!(matches!(decoded, Ok(Decoded::Pdu { .. })), "{decoded:?}");
        } else {
            assert_eq!(
                decoded,
                Err(PduError::TooManyItems {
                    pdu_type: PduType::AssociateRq,
                    offset: offsets[4096],
                    max: PduLimits::DEFAULT_MAX_ASSOCIATE_ITEMS
                })
            );
        }
    }
}
