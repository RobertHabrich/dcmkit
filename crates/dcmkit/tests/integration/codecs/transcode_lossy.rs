//! What a data set says of a lossy compression of its image (REQ-CODEC-0011; PS3.3 §C.7.6.1.1.5).

use dcmkit::codecs::{
    CodecError, CodecRegistry, Compression, Encoded, Encoder, ImageTranscodeError, LossyUid,
    PixelDescription, TranscodeIssue, Transcoded, Transcoder,
};
use dcmkit::core::{UidGenerator, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset};
use dcmkit::parser::{WriteOptions, read_file, transcode};

use super::transcoded_images::{
    BASELINE, EXPLICIT, EXTENDED, GRAY, INSTANCE, LOSSLESS_SV1, Layout, RLE, compressed, file,
    image, samples, text,
};

const LARGER: Layout = Layout {
    rows: 16,
    columns: 16,
    ..GRAY
};

fn original() -> Dataset<'static> {
    image(LARGER, 2, (0..=127_u8).flat_map(|n| [n; 4]).collect())
}

/// One that may compress with a loss.
fn allowing() -> Transcoder {
    Transcoder::default().with_lossy(true)
}

fn to_baseline(dataset: Dataset<'static>) -> Transcoded {
    let result = allowing().transcode(&file(EXPLICIT, dataset), BASELINE);
    result.unwrap()
}

/// The Purpose of Reference of item `index` of the Source Image Sequence, and the instance it names.
fn source(dataset: &Dataset<'_>, index: usize) -> (String, String, String) {
    let item = dataset.item(tags::SOURCE_IMAGE_SEQUENCE, index).unwrap();
    let purpose = item.item(tags::PURPOSE_OF_REFERENCE_CODE_SEQUENCE, 0);
    let purpose = purpose.unwrap();
    let one = |set: &Dataset<'_>, tag| text(set, tag).remove(0);
    assert_eq!(one(purpose, tags::CODING_SCHEME_DESIGNATOR), "DCM");
    assert_eq!(
        one(item, tags::REFERENCED_SOP_CLASS_UID),
        uids::SECONDARY_CAPTURE_IMAGE_STORAGE
    );
    (
        one(purpose, tags::CODE_VALUE),
        one(purpose, tags::CODE_MEANING),
        one(item, tags::REFERENCED_SOP_INSTANCE_UID),
    )
}

// Covers: REQ-CODEC-0011
#[test]
fn a_lossy_result_is_another_image_and_says_what_was_done() {
    let result = to_baseline(original());
    assert_eq!(result.issues, []);
    let file = read_file(&result.bytes).unwrap();
    let set = &file.dataset;
    let uid = result.sop_instance_uid.expect("a new one");
    assert_ne!(uid.as_str(), INSTANCE);
    assert_eq!(text(set, tags::SOP_INSTANCE_UID), [uid.as_str()]);
    let meta = file.meta.elements();
    assert_eq!(
        text(meta, tags::MEDIA_STORAGE_SOP_INSTANCE_UID),
        [uid.as_str()]
    );

    assert_eq!(text(set, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    assert_eq!(
        text(set, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
        ["ISO_10918_1"]
    );
    let ratio = text(set, tags::LOSSY_IMAGE_COMPRESSION_RATIO).remove(0);
    let pixels = set.get(tags::PIXEL_DATA).unwrap();
    let encoded = pixels.value_len();
    // Each of the two fragments can have a byte of padding.
    let measured: f64 = ratio.parse().unwrap();
    assert!(
        (512.0 / measured - f64::from(u32::try_from(encoded).unwrap())).abs() <= 2.0,
        "{ratio}"
    );
    assert_eq!(text(set, tags::IMAGE_TYPE), ["DERIVED", "SECONDARY"]);

    assert_eq!(
        text(set, tags::DERIVATION_DESCRIPTION),
        [format!("Lossy compression ISO_10918_1, ratio {ratio}")]
    );
    let code = set.item(tags::DERIVATION_CODE_SEQUENCE, 0).unwrap();
    assert_eq!(text(code, tags::CODE_VALUE), ["113040"]);
    assert_eq!(text(code, tags::CODE_MEANING), ["Lossy Compression"]);
    assert_eq!(
        source(set, 0),
        (
            "121320".to_owned(),
            "Uncompressed predecessor".to_owned(),
            INSTANCE.to_owned()
        )
    );
}

// Covers: REQ-CODEC-0011
#[test]
fn a_second_loss_is_added_to_the_first() {
    let mut set = original();
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01").unwrap();
    // Two compressions, of which the methods are not stated.
    let ratios = DataElement::bytes(
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
        Vr::Ds,
        &b"5.50\\3 "[..],
    );
    set.insert(ratios);
    set.set_strs(tags::IMAGE_TYPE, &["ORIGINAL", "PRIMARY", "AXIAL"])
        .unwrap();
    set.set_str(tags::DERIVATION_DESCRIPTION, "Cropped")
        .unwrap();
    let mut code = Dataset::new();
    code.set_str(tags::CODE_VALUE, "1").unwrap();
    for tag in [tags::DERIVATION_CODE_SEQUENCE, tags::SOURCE_IMAGE_SEQUENCE] {
        set.insert(DataElement::sequence(tag, vec![code.clone()]));
    }

    let result = to_baseline(set);
    let file = read_file(&result.bytes).unwrap();
    let set = &file.dataset;
    let ratios = text(set, tags::LOSSY_IMAGE_COMPRESSION_RATIO);
    assert_eq!(ratios[..2], ["5.50", "3"], "as they were written");
    assert_eq!(ratios.len(), 3);
    assert_eq!(
        text(set, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
        ["", "", "ISO_10918_1"]
    );
    assert_eq!(text(set, tags::IMAGE_TYPE), ["DERIVED", "PRIMARY", "AXIAL"]);
    assert_eq!(
        text(set, tags::DERIVATION_DESCRIPTION),
        [format!(
            "Cropped; Lossy compression ISO_10918_1, ratio {}",
            ratios[2]
        )]
    );
    let items = |tag| set.get(tag).unwrap().items().unwrap();
    assert_eq!(items(tags::DERIVATION_CODE_SEQUENCE).len(), 2);
    assert_eq!(items(tags::SOURCE_IMAGE_SEQUENCE)[0], code);
    let (purpose, meaning, _) = source(set, 1);
    assert_eq!(purpose, "121330");
    assert_eq!(meaning, "Lossy compressed predecessor");
}

// Covers: REQ-CODEC-0011
#[test]
fn the_uid_is_as_asked_for() {
    let native = file(EXPLICIT, original());
    let own = UidGenerator::new("1.2.826.0.1.3680043.9.9999").unwrap();
    let under = allowing().with_lossy_uid(LossyUid::NewUnder(own));
    let uid = under.transcode(&native, BASELINE).unwrap().sop_instance_uid;
    assert!(
        uid.unwrap()
            .as_str()
            .starts_with("1.2.826.0.1.3680043.9.9999.")
    );

    let keep = allowing().with_lossy_uid(LossyUid::Keep);
    let kept = keep.transcode(&native, BASELINE).unwrap();
    assert_eq!(kept.sop_instance_uid, None);
    let kept = read_file(&kept.bytes).unwrap().dataset;
    assert_eq!(text(&kept, tags::SOP_INSTANCE_UID), [INSTANCE]);
    assert_eq!(text(&kept, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    assert_eq!(text(&kept, tags::IMAGE_TYPE)[0], "DERIVED");
}

// Covers: REQ-CODEC-0011
#[test]
fn a_data_set_without_uids_gets_none() {
    let transcoder = allowing();
    let mut bare = original();
    bare.remove(tags::SOP_CLASS_UID);
    let result = transcoder.transcode_dataset(&bare, EXPLICIT, BASELINE);
    assert!(result.unwrap().sop_instance_uid.is_some());
    bare.remove(tags::SOP_INSTANCE_UID);
    let result = transcoder
        .transcode_dataset(&bare, EXPLICIT, BASELINE)
        .unwrap();
    assert_eq!(result.sop_instance_uid, None);

    // A file has them in its File Meta Information at least, or cannot be written.
    let refused = transcoder.transcode(&file(EXPLICIT, bare.clone()), BASELINE);
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("SOP Class UID"), "{refused}");
    let mut partial = file(EXPLICIT, bare);
    let mut meta = partial.meta.elements().clone();
    let class = uids::SECONDARY_CAPTURE_IMAGE_STORAGE;
    meta.set_str(tags::MEDIA_STORAGE_SOP_CLASS_UID, class)
        .unwrap();
    meta.set_str(tags::MEDIA_STORAGE_SOP_INSTANCE_UID, INSTANCE)
        .unwrap();
    partial.meta = dcmkit::object::FileMeta::new(meta);
    let result = transcoder.transcode(&partial, BASELINE).unwrap();
    let written = read_file(&result.bytes).unwrap();
    assert_eq!(source(&written.dataset, 0).2, INSTANCE);
    let uid = result.sop_instance_uid.unwrap();
    assert_eq!(
        text(
            written.meta.elements(),
            tags::MEDIA_STORAGE_SOP_INSTANCE_UID
        ),
        [uid.as_str()]
    );
}

// Covers: REQ-CODEC-0011
#[test]
fn a_description_that_has_no_room_stays() {
    let added = "; Lossy compression ISO_10918_1, ratio ".len();
    for (characters, fits) in [
        (1024 - added - 5, true),
        (1024 - added, false),
        (1024, false),
    ] {
        let mut set = original();
        // Two bytes each, so that characters and bytes are told apart.
        set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 192")
            .unwrap();
        let before = "é".repeat(characters);
        set.set_str(tags::DERIVATION_DESCRIPTION, &before).unwrap();
        let result = to_baseline(set);
        let file = read_file(&result.bytes).unwrap();
        let after = text(&file.dataset, tags::DERIVATION_DESCRIPTION).remove(0);
        assert!(after.starts_with(&before) && after.chars().count() <= 1024);
        let expected = TranscodeIssue::DerivationNotAdded {
            tag: tags::DERIVATION_DESCRIPTION,
        };
        assert_eq!(after != before, fits, "{characters}");
        assert_eq!(result.issues.contains(&expected), !fits);
    }

    // A text that cannot be read, and a sequence that is no items, stay as well.
    let mut set = original();
    set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 192")
        .unwrap();
    let tag = tags::DERIVATION_DESCRIPTION;
    set.insert(DataElement::bytes(tag, Vr::St, &b"\xFF\xFF"[..]));
    let sequence = tags::SOURCE_IMAGE_SEQUENCE;
    set.insert(DataElement::bytes(sequence, Vr::Un, &b"junk"[..]));
    let result = to_baseline(set);
    assert_eq!(
        result.issues,
        [
            TranscodeIssue::DerivationNotAdded { tag },
            TranscodeIssue::DerivationNotAdded { tag: sequence },
        ]
    );
    let file = read_file(&result.bytes).unwrap();
    let kept = file.dataset.get(tag).unwrap().value_bytes();
    assert_eq!(kept, Some(&b"\xFF\xFF"[..]));
}

/// The compressed image alone, as one that does not say how it was made.
fn unmarked() -> Dataset<'static> {
    let result = to_baseline(original());
    let mut set = read_file(&result.bytes).unwrap().dataset.into_owned();
    for tag in [
        tags::LOSSY_IMAGE_COMPRESSION,
        tags::LOSSY_IMAGE_COMPRESSION_RATIO,
        tags::LOSSY_IMAGE_COMPRESSION_METHOD,
        tags::IMAGE_TYPE,
    ] {
        set.remove(tag);
    }
    set
}

// Covers: REQ-CODEC-0011
#[test]
fn a_loss_that_is_not_stated_is_when_the_transfer_syntax_changes() {
    let transcoder = Transcoder::default();
    for from in [BASELINE, EXTENDED] {
        for to in [EXPLICIT, RLE, LOSSLESS_SV1] {
            let result = transcoder.transcode(&file(from, unmarked()), to).unwrap();
            assert_eq!(result.issues, [TranscodeIssue::LossNotStated]);
            assert_eq!(result.sop_instance_uid, None, "it is the same image");
            let set = read_file(&result.bytes).unwrap().dataset;
            assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
            assert_eq!(
                text(&set, tags::LOSSY_IMAGE_COMPRESSION_METHOD),
                ["ISO_10918_1"]
            );
            assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION_RATIO).len(), 1);
            assert_eq!(set.get(tags::IMAGE_TYPE), None);
        }
    }

    // What it has of the two stays.
    let mut set = unmarked();
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "00").unwrap();
    let ratio = tags::LOSSY_IMAGE_COMPRESSION_RATIO;
    set.set_str(ratio, "7").unwrap();
    let result = transcoder
        .transcode(&file(BASELINE, set), EXPLICIT)
        .unwrap();
    let set = read_file(&result.bytes).unwrap().dataset;
    assert_eq!(text(&set, ratio), ["7"]);
    assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    let method = tags::LOSSY_IMAGE_COMPRESSION_METHOD;
    assert_eq!(text(&set, method), ["ISO_10918_1"]);

    // One that says so is left alone, whatever is missing beside it; so is one that is not converted.
    let mut marked = unmarked();
    marked.set_str(tags::LOSSY_IMAGE_COMPRESSION, "01").unwrap();
    let result = transcoder
        .transcode(&file(BASELINE, marked), EXPLICIT)
        .unwrap();
    assert_eq!(result.issues, []);
    let set = read_file(&result.bytes).unwrap().dataset;
    assert_eq!(set.get(method), None);
    assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION), ["01"]);
    let same = transcoder
        .transcode(&file(BASELINE, unmarked()), BASELINE)
        .unwrap();
    let same = read_file(&same.bytes).unwrap().dataset;
    assert_eq!(same.get(tags::LOSSY_IMAGE_COMPRESSION), None);
}

/// It keeps the first byte of a frame, and calls that by the name it has.
#[derive(Debug)]
struct FirstByte(&'static str);

impl Encoder for FirstByte {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        let method = self.0.into();
        let lossy = Compression::Lossy { method };
        Ok(Encoded::new(
            frame[..1].to_vec(),
            description.clone(),
            lossy,
        ))
    }

    fn is_lossy(&self) -> bool {
        true
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn the_method_of_a_codec_of_your_own_has_to_be_a_code() {
    let target = compressed(uids::JPEG2000);
    for (method, valid) in [
        ("OWN_1", true),
        ("own", false),
        ("", false),
        ("A\\B", false),
        ("LONGER_THAN_16_CH", false),
    ] {
        let codecs = CodecRegistry::new().with_encoder(target.uid(), FirstByte(method));
        let transcoder = Transcoder::new(codecs).with_lossy(true);
        let result = transcoder.transcode(&file(EXPLICIT, original()), target);
        match result {
            Ok(result) => {
                assert!(valid, "{method}");
                let set = read_file(&result.bytes).unwrap().dataset;
                assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION_METHOD), [method]);
                assert_eq!(text(&set, tags::LOSSY_IMAGE_COMPRESSION_RATIO), ["256"]);
            }
            Err(error) => {
                assert!(!valid, "{method}: {error}");
                assert!(matches!(error, ImageTranscodeError::LossyMethod { .. }));
            }
        }
    }
}

/// What [`FirstByte`] says before it encodes anything.
#[derive(Debug)]
struct Declares(bool);

impl Encoder for Declares {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        Ok(Encoded::new(
            frame.to_vec(),
            description.clone(),
            Compression::Lossless,
        ))
    }

    fn is_lossy(&self) -> bool {
        self.0
    }
}

// Covers: REQ-CODEC-0004
#[test]
fn the_registry_says_before_encoding_whether_a_target_is_lossy() {
    let codecs = CodecRegistry::new();
    // JPEG Baseline quantizes (PS3.3 §C.7.6.1.1.5); the others keep every sample.
    for (uid, lossy) in [
        (uids::JPEG_BASELINE8_BIT, true),
        (uids::RLE_LOSSLESS, false),
        (uids::JPEG_LOSSLESS, false),
        (uids::JPEG_LOSSLESS_SV1, false),
        (uids::JPEGLS_LOSSLESS, false),
        (uids::JPEG2000_LOSSLESS, false),
        (
            uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN,
            false,
        ),
    ] {
        assert_eq!(codecs.is_lossy(uid), Some(lossy), "{uid}");
    }
    // A decoder alone is no target, and a padded UID is the same one.
    assert_eq!(codecs.is_lossy(uids::JPEG_EXTENDED12_BIT), None);
    assert_eq!(codecs.is_lossy(uids::JPEGLS_NEAR_LOSSLESS), None);
    assert_eq!(codecs.is_lossy(uids::JPEG2000), None);
    assert_eq!(
        codecs.is_lossy(&format!("{}\0", uids::RLE_LOSSLESS)),
        Some(false)
    );

    let own = "1.2.826.0.1.3680043.9.9999.6";
    let codecs = codecs.with_encoder(own, Declares(true));
    assert_eq!(codecs.is_lossy(own), Some(true));
    let codecs = codecs.with_encoder(own, Declares(false));
    assert_eq!(codecs.is_lossy(own), Some(false));
    assert_eq!(codecs.is_lossy(&format!("{own}\0")), Some(false));
}

/// It returns the frame as it is, called what `returns` says, after it said `says` of itself.
#[derive(Debug)]
struct Claims {
    says: bool,
    returns: Compression,
}

impl Encoder for Claims {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        let returns = self.returns.clone();
        Ok(Encoded::new(frame.to_vec(), description.clone(), returns))
    }

    fn is_lossy(&self) -> bool {
        self.says
    }
}

// Covers: REQ-CODEC-0004, REQ-CODEC-0011
#[test]
fn a_loss_an_encoder_did_not_declare_is_refused() {
    let target = compressed(uids::JPEG2000);
    let lossy = || Compression::Lossy {
        method: "OWN_1".into(),
    };
    let transcoded = |says, returns| {
        let encoder = Claims { says, returns };
        let codecs = CodecRegistry::new().with_encoder(target.uid(), encoder);
        let transcoder = Transcoder::new(codecs).with_lossy(true);
        transcoder.transcode(&file(EXPLICIT, original()), target)
    };
    let refused = transcoded(false, lossy()).unwrap_err();
    assert!(
        matches!(
            &refused,
            ImageTranscodeError::Encode {
                frame: 0,
                source: CodecError::UndeclaredLoss { method },
            } if method == "OWN_1"
        ),
        "{refused}"
    );
    // Said beforehand, a loss is fine; and so is one that did not come.
    let result = transcoded(true, lossy()).unwrap();
    assert!(result.sop_instance_uid.is_some());
    let result = transcoded(true, Compression::Lossless).unwrap();
    assert_eq!(result.sop_instance_uid, None);
    assert!(transcoded(false, Compression::Lossless).is_ok());
}

// Covers: REQ-CODEC-0011
#[test]
fn which_conversions_add_a_loss() {
    let transcoder = Transcoder::default();
    let rle = compressed(uids::RLE_LOSSLESS);
    let extended = compressed(uids::JPEG_EXTENDED12_BIT);
    let without = compressed(uids::JPEG2000);
    for (from, to, adds) in [
        (EXPLICIT, BASELINE, Some(true)),
        (rle, BASELINE, Some(true)),
        // A second loss.
        (extended, BASELINE, Some(true)),
        (EXPLICIT, rle, Some(false)),
        (BASELINE, rle, Some(false)),
        (BASELINE, EXPLICIT, Some(false)),
        (
            EXPLICIT,
            TransferSyntax::ImplicitVrLittleEndian,
            Some(false),
        ),
        // The frames stay, with an encoder or without.
        (BASELINE, BASELINE, Some(false)),
        (without, without, Some(false)),
        (EXPLICIT, without, None),
        (EXPLICIT, extended, None),
    ] {
        assert_eq!(transcoder.adds_loss(from, to), adds, "{from:?} to {to:?}");
    }
    // A source of which nothing is known is another than any target.
    assert_eq!(transcoder.adds_loss(None, BASELINE), Some(true));
    assert_eq!(transcoder.adds_loss(None, EXPLICIT), Some(false));

    // It asks the encoder that is registered.
    let own = Claims {
        says: false,
        returns: Compression::Lossless,
    };
    let codecs = CodecRegistry::new().with_encoder(BASELINE.uid(), own);
    let transcoder = Transcoder::new(codecs);
    assert_eq!(transcoder.adds_loss(EXPLICIT, BASELINE), Some(false));
}

// Covers: REQ-CODEC-0011
#[test]
fn a_mark_of_a_loss_stays_through_lossless_trips() {
    let lossy = to_baseline(original());
    let lossy = read_file(&lossy.bytes).unwrap();
    let transcoder = Transcoder::default();
    let native = transcoder.transcode(&lossy, EXPLICIT).unwrap();
    let native = read_file(&native.bytes).unwrap();
    let rle = transcoder.transcode(&native, RLE).unwrap();
    let rle = read_file(&rle.bytes).unwrap();
    for file in [&native, &rle] {
        for element in &lossy.dataset {
            if element.tag != tags::PIXEL_DATA {
                assert_eq!(file.dataset.get(element.tag), Some(element));
            }
        }
    }
    assert_eq!(samples(&native), samples(&lossy));
    assert_eq!(samples(&rle), samples(&lossy));
    // The parser alone goes on refusing compressed input.
    assert!(transcode(&lossy, EXPLICIT, WriteOptions::new()).is_err());
}
