//! Images for the tests of [`Transcoder`](dcmkit::codecs::Transcoder), and what is in its results.

use dcmkit::codecs::{
    CodecRegistry, FrameSamples, ImageFrames, PhotometricInterpretation, PlanarConfiguration,
    SampleType,
};
use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};

/// The SOP Instance UID of [`image`].
pub(super) const INSTANCE: &str = "1.2.826.0.1.3680043.9.9999.699";

pub(super) const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;
pub(super) const IMPLICIT: TransferSyntax = TransferSyntax::ImplicitVrLittleEndian;
pub(super) const RLE: TransferSyntax = compressed(uids::RLE_LOSSLESS);
pub(super) const BASELINE: TransferSyntax = compressed(uids::JPEG_BASELINE8_BIT);
pub(super) const EXTENDED: TransferSyntax = compressed(uids::JPEG_EXTENDED12_BIT);
pub(super) const LOSSLESS: TransferSyntax = compressed(uids::JPEG_LOSSLESS);
pub(super) const LOSSLESS_SV1: TransferSyntax = compressed(uids::JPEG_LOSSLESS_SV1);
pub(super) const LS_LOSSLESS: TransferSyntax = compressed(uids::JPEGLS_LOSSLESS);
pub(super) const J2K_LOSSLESS: TransferSyntax = compressed(uids::JPEG2000_LOSSLESS);
pub(super) const UNCOMPRESSED: TransferSyntax =
    compressed(uids::ENCAPSULATED_UNCOMPRESSED_EXPLICIT_VR_LITTLE_ENDIAN);

pub(super) const fn compressed(uid: &'static str) -> TransferSyntax {
    TransferSyntax::Encapsulated { uid }
}

/// How the samples of an image are stored.
#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pub interpretation: &'static str,
    pub samples: u16,
    /// 0 or 1, for more than one sample per pixel.
    pub planar: u16,
    pub rows: u16,
    pub columns: u16,
    pub allocated: u16,
    pub stored: u16,
    pub high: u16,
    pub signed: bool,
}

/// Grayscale of 8 bits.
pub(super) const GRAY: Layout = Layout {
    interpretation: "MONOCHROME2",
    samples: 1,
    planar: 0,
    rows: 2,
    columns: 4,
    allocated: 8,
    stored: 8,
    high: 7,
    signed: false,
};

/// Grayscale of 12 bits in 16.
pub(super) const GRAY12: Layout = Layout {
    allocated: 16,
    stored: 12,
    high: 11,
    ..GRAY
};

/// The attributes of an image as `layout` has it, without pixel data and Number of Frames.
pub(super) fn describe(layout: Layout) -> Dataset<'static> {
    let mut image = Dataset::new();
    let interpretation = layout.interpretation;
    image
        .set_str(tags::PHOTOMETRIC_INTERPRETATION, interpretation)
        .unwrap();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, layout.samples),
        (tags::ROWS, layout.rows),
        (tags::COLUMNS, layout.columns),
        (tags::BITS_ALLOCATED, layout.allocated),
        (tags::BITS_STORED, layout.stored),
        (tags::HIGH_BIT, layout.high),
        (tags::PIXEL_REPRESENTATION, layout.signed.into()),
    ] {
        image.set_u16s(tag, &[value]).unwrap();
    }
    if layout.samples > 1 {
        let planar = [layout.planar];
        image.set_u16s(tags::PLANAR_CONFIGURATION, &planar).unwrap();
    }
    image
}

/// An image instance with native `pixels` of `frames` frames.
pub(super) fn image(layout: Layout, frames: i32, pixels: Vec<u8>) -> Dataset<'static> {
    let mut image = describe(layout);
    for (tag, value) in [
        (tags::SOP_CLASS_UID, uids::SECONDARY_CAPTURE_IMAGE_STORAGE),
        (tags::SOP_INSTANCE_UID, INSTANCE),
        (tags::PATIENT_NAME, "Test^Transcoding"),
    ] {
        image.set_str(tag, value).unwrap();
    }
    if frames > 1 {
        image
            .set_integers(tags::NUMBER_OF_FRAMES, &[frames])
            .unwrap();
    }
    let vr = if layout.allocated > 8 { Vr::Ow } else { Vr::Ob };
    image.insert(DataElement::bytes(tags::PIXEL_DATA, vr, pixels));
    image
}

/// `image` with `fragments` for its pixel data, and an empty Basic Offset Table.
pub(super) fn with_fragments(
    mut image: Dataset<'static>,
    fragments: Vec<Vec<u8>>,
) -> Dataset<'static> {
    let pixels = EncapsulatedPixelData::new(vec![], fragments);
    image.insert(DataElement::encapsulated_pixel_data(pixels));
    image
}

/// A file with `dataset` as it would be read from `syntax`.
pub(super) fn file(syntax: TransferSyntax, dataset: Dataset<'_>) -> DicomFile<'_> {
    let mut meta = Dataset::new();
    meta.set_str(tags::TRANSFER_SYNTAX_UID, syntax.uid())
        .unwrap();
    DicomFile::new(FileMeta::new(meta), dataset)
}

/// Every sample of the image of `file`, color by pixel, frame by frame.
pub(super) fn samples(file: &DicomFile<'_>) -> Vec<Vec<i64>> {
    let uid = file.meta.transfer_syntax().unwrap().uid();
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&file.dataset, uid, &codecs).unwrap();
    frames
        .iter()
        .map(|frame| {
            let frame = frame.unwrap();
            FrameSamples::of(frame.data(), frame.description())
                .unwrap()
                .to_vec(PlanarConfiguration::ColorByPixel)
                .unwrap()
        })
        .collect()
}

/// What the image of `file` is described as, frame by frame, which its attributes have to say right:
/// Rows, Columns, Samples per Pixel, Photometric Interpretation, Bits Stored, and whether the samples
/// are signed.
pub(super) fn descriptions(
    file: &DicomFile<'_>,
) -> Vec<(u16, u16, u16, PhotometricInterpretation, u16, bool)> {
    let uid = file.meta.transfer_syntax().unwrap().uid();
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(&file.dataset, uid, &codecs).unwrap();
    let described = frames.iter().map(|frame| {
        let frame = frame.unwrap();
        assert_eq!(frame.contradictions(), []);
        let description = frame.description();
        let attributes = frames.description();
        let interpretation = description.photometric_interpretation();
        if *attributes.photometric_interpretation() == PhotometricInterpretation::YbrRct {
            // How the colors are encoded, which decoding undoes (PS3.5 §8.2.4).
            assert_eq!(*interpretation, PhotometricInterpretation::Rgb);
            assert_eq!(description.bits_allocated(), attributes.bits_allocated());
            assert_eq!(description.high_bit(), attributes.high_bit());
        } else {
            assert_eq!(description, attributes, "by the attributes");
        }
        (
            description.rows(),
            description.columns(),
            description.samples_per_pixel(),
            interpretation.clone(),
            description.bits_stored(),
            description.sample_type() == SampleType::Signed,
        )
    });
    described.collect()
}

/// The values of `tag`.
pub(super) fn text(dataset: &Dataset<'_>, tag: Tag) -> Vec<String> {
    let element = dataset.get(tag).unwrap_or_else(|| panic!("no {tag}"));
    let charset = dataset.character_set();
    let values = element.strings_in(charset).unwrap();
    values.into_iter().map(Into::into).collect()
}

/// The value of the US `tag`.
pub(super) fn number(dataset: &Dataset<'_>, tag: Tag) -> u16 {
    dataset.get(tag).unwrap().as_u16s().unwrap()[0]
}
