//! The VR the standard selects of a multi-VR entry by another attribute or by the encoding
//! (REQ-VAL-0004; `V0208`; PS3.5 Annex A, §8.3; PS3.3 Annex C), on data sets and files built in
//! memory.

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::TransferSyntax;
use dcmkit::object::{DataElement, Dataset, DicomFile, EncapsulatedPixelData, FileMeta};
use dcmkit::validate::{Finding, Rule, Severity, ValidateOptions, validate_file, validate_with};
use proptest::prelude::*;

/// An element of `tag`, `vr`, with the value `value`.
fn element(tag: Tag, vr: Vr, value: &[u8]) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.to_vec())
}

/// A US value.
fn us(value: u16) -> Vec<u8> {
    value.to_le_bytes().to_vec()
}

/// A data set of `elements`.
fn dataset(elements: Vec<DataElement<'static>>) -> Dataset<'static> {
    let mut dataset = Dataset::new();
    for element in elements {
        dataset.insert(element);
    }
    dataset
}

/// The V0208 findings of validating `dataset` as read in `transfer_syntax`.
fn selected_in(dataset: &Dataset<'_>, transfer_syntax: Option<TransferSyntax>) -> Vec<Finding> {
    let options = match transfer_syntax {
        Some(syntax) => ValidateOptions::new().with_transfer_syntax(syntax),
        None => ValidateOptions::new(),
    };
    validate_with(dataset, &options)
        .findings
        .into_iter()
        .filter(|finding| finding.rule == Rule::VrNotSelected)
        .collect()
}

/// The V0208 findings of validating `dataset` as read in Explicit VR Little Endian.
fn selected(dataset: &Dataset<'_>) -> Vec<Finding> {
    selected_in(dataset, Some(TransferSyntax::ExplicitVrLittleEndian))
}

/// The paths of `found`, as text.
fn paths(found: &[Finding]) -> Vec<String> {
    found
        .iter()
        .map(|finding| finding.path.to_string())
        .collect()
}

/// Native Pixel Data of `vr`, with Bits Allocated `bits` if any.
fn native(vr: Vr, bits: Option<u16>) -> Dataset<'static> {
    let mut elements = vec![element(tags::PIXEL_DATA, vr, &[0; 8])];
    if let Some(bits) = bits {
        elements.push(element(tags::BITS_ALLOCATED, Vr::Us, &us(bits)));
    }
    dataset(elements)
}

#[test]
fn the_rule_is_an_error_with_its_clause() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let rule = Rule::VrNotSelected;
    assert_eq!(rule.to_string(), "V0208");
    assert_eq!(Rule::from_number(208), Some(rule));
    assert_eq!(rule.severity(), Severity::Error);
    assert_eq!(rule.clause(), "PS3.5 Annex A, §8.3; PS3.3 Annex C");
}

#[test]
fn encapsulated_pixel_data_is_ob() {
    // Covers: REQ-VAL-0004
    let pixels = || EncapsulatedPixelData::new(vec![0], vec![vec![0; 4]]);
    let mut ow = DataElement::encapsulated_pixel_data(pixels());
    ow.vr = Vr::Ow;
    let found = selected(&dataset(vec![
        ow,
        element(tags::BITS_ALLOCATED, Vr::Us, &us(8)),
    ]));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(found[0].severity, Severity::Error);
    assert_eq!(found[0].path.to_string(), "(7FE0,0010)");
    assert_eq!(
        found[0].message,
        "Pixel Data (7FE0,0010) is encoded with VR OW; encapsulated Pixel Data has VR OB \
         (PS3.5 §A.4)"
    );
    let ob = DataElement::encapsulated_pixel_data(pixels());
    assert_eq!(ob.vr, Vr::Ob);
    assert!(selected(&dataset(vec![ob])).is_empty());
}

#[test]
fn native_pixel_data_of_more_than_8_bits_allocated_is_ow() {
    // Covers: REQ-VAL-0004
    let found = selected(&native(Vr::Ob, Some(16)));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].message,
        "Pixel Data (7FE0,0010) is encoded with VR OB; Bits Allocated (0028,0100) of 16 selects \
         OW (PS3.5 §A.2)"
    );
    assert_eq!(selected(&native(Vr::Ob, Some(32))).len(), 1);
    for (vr, bits) in [
        (Vr::Ow, Some(16)),
        (Vr::Ob, Some(8)),
        (Vr::Ow, Some(8)),
        (Vr::Ob, Some(1)),
    ] {
        assert!(selected(&native(vr, bits)).is_empty(), "{vr} {bits:?}");
    }
    // No Bits Allocated, or none of one value: nothing selects.
    assert!(selected(&native(Vr::Ob, None)).is_empty());
    let mut empty = native(Vr::Ob, None);
    empty.insert(element(tags::BITS_ALLOCATED, Vr::Us, &[]));
    assert!(selected(&empty).is_empty());
}

#[test]
fn top_level_pixel_data_of_an_encapsulated_syntax_is_ob_whatever_its_value_form() {
    // Covers: REQ-VAL-0004
    // PS3.5 §A.4: "It shall be Encapsulated Format if present in the top-level Data Set". A
    // defined-length sequence of fragments reads as bytes, which Bits Allocated must not decide.
    let jpeg = TransferSyntax::from_uid(uids::JPEG_BASELINE8_BIT);
    assert!(jpeg.is_some_and(TransferSyntax::is_encapsulated));
    let found = selected_in(&native(Vr::Ow, Some(16)), jpeg);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].message,
        "Pixel Data (7FE0,0010) is encoded with VR OW; the top-level Pixel Data of an \
         encapsulated transfer syntax has VR OB (PS3.5 §A.4)"
    );
    assert!(selected_in(&native(Vr::Ob, Some(16)), jpeg).is_empty());
    // In an item, such as an icon, Pixel Data is native or encapsulated by its own form (§A.4):
    // Bits Allocated selects for native Pixel Data there.
    let icon = |vr| {
        let mut top = native(Vr::Ob, Some(8));
        top.insert(DataElement::sequence(
            tags::ICON_IMAGE_SEQUENCE,
            vec![native(vr, Some(16))],
        ));
        top
    };
    assert!(selected_in(&icon(Vr::Ow), jpeg).is_empty());
    assert_eq!(
        paths(&selected_in(&icon(Vr::Ob), jpeg)),
        ["(0088,0200)[0].(7FE0,0010)"]
    );
    // Where the transfer syntax is native, the form of the value decides.
    assert_eq!(selected(&native(Vr::Ob, Some(16))).len(), 1);
}

#[test]
fn the_nearest_data_set_holding_the_selector_selects() {
    // Covers: REQ-VAL-0004
    // An icon with Bits Allocated of its own, 8: OB is allowed whatever the image's.
    let mut top = native(Vr::Ow, Some(16));
    top.insert(DataElement::sequence(
        tags::ICON_IMAGE_SEQUENCE,
        vec![native(Vr::Ob, Some(8))],
    ));
    assert!(selected(&top).is_empty());
    // An item without one takes the image's.
    let mut top = native(Vr::Ow, Some(16));
    top.insert(DataElement::sequence(
        tags::ICON_IMAGE_SEQUENCE,
        vec![native(Vr::Ob, None)],
    ));
    assert_eq!(paths(&selected(&top)), ["(0088,0200)[0].(7FE0,0010)"]);
    // An item whose own is not valid: nothing selects there, the image's not looked at.
    let mut icon = native(Vr::Ob, None);
    icon.insert(element(tags::BITS_ALLOCATED, Vr::Us, &[0; 4]));
    let mut top = native(Vr::Ow, Some(16));
    top.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    assert!(selected(&top).is_empty());
}

#[test]
fn nothing_is_selected_without_an_explicit_vr() {
    // Covers: REQ-VAL-0004
    // Implicit VR, or a transfer syntax not known: the VR is the parser's, not the encoder's.
    for syntax in [None, Some(TransferSyntax::ImplicitVrLittleEndian)] {
        assert!(selected_in(&native(Vr::Ob, Some(16)), syntax).is_empty());
    }
    for syntax in [
        TransferSyntax::ExplicitVrBigEndian,
        TransferSyntax::DeflatedExplicitVrLittleEndian,
    ] {
        assert_eq!(
            selected_in(&native(Vr::Ob, Some(16)), Some(syntax)).len(),
            1
        );
    }
    // PS3.5 §6.2.2: the items of a UN sequence are Implicit VR.
    let mut sequence =
        DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![native(Vr::Ob, Some(16))]);
    sequence.vr = Vr::Un;
    assert!(selected(&dataset(vec![sequence])).is_empty());
    // An element encoded as UN, or with a VR its entry does not give, is the other rules'.
    assert!(selected(&native(Vr::Un, Some(16))).is_empty());
    assert!(selected(&native(Vr::Ul, Some(16))).is_empty());
}

#[test]
fn validate_file_takes_the_transfer_syntax_from_the_meta() {
    // Covers: REQ-VAL-0004
    let file = |uid: &str| {
        let mut meta = Dataset::new();
        meta.set_str(tags::TRANSFER_SYNTAX_UID, uid)
            .expect("a UID is a valid UI value");
        DicomFile::new(FileMeta::new(meta), native(Vr::Ob, Some(16)))
    };
    let count = |file: &DicomFile<'_>| {
        validate_file(file)
            .findings
            .iter()
            .filter(|finding| finding.rule == Rule::VrNotSelected)
            .count()
    };
    assert_eq!(count(&file(uids::EXPLICIT_VR_LITTLE_ENDIAN)), 1);
    assert_eq!(count(&file(uids::IMPLICIT_VR_LITTLE_ENDIAN)), 0);
}

/// A data set with Pixel Representation `representation` and `element`.
fn represented(representation: &[u8], element: DataElement<'static>) -> Dataset<'static> {
    dataset(vec![
        self::element(tags::PIXEL_REPRESENTATION, Vr::Us, representation),
        element,
    ])
}

#[test]
fn pixel_representation_selects_us_or_ss() {
    // Covers: REQ-VAL-0004
    let found = selected(&represented(
        &us(1),
        element(tags::PIXEL_PADDING_VALUE, Vr::Us, &us(0)),
    ));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert_eq!(
        found[0].message,
        "Pixel Padding Value (0028,0120) is encoded with VR US; Pixel Representation (0028,0103) \
         of 1 selects SS (PS3.3 §C.7.5.1)"
    );
    let found = selected(&represented(
        &us(0),
        element(tags::PIXEL_PADDING_RANGE_LIMIT, Vr::Ss, &us(0)),
    ));
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(
        found[0]
            .message
            .ends_with("Pixel Representation (0028,0103) of 0 selects US (PS3.3 §C.7.6.3)"),
        "{}",
        found[0].message
    );
    let found = selected(&represented(
        &us(1),
        element(tags::ZERO_VELOCITY_PIXEL_VALUE, Vr::Us, &us(0)),
    ));
    assert!(found[0].message.ends_with("(PS3.3 §C.7.6.16.2.24.3)"));
    for (representation, vr) in [(us(0), Vr::Us), (us(1), Vr::Ss)] {
        let data = represented(
            &representation,
            element(tags::PIXEL_PADDING_VALUE, vr, &us(0)),
        );
        assert!(selected(&data).is_empty(), "{vr}");
    }
    // Absent, of no value 0 or 1, or not one US: nothing selects.
    let padding = || element(tags::PIXEL_PADDING_VALUE, Vr::Ss, &us(0));
    assert!(selected(&dataset(vec![padding()])).is_empty());
    assert!(selected(&represented(&us(2), padding())).is_empty());
    assert!(selected(&represented(&[0; 4], padding())).is_empty());
    assert!(selected(&represented(&[], padding())).is_empty());
    // Other "US or SS" entries the standard selects no VR of in so many words.
    let smallest = element(tags::SMALLEST_IMAGE_PIXEL_VALUE, Vr::Us, &us(0));
    assert!(selected(&represented(&us(1), smallest)).is_empty());
}

#[test]
fn histogram_bins_take_the_pixel_representation_of_the_data_set() {
    // Covers: REQ-VAL-0004
    let item = dataset(vec![
        element(tags::HISTOGRAM_FIRST_BIN_VALUE, Vr::Us, &us(0)),
        element(tags::HISTOGRAM_LAST_BIN_VALUE, Vr::Ss, &us(0)),
    ]);
    let top = represented(
        &us(1),
        DataElement::sequence(tags::HISTOGRAM_SEQUENCE, vec![item]),
    );
    let found = selected(&top);
    assert_eq!(paths(&found), ["(0060,3000)[0].(0060,3004)"]);
    assert!(found[0].message.ends_with("(PS3.3 §C.11.5)"));
}

#[test]
fn real_world_values_mapped_are_ss_for_floating_point_pixel_data() {
    // Covers: REQ-VAL-0004
    let mapping = |vr| {
        DataElement::sequence(
            tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
            vec![dataset(vec![
                element(tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED, vr, &us(0)),
                element(tags::REAL_WORLD_VALUE_LAST_VALUE_MAPPED, vr, &us(1)),
            ])],
        )
    };
    let float = dataset(vec![
        element(tags::FLOAT_PIXEL_DATA, Vr::Of, &[0; 4]),
        mapping(Vr::Us),
    ]);
    let found = selected(&float);
    assert_eq!(
        paths(&found),
        ["(0040,9096)[0].(0040,9211)", "(0040,9096)[0].(0040,9216)"]
    );
    assert_eq!(
        found[1].message,
        "Real World Value First Value Mapped (0040,9216) is encoded with VR US; Float Pixel Data \
         (7FE0,0008) selects SS (PS3.3 §C.7.6.16.2.11.1.2)"
    );
    let double = dataset(vec![
        element(tags::DOUBLE_FLOAT_PIXEL_DATA, Vr::Od, &[0; 8]),
        mapping(Vr::Us),
    ]);
    assert!(
        selected(&double)[0]
            .message
            .contains("Double Float Pixel Data (7FE0,0009)")
    );
    let float = dataset(vec![
        element(tags::FLOAT_PIXEL_DATA, Vr::Of, &[0; 4]),
        mapping(Vr::Ss),
    ]);
    assert!(selected(&float).is_empty());
    // Integer pixel data: by Pixel Representation.
    assert_eq!(selected(&represented(&us(1), mapping(Vr::Us))).len(), 2);
    assert!(selected(&represented(&us(0), mapping(Vr::Us))).is_empty());
}

/// A sequence `tag` of one item holding a LUT Descriptor of `vr`.
fn lut(tag: Tag, vr: Vr) -> DataElement<'static> {
    let descriptor = element(tags::LUT_DESCRIPTOR, vr, &[0, 1, 0, 0, 16, 0]);
    DataElement::sequence(tag, vec![dataset(vec![descriptor])])
}

#[test]
fn the_lut_descriptor_is_selected_by_its_sequence() {
    // Covers: REQ-VAL-0004
    // Modality LUT: by Pixel Representation (PS3.3 §C.11.1.1.1).
    let found = selected(&represented(
        &us(1),
        lut(tags::MODALITY_LUT_SEQUENCE, Vr::Us),
    ));
    assert_eq!(paths(&found), ["(0028,3000)[0].(0028,3002)"]);
    assert!(
        found[0]
            .message
            .ends_with("of 1 selects SS (PS3.3 §C.11.1.1.1)")
    );
    assert!(
        selected(&represented(
            &us(1),
            lut(tags::MODALITY_LUT_SEQUENCE, Vr::Ss)
        ))
        .is_empty()
    );
    // Presentation LUT: always US (§C.11.4.1, §C.11.6.1.1), with or without Pixel
    // Representation.
    let found = selected(&dataset(vec![lut(tags::PRESENTATION_LUT_SEQUENCE, Vr::Ss)]));
    assert_eq!(
        found[0].message,
        "LUT Descriptor (0028,3002) is encoded with VR SS; in the Presentation LUT Sequence \
         (2050,0010) it is always US (PS3.3 §C.11.4.1, §C.11.6.1.1)"
    );
    assert!(selected(&dataset(vec![lut(tags::PRESENTATION_LUT_SEQUENCE, Vr::Us)])).is_empty());
    // VOI LUT: by Pixel Representation where no Modality LUT or rescaling is specified
    // (§C.11.2.1.1).
    let found = selected(&represented(&us(1), lut(tags::VOILUT_SEQUENCE, Vr::Us)));
    assert!(found[0].message.ends_with("(PS3.3 §C.11.2.1.1)"));
    for other in [
        element(tags::RESCALE_SLOPE, Vr::Ds, b"1 "),
        element(tags::RESCALE_INTERCEPT, Vr::Ds, b"0 "),
        lut(tags::MODALITY_LUT_SEQUENCE, Vr::Ss),
        DataElement::sequence(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![]),
    ] {
        let mut data = represented(&us(1), lut(tags::VOILUT_SEQUENCE, Vr::Us));
        data.insert(other);
        assert!(selected(&data).is_empty(), "{data:#?}");
    }
    // A VOI LUT Sequence in an item, as of a functional group: not checked.
    let nested = DataElement::sequence(
        tags::FRAME_VOILUT_SEQUENCE,
        vec![dataset(vec![lut(tags::VOILUT_SEQUENCE, Vr::Us)])],
    );
    assert!(selected(&represented(&us(1), nested)).is_empty());
    // At the top level, or in another sequence: not selected.
    let top = represented(&us(1), element(tags::LUT_DESCRIPTOR, Vr::Us, &[0; 6]));
    assert!(selected(&top).is_empty());
    let other = represented(&us(1), lut(tags::REFERENCED_IMAGE_SEQUENCE, Vr::Us));
    assert!(selected(&other).is_empty());
}

/// A Waveform Sequence item of Waveform Bits Allocated `bits`, Waveform Data of `data`, and the
/// other elements `others`.
fn waveform(bits: u16, data: Vr, others: Vec<DataElement<'static>>) -> Dataset<'static> {
    let mut item = dataset(others);
    item.insert(element(tags::WAVEFORM_BITS_ALLOCATED, Vr::Us, &us(bits)));
    item.insert(element(tags::WAVEFORM_DATA, data, &[0; 8]));
    dataset(vec![DataElement::sequence(
        tags::WAVEFORM_SEQUENCE,
        vec![item],
    )])
}

#[test]
fn waveform_data_is_ob_for_8_bits_and_ow_otherwise() {
    // Covers: REQ-VAL-0004
    let found = selected(&waveform(16, Vr::Ob, vec![]));
    assert_eq!(paths(&found), ["(5400,0100)[0].(5400,1010)"]);
    assert_eq!(
        found[0].message,
        "Waveform Data (5400,1010) is encoded with VR OB; Waveform Bits Allocated (5400,1004) of \
         16 selects OW (PS3.5 §8.3)"
    );
    let found = selected(&waveform(8, Vr::Ow, vec![]));
    assert!(
        found[0].message.contains("of 8 selects OB"),
        "{}",
        found[0].message
    );
    assert!(selected(&waveform(8, Vr::Ob, vec![])).is_empty());
    assert!(selected(&waveform(32, Vr::Ow, vec![])).is_empty());
}

#[test]
fn channel_limits_and_padding_take_the_vr_of_the_waveform_data() {
    // Covers: REQ-VAL-0004
    let channel = dataset(vec![
        element(tags::CHANNEL_MINIMUM_VALUE, Vr::Ob, &[0, 0]),
        element(tags::CHANNEL_MAXIMUM_VALUE, Vr::Ow, &[0, 0]),
    ]);
    let others = vec![
        DataElement::sequence(tags::CHANNEL_DEFINITION_SEQUENCE, vec![channel]),
        element(tags::WAVEFORM_PADDING_VALUE, Vr::Ob, &[0, 0]),
    ];
    let found = selected(&waveform(16, Vr::Ow, others));
    assert_eq!(
        paths(&found),
        [
            "(5400,0100)[0].(003A,0200)[0].(5400,0110)",
            "(5400,0100)[0].(5400,100A)",
        ]
    );
    assert_eq!(
        found[1].message,
        "Waveform Padding Value (5400,100A) is encoded with VR OB; the Waveform Data (5400,1010) \
         it goes with is encoded with VR OW (PS3.5 §8.3)"
    );
    // Without Waveform Data, nothing to take.
    let padding = element(tags::WAVEFORM_PADDING_VALUE, Vr::Ob, &[0, 0]);
    let item = dataset(vec![padding]);
    let data = dataset(vec![DataElement::sequence(
        tags::WAVEFORM_SEQUENCE,
        vec![item],
    )]);
    assert!(selected(&data).is_empty());
}

/// The tags Pixel Representation selects the VR of, wherever they are.
const BY_PIXEL_REPRESENTATION: [Tag; 6] = [
    tags::PIXEL_PADDING_VALUE,
    tags::PIXEL_PADDING_RANGE_LIMIT,
    tags::HISTOGRAM_FIRST_BIN_VALUE,
    tags::HISTOGRAM_LAST_BIN_VALUE,
    tags::ZERO_VELOCITY_PIXEL_VALUE,
    tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
];

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(64, 2))]

    /// An element Pixel Representation selects the VR of is a V0208 exactly where its VR is not
    /// the one selected, at the top level or in an item that inherits the Pixel Representation.
    #[test]
    fn pixel_representation_selects_exactly(
        tag in proptest::sample::select(BY_PIXEL_REPRESENTATION.to_vec()),
        signed in any::<bool>(),
        vr in proptest::sample::select(vec![Vr::Us, Vr::Ss]),
        nested in any::<bool>(),
    ) {
        let value = element(tag, vr, &us(7));
        let inner = if nested {
            DataElement::sequence(tags::HISTOGRAM_SEQUENCE, vec![dataset(vec![value])])
        } else {
            value
        };
        let data = represented(&us(u16::from(signed)), inner);
        let wanted = if signed { Vr::Ss } else { Vr::Us };
        let found = selected(&data);
        prop_assert_eq!(found.len(), usize::from(vr != wanted), "{:#?}", found);
    }
}

/// The V0208 findings of validating `dataset` as read in Explicit VR Little Endian, its parsing
/// stopped before `tag`.
fn selected_stopped(dataset: &Dataset<'_>, tag: Tag) -> Vec<Finding> {
    let options = ValidateOptions::new()
        .with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian)
        .with_stopped_before(tag);
    validate_with(dataset, &options)
        .findings
        .into_iter()
        .filter(|finding| finding.rule == Rule::VrNotSelected)
        .collect()
}

#[test]
fn an_attribute_a_stopped_parse_may_have_left_unread_selects_nothing() {
    // Covers: REQ-VAL-0004
    // An attribute the data set does not hold at or after the tag its parsing stopped before is
    // not known to be absent (ValidateOptions::stopped_before).
    let mapping = DataElement::sequence(
        tags::REAL_WORLD_VALUE_MAPPING_SEQUENCE,
        vec![dataset(vec![element(
            tags::REAL_WORLD_VALUE_FIRST_VALUE_MAPPED,
            Vr::Us,
            &us(0),
        )])],
    );
    let integer = represented(&us(1), mapping);
    // Float Pixel Data, may be unread: the pixel data is not known to be integer.
    assert!(selected_stopped(&integer, tags::FLOAT_PIXEL_DATA).is_empty());
    // A header read, up to Pixel Data, has read where either would be.
    assert_eq!(selected_stopped(&integer, tags::PIXEL_DATA).len(), 1);
    // The VOI LUT: a Rescale Intercept or functional groups that may be unread.
    let voi = represented(&us(1), lut(tags::VOILUT_SEQUENCE, Vr::Us));
    assert_eq!(selected(&voi).len(), 1);
    for stop in [
        tags::RESCALE_INTERCEPT,
        tags::MODALITY_LUT_SEQUENCE,
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
    ] {
        assert!(selected_stopped(&voi, stop).is_empty(), "{stop}");
    }
    assert_eq!(selected_stopped(&voi, tags::PIXEL_DATA).len(), 1);
    // Pixel Representation itself, unread at the top level: an item's own still selects.
    let padding = dataset(vec![element(tags::PIXEL_PADDING_VALUE, Vr::Us, &us(0))]);
    assert!(selected_stopped(&padding, tags::PIXEL_REPRESENTATION).is_empty());
    let padded = represented(&us(1), element(tags::PIXEL_PADDING_VALUE, Vr::Us, &us(0)));
    assert_eq!(selected_stopped(&padded, tags::PIXEL_DATA).len(), 1);
    let mut icon = native(Vr::Ob, Some(16));
    icon.remove(tags::BITS_ALLOCATED);
    let mut top = dataset(vec![DataElement::sequence(
        tags::ICON_IMAGE_SEQUENCE,
        vec![native(Vr::Ob, Some(16))],
    )]);
    assert_eq!(
        paths(&selected_stopped(&top, tags::BITS_ALLOCATED)),
        ["(0088,0200)[0].(7FE0,0010)"]
    );
    // An icon without Bits Allocated of its own, under an image whose is unread: none.
    top.insert(DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![icon]));
    assert!(selected_stopped(&top, tags::BITS_ALLOCATED).is_empty());
}

/// A private sequence (0009,1110) of one item holding `elements`.
fn private_sequence(elements: Vec<DataElement<'static>>) -> DataElement<'static> {
    DataElement::sequence(Tag::new(0x0009, 0x1110), vec![dataset(elements)])
}

#[test]
fn nothing_selects_a_vr_inside_a_private_sequence() {
    // Covers: REQ-VAL-0004
    // PS3.5 §7.8.2: the standard elements of a private sequence use the VRs PS3.6 defines, and
    // their semantics and the definition of their attribute values are implementation dependent.
    // The icon of a vendor: Pixel Data OB with Bits Allocated 16, which selects OW elsewhere.
    let icon = [
        element(tags::PIXEL_DATA, Vr::Ob, &[0; 8]),
        element(tags::BITS_ALLOCATED, Vr::Us, &us(16)),
        element(tags::PIXEL_PADDING_VALUE, Vr::Us, &us(0)),
        element(tags::PIXEL_REPRESENTATION, Vr::Us, &us(1)),
    ];
    assert!(selected(&dataset(vec![private_sequence(icon.to_vec())])).is_empty());
    // The same at the top level is checked: Pixel Data and Pixel Padding Value.
    assert_eq!(selected(&dataset(icon.to_vec())).len(), 2);
    // A standard sequence at the top level is still checked.
    let standard = DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![native(Vr::Ob, Some(16))]);
    assert_eq!(
        paths(&selected(&dataset(vec![standard]))),
        ["(0088,0200)[0].(7FE0,0010)"]
    );
    // A standard sequence nested in a private one is not, at any depth.
    let nested = DataElement::sequence(tags::ICON_IMAGE_SEQUENCE, vec![native(Vr::Ob, Some(16))]);
    let deeper = DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        vec![dataset(vec![nested.clone()])],
    );
    assert!(selected(&dataset(vec![private_sequence(vec![nested])])).is_empty());
    assert!(selected(&dataset(vec![private_sequence(vec![deeper])])).is_empty());
}

#[test]
fn a_vr_that_is_none_of_the_dictionary_s_is_still_reported_in_a_private_sequence() {
    // Covers: REQ-VAL-0004
    let found = validate_with(
        &dataset(vec![private_sequence(vec![element(
            tags::PIXEL_DATA,
            Vr::Lo,
            b"ab",
        )])]),
        &ValidateOptions::new().with_transfer_syntax(TransferSyntax::ExplicitVrLittleEndian),
    )
    .findings;
    assert!(found.iter().any(|finding| finding.rule == Rule::VrMismatch
        && finding.path.to_string() == "(0009,1110)[0].(7FE0,0010)"));
}
