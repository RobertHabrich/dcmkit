//! A loss that a decoder reports (REQ-CODEC-0011; PS3.3 §C.7.6.1.1.5): JPEG-LS with a NEAR above 0,
//! and a decoder of one's own, are treated as the sources that always lose something.

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, DecodeRequest, Decoded, Decoder,
    ImageTranscodeError, TranscodeIssue, Transcoder,
};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::Dataset;
use dcmkit::parser::read_file;

use super::jpeg_ls_encoder::{Encoder, Scan};
use super::jpeg2000_encoder::{Encoder as Jpeg2000Encoder, planes};
use super::transcoded_images::{
    BASELINE, EXPLICIT, GRAY, LOSSLESS_SV1, Layout, RLE, compressed, file, image, text,
    with_fragments,
};

const LARGER: Layout = Layout {
    rows: 16,
    columns: 16,
    ..GRAY
};

const NEAR_LOSSLESS: TransferSyntax = compressed(uids::JPEGLS_NEAR_LOSSLESS);
const LOSSLESS: TransferSyntax = compressed(uids::JPEGLS_LOSSLESS);

/// A codestream of 16 by 16 samples whose scan has this NEAR.
fn codestream(near: i32) -> Vec<u8> {
    let plane = (0..256_u16).map(|at| (at * 7) % 251).collect();
    let mut encoder = Encoder::new(8, 16, 16, vec![plane]);
    encoder.scans = vec![Scan {
        near,
        ..Scan::of([0])
    }];
    encoder.encode()
}

/// An image of one frame for each of `nears`, as the attributes of the data set have it: they do not
/// say that it was compressed with a loss.
fn jpeg_ls(nears: &[i32]) -> Dataset<'static> {
    let frames = i32::try_from(nears.len()).unwrap();
    let set = image(LARGER, frames, Vec::new());
    with_fragments(set, nears.iter().map(|near| codestream(*near)).collect())
}

const TARGETS: [TransferSyntax; 3] = [EXPLICIT, RLE, LOSSLESS_SV1];

/// What the result of converting says of the loss.
fn stated(set: &Dataset<'_>) -> (Vec<String>, Vec<String>, usize) {
    let method = text(set, tags::LOSSY_IMAGE_COMPRESSION_METHOD);
    let ratios = text(set, tags::LOSSY_IMAGE_COMPRESSION_RATIO).len();
    (text(set, tags::LOSSY_IMAGE_COMPRESSION), method, ratios)
}

// Covers: REQ-CODEC-0011
#[test]
fn a_near_lossless_source_that_does_not_say_so_is_marked() {
    let transcoder = Transcoder::default();
    // Either transfer syntax: the codestream says what it is.
    for from in [NEAR_LOSSLESS, LOSSLESS] {
        for to in TARGETS {
            let result = transcoder
                .transcode(&file(from, jpeg_ls(&[2])), to)
                .unwrap();
            // The lossless syntax has the codestream's loss as a contradiction too.
            let issues = if from == LOSSLESS { 2 } else { 1 };
            assert_eq!(result.issues.len(), issues, "{from:?} {to:?}");
            assert!(
                result.issues.contains(&TranscodeIssue::LossNotStated),
                "{from:?} {to:?}"
            );
            assert_eq!(result.sop_instance_uid, None, "it is the same image");
            let set = read_file(&result.bytes).unwrap().dataset;
            let (marked, method, ratios) = stated(&set);
            assert_eq!(marked, ["01"]);
            assert_eq!(method, ["ISO_14495_1"]);
            assert_eq!(ratios, 1);
            assert_eq!(set.get(tags::IMAGE_TYPE), None);
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn a_lossless_codestream_is_left_as_it_is() {
    let transcoder = Transcoder::default();
    for from in [NEAR_LOSSLESS, LOSSLESS] {
        for to in TARGETS {
            let result = transcoder
                .transcode(&file(from, jpeg_ls(&[0, 0])), to)
                .unwrap();
            assert_eq!(result.issues, []);
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION), None);
            assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION_METHOD), None);
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn an_image_with_one_lossy_frame_is_lossy() {
    let transcoder = Transcoder::default();
    for nears in [[0, 3], [3, 0], [0, 1]] {
        for to in TARGETS {
            let result = transcoder
                .transcode(&file(NEAR_LOSSLESS, jpeg_ls(&nears)), to)
                .unwrap();
            assert_eq!(result.issues, [TranscodeIssue::LossNotStated]);
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(
                stated(&set),
                (vec!["01".into()], vec!["ISO_14495_1".into()], 1)
            );
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn an_image_that_says_it_was_lossy_is_not_changed() {
    let mut set = jpeg_ls(&[2]);
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01").unwrap();
    for to in TARGETS {
        let result = Transcoder::default()
            .transcode(&file(NEAR_LOSSLESS, set.clone()), to)
            .unwrap();
        assert_eq!(result.issues, []);
        let set = read_file(&result.bytes).unwrap().dataset;
        assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
        assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION_METHOD), None);
        assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION_RATIO), None);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn a_frame_that_is_not_decoded_is_not_looked_at() {
    // The same transfer syntax: the frames stay, nothing is decoded and nothing said.
    let result = Transcoder::default()
        .transcode(&file(NEAR_LOSSLESS, jpeg_ls(&[2])), NEAR_LOSSLESS)
        .unwrap();
    assert_eq!(result.issues, []);
    let set = read_file(&result.bytes).unwrap().dataset;
    assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION), None);
}

// Covers: REQ-CODEC-0011
#[test]
fn a_loss_reported_counts_as_one_before_a_lossy_target() {
    let result = Transcoder::default()
        .with_lossy(true)
        .transcode(&file(NEAR_LOSSLESS, jpeg_ls(&[2])), BASELINE)
        .unwrap();
    assert_eq!(result.issues, [TranscodeIssue::LossNotStated]);
    assert!(
        result.sop_instance_uid.is_some(),
        "the result is another image"
    );
    let set = read_file(&result.bytes).unwrap().dataset;
    // Both compressions, the first one stated by the library.
    let (_, methods, ratios) = stated(&set);
    assert_eq!(methods, ["ISO_14495_1", "ISO_10918_1"]);
    assert_eq!(ratios, 2);
    let item = set.item(tags::SOURCE_IMAGE_SEQUENCE, 0).unwrap();
    let purpose = item
        .item(tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE, 0)
        .unwrap();
    assert_eq!(
        text(purpose, tags::CODE_VALUE),
        ["121330"],
        "lossy compressed predecessor"
    );
}

/// Says that its frames were compressed with a loss of this method, if they start with a byte that
/// is not 0.
#[derive(Debug)]
struct Own(&'static str);

impl Decoder for Own {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(
        &self,
        codestream: &[u8],
        request: &DecodeRequest<'_>,
    ) -> Result<Decoded, CodecError> {
        let description = request.description().clone();
        let data = vec![0; usize::try_from(description.frame_len()?).unwrap()];
        let frame = Decoded::new(data, description);
        Ok(if codestream.first().is_some_and(|byte| *byte != 0) {
            frame.with_loss(self.0)
        } else {
            frame
        })
    }
}

fn own(method: &'static str, firsts: &[u8]) -> (Transcoder, Dataset<'static>) {
    let codecs = CodecRegistry::new().with_decoder(uids::JPEG2000, Own(method));
    let frames = i32::try_from(firsts.len()).unwrap();
    let set = with_fragments(
        image(LARGER, frames, Vec::new()),
        firsts.iter().map(|first| vec![*first, 0]).collect(),
    );
    (Transcoder::new(codecs), set)
}

// Covers: REQ-CODEC-0011
#[test]
fn a_decoder_of_your_own_can_report_a_loss() {
    let from = compressed(uids::JPEG2000);
    for firsts in [&[1_u8][..], &[0, 1], &[1, 1]] {
        for to in TARGETS {
            let (transcoder, set) = own("OWN_1", firsts);
            let result = transcoder.transcode(&file(from, set), to).unwrap();
            assert_eq!(result.issues, [TranscodeIssue::LossNotStated]);
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(stated(&set), (vec!["01".into()], vec!["OWN_1".into()], 1));
        }
    }
    // None of the frames says so.
    let (transcoder, set) = own("OWN_1", &[0, 0]);
    let result = transcoder.transcode(&file(from, set), EXPLICIT).unwrap();
    assert_eq!(result.issues, []);
    let set = read_file(&result.bytes).unwrap().dataset;
    assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION), None);
}

// Covers: REQ-CODEC-0011
#[test]
fn a_method_that_cannot_be_written_is_an_error() {
    let from = compressed(uids::JPEG2000);
    for method in ["own", "", "LONGER_THAN_16_CH"] {
        let (transcoder, set) = own(method, &[1]);
        let result = transcoder.transcode(&file(from, set), EXPLICIT);
        assert!(
            matches!(result, Err(ImageTranscodeError::LossyMethod { .. })),
            "{method:?}"
        );
    }
    // One that need not be written is not looked at.
    let (transcoder, mut set) = own("own", &[1]);
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01").unwrap();
    assert!(transcoder.transcode(&file(from, set), EXPLICIT).is_ok());
}

const JPEG2000: TransferSyntax = compressed(uids::JPEG2000);
const JPEG2000_LOSSLESS: TransferSyntax = compressed(uids::JPEG2000_LOSSLESS);

/// An image of one frame of 16 by 16 samples in JPEG 2000, as the attributes of the data set have it: they
/// do not say that it was compressed with a loss.
fn jpeg2000(reversible: bool) -> Dataset<'static> {
    let encoder = Jpeg2000Encoder {
        reversible,
        ..Jpeg2000Encoder::new(16, 16, 8, planes(1, 16, 16, 8))
    };
    with_fragments(image(LARGER, 1, Vec::new()), vec![encoder.encode()])
}

// Covers: REQ-CODEC-0011
#[test]
fn an_irreversible_jpeg_2000_source_that_does_not_say_so_is_marked() {
    if cfg!(miri) {
        return;
    }
    let transcoder = Transcoder::default();
    for from in [JPEG2000, JPEG2000_LOSSLESS] {
        for to in TARGETS {
            let result = transcoder
                .transcode(&file(from, jpeg2000(false)), to)
                .unwrap();
            // The lossless syntax has the codestream's loss as a contradiction too.
            let issues = if from == JPEG2000_LOSSLESS { 2 } else { 1 };
            assert_eq!(result.issues.len(), issues, "{from:?} {to:?}");
            assert!(
                result.issues.contains(&TranscodeIssue::LossNotStated),
                "{from:?} {to:?}"
            );
            assert_eq!(result.sop_instance_uid, None, "it is the same image");
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(
                stated(&set),
                (vec!["01".into()], vec!["ISO_15444_1".into()], 1)
            );
        }
    }
    // One that says so is not changed.
    let mut set = jpeg2000(false);
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01").unwrap();
    let result = transcoder
        .transcode(&file(JPEG2000, set), EXPLICIT)
        .unwrap();
    assert_eq!(result.issues, []);
    let set = read_file(&result.bytes).unwrap().dataset;
    assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION_METHOD), None);
}

// Covers: REQ-CODEC-0011
#[test]
fn a_reversible_jpeg_2000_source_is_left_as_it_is() {
    if cfg!(miri) {
        return;
    }
    let transcoder = Transcoder::default();
    for from in [JPEG2000, JPEG2000_LOSSLESS] {
        for to in TARGETS {
            let result = transcoder
                .transcode(&file(from, jpeg2000(true)), to)
                .unwrap();
            assert_eq!(result.issues, []);
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION), None);
            assert_eq!(set.get(tags::LOSSY_IMAGE_COMPRESSION_METHOD), None);
        }
    }
}
