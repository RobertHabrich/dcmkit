//! A conversion that adds a loss takes the caller's consent (REQ-CODEC-0011): what is refused without it,
//! that nothing is done before that, and that nothing else is refused.

use std::io::{self, Read, Seek, SeekFrom};

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, DecodeRequest, Decoded, Decoder, Encoded, Encoder,
    ImageTranscodeError, PixelDescription, Transcoded, Transcoder,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, transfer_syntaxes, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{ReadOptions, TranscodeError, WriteOptions, read_file, read_file_from};

use super::transcoded_images::{
    BASELINE, EXPLICIT, EXTENDED, GRAY, GRAY12, IMPLICIT, J2K_LOSSLESS, LOSSLESS, LOSSLESS_SV1,
    LS_LOSSLESS, RLE, UNCOMPRESSED, compressed, file, image, samples, with_fragments,
};

const JPEG2000: TransferSyntax = compressed(uids::JPEG2000);

/// Whether an error is the one expected.
type Other = fn(&ImageTranscodeError) -> bool;

type Conversion = Result<Transcoded, ImageTranscodeError>;

fn is_loss_refused(result: &Conversion, to: TransferSyntax) -> bool {
    matches!(result, Err(ImageTranscodeError::LossyNotAllowed { uid }) if *uid == to.uid())
}

/// A codec that must not be called, lossy or not as it says.
#[derive(Debug)]
struct Untouched {
    lossy: bool,
}

impl Encoder for Untouched {
    fn encode(&self, _: &[u8], _: &PixelDescription) -> Result<Encoded, CodecError> {
        panic!("a frame is encoded")
    }

    fn is_lossy(&self) -> bool {
        self.lossy
    }
}

impl Decoder for Untouched {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        panic!("a header is read")
    }

    fn decode(&self, _: &[u8], _: &DecodeRequest<'_>) -> Result<Decoded, CodecError> {
        panic!("a frame is decoded")
    }
}

/// A source that must not be touched.
struct Closed;

impl Read for Closed {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        panic!("the source is read")
    }
}

impl Seek for Closed {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        panic!("the source is sought")
    }
}

/// `set`, in `from`, converted to `to` in each of the ways there are.
fn each_way(
    transcoder: &Transcoder,
    set: &Dataset<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
) -> [Conversion; 3] {
    let file = file(from, set.clone());
    [
        transcoder.transcode(&file, to),
        transcoder.transcode_from(&file, to, &mut Closed),
        transcoder.transcode_dataset(set, from, to),
    ]
}

// Covers: REQ-CODEC-0011
#[test]
fn a_loss_that_is_not_allowed_is_refused_before_anything_is_read_or_decoded() {
    let untouched = |lossy| Untouched { lossy };
    let codecs = CodecRegistry::new()
        .with_encoder(BASELINE.uid(), untouched(true))
        .with_encoder(JPEG2000.uid(), untouched(true))
        .with_decoder(RLE.uid(), untouched(false))
        .with_decoder(BASELINE.uid(), untouched(false))
        .with_decoder(EXTENDED.uid(), untouched(false));
    let by_default = Transcoder::new(codecs);
    let taken_back = by_default.clone().with_lossy(true).with_lossy(false);

    let native = image(GRAY, 1, vec![7; 8]);
    let fragments = with_fragments(native.clone(), vec![vec![1; 8]]);
    for (set, from, to) in [
        (&native, EXPLICIT, BASELINE),
        (&native, EXPLICIT, JPEG2000),
        (&fragments, RLE, BASELINE),
        // Of a source that is lossy already, it is a second loss.
        (&fragments, EXTENDED, BASELINE),
        (&fragments, BASELINE, JPEG2000),
    ] {
        for transcoder in [&by_default, &taken_back] {
            assert_eq!(transcoder.adds_loss(from, to), Some(true));
            for result in each_way(transcoder, set, from, to) {
                assert!(is_loss_refused(&result, to), "{from:?} {to:?}: {result:?}");
            }
        }
    }

    // Values left unread stay so, where there is a source for them and where there is none.
    let transcoder = Transcoder::default();
    let bytes = transcoder.transcode(&file(EXPLICIT, native), EXPLICIT);
    let bytes = bytes.unwrap().bytes;
    let options = ReadOptions::new().with_defer_values_above(4);
    let unread = read_file_from(&mut io::Cursor::new(&bytes), options).unwrap();
    let result = transcoder.transcode_from(&unread, BASELINE, &mut Closed);
    assert!(is_loss_refused(&result, BASELINE), "{result:?}");
    let result = transcoder.transcode(&unread, BASELINE);
    assert!(is_loss_refused(&result, BASELINE), "{result:?}");

    let text = result.unwrap_err().to_string();
    let expected = format!(
        "the transfer syntax {} compresses with a loss, which is not allowed",
        uids::JPEG_BASELINE8_BIT
    );
    assert_eq!(text, expected);
}

/// Whatever else is wrong with a conversion, that it may not add a loss is the error. Allowed, it is the
/// other one.
// Covers: REQ-CODEC-0011
#[test]
fn a_loss_that_is_not_allowed_is_the_first_error_of_several() {
    let refusing = Transcoder::default();
    let allowing = Transcoder::default().with_lossy(true);
    let native = image(GRAY, 1, vec![7; 8]);
    let mut without = native.clone();
    without.remove(tags::PIXEL_DATA);
    let mut floating = without.clone();
    let float = DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, vec![0; 32]);
    floating.insert(float);
    let too_wide = image(GRAY12, 1, vec![0; 16]);
    let fragments = with_fragments(native.clone(), vec![vec![0xFF; 8]]);

    let cases: [(Dataset<'_>, TransferSyntax, Other); 6] = [
        (without, EXPLICIT, |error| {
            matches!(error, ImageTranscodeError::NoPixelData)
        }),
        (floating, EXPLICIT, |error| {
            matches!(error, ImageTranscodeError::FloatingPoint { .. })
        }),
        (too_wide, EXPLICIT, |error| {
            matches!(error, ImageTranscodeError::Encode { .. })
        }),
        (fragments.clone(), RLE, |error| {
            matches!(error, ImageTranscodeError::Image { .. })
        }),
        (fragments, EXPLICIT, |error| {
            let fragments = |error| matches!(error, &TranscodeError::EncapsulatedPixelData { .. });
            matches!(error, ImageTranscodeError::Write(error) if fragments(error))
        }),
        (native.clone(), RLE, |error| {
            matches!(error, ImageTranscodeError::NotEncapsulated { .. })
        }),
    ];
    for (set, from, is_other) in cases {
        for result in each_way(&refusing, &set, from, BASELINE) {
            assert!(is_loss_refused(&result, BASELINE), "{from:?}: {result:?}");
        }
        let error = allowing.transcode(&file(from, set), BASELINE).unwrap_err();
        assert!(is_other(&error), "{from:?}: {error}");
    }

    // A file that does not say what it is in. To an uncompressed target, that is the error.
    let unnamed = DicomFile::new(FileMeta::default(), native);
    let result = refusing.transcode(&unnamed, BASELINE);
    assert!(is_loss_refused(&result, BASELINE), "{result:?}");
    for (transcoder, to) in [(&allowing, BASELINE), (&refusing, EXPLICIT)] {
        let error = transcoder.transcode(&unnamed, to).unwrap_err();
        assert!(
            matches!(
                error,
                ImageTranscodeError::Write(TranscodeError::NoSourceTransferSyntax)
            ),
            "{error}"
        );
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn what_adds_no_loss_needs_no_consent_and_is_the_same_with_it() {
    let refusing = Transcoder::default().with_write_options(WriteOptions::pass_through());
    let allowing = refusing.clone().with_lossy(true);
    let native = file(EXPLICIT, image(GRAY, 2, (0..16).collect()));
    let lossy = allowing.transcode(&native, BASELINE).unwrap();
    assert!(lossy.sop_instance_uid.is_some());
    let lossy = read_file(&lossy.bytes).unwrap();

    for source in [&native, &lossy] {
        let from = source.meta.transfer_syntax().unwrap();
        for to in [
            // For the lossy one, the transfer syntax it is in.
            from,
            EXPLICIT,
            IMPLICIT,
            RLE,
            LOSSLESS,
            LOSSLESS_SV1,
            LS_LOSSLESS,
            J2K_LOSSLESS,
            UNCOMPRESSED,
        ] {
            let result = refusing.transcode(source, to).unwrap();
            assert_eq!(result.sop_instance_uid, None, "{from:?} {to:?}");
            let read = read_file(&result.bytes).unwrap();
            assert_eq!(samples(&read), samples(source), "{from:?} {to:?}");
            assert_eq!(result, allowing.transcode(source, to).unwrap());
        }
    }
}

/// Of each transfer syntax the library knows to each: refused as a loss exactly where
/// [`Transcoder::adds_loss`] says that there is one, and never where a loss is allowed.
// Covers: REQ-CODEC-0011
#[test]
fn what_is_refused_is_what_adds_loss_says() {
    let mut known: Vec<TransferSyntax> = transfer_syntaxes()
        .filter_map(|entry| TransferSyntax::from_uid(entry.value))
        .collect();
    assert!(known.len() > 20, "{known:?}");
    if cfg!(miri) {
        known = vec![EXPLICIT, EXTENDED, BASELINE, JPEG2000, RLE];
    }
    let own = |lossy, uid| CodecRegistry::new().with_encoder(uid, Untouched { lossy });
    let registries = [
        // Lossy for JPEG Baseline only.
        (CodecRegistry::new(), vec![BASELINE]),
        // It is the encoder that is registered that counts, not the transfer syntax.
        (own(false, BASELINE.uid()), vec![]),
        (own(true, JPEG2000.uid()), vec![BASELINE, JPEG2000]),
        (own(true, RLE.uid()), vec![BASELINE, RLE]),
    ];
    // Without an image, nothing is ever encoded.
    let mut set = image(GRAY, 1, vec![]);
    set.remove(tags::PIXEL_DATA);
    for (codecs, lossy) in registries {
        let refusing = Transcoder::new(codecs);
        let allowing = refusing.clone().with_lossy(true);
        for &from in &known {
            for &to in &known {
                let adds = refusing.adds_loss(from, to);
                assert_eq!(adds, allowing.adds_loss(from, to));
                assert_eq!(adds == Some(true), lossy.contains(&to) && from != to);
                for result in each_way(&refusing, &set, from, to) {
                    let is_refused = is_loss_refused(&result, to);
                    assert_eq!(is_refused, adds == Some(true), "{from:?} {to:?}");
                }
                let result = allowing.transcode_dataset(&set, from, to);
                assert!(!is_loss_refused(&result, to), "{from:?} {to:?}");
            }
        }
    }
}
