//! The Storage SCU with a `Transcoding` against SCPs that do not accept what is stored, over
//! 127.0.0.1 (REQ-SVC-0008). An association that ends while an instance is transcoded is made to by an
//! encoder that waits for it, not by timers.

// As in `storage`: sockets, and timers that are real.
#![cfg(not(miri))]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, Encoded, Encoder, ImageFrameError, ImageTranscodeError,
    LossyUid, PixelDescription, SampleType, Transcoder,
};
use dcmkit::core::{Uid, UidError, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{EncodeError, EncodeOptions, TransferSyntax};
use dcmkit::net::association::{Association, AssociationError, Message, Received};
use dcmkit::net::dimse::{CStoreRq, CStoreRsp, Command, Status};
use dcmkit::net::negotiation::{Answer, AssociationRequest, Name};
use dcmkit::net::pdu::{AssociateRj, RejectResult, RejectSource, UserRejectReason};
use dcmkit::net::server::{Connection, Handler, ServerEvent, Shutdown};
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::parser::{
    ReadOptions, TranscodeError, WriteError, WriteOptions, encode_dataset, read_file,
    read_file_header_from, write_file,
};
use dcmkit::services::scp::Scp;
use dcmkit::services::storage::{
    Instance, NotSent, Outcome, StoreError, StoreScu, TranscodeFailure, TranscodeRefusal,
    Transcoding, TranscodingError,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::mpsc as signals;

use super::storage::{Capture, Running, TempFile, identity, made_up, run, scu, soon, uid};

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
const RLE: TransferSyntax = compressed(uids::RLE_LOSSLESS);
const BASELINE: TransferSyntax = compressed(uids::JPEG_BASELINE8_BIT);
const LOSSLESS: TransferSyntax = compressed(uids::JPEG_LOSSLESS_SV1);
/// One without a codec.
const JPEG2000: TransferSyntax = compressed(uids::JPEG2000);
/// One that no build has a decoder for.
const NO_DECODER: TransferSyntax = compressed(uids::JPEG2000MC);

const fn compressed(uid: &'static str) -> TransferSyntax {
    TransferSyntax::Encapsulated { uid }
}

fn syntax(syntax: TransferSyntax) -> Uid {
    uid(syntax.uid())
}

fn secondary_capture() -> Uid {
    uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
}

/// An instance without an image, numbered `n`.
fn without_image(sop_class: &str, n: usize) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    dataset.set_uid(tags::SOP_CLASS_UID, sop_class).unwrap();
    let instance = made_up(n);
    dataset
        .set_uid(tags::SOP_INSTANCE_UID, instance.as_str())
        .unwrap();
    dataset.set_str(tags::PATIENT_NAME, "Test^Store").unwrap();
    dataset
}

/// A grayscale image of 16 by 16 pixels of `bits` bits, 8 or 16, numbered `n`.
fn image(n: usize, bits: u16) -> Dataset<'static> {
    let mut dataset = without_image(uids::SECONDARY_CAPTURE_IMAGE_STORAGE, n);
    dataset
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .unwrap();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, 16),
        (tags::COLUMNS, 16),
        (tags::BITS_ALLOCATED, bits),
        (tags::BITS_STORED, bits),
        (tags::HIGH_BIT, bits - 1),
        (tags::PIXEL_REPRESENTATION, 0),
    ] {
        dataset.set_u16s(tag, &[value]).unwrap();
    }
    let len = usize::from(bits / 8) * 256;
    let pixels: Vec<u8> = (0..len).map(|at| (at / 7).to_le_bytes()[0]).collect();
    let vr = if bits > 8 { Vr::Ow } else { Vr::Ob };
    dataset.insert(DataElement::bytes(tags::PIXEL_DATA, vr, pixels));
    dataset
}

fn pixels<'a>(dataset: &'a Dataset<'_>) -> &'a [u8] {
    dataset
        .get(tags::PIXEL_DATA)
        .unwrap()
        .value_bytes()
        .unwrap()
}

/// `dataset` in memory, as an instance in `transfer_syntax`.
fn in_memory(dataset: &Dataset<'_>, transfer_syntax: TransferSyntax) -> Instance {
    Instance::from_dataset(dataset, transfer_syntax).unwrap()
}

fn part10(dataset: &Dataset<'_>, transfer_syntax: TransferSyntax) -> Vec<u8> {
    let file = DicomFile::new(FileMeta::new(Dataset::new()), dataset.clone());
    let written = write_file(&file, transfer_syntax, WriteOptions::new());
    written.unwrap().bytes
}

fn transcoding(targets: impl IntoIterator<Item = TransferSyntax>) -> Transcoding {
    Transcoding::new(Transcoder::default(), targets).unwrap()
}

fn sending(transcoding: Transcoding) -> StoreScu {
    scu().with_transcoding(transcoding)
}

/// An SCP of Secondary Captures in `accepted`.
fn accepting(accepted: &[TransferSyntax]) -> Capture {
    let accepted = accepted.iter().map(|&accepted| syntax(accepted));
    Capture::new(accepted.map(|accepted| (secondary_capture(), accepted)))
}

/// What becomes of `instances` that `scu` sends to `capture`.
async fn sent(scu: &StoreScu, capture: &Capture, instances: Vec<Instance>) -> Vec<Outcome> {
    let server = Running::capturing(capture).await;
    let outcomes = run(scu, server.address, instances).await;
    server.stop().await;
    outcomes
}

/// The data set in the bare `data`, in `transfer_syntax`.
fn decoded(data: &[u8], transfer_syntax: Uid) -> Dataset<'static> {
    let known = TransferSyntax::from_uid(transfer_syntax.as_str()).unwrap();
    // The start of a file that names it, before the data.
    let mut file = part10(&without_image(uids::RAW_DATA_STORAGE, 1), known);
    let start =
        read_file_header_from(&mut std::io::Cursor::new(&file), ReadOptions::new()).unwrap();
    file.truncate(usize::try_from(start.dataset_start).unwrap());
    file.extend_from_slice(data);
    read_file(&file).unwrap().dataset.into_owned()
}

fn text(dataset: &Dataset<'_>, tag: dcmkit::core::Tag) -> String {
    let element = dataset.get(tag).unwrap_or_else(|| panic!("no {tag}"));
    element.strings().unwrap().remove(0).into_owned()
}

fn refusal(outcome: &Outcome) -> &TranscodeRefusal {
    assert_eq!(outcome.transfer_syntax, None, "nothing was sent");
    assert_eq!(outcome.transcoded, None);
    match &outcome.result {
        Err(NotSent::Transcode(refusal)) => refusal,
        other => panic!("not a refusal: {other:?}"),
    }
}

// --- What is sent ---

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_instance_in_a_transfer_syntax_not_accepted_is_sent_transcoded_without_loss() {
    let original = image(1, 16);
    let file = TempFile::with("lossless.dcm", &part10(&original, EXPLICIT));
    let stored_before = std::fs::read(&file.0).unwrap();
    let from_file = Instance::from_file(&file.0, secondary_capture(), made_up(1), syntax(EXPLICIT));
    let mut bare = Vec::new();
    encode_dataset(&original, EXPLICIT, EncodeOptions::new(), &mut bare).unwrap();
    let bare = TempFile::with("bare", &bare);
    let from_bare = Instance::from_file(&bare.0, secondary_capture(), made_up(1), syntax(EXPLICIT));
    // Read from a file, whichever way, and from memory.
    let instances = vec![
        Instance::open(&file.0).await.unwrap(),
        from_file,
        from_bare,
        in_memory(&original, EXPLICIT),
    ];
    let capture = accepting(&[RLE]);
    let outcomes = sent(&sending(transcoding([LOSSLESS, RLE])), &capture, instances).await;

    let stored = capture.stored();
    assert_eq!((outcomes.len(), stored.len()), (4, 4), "{outcomes:?}");
    for (outcome, stored) in outcomes.iter().zip(&stored) {
        assert!(outcome.is_stored(), "{outcome:?}");
        assert_eq!(outcome.transfer_syntax, Some(syntax(RLE)));
        let copy = outcome.transcoded.as_ref().unwrap();
        assert_eq!(copy.sop_instance, None, "the same instance");
        assert_eq!((copy.issues.len(), copy.warnings.len()), (0, 0));
        assert_eq!(outcome.instance.transfer_syntax(), syntax(EXPLICIT));

        assert_eq!(stored.transfer_syntax, syntax(RLE));
        assert_eq!(stored.sop_instance, Name::Valid(made_up(1)));
        let received = decoded(&stored.data, syntax(RLE));
        assert_eq!(text(&received, tags::SOP_INSTANCE_UID), made_up(1).as_str());
        assert!(received.get(tags::LOSSY_IMAGE_COMPRESSION).is_none());
        let back = Transcoder::default()
            .transcode_dataset(&received, RLE, EXPLICIT)
            .unwrap();
        assert_eq!(
            pixels(&decoded(&back.bytes, syntax(EXPLICIT))),
            pixels(&original)
        );
    }
    assert_eq!(std::fs::read(&file.0).unwrap(), stored_before);
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn a_lossy_copy_is_sent_as_a_new_instance() {
    let original = image(1, 8);
    // One that does not name itself in its data set: the file does.
    let mut unnamed = image(2, 8);
    let bytes = part10(&unnamed, EXPLICIT);
    let named = read_file(&bytes).unwrap().meta;
    unnamed.remove(tags::SOP_INSTANCE_UID);
    unnamed.remove(tags::SOP_CLASS_UID);
    let unnamed = DicomFile::new(named, unnamed);
    let written = write_file(&unnamed, EXPLICIT, WriteOptions::new()).unwrap();
    let file = TempFile::with("unnamed.dcm", &written.bytes);
    let instances = vec![
        in_memory(&original, EXPLICIT),
        Instance::open(&file.0).await.unwrap(),
    ];
    let capture = accepting(&[BASELINE]);
    let scu = sending(transcoding([BASELINE]).with_lossy(true))
        .with_move_originator("MOVE_SCU".parse().unwrap(), 7);
    let outcomes = sent(&scu, &capture, instances).await;

    let stored = capture.stored();
    assert_eq!((outcomes.len(), stored.len()), (2, 2), "{outcomes:?}");
    for (outcome, stored) in outcomes.iter().zip(&stored) {
        assert!(outcome.is_stored(), "{outcome:?}");
        let was = made_up(outcome.index + 1);
        assert_eq!(*outcome.instance.sop_instance(), Name::Valid(was));
        assert_eq!(outcome.transfer_syntax, Some(syntax(BASELINE)));
        let new = outcome.transcoded.as_ref().unwrap().sop_instance.unwrap();
        assert_ne!(new, was);
        // The request, the response and the data set name the new one.
        assert_eq!(stored.sop_instance, Name::Valid(new));
        let received = decoded(&stored.data, syntax(BASELINE));
        assert_eq!(text(&received, tags::SOP_INSTANCE_UID), new.as_str());
        assert_eq!(text(&received, tags::IMAGE_TYPE), "DERIVED");
        assert_eq!(text(&received, tags::LOSSY_IMAGE_COMPRESSION), "01");
        assert_eq!(
            text(&received, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
            "ISO_10918_1"
        );
        let source = received.item(tags::SOURCE_IMAGE_SEQUENCE, 0).unwrap();
        assert_eq!(
            text(source, tags::REFERENCED_SOP_INSTANCE_UID),
            was.as_str()
        );
        let originator = stored.request.move_originator_ae_title.as_ref();
        assert_eq!(
            originator.map(ToString::to_string).as_deref(),
            Some("MOVE_SCU")
        );
        assert_eq!(stored.request.move_originator_message_id, Some(7));
    }
}

// Covers: REQ-SVC-0008, REQ-SVC-0007
#[tokio::test]
async fn an_instance_whose_own_transfer_syntax_is_accepted_is_sent_unchanged() {
    // What no transcoding would leave as it is: it does not decode.
    let bytes = vec![0xAB; 64];
    let own = Instance::from_encoded(secondary_capture(), made_up(1), syntax(IMPLICIT), bytes);
    let own = own.unwrap();
    let capture = accepting(&[EXPLICIT, RLE, IMPLICIT]);
    let scu = sending(transcoding([RLE, EXPLICIT, IMPLICIT]));
    let outcomes = sent(&scu, &capture, vec![own]).await;
    assert!(outcomes[0].is_stored(), "{outcomes:?}");
    assert_eq!(outcomes[0].transfer_syntax, Some(syntax(IMPLICIT)));
    assert_eq!(outcomes[0].transcoded, None);
    let stored = capture.stored();
    assert_eq!(stored[0].transfer_syntax, syntax(IMPLICIT));
    assert_eq!(stored[0].data, [0xAB; 64]);
}

// Covers: REQ-SVC-0008, REQ-SVC-0007
#[tokio::test]
async fn a_malformed_sop_instance_uid_stays_without_loss_and_is_replaced_with() {
    let malformed = "1.2.826.0.1.3680043.9.9999.801.01";
    let mut dataset = image(1, 8);
    let value = [malformed.as_bytes(), b"\0"].concat();
    dataset.insert(DataElement::bytes(tags::SOP_INSTANCE_UID, Vr::Ui, value));
    let mut data = Vec::new();
    encode_dataset(&dataset, EXPLICIT, EncodeOptions::new(), &mut data).unwrap();
    let name = Name::Invalid(malformed.as_bytes().to_vec());
    let instance =
        Instance::from_encoded(secondary_capture(), name.clone(), syntax(EXPLICIT), data).unwrap();

    let capture = accepting(&[RLE]);
    let scu = sending(transcoding([RLE]));
    let outcomes = sent(&scu, &capture, vec![instance.clone()]).await;
    assert!(outcomes[0].is_stored(), "{outcomes:?}");
    assert!(matches!(
        outcomes[0].malformed_sop_instance,
        Some(UidError::LeadingZero { .. })
    ));
    let stored = capture.stored();
    assert_eq!(stored[0].sop_instance, name);
    let received = decoded(&stored[0].data, syntax(RLE));
    assert_eq!(text(&received, tags::SOP_INSTANCE_UID), malformed);

    let capture = accepting(&[BASELINE]);
    let scu = sending(transcoding([BASELINE]).with_lossy(true));
    let outcomes = sent(&scu, &capture, vec![instance]).await;
    assert!(outcomes[0].is_stored(), "{outcomes:?}");
    assert_eq!(outcomes[0].malformed_sop_instance, None, "it was not sent");
    let new = outcomes[0].transcoded.as_ref().unwrap().sop_instance;
    assert_eq!(capture.stored()[0].sop_instance, Name::Valid(new.unwrap()));
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn a_transfer_syntax_that_cannot_hold_the_image_gives_way_to_the_next() {
    let report = uid(uids::BASIC_TEXT_SR_STORAGE);
    let accepted = [BASELINE, RLE, IMPLICIT].map(syntax);
    let pairs = accepted.map(|accepted| [secondary_capture(), report].map(|of| (of, accepted)));
    let capture = Capture::new(pairs.concat());
    let instances = vec![
        // JPEG Baseline has 8 bits.
        in_memory(&image(1, 16), EXPLICIT),
        // A structured report has no image to compress.
        in_memory(&without_image(uids::BASIC_TEXT_SR_STORAGE, 2), EXPLICIT),
    ];
    let scu = sending(transcoding([BASELINE, RLE, IMPLICIT]).with_lossy(true));
    let outcomes = sent(&scu, &capture, instances).await;
    let sent_in: Vec<_> = outcomes.iter().map(|sent| sent.transfer_syntax).collect();
    assert_eq!(sent_in, [Some(syntax(RLE)), Some(syntax(IMPLICIT))]);
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    let new = |sent: &Outcome| sent.transcoded.as_ref().unwrap().sop_instance;
    assert_eq!((new(&outcomes[0]), new(&outcomes[1])), (None, None));
}

/// A codec that does what `encode` says.
struct Own<F>(F);

impl<F> std::fmt::Debug for Own<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Own")
    }
}

impl<F> Encoder for Own<F>
where
    F: Fn(&[u8], &PixelDescription) -> Encoded + Send + Sync,
{
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        Ok(self.0(frame, description))
    }

    fn is_lossy(&self) -> bool {
        true
    }
}

type Check = fn(&ImageTranscodeError) -> bool;

/// What the transfer syntax preferred cannot carry, another can.
#[derive(Debug)]
struct OnlyTheSecond {
    dataset: Dataset<'static>,
    stored: TransferSyntax,
    targets: [TransferSyntax; 2],
    /// Whether it is what the first fails for.
    fails: Check,
}

fn elements_only_the_second_can_carry() -> [OnlyTheSecond; 4] {
    const BIG_ENDIAN: TransferSyntax = TransferSyntax::ExplicitVrBigEndian;
    const DEFLATED: TransferSyntax = TransferSyntax::DeflatedExplicitVrLittleEndian;
    // The one implicit transfer syntax beside Implicit VR Little Endian.
    const GE: TransferSyntax = TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData;
    let with = |element: DataElement<'static>| {
        let mut dataset = without_image(uids::SECONDARY_CAPTURE_IMAGE_STORAGE, 1);
        dataset.insert(element);
        dataset
    };
    [
        OnlyTheSecond {
            dataset: with(DataElement::sequence(tags::ROWS, vec![Dataset::new()])),
            stored: BIG_ENDIAN,
            targets: [IMPLICIT, EXPLICIT],
            fails: |error| {
                let error = write_error(error);
                matches!(error, Some(TranscodeError::SequenceUnderValueTag { .. }))
            },
        },
        OnlyTheSecond {
            dataset: with(DataElement::bytes(
                tags::SOURCE_IMAGE_SEQUENCE,
                Vr::Lo,
                b"text".to_vec(),
            )),
            stored: BIG_ENDIAN,
            targets: [IMPLICIT, EXPLICIT],
            fails: |error| {
                matches!(
                    encode_error(error),
                    Some(EncodeError::ValueUnderSequenceTag { .. })
                )
            },
        },
        OnlyTheSecond {
            dataset: with(DataElement::bytes(
                dcmkit::core::Tag::new(0x0009, 0x0010),
                Vr::Lo,
                vec![b'A'; 0x1_0000],
            )),
            stored: IMPLICIT,
            targets: [EXPLICIT, GE],
            fails: |error| matches!(encode_error(error), Some(EncodeError::ValueTooLong { .. })),
        },
        OnlyTheSecond {
            dataset: with(DataElement::sequence(
                tags::DIRECTORY_RECORD_SEQUENCE,
                vec![],
            )),
            stored: IMPLICIT,
            targets: [DEFLATED, EXPLICIT],
            fails: |error| {
                let error = write_error(error);
                let Some(TranscodeError::Write(error)) = error else {
                    return false;
                };
                matches!(error, WriteError::DirectoryTransferSyntax { .. })
            },
        },
    ]
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_element_a_transfer_syntax_cannot_carry_gives_way_to_the_next() {
    for case in elements_only_the_second_can_carry() {
        let instance = in_memory(&case.dataset, case.stored);
        for (targets, sent_in) in [
            (&case.targets[..], Some(case.targets[1])),
            (&case.targets[..1], None),
        ] {
            let scu = sending(transcoding(targets.iter().copied()));
            let outcomes = sent(&scu, &accepting(targets), vec![instance.clone()]).await;
            if let Some(sent_in) = sent_in {
                assert!(outcomes[0].is_stored(), "{case:?}: {outcomes:?}");
                assert_eq!(outcomes[0].transfer_syntax, Some(syntax(sent_in)));
                continue;
            }
            let TranscodeRefusal::Failed {
                source: TranscodeFailure::Image(error),
                ..
            } = refusal(&outcomes[0])
            else {
                panic!("{outcomes:?}");
            };
            assert!((case.fails)(error), "{error:?}");
        }
    }
}

fn write_error(error: &ImageTranscodeError) -> Option<&TranscodeError> {
    match error {
        ImageTranscodeError::Write(error) => Some(error),
        _ => None,
    }
}

fn encode_error(error: &ImageTranscodeError) -> Option<&EncodeError> {
    match write_error(error)? {
        TranscodeError::Write(WriteError::Encode(error)) => Some(error),
        _ => None,
    }
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn what_an_encoder_makes_that_cannot_be_used_gives_way_to_the_next() {
    let mut dataset = image(1, 8);
    dataset
        .set_u16s(tags::SMALLEST_IMAGE_PIXEL_VALUE, &[0])
        .unwrap();
    let instance = in_memory(&dataset, EXPLICIT);

    let lossy = |method: &'static str| Compression::Lossy {
        method: method.into(),
    };
    let kept = |frame: &[u8], description: &PixelDescription, compression| {
        Encoded::new(frame.to_vec(), description.clone(), compression)
    };
    let codecs = || CodecRegistry::new();
    let method = codecs().with_encoder(
        JPEG2000.uid(),
        Own(move |frame: &[u8], description: &PixelDescription| {
            kept(frame, description, lossy("no name"))
        }),
    );
    let signed = codecs().with_encoder(
        JPEG2000.uid(),
        Own(move |frame: &[u8], description: &PixelDescription| {
            let description = description.clone().with_cell(8, 8, 7, SampleType::Signed);
            kept(frame, &description.unwrap(), Compression::Lossless)
        }),
    );
    let fails: [(CodecRegistry, Check); 2] = [
        (method, |error| {
            matches!(error, ImageTranscodeError::LossyMethod { .. })
        }),
        (signed, |error| {
            matches!(error, ImageTranscodeError::SampleSign { .. })
        }),
    ];
    for (codecs, fails) in fails {
        let transcoder = Transcoder::new(codecs).with_lossy(true);
        let error = transcoder.transcode_dataset(&dataset, EXPLICIT, JPEG2000);
        let error = error.unwrap_err();
        assert!(fails(&error), "{error:?}");
        let targets = [JPEG2000, RLE];
        let transcoding = Transcoding::new(transcoder, targets).unwrap();
        let scu = sending(transcoding.with_lossy(true));
        let outcomes = sent(&scu, &accepting(&targets), vec![instance.clone()]).await;
        assert!(outcomes[0].is_stored(), "{outcomes:?}");
        assert_eq!(outcomes[0].transfer_syntax, Some(syntax(RLE)));
    }
}

// Covers: REQ-SVC-0008
/// The damage is what is told, not why the transfer syntax before gave way.
#[tokio::test]
async fn frames_that_differ_end_it_though_another_transfer_syntax_gave_way_before() {
    let compressed = |rows: u16| {
        let mut one = image(1, 16);
        one.set_u16s(tags::ROWS, &[rows]).unwrap();
        let pixels = vec![1; usize::from(rows) * 16 * 2];
        one.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, pixels));
        let made = Transcoder::default().transcode_dataset(&one, EXPLICIT, LOSSLESS);
        decoded(&made.unwrap().bytes, syntax(LOSSLESS))
    };
    let mut dataset = compressed(16);
    let frames = [&dataset, &compressed(8)].map(|one| {
        let pixels = one.get(tags::PIXEL_DATA).unwrap().encapsulated().unwrap();
        pixels.fragments[0].to_vec()
    });
    let pixels = EncapsulatedPixelData::new(vec![], frames);
    dataset.insert(DataElement::encapsulated_pixel_data(pixels));
    dataset.set_integers(tags::NUMBER_OF_FRAMES, &[2]).unwrap();

    let tried = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&tried);
    let last = Own(move |frame: &[u8], description: &PixelDescription| {
        count.fetch_add(1, Ordering::SeqCst);
        Encoded::new(frame.to_vec(), description.clone(), Compression::Lossless)
    });
    let codecs = CodecRegistry::new().with_encoder(JPEG2000.uid(), last);
    let instance = in_memory(&dataset, LOSSLESS);
    let failure = async |targets: &[TransferSyntax]| {
        let transcoder = Transcoder::new(codecs.clone());
        let transcoding = Transcoding::new(transcoder, targets.iter().copied()).unwrap();
        let scu = sending(transcoding.with_lossy(true));
        let mut outcomes = sent(&scu, &accepting(targets), vec![instance.clone()]).await;
        match outcomes.remove(0).result {
            Err(NotSent::Transcode(TranscodeRefusal::Failed {
                to,
                source: TranscodeFailure::Image(error),
                ..
            })) => (to, error),
            result => panic!("{result:?}"),
        }
    };
    // JPEG Baseline cannot hold 16 bits, which its first frame shows.
    let (to, error) = failure(&[BASELINE]).await;
    assert_eq!(to, syntax(BASELINE));
    assert!(
        matches!(error, ImageTranscodeError::Encode { frame: 0, .. }),
        "{error:?}"
    );

    let (to, error) = failure(&[BASELINE, RLE, JPEG2000]).await;
    assert_eq!(to, syntax(RLE));
    assert!(
        matches!(error, ImageTranscodeError::FramesDiffer { frame: 1, .. }),
        "{error:?}"
    );
    assert_eq!(tried.load(Ordering::SeqCst), 0, "the last is not tried");
}

// Covers: REQ-SVC-0008
/// It is the source that is wrong: no other transfer syntax is tried.
#[tokio::test]
async fn fragments_in_an_uncompressed_source_end_it_at_once() {
    let rle = Transcoder::default().transcode_dataset(&image(1, 8), EXPLICIT, RLE);
    let bytes = rle.unwrap().bytes;
    let instance = Instance::from_encoded(secondary_capture(), made_up(1), syntax(EXPLICIT), bytes);
    let targets = [IMPLICIT, LOSSLESS];
    let scu = sending(transcoding(targets));
    let outcomes = sent(&scu, &accepting(&targets), vec![instance.unwrap()]).await;
    let TranscodeRefusal::Failed {
        to,
        source: TranscodeFailure::Image(error),
        ..
    } = refusal(&outcomes[0])
    else {
        panic!("{outcomes:?}");
    };
    assert_eq!(*to, syntax(IMPLICIT));
    assert!(
        matches!(
            write_error(error),
            Some(TranscodeError::EncapsulatedPixelData { .. })
        ),
        "{error:?}"
    );
}

// Covers: REQ-SVC-0008
/// The limit is the caller's: that another transfer syntax would stay below it changes nothing.
#[tokio::test]
async fn an_image_over_the_limit_is_not_sent_in_another_transfer_syntax() {
    let mut flat = image(1, 8);
    flat.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![0; 256]));
    let stored = Transcoder::default().transcode_dataset(&flat, EXPLICIT, RLE);
    let instance = in_memory(&decoded(&stored.unwrap().bytes, syntax(RLE)), RLE);
    let transcoder = Transcoder::default().with_max_pixel_data_len(200);
    assert!(
        transcoder
            .transcode_dataset(&flat, EXPLICIT, LOSSLESS)
            .is_ok(),
        "it would do"
    );
    let targets = [EXPLICIT, LOSSLESS];
    let scu = sending(Transcoding::new(transcoder, targets).unwrap());
    let outcomes = sent(&scu, &accepting(&targets), vec![instance]).await;
    assert!(
        matches!(
            refusal(&outcomes[0]),
            TranscodeRefusal::Failed {
                to,
                source: TranscodeFailure::Image(ImageTranscodeError::TooLarge { .. }),
            } if *to == syntax(EXPLICIT)
        ),
        "{outcomes:?}"
    );
}

// --- Why something is not sent ---

// Covers: REQ-SVC-0008
#[tokio::test]
async fn each_reason_not_to_transcode_is_its_own() {
    let native = in_memory(&image(1, 8), EXPLICIT);
    let foreign = |n, syntax| {
        Instance::from_encoded(secondary_capture(), made_up(n), syntax, vec![0; 8]).unwrap()
    };
    let lossy_only = accepting(&[BASELINE]);
    let scu = sending(transcoding([BASELINE, RLE]));
    let instances = vec![
        native.clone(),
        // That it cannot be decoded is the reason even where the loss would be one too.
        foreign(2, syntax(NO_DECODER)),
        foreign(3, made_up(77)),
    ];
    let outcomes = sent(&scu, &lossy_only, instances).await;
    assert_eq!(outcomes.len(), 3, "the run goes on");
    assert!(
        matches!(
            refusal(&outcomes[0]),
            TranscodeRefusal::LossyNotAllowed { sop_class, accepted }
                if *sop_class == secondary_capture() && accepted[..] == [syntax(BASELINE)]
        ),
        "{outcomes:?}"
    );
    for (outcome, own) in outcomes[1..].iter().zip([syntax(NO_DECODER), made_up(77)]) {
        assert!(
            matches!(
                refusal(outcome),
                TranscodeRefusal::NotDecodable { transfer_syntax } if *transfer_syntax == own
            ),
            "{outcome:?}"
        );
    }
    assert!(lossy_only.stored().is_empty());

    let other = accepting(&[LOSSLESS]);
    let outcomes = sent(&scu, &other, vec![native, foreign(2, syntax(NO_DECODER))]).await;
    assert!(
        matches!(
            refusal(&outcomes[0]),
            TranscodeRefusal::NoTargetAccepted { sop_class, transfer_syntax }
                if *sop_class == secondary_capture() && *transfer_syntax == syntax(EXPLICIT)
        ),
        "{outcomes:?}"
    );
    assert!(matches!(
        refusal(&outcomes[1]),
        TranscodeRefusal::NotDecodable { .. }
    ));
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn a_damaged_or_missing_source_is_not_sent_and_the_run_goes_on() {
    let class = secondary_capture();
    // A data set that is cut off, in a file, whose offsets the error has.
    let whole = part10(&image(1, 8), EXPLICIT);
    let cut = TempFile::with("cut.dcm", &whole[..whole.len() - 4]);
    // An RLE image whose frame is none: any other transfer syntax fails alike.
    let mut broken = image(2, 8);
    let fragments = EncapsulatedPixelData::new(vec![], vec![vec![0xFF; 70]]);
    broken.insert(DataElement::encapsulated_pixel_data(fragments));
    // No image for a target that needs one, and no other target.
    let empty = without_image(uids::SECONDARY_CAPTURE_IMAGE_STORAGE, 3);
    let gone = TempFile::with("gone.dcm", &part10(&image(4, 8), EXPLICIT));
    // One that has become another file's since.
    let changed = TempFile::with("changed.dcm", &part10(&image(5, 8), EXPLICIT));
    let instances = vec![
        Instance::open(&cut.0).await.unwrap(),
        in_memory(&broken, RLE),
        in_memory(&empty, EXPLICIT),
        Instance::open(&gone.0).await.unwrap(),
        Instance::open(&changed.0).await.unwrap(),
        Instance::from_encoded(class, made_up(6), syntax(EXPLICIT), vec![0xAB; 8]).unwrap(),
        in_memory(&image(7, 8), EXPLICIT),
    ];
    std::fs::remove_file(&gone.0).unwrap();
    std::fs::write(&changed.0, part10(&image(5, 16), IMPLICIT)).unwrap();

    let capture = accepting(&[LOSSLESS, BASELINE]);
    let scu = sending(transcoding([LOSSLESS, BASELINE]).with_lossy(true));
    let outcomes = sent(&scu, &capture, instances).await;
    assert_eq!(outcomes.len(), 7);
    let failure = |at: usize| match refusal(&outcomes[at]) {
        TranscodeRefusal::Failed { to, source } => {
            assert_eq!(*to, syntax(LOSSLESS), "the first");
            source
        }
        other => panic!("{other:?}"),
    };
    assert!(
        matches!(failure(0), TranscodeFailure::Decode(_)),
        "{:?}",
        failure(0)
    );
    assert!(
        matches!(
            failure(1),
            TranscodeFailure::Image(ImageTranscodeError::Image { source, .. })
                if !matches!(source, ImageFrameError::Read(_))
        ),
        "{:?}",
        failure(1)
    );
    assert!(
        matches!(
            failure(2),
            TranscodeFailure::Image(ImageTranscodeError::NoPixelData)
        ),
        "{:?}",
        failure(2)
    );
    for (at, kind) in [
        (3, std::io::ErrorKind::NotFound),
        (4, std::io::ErrorKind::InvalidData),
    ] {
        assert!(
            matches!(
                &outcomes[at].result,
                Err(NotSent::Store(StoreError::Open(error))) if error.kind() == kind
            ),
            "{:?}",
            outcomes[at]
        );
    }
    assert!(
        matches!(failure(5), TranscodeFailure::Decode(_)),
        "{:?}",
        failure(5)
    );
    assert!(outcomes[6].is_stored(), "{:?}", outcomes[6]);
    assert_eq!(capture.stored().len(), 1);
}

/// The option says whether a copy may lose something, not the transcoder it is given.
// Covers: REQ-SVC-0008
#[tokio::test]
async fn what_the_transcoder_allows_does_not_count_as_allowing_loss() {
    let allowing = Transcoder::default().with_lossy(true);
    let by_default = Transcoding::new(allowing, [BASELINE, RLE]).unwrap();
    let taken_back = by_default.clone().with_lossy(true).with_lossy(false);
    let native = in_memory(&image(1, 8), EXPLICIT);
    for transcoding in [by_default.clone(), taken_back] {
        let scu = sending(transcoding);
        let capture = accepting(&[BASELINE]);
        let outcomes = sent(&scu, &capture, vec![native.clone()]).await;
        assert!(
            matches!(
                refusal(&outcomes[0]),
                TranscodeRefusal::LossyNotAllowed { accepted, .. }
                    if accepted[..] == [syntax(BASELINE)]
            ),
            "{outcomes:?}"
        );
        assert!(capture.stored().is_empty());
        // Preferred, and still passed over for the one without loss.
        let outcomes = sent(&scu, &accepting(&[BASELINE, RLE]), vec![native.clone()]).await;
        assert!(outcomes[0].is_stored(), "{outcomes:?}");
        assert_eq!(outcomes[0].transfer_syntax, Some(syntax(RLE)));
    }

    // And the option allows it for a transcoder that does not.
    for transcoding in [by_default, transcoding([BASELINE, RLE])] {
        let scu = sending(transcoding.with_lossy(true));
        let outcomes = sent(&scu, &accepting(&[BASELINE, RLE]), vec![native.clone()]).await;
        assert!(outcomes[0].is_stored(), "{outcomes:?}");
        assert_eq!(outcomes[0].transfer_syntax, Some(syntax(BASELINE)));
    }
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn a_run_told_to_stops_at_a_refusal() {
    let instances = vec![
        in_memory(&image(1, 8), EXPLICIT),
        in_memory(&image(2, 8), EXPLICIT),
    ];
    let scu = sending(transcoding([BASELINE])).with_stop_on_failure(true);
    let outcomes = sent(&scu, &accepting(&[BASELINE]), instances).await;
    assert!(matches!(
        refusal(&outcomes[0]),
        TranscodeRefusal::LossyNotAllowed { .. }
    ));
    assert!(matches!(outcomes[1].result, Err(NotSent::Stopped)));
}

// Covers: REQ-SVC-0008
#[test]
fn what_no_transcoding_can_be_made_of_is_refused() {
    let made = |transcoder, targets: &[TransferSyntax]| {
        Transcoding::new(transcoder, targets.iter().copied()).unwrap_err()
    };
    assert_eq!(
        made(Transcoder::default(), &[]),
        TranscodingError::NoTransferSyntax
    );
    assert_eq!(
        made(Transcoder::default(), &[RLE, JPEG2000]),
        TranscodingError::NoEncoder {
            uid: syntax(JPEG2000)
        }
    );
    let keeps = Transcoder::default().with_lossy_uid(LossyUid::Keep);
    // Whatever the target, and whether loss is allowed or not.
    assert_eq!(made(keeps, &[RLE]), TranscodingError::KeepsLossyUid);
    assert!(matches!(
        made(Transcoder::default(), &[compressed("1..2")]),
        TranscodingError::InvalidUid { uid: "1..2", .. }
    ));
}

// --- An association that ends while an instance is transcoded ---

const REJECTED: AssociateRj = AssociateRj {
    result: RejectResult::Transient,
    source: RejectSource::ServiceUser(UserRejectReason::NoReasonGiven),
};

/// How an SCP ends an association.
#[derive(Debug, Clone, Copy)]
enum End {
    /// It releases it once an encoder is at work.
    Release,
    /// It aborts it once an encoder is at work.
    Abort,
    /// It aborts it once it has received a C-STORE, which it does not answer.
    AbortOnStore,
}

/// An SCP that ends its first associations as `ends` says, and serves the later ones to their end. The
/// encoder of [`gated`] waits until it has seen the association through.
struct Ending {
    ends: Vec<End>,
    /// What answers the first association, and what the later ones, which it rejects if nothing does.
    first: Scp,
    later: Option<Scp>,
    answered: AtomicUsize,
    served: AtomicUsize,
    /// How many times the encoder has begun.
    encoded: Arc<AtomicUsize>,
    releasing: AtomicBool,
    encoding: tokio::sync::Mutex<signals::UnboundedReceiver<()>>,
    go_on: mpsc::Sender<()>,
    stored: Arc<Mutex<Vec<(usize, CStoreRq)>>>,
}

impl Handler for Ending {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        if self.answered.fetch_add(1, Ordering::SeqCst) == 0 {
            return self.first.answer(connection, request).await;
        }
        match &self.later {
            Some(scp) => scp.answer(connection, request).await,
            None => Answer::Reject(REJECTED),
        }
    }

    async fn serve<S>(&self, _: &Connection, association: &mut Association<S>, _: &Shutdown)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        let number = self.served.fetch_add(1, Ordering::SeqCst);
        let end = self.ends.get(number).copied();
        let mut encoding = self.encoding.lock().await;
        loop {
            tokio::select! {
                Some(()) = encoding.recv() => {
                    match end {
                        // The server does it, and tells of it.
                        Some(End::Release) => {
                            self.releasing.store(true, Ordering::SeqCst);
                            return;
                        }
                        // It returns once the peer has closed the connection: so it knows.
                        Some(End::Abort) => {
                            association.abort_in_place().await.unwrap();
                            self.go_on.send(()).unwrap();
                            return;
                        }
                        _ => self.go_on.send(()).unwrap(),
                    }
                }
                received = association.receive() => {
                    let Ok(Received::Message(Message { context_id, command, data, .. })) = received
                    else {
                        return;
                    };
                    let Ok(Command::CStoreRq(request)) = command else {
                        panic!("{command:?}")
                    };
                    data.unwrap().read_to_end(&mut Vec::new()).await.unwrap();
                    self.stored.lock().unwrap().push((number, request.clone()));
                    if matches!(end, Some(End::AbortOnStore)) {
                        association.abort_in_place().await.unwrap();
                        return;
                    }
                    let response = CStoreRsp::answering(&request, Status::SUCCESS).into();
                    association.send(context_id, &response, None::<&[u8]>).await.unwrap();
                }
            }
        }
    }

    fn event(&self, event: &ServerEvent) {
        // The peer has answered the release.
        if matches!(event, ServerEvent::Ended { .. })
            && self.releasing.swap(false, Ordering::SeqCst)
        {
            self.go_on.send(()).unwrap();
        }
    }
}

/// An encoder that keeps the frame as it is, once the SCP lets it go on.
#[derive(Debug)]
struct Gated {
    encoding: signals::UnboundedSender<()>,
    encoded: Arc<AtomicUsize>,
    go_on: Mutex<mpsc::Receiver<()>>,
}

impl Encoder for Gated {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        self.encoded.fetch_add(1, Ordering::SeqCst);
        self.encoding.send(()).unwrap();
        self.go_on.lock().unwrap().recv().unwrap();
        let kept = Compression::Lossless;
        Ok(Encoded::new(frame.to_vec(), description.clone(), kept))
    }

    fn is_lossy(&self) -> bool {
        false
    }
}

fn scp(accepted: &[TransferSyntax]) -> Scp {
    Scp::new(identity()).with_service(accepting(accepted))
}

/// An SCP that ends its associations as `ends` says, the first accepting [`JPEG2000`] and the later
/// ones `later`, or rejecting them for none, and a Storage SCU that transcodes to [`JPEG2000`] with the encoder that waits for it.
fn gated(ends: &[End], later: &[TransferSyntax]) -> (Arc<Ending>, StoreScu) {
    let (began, encoding) = signals::unbounded_channel();
    let (go_on, wait) = mpsc::channel();
    let count = Arc::new(AtomicUsize::new(0));
    let handler = Arc::new(Ending {
        ends: ends.to_vec(),
        first: scp(&[JPEG2000, EXPLICIT]),
        later: (!later.is_empty()).then(|| scp(later)),
        answered: AtomicUsize::new(0),
        served: AtomicUsize::new(0),
        encoded: Arc::clone(&count),
        releasing: AtomicBool::new(false),
        encoding: tokio::sync::Mutex::new(encoding),
        go_on,
        stored: Arc::default(),
    });
    let encoder = Gated {
        encoding: began,
        encoded: count,
        go_on: Mutex::new(wait),
    };
    let codecs = CodecRegistry::new().with_encoder(JPEG2000.uid(), encoder);
    let transcoding = Transcoding::new(Transcoder::new(codecs), [JPEG2000]).unwrap();
    (handler, sending(transcoding))
}

/// Instances 1 to `count`, which have to be transcoded.
fn to_transcode(count: usize) -> Vec<Instance> {
    let instances = (1..=count).map(|n| in_memory(&image(n, 8), IMPLICIT));
    instances.collect()
}

/// What `handler` received, by the number of the association it came on.
fn received(handler: &Ending) -> Vec<(usize, Uid)> {
    let stored = handler.stored.lock().unwrap();
    let named = stored.iter().map(|(on, of)| (*on, of.sop_instance.uid()));
    named.map(|(on, of)| (on, of.unwrap())).collect()
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_association_lost_while_transcoding_is_opened_again_for_each_instance() {
    for end in [End::Abort, End::Release] {
        // Two in a row lose it, and the third is transcoded undisturbed.
        let (handler, scu) = gated(&[end, end], &[JPEG2000, EXPLICIT]);
        let server = Running::start(Arc::clone(&handler)).await;
        let outcomes = run(&scu, server.address, to_transcode(3)).await;
        server.stop().await;
        assert_eq!(outcomes.len(), 3);
        for outcome in &outcomes {
            assert!(outcome.is_stored(), "{end:?}: {outcome:?}");
            assert_eq!(outcome.transfer_syntax, Some(syntax(JPEG2000)));
        }
        let expected = [(1, made_up(1)), (2, made_up(2)), (2, made_up(3))];
        assert_eq!(received(&handler), expected, "{end:?}: each once");
        assert_eq!(handler.answered.load(Ordering::SeqCst), 3);
    }
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_association_that_ends_after_it_was_opened_again_is_not_opened_once_more() {
    let (handler, scu) = gated(&[End::Abort, End::AbortOnStore], &[JPEG2000]);
    let server = Running::start(Arc::clone(&handler)).await;
    let outcomes = run(&scu, server.address, to_transcode(2)).await;
    server.stop().await;
    assert!(
        matches!(
            outcomes[0].result,
            Err(NotSent::Store(StoreError::Aborted(_)))
        ),
        "{outcomes:?}"
    );
    // The request went out, with the copy.
    assert_eq!(outcomes[0].transfer_syntax, Some(syntax(JPEG2000)));
    assert!(outcomes[0].transcoded.is_some());
    assert!(matches!(outcomes[1].result, Err(NotSent::AssociationLost)));
    assert_eq!(received(&handler), [(1, made_up(1))], "sent once");
    assert_eq!(handler.answered.load(Ordering::SeqCst), 2);
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn a_copy_whose_sending_has_begun_is_not_sent_again() {
    let (handler, scu) = gated(&[End::AbortOnStore], &[JPEG2000]);
    let server = Running::start(Arc::clone(&handler)).await;
    let outcomes = run(&scu, server.address, to_transcode(1)).await;
    server.stop().await;
    assert!(
        matches!(
            outcomes[0].result,
            Err(NotSent::Store(StoreError::Aborted(_)))
        ),
        "{outcomes:?}"
    );
    assert_eq!(received(&handler), [(0, made_up(1))]);
    assert_eq!(handler.answered.load(Ordering::SeqCst), 1);
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn the_association_opened_again_may_not_have_the_transfer_syntax_of_the_copy() {
    let (handler, scu) = gated(&[End::Abort], &[EXPLICIT, IMPLICIT]);
    let server = Running::start(Arc::clone(&handler)).await;
    let outcomes = run(&scu, server.address, to_transcode(2)).await;
    server.stop().await;
    assert!(
        matches!(
            outcomes[0].result,
            Err(NotSent::Store(StoreError::NotAccepted { transfer_syntax, .. }))
                if transfer_syntax == syntax(JPEG2000)
        ),
        "{outcomes:?}"
    );
    assert_eq!(outcomes[0].transfer_syntax, None);
    assert_eq!(outcomes[0].transcoded, None);
    // The next goes on it as it is stored.
    assert!(outcomes[1].is_stored(), "{outcomes:?}");
    assert_eq!(outcomes[1].transcoded, None);
    assert_eq!(handler.answered.load(Ordering::SeqCst), 2);
}

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_association_that_cannot_be_opened_again_leaves_its_instances_unsent() {
    let (handler, scu) = gated(&[End::Abort], &[]);
    let server = Running::start(Arc::clone(&handler)).await;
    let outcomes = run(&scu, server.address, to_transcode(2)).await;
    server.stop().await;
    assert_eq!(outcomes.len(), 2);
    for outcome in &outcomes {
        assert!(
            matches!(outcome.result, Err(NotSent::Associate(_))),
            "{outcome:?}"
        );
        assert_eq!(outcome.transfer_syntax, None);
        assert_eq!(outcome.transcoded, None);
    }
    assert_eq!(handler.answered.load(Ordering::SeqCst), 2);
}

// --- A run that is cancelled ---

// Covers: REQ-SVC-0008
#[tokio::test]
async fn an_instance_cancelled_while_it_is_transcoded_has_no_outcome_and_the_next_are_stored() {
    let (handler, scu) = gated(&[], &[]);
    let server = Running::start(Arc::clone(&handler)).await;
    let mut run = scu.run(server.address, to_transcode(3));
    // The SCP does not let the encoder go on before it has the lock.
    let held = handler.encoding.lock().await;
    {
        let mut next = Box::pin(run.next());
        while handler.encoded.load(Ordering::SeqCst) == 0 {
            tokio::select! {
                biased;
                outcome = &mut next => panic!("{outcome:?}"),
                () = tokio::task::yield_now() => {}
            }
        }
    }
    drop(held);
    let mut outcomes = Vec::new();
    while let Some(outcome) = Box::pin(soon(run.next())).await {
        outcomes.push(outcome);
    }
    server.stop().await;
    let indices: Vec<_> = outcomes.iter().map(|outcome| outcome.index).collect();
    assert_eq!(indices, [1, 2]);
    assert!(outcomes.iter().all(Outcome::is_stored), "{outcomes:?}");
    // On the association it was, and nothing of the first.
    assert_eq!(received(&handler), [(0, made_up(2)), (0, made_up(3))]);
    assert_eq!(handler.answered.load(Ordering::SeqCst), 1);
}

/// An SCP that does not read the first data set it is sent before it is told to.
struct Stalling {
    scp: Scp,
    served: AtomicUsize,
    began: signals::UnboundedSender<()>,
    cancelled: tokio::sync::Mutex<signals::UnboundedReceiver<()>>,
}

impl Handler for Stalling {
    async fn answer(&self, connection: &Connection, request: &AssociationRequest) -> Answer {
        self.scp.answer(connection, request).await
    }

    async fn serve<S>(
        &self,
        connection: &Connection,
        association: &mut Association<S>,
        shutdown: &Shutdown,
    ) where
        S: AsyncRead + AsyncWrite + Unpin + Send,
    {
        if self.served.fetch_add(1, Ordering::SeqCst) > 0 {
            return self.scp.serve(connection, association, shutdown).await;
        }
        let Ok(Received::Message(Message { data, .. })) = association.receive().await else {
            panic!("no request");
        };
        self.began.send(()).unwrap();
        self.cancelled.lock().await.recv().await;
        // Until the peer aborts.
        let _ = data.unwrap().read_to_end(&mut Vec::new()).await;
    }
}

// Covers: REQ-SVC-0008, REQ-SVC-0002
#[tokio::test]
async fn after_a_cancelled_send_an_instance_to_transcode_has_the_association_opened_again() {
    for next_is_transcoded in [true, false] {
        let (began, mut has_begun) = signals::unbounded_channel();
        let (cancel, cancelled) = signals::unbounded_channel();
        let capture = accepting(&[EXPLICIT]);
        let handler = Arc::new(Stalling {
            scp: Scp::new(identity()).with_service(capture.clone()),
            served: AtomicUsize::new(0),
            began,
            cancelled: tokio::sync::Mutex::new(cancelled),
        });
        let server = Running::start(Arc::clone(&handler)).await;
        // More than a connection holds.
        let large = vec![0; 64 << 20];
        let large =
            Instance::from_encoded(secondary_capture(), made_up(1), syntax(EXPLICIT), large);
        let stored_in = if next_is_transcoded {
            IMPLICIT
        } else {
            EXPLICIT
        };
        let instances = vec![
            large.unwrap(),
            in_memory(&image(2, 8), stored_in),
            in_memory(&image(3, 8), EXPLICIT),
        ];
        let mut run = sending(transcoding([EXPLICIT])).run(server.address, instances);
        tokio::select! {
            biased;
            _ = has_begun.recv() => {}
            outcome = Box::pin(soon(run.next())) => panic!("{outcome:?}"),
        }
        cancel.send(()).unwrap();
        let second = Box::pin(soon(run.next())).await.unwrap();
        let third = Box::pin(soon(run.next())).await.unwrap();
        assert!(Box::pin(soon(run.next())).await.is_none());
        server.stop().await;
        assert_eq!((second.index, third.index), (1, 2));
        if next_is_transcoded {
            assert!(
                second.is_stored() && third.is_stored(),
                "{second:?} {third:?}"
            );
            assert_eq!(capture.stored().len(), 2);
            assert_eq!(handler.served.load(Ordering::SeqCst), 2);
        } else {
            let broken = |error: &StoreError| {
                matches!(error, StoreError::Association(AssociationError::Broken))
            };
            assert!(
                matches!(&second.result, Err(NotSent::Store(error)) if broken(error)),
                "{second:?}"
            );
            assert!(matches!(third.result, Err(NotSent::AssociationLost)));
        }
    }
}

// Covers: REQ-SVC-0008
/// Without the option, nothing changes: what is not accepted is not sent.
#[tokio::test]
async fn without_the_option_nothing_is_transcoded() {
    let capture = accepting(&[RLE]);
    let outcomes = sent(&scu(), &capture, vec![in_memory(&image(1, 8), EXPLICIT)]).await;
    assert!(matches!(
        outcomes[0].result,
        Err(NotSent::Store(StoreError::NotAccepted { .. }))
    ));
    assert_eq!(outcomes[0].transcoded, None);
    assert!(capture.stored().is_empty());
}
