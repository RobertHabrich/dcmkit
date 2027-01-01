//! Transcoding between any two transfer syntaxes: what stays, what is corrected and what is refused
//! (REQ-CODEC-0011).

use std::io::Cursor;

use dcmkit::codecs::{
    CodecError, CodecRegistry, CodestreamHeader, Compression, Contradiction, DecodeLimits,
    DecodeRequest, Decoded, Decoder, Encoded, Encoder, ImageFrameError, ImageTranscodeError,
    PixelDescription, SampleType, TranscodeIssue, Transcoder,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta, Value};
use dcmkit::parser::{
    ReadOptions, TranscodeError, WriteError, WriteOptions, read_file, read_file_from, transcode,
    write_file,
};

use super::transcoded_images::{
    BASELINE, EXPLICIT, GRAY, GRAY12, IMPLICIT, LOSSLESS, LOSSLESS_SV1, LS_LOSSLESS, Layout, RLE,
    UNCOMPRESSED, compressed, describe, file, image, number, samples, text, with_fragments,
};

/// `dataset`, read from `from`, converted and read again, with what was reported.
fn converted(
    dataset: Dataset<'_>,
    from: TransferSyntax,
    to: TransferSyntax,
) -> (DicomFile<'static>, Vec<TranscodeIssue>) {
    let transcoder = Transcoder::default().with_lossy(true);
    let result = transcoder.transcode(&file(from, dataset), to);
    let result = result.unwrap();
    (
        read_file(&result.bytes).unwrap().into_owned(),
        result.issues,
    )
}

fn refused(dataset: Dataset<'_>, from: TransferSyntax, to: TransferSyntax) -> ImageTranscodeError {
    let transcoder = Transcoder::default().with_lossy(true);
    let result = transcoder.transcode(&file(from, dataset), to);
    result.expect_err("it is refused")
}

fn encapsulated<'d>(dataset: &'d Dataset<'_>) -> &'d EncapsulatedPixelData<'d> {
    let pixels = dataset.get(tags::PIXEL_DATA).unwrap();
    pixels.encapsulated().expect("fragments")
}

fn us(tag: Tag, value: u16) -> DataElement<'static> {
    DataElement::bytes(tag, Vr::Us, value.to_le_bytes().to_vec())
}

// ---- What stays ----

// Covers: REQ-CODEC-0011
#[test]
fn the_same_transfer_syntax_needs_no_codec_and_changes_nothing() {
    let jpeg2000 = compressed(uids::JPEG2000);
    let mut set = with_fragments(
        image(GRAY, 2, vec![]),
        vec![vec![1; 6], vec![2, 2], vec![3; 4]],
    );
    // Tables that are wrong, and a planar configuration that should not be there.
    let table = EncapsulatedPixelData::new(vec![0, 99], vec![vec![1; 6], vec![2, 2], vec![3; 4]]);
    set.insert(DataElement::encapsulated_pixel_data(table));
    set.insert(us(tags::PLANAR_CONFIGURATION, 0));
    set.set_str(tags::LOSSY_IMAGE_COMPRESSION, "00").unwrap();
    let mut icon = describe(GRAY);
    let fragments = EncapsulatedPixelData::new(vec![], vec![vec![7; 2]]);
    icon.insert(DataElement::encapsulated_pixel_data(fragments));
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));

    let (result, issues) = converted(set.clone(), jpeg2000, jpeg2000);
    assert_eq!(result.dataset, set);
    assert_eq!(issues, []);
    let options = WriteOptions::pass_through();
    let transcoder = Transcoder::default().with_write_options(options);
    let bytes = transcoder.transcode(&file(jpeg2000, set.clone()), jpeg2000);
    let bytes = bytes.unwrap().bytes;
    let again = transcoder.transcode(&read_file(&bytes).unwrap(), jpeg2000);
    assert_eq!(again.unwrap().bytes, bytes);
    let bare = transcoder
        .transcode_dataset(&set, jpeg2000, jpeg2000)
        .unwrap();
    assert!(bytes.ends_with(&bare.bytes));
}

// Covers: REQ-CODEC-0011
#[test]
fn two_uncompressed_transfer_syntaxes_are_the_parsers_business() {
    let set = image(GRAY12, 1, (0..16).collect());
    let native = file(EXPLICIT, set);
    let options = WriteOptions::pass_through();
    let transcoder = Transcoder::default().with_write_options(options);
    for to in [
        EXPLICIT,
        IMPLICIT,
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        let expected = transcode(&native, to, options).unwrap();
        let result = transcoder.transcode(&native, to).unwrap();
        assert_eq!(result.bytes, expected.bytes);
        assert_eq!(result.warnings, expected.warnings);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn a_group_length_that_is_there_is_recomputed() {
    let mut set = image(GRAY, 2, (0..16).collect());
    for group in [0x0008, 0x0028, 0x7FE0] {
        let length = DataElement::bytes(Tag::new(group, 0), Vr::Ul, vec![9, 9, 9, 9]);
        set.insert(length);
    }
    let transcoder = Transcoder::default().with_lossy(true);
    let encoded = transcoder.transcode_dataset(&set, EXPLICIT, BASELINE);
    let encoded = encoded.unwrap().bytes;
    let start = encoded.windows(4).position(|tag| tag == [0x28, 0, 0, 0]);
    let start = start.unwrap();
    let length = u32::from_le_bytes(encoded[start + 8..start + 12].try_into().unwrap());
    let end = start + 12 + usize::try_from(length).unwrap();
    assert_eq!(encoded[end..end + 4], [0xE0, 0x7F, 0, 0], "the next group");
    let length = u32::from_le_bytes(encoded[end + 8..end + 12].try_into().unwrap());
    assert_eq!(encoded.len(), end + 12 + usize::try_from(length).unwrap());
}

// Covers: REQ-CODEC-0011
#[test]
fn a_file_left_unread_gives_what_one_in_memory_gives() {
    let mut set = image(GRAY12, 3, (0..48).collect());
    set.set_str(tags::SPECIFIC_CHARACTER_SET, "ISO_IR 192")
        .unwrap();
    let mut item = Dataset::new();
    let derived = DataElement::bytes(tags::DERIVATION_DESCRIPTION, Vr::St, "Größe".as_bytes());
    item.insert(derived);
    set.insert(DataElement::sequence(
        tags::SOURCE_IMAGE_SEQUENCE,
        vec![item],
    ));
    let mut icon = describe(GRAY);
    icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, vec![5; 8]));
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    let transcoder = Transcoder::default().with_write_options(WriteOptions::pass_through());

    let syntaxes = [
        EXPLICIT,
        TransferSyntax::ExplicitVrBigEndian,
        RLE,
        LOSSLESS_SV1,
        LS_LOSSLESS,
    ];
    for from in syntaxes {
        let bytes = transcoder.transcode(&file(EXPLICIT, set.clone()), from);
        let bytes = bytes.unwrap().bytes;
        let read = read_file(&bytes).unwrap();
        for threshold in [4, 20] {
            let options = ReadOptions::new().with_defer_values_above(threshold);
            let mut source = Cursor::new(&bytes);
            let unread = read_file_from(&mut source, options).unwrap();
            for to in syntaxes {
                let expected = transcoder.transcode(&read, to).unwrap();
                let result = transcoder.transcode_from(&unread, to, &mut source);
                assert_eq!(result.unwrap(), expected, "{from:?} to {to:?}");

                let error = transcoder.transcode(&unread, to).unwrap_err();
                let ImageTranscodeError::Write(TranscodeError::Write(error)) = error else {
                    panic!("{error}");
                };
                assert!(matches!(error, WriteError::DeferredValue { .. }));
            }
        }
    }
}

// ---- What is corrected ----

// Covers: REQ-CODEC-0011
#[test]
fn frames_of_bits_are_packed_without_a_gap() {
    let layout = Layout {
        rows: 1,
        columns: 5,
        allocated: 1,
        stored: 1,
        high: 0,
        ..GRAY
    };
    // 3 frames of 5 bits.
    let pixels = vec![0b1011_0101, 0b0110_1101];
    let native = image(layout, 3, pixels.clone());
    let (rle, _) = converted(native.clone(), EXPLICIT, RLE);
    assert_eq!(encapsulated(&rle.dataset).fragments.len(), 3);
    let (back, _) = converted(rle.dataset, RLE, EXPLICIT);
    assert_eq!(back.dataset, native);
    let bits = [0b10101, 0b01101, 0b11011]
        .map(|frame: i64| -> Vec<i64> { (0..5).map(|bit| frame >> bit & 1).collect() });
    assert_eq!(samples(&back), bits);
}

// Covers: REQ-CODEC-0011
#[test]
fn the_vr_of_native_pixel_data_is_that_of_its_cells() {
    let vr = |file: &DicomFile<'_>| file.dataset.get(tags::PIXEL_DATA).unwrap().vr;
    for (layout, expected) in [(GRAY, Vr::Ob), (GRAY12, Vr::Ow)] {
        let native = image(
            layout,
            1,
            vec![1; 16][..usize::from(layout.allocated)].to_vec(),
        );
        let (rle, _) = converted(native, EXPLICIT, RLE);
        assert_eq!(vr(&rle), Vr::Ob);
        let big_endian = TransferSyntax::ExplicitVrBigEndian;
        for to in [EXPLICIT, big_endian] {
            assert_eq!(vr(&converted(rle.dataset.clone(), RLE, to).0), expected);
        }
        assert_eq!(vr(&converted(rle.dataset, RLE, IMPLICIT).0), Vr::Ow);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn the_offset_tables_are_those_of_the_result() {
    let native = image(GRAY, 2, (0..16).collect());
    let (rle, _) = converted(native, EXPLICIT, RLE);
    let mut set = rle.dataset;
    let fragments = encapsulated(&set).clone().into_owned().fragments;
    let second = 8 + u32::try_from(fragments[0].len()).unwrap();
    assert_eq!(encapsulated(&set).offset_table, [0, second]);
    assert_eq!(set.get(tags::EXTENDED_OFFSET_TABLE), None);
    let total = tags::ENCAPSULATED_PIXEL_DATA_VALUE_TOTAL_LENGTH;
    assert_eq!(set.get(total), None, "it was not there");

    // The other table, and a total length.
    let pixels = EncapsulatedPixelData::new(vec![], fragments.clone());
    set.insert(DataElement::encapsulated_pixel_data(pixels));
    set.set_u64s(tags::EXTENDED_OFFSET_TABLE, &[0, second.into()])
        .unwrap();
    let lengths: Vec<u64> = fragments.iter().map(|f| f.len() as u64).collect();
    set.set_u64s(tags::EXTENDED_OFFSET_TABLE_LENGTHS, &lengths)
        .unwrap();
    set.set_u64s(total, &[lengths.iter().sum()]).unwrap();

    let (other, _) = converted(set.clone(), RLE, UNCOMPRESSED);
    assert_eq!(encapsulated(&other.dataset).offset_table, [0, 16]);
    assert_eq!(other.dataset.get(tags::EXTENDED_OFFSET_TABLE), None);
    assert_eq!(other.dataset.get(tags::EXTENDED_OFFSET_TABLE_LENGTHS), None);
    let length = other.dataset.get(total).unwrap();
    assert_eq!(length.as_u64s().unwrap()[..], [16]);

    let (native, _) = converted(set, RLE, EXPLICIT);
    for tag in [
        tags::EXTENDED_OFFSET_TABLE,
        tags::EXTENDED_OFFSET_TABLE_LENGTHS,
        total,
    ] {
        assert_eq!(native.dataset.get(tag), None);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn a_number_of_frames_that_only_the_offset_table_tells_is_written() {
    let mut set = image(GRAY, 1, vec![]);
    let frames = EncapsulatedPixelData::new(vec![0, 16], vec![vec![1; 8], vec![2; 8]]);
    set.insert(DataElement::encapsulated_pixel_data(frames));
    for to in [EXPLICIT, RLE] {
        let (result, _) = converted(set.clone(), UNCOMPRESSED, to);
        assert_eq!(text(&result.dataset, tags::NUMBER_OF_FRAMES), ["2"]);
        assert_eq!(samples(&result), [[1; 8], [2; 8]]);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn the_attributes_are_corrected_to_the_codestream_and_that_is_reported() {
    let large = Layout {
        rows: 8,
        columns: 8,
        ..GRAY
    };
    let native = image(large, 3, vec![100; 192]);
    let (jpeg, _) = converted(native, EXPLICIT, LOSSLESS_SV1);
    let mut set = jpeg.dataset;
    set.set_u16s(tags::ROWS, &[7]).unwrap();
    // It has no meaning for one sample per pixel.
    set.insert(us(tags::PLANAR_CONFIGURATION, 1));
    for to in [EXPLICIT, RLE] {
        let (result, issues) = converted(set.clone(), LOSSLESS_SV1, to);
        assert_eq!(number(&result.dataset, tags::ROWS), 8);
        assert_eq!(result.dataset.get(tags::PLANAR_CONFIGURATION), None);
        assert_eq!(samples(&result), vec![vec![100; 64]; 3]);
        let [
            issue @ TranscodeIssue::Contradiction {
                path,
                contradiction,
                first_frame: 0,
                frames: 3,
            },
        ] = &issues[..]
        else {
            panic!("{issues:?}");
        };
        assert_eq!(path.to_string(), "(7FE0,0010)");
        let expected = Contradiction::Rows {
            declared: 7,
            codestream: 8,
        };
        assert_eq!(*contradiction, expected);
        assert_eq!(
            issue.to_string(),
            "(7FE0,0010): frame 0, counted from 0, and others, 3 in all: the codestream has 8 rows, \
             and Rows (0028,0010) is 7"
        );
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn shared_chrominance_is_repeated_where_the_target_has_none() {
    let layout = Layout {
        interpretation: "YBR_FULL_422",
        samples: 3,
        rows: 1,
        ..GRAY
    };
    let native = image(layout, 2, (1..=16).collect());
    let expected = samples(&file(EXPLICIT, native.clone()));
    for to in [RLE, LOSSLESS, LS_LOSSLESS] {
        let (result, issues) = converted(native.clone(), EXPLICIT, to);
        assert_eq!(issues, [TranscodeIssue::ChrominanceRepeated]);
        let interpretation = tags::PHOTOMETRIC_INTERPRETATION;
        assert_eq!(text(&result.dataset, interpretation), ["YBR_FULL"]);
        assert_eq!(number(&result.dataset, tags::PLANAR_CONFIGURATION), 0);
        assert_eq!(samples(&result), expected);
    }
    // JPEG Baseline has it, and Encapsulated Uncompressed is the native form.
    for to in [BASELINE, UNCOMPRESSED] {
        let (result, issues) = converted(native.clone(), EXPLICIT, to);
        assert_eq!(issues, []);
        let interpretation = tags::PHOTOMETRIC_INTERPRETATION;
        assert_eq!(text(&result.dataset, interpretation), ["YBR_FULL_422"]);
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn bytes_after_the_last_frame_are_dropped_and_reported() {
    let native = image(GRAY, 1, vec![1; 14]);
    let (result, issues) = converted(native, EXPLICIT, RLE);
    assert_eq!(issues, [TranscodeIssue::SurplusDropped { len: 6 }]);
    assert_eq!(samples(&result), [[1; 8]]);
}

// ---- Images in items ----

// Covers: REQ-CODEC-0011
#[test]
fn compressed_images_in_items_become_native_and_native_ones_stay() {
    let private = Tag::new(0x0009, 0x1001);
    let native_icon = {
        let mut icon = describe(GRAY);
        icon.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![5; 8]));
        icon
    };
    let icon = |rows: u16| {
        let native = image(GRAY, 1, (0..8).collect());
        let (jpeg, _) = converted(native, EXPLICIT, LOSSLESS_SV1);
        let mut icon = jpeg.dataset;
        icon.set_u16s(tags::ROWS, &[rows]).unwrap();
        icon
    };
    let inner = DataElement::sequence(
        tags::ICON_IMAGE_SEQUENCE,
        vec![native_icon.clone(), icon(2)],
    );
    let mut outer = Dataset::new();
    outer.insert(inner);
    let as_un = Value::Sequence(vec![outer, icon(3)]);

    let native = image(GRAY, 1, (0..8).collect());
    let (jpeg, _) = converted(native, EXPLICIT, LOSSLESS_SV1);
    let mut set = jpeg.dataset;
    set.insert(DataElement::bytes(
        Tag::new(0x0009, 0x0010),
        Vr::Lo,
        &b"TEST"[..],
    ));
    set.insert(DataElement::new(private, Vr::Un, as_un));

    for to in [EXPLICIT, IMPLICIT, RLE, BASELINE] {
        let (result, issues) = converted(set.clone(), LOSSLESS_SV1, to);
        let outer = result.dataset.item(private, 0).unwrap();
        let kept = outer.item(tags::ICON_IMAGE_SEQUENCE, 0).unwrap();
        assert_eq!(*kept, native_icon);
        let decoded = outer.item(tags::ICON_IMAGE_SEQUENCE, 1).unwrap();
        let corrected = result.dataset.item(private, 1).unwrap();
        for icon in [decoded, corrected] {
            let pixels = icon.get(tags::PIXEL_DATA).unwrap().value_bytes().unwrap();
            assert_eq!(pixels, [0, 1, 2, 3, 4, 5, 6, 7]);
            assert_eq!(number(icon, tags::ROWS), 2);
        }
        let [TranscodeIssue::Contradiction { path, .. }] = &issues[..] else {
            panic!("{issues:?}");
        };
        assert_eq!(path.to_string(), "(0009,1001)[1].(7FE0,0010)");
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn an_image_in_an_item_that_cannot_be_decoded_is_named() {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::ENCAPSULATED_PDF_STORAGE)
        .unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "2.25.1").unwrap();
    let icon = with_fragments(describe(GRAY), vec![vec![1, 2]]);
    set.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    let error = refused(set, LOSSLESS, EXPLICIT);
    let ImageTranscodeError::Image { path, source } = &error else {
        panic!("{error}");
    };
    assert_eq!(path.to_string(), "(0088,0200)[0].(7FE0,0010)");
    assert!(matches!(source, ImageFrameError::Codec { index: 0, .. }));
}

// ---- What the target cannot keep ----

// Covers: REQ-CODEC-0011
#[test]
fn bits_that_mean_nothing_are_dropped_and_reported_where_the_encoder_drops_them() {
    let words = |words: [u16; 8]| words.map(u16::to_le_bytes).concat();
    let clean = words([0x0FFF; 8]);
    let mut pixels = clean.clone();
    pixels.extend(words([0, 0, 0x1000, 0, 0, 0, 0, 0]));
    pixels.extend(words([0x8000; 8]));
    let native = image(GRAY12, 3, pixels);

    let (result, issues) = converted(native.clone(), EXPLICIT, LOSSLESS_SV1);
    let dropped = TranscodeIssue::UnusedBitsDropped {
        first_frame: 1,
        frames: 2,
    };
    assert_eq!(issues, [dropped]);
    assert_eq!(samples(&result)[2], [0; 8]);
    let (result, issues) = converted(native.clone(), EXPLICIT, RLE);
    assert_eq!(issues, []);
    let (back, _) = converted(result.dataset, RLE, EXPLICIT);
    assert_eq!(back.dataset, native);
}

// Covers: REQ-CODEC-0011
#[test]
fn an_overlay_in_the_pixel_data_has_to_stay_where_it_is() {
    for group in (0x6000..0x6020_u16).step_by(2) {
        let of_group = |tag: Tag| Tag::new(group, tag.element);
        let with = |allocated: Option<u16>, bit: u16| {
            let mut set = image(GRAY12, 1, vec![0; 16]);
            if let Some(allocated) = allocated {
                set.insert(us(of_group(tags::OVERLAY_BITS_ALLOCATED), allocated));
            }
            set.insert(us(of_group(tags::OVERLAY_BIT_POSITION), bit));
            set
        };
        for allocated in [None, Some(1), Some(16)] {
            let error = refused(with(allocated, 12), EXPLICIT, LOSSLESS);
            let ImageTranscodeError::Overlay { position, bit: 12 } = error else {
                panic!("{error}");
            };
            assert_eq!(position, of_group(tags::OVERLAY_BIT_POSITION));
            // RLE keeps every bit of a cell.
            let (rle, _) = converted(with(allocated, 12), EXPLICIT, RLE);
            assert_eq!(number(&rle.dataset, position), 12);
        }

        // One in Overlay Data is not in the pixel data, whatever its position says, and neither is one
        // that is as the standard has it today.
        let mut with_data = with(Some(16), 12);
        let data = DataElement::bytes(of_group(tags::OVERLAY_DATA), Vr::Ow, vec![1, 0]);
        with_data.insert(data);
        converted(with_data, EXPLICIT, LOSSLESS);
        converted(with(Some(1), 0), EXPLICIT, LOSSLESS);
    }

    // Below the samples, which the encoder moves down.
    let low = Layout { high: 15, ..GRAY12 };
    let mut set = image(low, 1, vec![0; 16]);
    set.insert(us(tags::OVERLAY_BITS_ALLOCATED, 16));
    set.insert(us(tags::OVERLAY_BIT_POSITION, 0));
    let error = refused(set, EXPLICIT, LOSSLESS);
    assert!(matches!(error, ImageTranscodeError::Overlay { bit: 0, .. }));
}

/// It keeps the bytes of a frame, and says that the samples are now in the upper bits, or that they
/// have another sign.
#[derive(Debug)]
struct Relabels {
    high: u16,
    sample_type: SampleType,
}

impl Relabels {
    fn relabelled(&self, description: &PixelDescription) -> PixelDescription {
        let (allocated, stored) = (description.bits_allocated(), description.bits_stored());
        let description = description.clone();
        description
            .with_cell(allocated, stored, self.high, self.sample_type)
            .unwrap()
    }
}

impl Encoder for Relabels {
    fn encode(&self, frame: &[u8], description: &PixelDescription) -> Result<Encoded, CodecError> {
        let description = self.relabelled(description);
        Ok(Encoded::new(
            frame.to_vec(),
            description,
            Compression::Lossless,
        ))
    }

    fn keeps_unused_bits(&self) -> bool {
        true
    }

    fn is_lossy(&self) -> bool {
        false
    }
}

impl Decoder for Relabels {
    fn header(&self, _: &[u8]) -> Result<CodestreamHeader, CodecError> {
        Ok(CodestreamHeader::new())
    }

    fn decode(&self, data: &[u8], request: &DecodeRequest<'_>) -> Result<Decoded, CodecError> {
        let description = self.relabelled(request.description());
        Ok(Decoded::new(data.to_vec(), description))
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn an_overlay_is_not_kept_if_the_samples_move() {
    let codec = |high| Relabels {
        high,
        sample_type: SampleType::Unsigned,
    };
    let mut set = image(GRAY12, 1, vec![0; 16]);
    set.insert(us(tags::OVERLAY_BIT_POSITION, 12));
    let native = file(EXPLICIT, set);
    let target = compressed(uids::JPEG2000);
    let transcode = |high| {
        let codecs = CodecRegistry::new().with_encoder(target.uid(), codec(high));
        Transcoder::new(codecs).transcode(&native, target)
    };
    assert!(transcode(11).is_ok());
    let error = transcode(13).unwrap_err();
    assert!(matches!(
        error,
        ImageTranscodeError::Overlay { bit: 12, .. }
    ));
}

// Covers: REQ-CODEC-0011
#[test]
fn another_sign_is_refused_where_an_attribute_depends_on_it() {
    let source = compressed(uids::JPEG2000);
    let codec = Relabels {
        high: 11,
        sample_type: SampleType::Signed,
    };
    let codecs = CodecRegistry::new().with_decoder(source.uid(), codec);
    let transcoder = Transcoder::new(codecs);
    let set = with_fragments(image(GRAY12, 1, vec![]), vec![vec![1; 16]]);

    let result = transcoder.transcode(&file(source, set.clone()), EXPLICIT);
    let result = result.unwrap().bytes;
    let result = read_file(&result).unwrap();
    assert_eq!(number(&result.dataset, tags::PIXEL_REPRESENTATION), 1);

    let mut item = Dataset::new();
    item.insert(us(tags::SMALLEST_IMAGE_PIXEL_VALUE, 1));
    let mut nested = set.clone();
    let sequence = tags::REFERENCED_IMAGE_SEQUENCE;
    nested.insert(DataElement::sequence(sequence, vec![item.clone()]));
    let mut top = set.clone();
    top.insert(us(tags::PIXEL_PADDING_VALUE, 1));
    for (set, at) in [(top, "(0028,0120)"), (nested, "(0008,1140)[0].(0028,0106)")] {
        let error = transcoder.transcode(&file(source, set), EXPLICIT);
        let Err(ImageTranscodeError::SampleSign { path }) = error else {
            panic!("{error:?}");
        };
        assert_eq!(path.to_string(), at);
    }
    // An item that says itself what its samples are is not concerned.
    item.insert(us(tags::PIXEL_REPRESENTATION, 0));
    let mut own = set;
    own.insert(DataElement::sequence(sequence, vec![item]));
    assert!(transcoder.transcode(&file(source, own), EXPLICIT).is_ok());
}

// ---- What is refused ----

// Covers: REQ-CODEC-0011
#[test]
fn an_image_the_target_cannot_hold_is_refused() {
    let wide = Layout {
        allocated: 32,
        stored: 32,
        high: 31,
        ..GRAY
    };
    let error = refused(image(wide, 1, vec![0; 32]), EXPLICIT, LOSSLESS);
    let ImageTranscodeError::Encode { frame: 0, source } = error else {
        panic!("{error}");
    };
    assert!(matches!(source, CodecError::Unsupported(_)));
    // Of 12 bits, too much for JPEG Baseline; nothing is scaled.
    let error = refused(image(GRAY12, 1, vec![0; 16]), EXPLICIT, BASELINE);
    assert!(matches!(error, ImageTranscodeError::Encode { .. }));
}

// Covers: REQ-CODEC-0011
#[test]
fn a_compressed_target_needs_pixel_data_and_an_encoder() {
    let native = image(GRAY, 1, vec![0; 8]);
    let jpeg2000 = compressed(uids::JPEG2000);
    let error = refused(native.clone(), EXPLICIT, jpeg2000);
    assert!(matches!(
        error,
        ImageTranscodeError::NoEncoder {
            uid: uids::JPEG2000
        }
    ));

    let mut none = native.clone();
    none.remove(tags::PIXEL_DATA);
    let error = refused(none.clone(), EXPLICIT, RLE);
    assert!(matches!(error, ImageTranscodeError::NoPixelData));
    let error = refused(none.clone(), LOSSLESS, RLE);
    assert!(matches!(error, ImageTranscodeError::NoPixelData));
    let (result, _) = converted(none.clone(), LOSSLESS, EXPLICIT);
    assert_eq!(result.dataset, none);

    let tag = tags::FLOAT_PIXEL_DATA;
    none.insert(DataElement::bytes(tag, Vr::Of, vec![0; 32]));
    let error = refused(none, EXPLICIT, RLE);
    assert!(matches!(error, ImageTranscodeError::FloatingPoint { tag: at } if at == tag));
}

// Covers: REQ-CODEC-0011
#[test]
fn a_source_without_a_decoder_is_refused() {
    let other = compressed(uids::JPEG2000MC);
    let set = with_fragments(image(GRAY, 1, vec![]), vec![vec![1; 8]]);
    let error = refused(set, other, EXPLICIT);
    let ImageTranscodeError::Image { source, .. } = error else {
        panic!("{error}");
    };
    let ImageFrameError::Codec { index: 0, source } = source else {
        panic!("{source}");
    };
    assert!(matches!(source, CodecError::NoDecoder { .. }));
}

// Covers: REQ-CODEC-0011
#[test]
fn pixel_data_that_is_not_as_the_source_has_it_is_refused() {
    // Bytes under a compressed transfer syntax, for any target.
    let plain = image(GRAY, 1, vec![0; 8]);
    for to in [EXPLICIT, RLE, LOSSLESS] {
        let error = refused(plain.clone(), RLE, to);
        assert!(matches!(error, ImageTranscodeError::NotEncapsulated { .. }));
        let bare = Transcoder::default().transcode_dataset(&plain, RLE, to);
        let bare = bare.unwrap_err();
        assert!(matches!(bare, ImageTranscodeError::NotEncapsulated { .. }));
    }
    // Fragments under an uncompressed one, at the top or in an item.
    let fragments = with_fragments(image(GRAY, 1, vec![]), vec![vec![1; 8]]);
    let mut nested = plain;
    let icon = with_fragments(describe(GRAY), vec![vec![1; 8]]);
    nested.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    for set in [fragments, nested] {
        for to in [IMPLICIT, EXPLICIT, RLE] {
            let error = refused(set.clone(), EXPLICIT, to);
            let ImageTranscodeError::Write(error) = error else {
                panic!("{error}");
            };
            assert!(matches!(
                error,
                TranscodeError::EncapsulatedPixelData { .. }
            ));
        }
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn a_directory_stays_in_its_transfer_syntax() {
    let mut set = Dataset::new();
    set.set_str(tags::SOP_CLASS_UID, uids::MEDIA_STORAGE_DIRECTORY_STORAGE)
        .unwrap();
    set.set_str(tags::SOP_INSTANCE_UID, "2.25.1").unwrap();
    set.insert(DataElement::sequence(
        tags::DIRECTORY_RECORD_SEQUENCE,
        vec![],
    ));
    let error = refused(set, EXPLICIT, RLE);
    let ImageTranscodeError::Write(TranscodeError::Write(error)) = error else {
        // A directory has no pixel data either, which is not what is said of it.
        panic!("{error}");
    };
    assert!(matches!(error, WriteError::DirectoryTransferSyntax { .. }));
}

// Covers: REQ-CODEC-0011
#[test]
fn frames_that_differ_are_refused() {
    let one = |rows, columns| {
        let layout = Layout {
            rows,
            columns,
            ..GRAY
        };
        let (jpeg, _) = converted(image(layout, 1, vec![9; 8]), EXPLICIT, LOSSLESS);
        encapsulated(&jpeg.dataset).fragments[0].to_vec()
    };
    let mut set = image(GRAY, 2, vec![]);
    let fragments = EncapsulatedPixelData::new(vec![], vec![one(2, 4), one(4, 2)]);
    set.insert(DataElement::encapsulated_pixel_data(fragments));
    for to in [EXPLICIT, RLE] {
        let error = refused(set.clone(), LOSSLESS, to);
        assert!(matches!(
            error,
            ImageTranscodeError::FramesDiffer { frame: 1, .. }
        ));
    }
}

// Covers: REQ-CODEC-0011
#[test]
fn the_memory_is_limited_before_and_while_decoding() {
    let native = image(GRAY, 4, vec![7; 32]);
    let (rle, _) = converted(native, EXPLICIT, RLE);
    let rle = file(RLE, rle.dataset);
    let limited = |len| Transcoder::default().with_max_pixel_data_len(len);
    assert!(limited(32).transcode(&rle, EXPLICIT).is_ok());
    let error = limited(31).transcode(&rle, EXPLICIT).unwrap_err();
    let expected = "(7FE0,0010): the pixel data takes 32 bytes or more, over the limit of 31";
    assert_eq!(error.to_string(), expected);

    // A claim of more than an element holds, with nothing to decode for it.
    let mut claim = rle.clone();
    claim.dataset.set_u16s(tags::ROWS, &[65535]).unwrap();
    claim.dataset.set_u16s(tags::COLUMNS, &[65535]).unwrap();
    let error = limited(u64::MAX).transcode(&claim, EXPLICIT).unwrap_err();
    let ImageTranscodeError::TooLarge { limit, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(limit, 0xFFFF_FFFE);

    // The attributes understate what the codestream has.
    let large = Layout {
        rows: 16,
        columns: 16,
        ..GRAY
    };
    let (jpeg, _) = converted(image(large, 2, vec![7; 512]), EXPLICIT, LOSSLESS);
    let mut jpeg = file(LOSSLESS, jpeg.dataset);
    jpeg.dataset.set_u16s(tags::ROWS, &[1]).unwrap();
    let error = limited(100).transcode(&jpeg, EXPLICIT).unwrap_err();
    assert!(matches!(
        error,
        ImageTranscodeError::TooLarge { needed: 512, .. }
    ));

    // What is encoded counts, and so do images in items.
    // 4 frames of 8 bytes, and 72 for each.
    assert!(limited(320).transcode(&rle, UNCOMPRESSED).is_ok());
    let needed = |limit| match limited(limit).transcode(&rle, UNCOMPRESSED) {
        Err(ImageTranscodeError::TooLarge { needed, .. }) => needed,
        other => panic!("{other:?}"),
    };
    assert_eq!(needed(319), 320);
    assert_eq!(needed(287), 288, "before a frame is encoded");
    let mut nested = rle.clone();
    let icon = rle.dataset.clone();
    nested
        .dataset
        .insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    let error = limited(63).transcode(&nested, EXPLICIT).unwrap_err();
    assert!(matches!(
        error,
        ImageTranscodeError::TooLarge { needed: 64, .. }
    ));
    assert!(limited(64).transcode(&nested, EXPLICIT).is_ok());

    // Each frame has the limit of decoding.
    let limits = DecodeLimits::new().with_max_frame_len(7);
    let transcoder = Transcoder::default().with_decode_limits(limits);
    let error = transcoder.transcode(&rle, EXPLICIT).unwrap_err();
    assert!(matches!(error, ImageTranscodeError::Image { .. }));
}

/// Bytes under a compressed transfer syntax are refused whether they were read or left unread, for
/// any target (PS3.5 Annex A.4). Deflated Explicit VR Little Endian is not one: its bytes are native.
// Covers: REQ-CODEC-0011, REQ-CODEC-0004
#[test]
fn bytes_under_a_compressed_transfer_syntax_are_refused_unread_too() {
    let transcoder = Transcoder::default();
    let set = image(GRAY12, 3, (0..48).collect());
    let written = |syntax| {
        let file = DicomFile::new(FileMeta::default(), set.clone());
        write_file(&file, syntax, WriteOptions::new())
            .unwrap()
            .bytes
    };
    for syntax in [RLE, UNCOMPRESSED] {
        let bytes = written(syntax);
        for threshold in [None, Some(4_u32)] {
            let mut options = ReadOptions::new();
            if let Some(threshold) = threshold {
                options = options.with_defer_values_above(threshold);
            }
            let mut source = Cursor::new(&bytes);
            let read = read_file_from(&mut source, options).unwrap();
            assert_eq!(read.meta.transfer_syntax(), Some(syntax));
            for to in [EXPLICIT, LOSSLESS, RLE] {
                let result = transcoder.transcode_from(&read, to, &mut source);
                let error = result.unwrap_err();
                assert!(
                    matches!(error, ImageTranscodeError::NotEncapsulated { .. }),
                    "{syntax:?} {threshold:?} {to:?}: {error}"
                );
            }
        }
    }

    let deflated = TransferSyntax::DeflatedExplicitVrLittleEndian;
    let bytes = written(deflated);
    let mut source = Cursor::new(&bytes);
    let read = read_file_from(&mut source, ReadOptions::new()).unwrap();
    let result = transcoder.transcode_from(&read, RLE, &mut source);
    assert!(result.is_ok(), "{result:?}");
}
