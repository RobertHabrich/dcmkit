//! The VR the standard selects for the LUT Descriptor (0028,3002) of a VOI LUT, by what precedes
//! the VOI LUT (REQ-VAL-0004; `V0208`; PS3.3 §C.11.2.1.1): a finding where that is certain and the
//! VR another, and none where it is not certain.

use std::collections::BTreeSet;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{ByteOrder, TransferSyntax};
use dcmkit::iod::iod_for_sop_class;
use dcmkit::object::{ByteRange, DataElement, Dataset, DeferredValue, Value};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_with, transcode, write_file};
use dcmkit::validate::{Finding, Rule, ValidateOptions, validate_with};
use proptest::prelude::*;

const EXPLICIT: TransferSyntax = TransferSyntax::ExplicitVrLittleEndian;

fn bytes(tag: Tag, vr: Vr, value: impl Into<Vec<u8>>) -> DataElement<'static> {
    DataElement::bytes(tag, vr, value.into())
}

fn set_of(elements: impl IntoIterator<Item = DataElement<'static>>) -> Dataset<'static> {
    let mut set = Dataset::new();
    for element in elements {
        set.insert(element);
    }
    set
}

fn sq(tag: Tag, item: Dataset<'static>) -> DataElement<'static> {
    DataElement::sequence(tag, vec![item])
}

/// `set` with these elements too.
fn with(
    mut set: Dataset<'static>,
    elements: impl IntoIterator<Item = DataElement<'static>>,
) -> Dataset<'static> {
    for element in elements {
        set.insert(element);
    }
    set
}

/// `set`, read up to `tag`.
fn marked(mut set: Dataset<'static>, tag: Tag) -> Dataset<'static> {
    set.set_unread_from(Some(tag));
    set
}

/// An element of `tag` whose value was left unread.
fn deferred(tag: Tag, vr: Vr) -> DataElement<'static> {
    let value = DeferredValue::new(
        ByteRange {
            offset: 0,
            length: 2,
        },
        ByteOrder::LittleEndian,
    );
    DataElement::new(tag, vr, Value::Deferred(value))
}

fn pixels(representation: u16) -> DataElement<'static> {
    let value = representation.to_le_bytes();
    bytes(tags::PIXEL_REPRESENTATION, Vr::Us, value)
}

fn bits(stored: u16) -> DataElement<'static> {
    bytes(tags::BITS_STORED, Vr::Us, stored.to_le_bytes())
}

fn slope(value: &str) -> DataElement<'static> {
    bytes(tags::RESCALE_SLOPE, Vr::Ds, value)
}

fn intercept(value: &str) -> DataElement<'static> {
    bytes(tags::RESCALE_INTERCEPT, Vr::Ds, value)
}

fn unit(value: &str) -> DataElement<'static> {
    bytes(tags::RESCALE_TYPE, Vr::Lo, value)
}

fn sop_class(uid: &str) -> DataElement<'static> {
    bytes(tags::SOP_CLASS_UID, Vr::Ui, uid)
}

/// A Modality LUT Sequence with an item.
fn modality() -> DataElement<'static> {
    sq(tags::MODALITY_LUT_SEQUENCE, Dataset::new())
}

/// A VOI LUT Sequence with an item.
fn voi() -> DataElement<'static> {
    let descriptor = bytes(tags::LUT_DESCRIPTOR, Vr::Us, [0, 1, 0, 0, 16, 0]);
    sq(tags::VOILUT_SEQUENCE, set_of([descriptor]))
}

/// A rescaling of unspecified units.
fn rescaling(by: &str, to: &str) -> [DataElement<'static>; 3] {
    [slope(by), intercept(to), unit("US")]
}

/// Gives every LUT Descriptor of a VOI LUT in `set` the VR `vr`, and its path, prefixed by `path`, to
/// `paths`, in order.
fn encode(set: &Dataset<'static>, vr: Vr, path: &str, paths: &mut Vec<String>) -> Dataset<'static> {
    let mut encoded = Dataset::new();
    encoded.set_unread_from(set.unread_from());
    for element in set {
        let mut element = element.clone();
        let tag = element.tag;
        if let Value::Sequence(items) = &mut element.value {
            for (index, item) in items.iter_mut().enumerate() {
                let path = format!("{path}{tag}[{index}].");
                *item = encode(item, vr, &path, paths);
                if tag == tags::VOILUT_SEQUENCE
                    && let Some(mut descriptor) = item.get(tags::LUT_DESCRIPTOR).cloned()
                {
                    descriptor.vr = vr;
                    item.insert(descriptor);
                    paths.push(format!("{path}{}", tags::LUT_DESCRIPTOR));
                }
            }
        }
        encoded.insert(element);
    }
    encoded
}

/// The V0208 findings about `set`.
fn findings(set: &Dataset<'_>, options: &ValidateOptions<'_>) -> Vec<Finding> {
    let mut findings = validate_with(set, options).findings;
    findings.retain(|finding| finding.rule == Rule::VrNotSelected);
    findings
}

/// The VR the validator holds to be selected for each VOI LUT's descriptor in `set`, in order: the
/// one that is not reported where the other is; `None` where neither is.
fn selected_by(set: &Dataset<'static>, options: &ValidateOptions<'_>) -> Vec<Option<Vr>> {
    let reported = |vr| {
        let mut paths = Vec::new();
        let set = encode(set, vr, "", &mut paths);
        let found = findings(&set, options);
        let found: BTreeSet<String> = found.iter().map(|found| found.path.to_string()).collect();
        (paths, found)
    };
    let (paths, signed) = reported(Vr::Us);
    let (_, unsigned) = reported(Vr::Ss);
    let all: BTreeSet<&String> = paths.iter().collect();
    assert!(
        signed
            .iter()
            .chain(&unsigned)
            .all(|path| all.contains(path))
    );
    let selected = |path| match (signed.contains(path), unsigned.contains(path)) {
        (false, false) => None,
        (true, false) => Some(Vr::Ss),
        (false, true) => Some(Vr::Us),
        (true, true) => panic!("neither VR is right: {path}"),
    };
    paths.iter().map(selected).collect()
}

fn explicit() -> ValidateOptions<'static> {
    ValidateOptions::new().with_transfer_syntax(EXPLICIT)
}

/// [`selected_by`] of a whole data set.
fn selected(set: &Dataset<'static>) -> Vec<Option<Vr>> {
    selected_by(set, &explicit())
}

/// The message about the one VOI LUT of a data set of `elements`, its descriptor of VR `vr`.
fn message(elements: Vec<DataElement<'static>>, vr: Vr) -> String {
    let set = encode(&with(set_of(elements), [voi()]), vr, "", &mut Vec::new());
    let found = findings(&set, &explicit());
    assert_eq!(found.len(), 1, "{found:#?}");
    found[0].message.clone()
}

const SS: Option<Vr> = Some(Vr::Ss);
const US: Option<Vr> = Some(Vr::Us);

/// Checks that a VOI LUT beside `elements`, and one in the Softcopy VOI LUT Sequence beside them, has
/// the VR `expected`.
fn check(why: &str, elements: &[DataElement<'static>], expected: Option<Vr>) {
    let set = set_of(elements.to_vec());
    let beside = with(set.clone(), [voi()]);
    assert_eq!(selected(&beside), [expected], "{why}");
    let softcopy = sq(tags::SOFTCOPY_VOILUT_SEQUENCE, set_of([voi()]));
    assert_eq!(
        selected(&with(set, [softcopy])),
        [expected],
        "{why}, nested"
    );
}

// ---- One data set ----

#[test]
fn stored_values_go_by_pixel_representation() {
    // Covers: REQ-VAL-0004
    check("signed", &[pixels(1)], SS);
    check("unsigned", &[pixels(0)], US);
    check("absent", &[], None);
    check("neither", &[pixels(2)], None);
    let two = bytes(tags::PIXEL_REPRESENTATION, Vr::Us, [1, 0, 1, 0]);
    check("two values", &[two], None);
    check(
        "empty",
        &[bytes(tags::PIXEL_REPRESENTATION, Vr::Us, [])],
        None,
    );
    check(
        "deferred",
        &[deferred(tags::PIXEL_REPRESENTATION, Vr::Us)],
        None,
    );
    // A type of no rescaling, and a Modality LUT Sequence without items.
    check("type alone", &[pixels(0), unit("HU")], US);
    let none = DataElement::sequence(tags::MODALITY_LUT_SEQUENCE, vec![]);
    check("no Modality LUT", &[pixels(1), none], SS);
}

#[test]
fn a_modality_lut_gives_us() {
    // Covers: REQ-VAL-0004
    check("signed", &[pixels(1), modality()], US);
    check("nothing else", &[modality()], US);
    check(
        "empty rescaling",
        &[pixels(1), modality(), slope(""), intercept(""), unit("")],
        US,
    );
    // PS3.3 §C.11.1 forbids both: certain only if they agree.
    let beside = |by, to| {
        let [by, to, unit] = rescaling(by, to);
        [pixels(0), bits(12), modality(), by, to, unit]
    };
    check("never negative too", &beside("1 ", "0 "), US);
    check("negative", &beside("1 ", "-1"), None);
    check("malformed", &beside("1 ", "x "), None);
    check("slope alone", &[pixels(0), modality(), slope("1 ")], None);
    // Not as items.
    let opaque = bytes(tags::MODALITY_LUT_SEQUENCE, Vr::Un, [0; 4]);
    check("opaque", &[pixels(0), opaque], None);
}

#[test]
fn a_rescaling_gives_ss_where_its_output_can_be_negative() {
    // Covers: REQ-VAL-0004
    let of = |representation, stored, by, to| {
        let [by, to, unit] = rescaling(by, to);
        [pixels(representation), bits(stored), by, to, unit]
    };
    for (why, elements, expected) in [
        ("CT", of(0, 12, "1 ", "-1024 "), SS),
        ("0 is the lowest", of(0, 12, "1 ", "0 "), US),
        ("-1 is the lowest", of(0, 12, "1 ", "-1"), SS),
        ("just below 0", of(0, 12, "1 ", "-0.0001 "), SS),
        ("signed, 0 is the lowest", of(1, 12, "1 ", "2048"), US),
        ("signed, -1 is the lowest", of(1, 12, "1 ", "2047"), SS),
        ("inverted, to 0", of(0, 8, "-1", "255 "), US),
        ("inverted, to -1", of(0, 8, "-1", "254 "), SS),
        // 255 * -0.01 + 2.55 is -4e-16 in binary floating point.
        ("rounded, to 0", of(0, 8, "-0.01 ", "2.55"), US),
        ("rounded, below 0", of(0, 8, "-0.01 ", "2.54"), SS),
        ("9 bits", of(0, 9, "-0.01 ", "2.55"), SS),
    ] {
        check(why, &elements, expected);
    }
}

#[test]
fn a_range_that_is_not_known_selects_only_what_it_gives_either_way() {
    // Covers: REQ-VAL-0004
    let of = |known: &[DataElement<'static>], by, to| {
        let mut elements = known.to_vec();
        elements.extend(rescaling(by, to));
        elements
    };
    // 0 can be stored, whatever the range.
    check("nothing known", &of(&[], "1 ", "-1024 "), SS);
    check("nothing known, from 0", &of(&[], "1 ", "0 "), None);
    check("nothing known, high", &of(&[], "1 ", "9999"), None);
    // Without Bits Stored.
    check("unsigned", &of(&[pixels(0)], "1 ", "0 "), US);
    check("unsigned, inverted", &of(&[pixels(0)], "-1", "255 "), None);
    check("signed", &of(&[pixels(1)], "1 ", "9999"), None);
    for stored in [0, 65] {
        let known = [pixels(1), bits(stored)];
        check("no such Bits Stored", &of(&known, "1 ", "9999"), None);
    }
    let two = bytes(tags::BITS_STORED, Vr::Us, [8, 0, 8, 0]);
    check(
        "two Bits Stored",
        &of(&[pixels(1), two], "1 ", "9999"),
        None,
    );
    // Without Pixel Representation: of 8 bits, from -128 or to 255.
    check("8 bits, high", &of(&[bits(8)], "1 ", "128 "), US);
    check("8 bits, high by 127", &of(&[bits(8)], "1 ", "127 "), None);
    check("8 bits, inverted", &of(&[bits(8)], "-1", "254 "), None);
    check("8 bits, inverted, high", &of(&[bits(8)], "-1", "255 "), US);
    check("neither", &of(&[pixels(2), bits(8)], "1 ", "0 "), None);
}

#[test]
fn a_rescaling_that_is_not_whole_selects_nothing() {
    // Covers: REQ-VAL-0004
    let base = || vec![pixels(0), bits(12), unit("US")];
    let but = |elements: &[DataElement<'static>]| [base(), elements.to_vec()].concat();
    check("slope alone", &but(&[slope("1 ")]), None);
    check("intercept alone", &but(&[intercept("-1")]), None);
    check("empty slope", &but(&[slope(""), intercept("-1")]), None);
    check("empty intercept", &but(&[slope("1 "), intercept("")]), None);
    check("both empty", &but(&[slope(""), intercept("")]), None);
    check("no number", &but(&[slope("1 "), intercept("x ")]), None);
    check("two values", &but(&[slope("1\\1 "), intercept("-1")]), None);
    let unread = deferred(tags::RESCALE_INTERCEPT, Vr::Ds);
    check("deferred", &but(&[slope("1 "), unread]), None);
    // Nor by its type.
    check("HU, no intercept", &[slope("1 "), unit("HU")], None);
}

#[test]
fn hounsfield_units_are_signed() {
    // Covers: REQ-VAL-0004
    let of = |unit| vec![pixels(0), bits(12), slope("1 "), intercept("0 "), unit];
    check("HU", &of(unit("HU")), SS);
    check("padded", &of(unit("HU \0")), SS);
    check("no range", &[slope("1 "), intercept("0 "), unit("HU")], SS);
    check("another", &of(unit("OD")), US);
    for class in [uids::CT_IMAGE_STORAGE, uids::MR_IMAGE_STORAGE] {
        let elements = [of(unit("HU")), vec![sop_class(class)]].concat();
        check(class, &elements, SS);
    }
    // A type that is not known may be HU, which matters where the range is not negative.
    let below = |unit| vec![pixels(0), bits(12), slope("1 "), intercept("-1"), unit];
    for unit in [
        unit("HU\\US "),
        bytes(tags::RESCALE_TYPE, Vr::Lo, [0xFF, 0x20]),
        deferred(tags::RESCALE_TYPE, Vr::Lo),
    ] {
        check("type not valid", &of(unit.clone()), None);
        check("type not valid, below 0", &below(unit), SS);
    }
}

#[test]
fn a_ct_image_without_a_rescale_type_may_be_in_hounsfield_units() {
    // Covers: REQ-VAL-0004
    // PS3.3 §C.8.2.1: Rescale Type is "Required if the Rescale Type is not HU".
    let of = |class: DataElement<'static>, to| {
        let range = [pixels(0), bits(12), slope("1 "), intercept(to)];
        [vec![class], range.to_vec()].concat()
    };
    for ct in [
        uids::CT_IMAGE_STORAGE,
        uids::CT_IMAGE_STORAGE_FOR_PROCESSING,
    ] {
        let class = || sop_class(ct);
        check("absent", &of(class(), "0 "), None);
        check("absent, below 0", &of(class(), "-1024 "), SS);
        for empty in ["", "  "] {
            let elements = [of(class(), "0 "), vec![unit(empty)]].concat();
            check("empty", &elements, None);
        }
        let elements = [of(class(), "0 "), vec![unit("US")]].concat();
        check("not HU", &elements, US);
    }
    for other in [uids::MR_IMAGE_STORAGE, uids::ENHANCED_CT_IMAGE_STORAGE] {
        check(other, &of(sop_class(other), "0 "), US);
    }
    // A SOP Class that is not known may have the CT Image IOD.
    for class in [
        sop_class(""),
        sop_class("1.2.3.4"),
        deferred(tags::SOP_CLASS_UID, Vr::Ui),
    ] {
        check("SOP Class not known", &of(class.clone(), "0 "), None);
        check("SOP Class not known, below 0", &of(class, "-1"), SS);
    }
    let range = [pixels(0), bits(12), slope("1 "), intercept("0 ")];
    check("no SOP Class", &range, None);
}

#[test]
fn the_ct_image_sop_classes_are_those_of_ps3_4() {
    // Covers: REQ-VAL-0004
    // The rule names them, as it cannot use the tables of the IODs: every SOP Class of the IOD has
    // no finding, every other one has.
    let range = [pixels(0), bits(12), slope("1 "), intercept("0 "), voi()];
    for entry in dcmkit::dictionary::sop_classes() {
        let Some(iod) = iod_for_sop_class(entry.value) else {
            continue;
        };
        let set = with(set_of(range.clone()), [sop_class(entry.value)]);
        let expected = if iod.name == "CT Image IOD" { None } else { US };
        assert_eq!(selected(&set), [expected], "{}", entry.name);
    }
}

// ---- Data sets within data sets ----

#[test]
fn the_nearest_data_set_wins() {
    // Covers: REQ-VAL-0004
    let of = |outer: &[DataElement<'static>], inner: &[DataElement<'static>]| {
        let item = with(set_of(inner.to_vec()), [voi()]);
        let outer = with(set_of(outer.to_vec()), [pixels(0), bits(12)]);
        with(outer, [sq(tags::SOFTCOPY_VOILUT_SEQUENCE, item)])
    };
    let below = rescaling("1 ", "-1024 ");
    let above = rescaling("1 ", "0 ");
    for (why, outer, inner, expected) in [
        ("outer below 0", &below[..], &[][..], SS),
        ("outer above 0", &above, &[], US),
        ("inner above 0", &below, &above, US),
        ("inner below 0", &above, &below, SS),
        ("inner Modality LUT", &below, &[modality()], US),
        ("outer Modality LUT", &[modality()], &below, SS),
        // What does not tell hides what is around it.
        (
            "inner malformed",
            &below,
            &[slope("1 "), intercept("x ")],
            None,
        ),
        ("inner empty", &below, &[slope(""), intercept("")], None),
        ("inner signed", &[], &[pixels(1)], SS),
        ("inner neither", &[], &[pixels(2)], None),
        // The range by the attributes nearest: signed values of 12 bits.
        ("inner signed, rescaled", &above, &[pixels(1)], SS),
    ] {
        assert_eq!(selected(&of(outer, inner)), [expected], "{why}");
    }
    let unread = |from| {
        let item = marked(set_of([voi()]), from);
        let outer = with(set_of(below.clone()), [pixels(0), bits(12)]);
        with(outer, [sq(tags::SOFTCOPY_VOILUT_SEQUENCE, item)])
    };
    assert_eq!(selected(&unread(tags::RESCALE_INTERCEPT)), [None]);
    assert_eq!(selected(&unread(tags::PIXEL_DATA)), [SS]);
}

#[test]
fn modified_attributes_do_not_tell_what_preceded_a_voi_lut() {
    // Covers: REQ-VAL-0004
    // PS3.3 §C.12.1.1.9: an item has what one change replaced or removed, and nothing else.
    let set = |now: &[DataElement<'static>], item: Dataset<'static>| {
        let original = set_of([sq(tags::MODIFIED_ATTRIBUTES_SEQUENCE, item)]);
        let now = with(set_of(now.to_vec()), [pixels(0), bits(12), voi()]);
        with(now, [sq(tags::ORIGINAL_ATTRIBUTES_SEQUENCE, original)])
    };
    let prior = |before: &[DataElement<'static>]| with(set_of(before.to_vec()), [voi()]);
    let below = rescaling("1 ", "-1024 ");
    let hounsfield = [slope("1 "), intercept("0 "), unit("HU")];
    for (why, now, before, current) in [
        // The prior VOI LUT may be SS by a rescaling that a later change removed.
        ("nothing, now or before", &[][..], &[][..], US),
        ("rescaling now", &below, &[], SS),
        ("Modality LUT now", &[modality()], &[], US),
        ("rescaling before", &[], &below, US),
        ("both", &below, &rescaling("1 ", "0 "), SS),
        ("Modality LUT before", &[], &[modality()], US),
        // The type is as it was, so that the item does not have it.
        (
            "HU unchanged",
            &hounsfield,
            &[slope("1 "), intercept("1 ")],
            SS,
        ),
        ("signed before", &[], &[pixels(1)], US),
    ] {
        // The VOI LUT of the data set as it is now is still judged.
        assert_eq!(selected(&set(now, prior(before))), [current, None], "{why}");
        let softcopy = set_of([sq(tags::SOFTCOPY_VOILUT_SEQUENCE, prior(before))]);
        assert_eq!(
            selected(&set(now, softcopy)),
            [current, None],
            "{why}, deeper"
        );
    }
}

#[test]
fn a_mask_subtraction_may_make_the_input_signed() {
    // Covers: REQ-VAL-0004
    // PS3.4 §N.2.1.2: "The result will be a signed value", whatever precedes the subtraction.
    let mask = || sq(tags::MASK_SUBTRACTION_SEQUENCE, Dataset::new());
    let rescaled = |to| [vec![pixels(0), bits(12)], rescaling("1 ", to).to_vec()].concat();
    for (why, elements, without, masked) in [
        ("image of unsigned values", vec![pixels(0)], US, None),
        ("image of signed values", vec![pixels(1)], SS, SS),
        ("Modality LUT", vec![modality()], US, None),
        ("rescaling", rescaled("0 "), US, None),
        ("rescaling below 0", rescaled("-1"), SS, SS),
    ] {
        check(why, &elements, without);
        check(why, &[elements.clone(), vec![mask()]].concat(), masked);
        // Perhaps unread, in the item that holds the VOI LUT; not where the reading went past it.
        let read_to = |from| {
            let item = marked(set_of([voi()]), from);
            let set = set_of(elements.clone());
            selected(&with(set, [sq(tags::SOFTCOPY_VOILUT_SEQUENCE, item)]))
        };
        assert_eq!(read_to(tags::MASK_SUBTRACTION_SEQUENCE), [masked], "{why}");
        assert_eq!(read_to(tags::PIXEL_DATA), [without], "{why}");
        // In the data set itself, functional groups are then unread too.
        let set = with(set_of(elements), [voi()]);
        let from = tags::MASK_SUBTRACTION_SEQUENCE;
        assert_eq!(selected(&marked(set.clone(), from)), [None], "{why}");
        let stopped = explicit().with_stopped_before(from);
        assert_eq!(selected_by(&set, &stopped), [None], "{why}");
    }
    // The transformations of frames.
    for (to, without, masked) in [(ABOVE, US, None), (BELOW, SS, SS)] {
        let set = enhanced(0, group(None, true), vec![group(to, false)]);
        assert_eq!(selected(&set), [without]);
        assert_eq!(selected(&with(set, [mask()])), [masked]);
    }
    // Nothing but a VOI LUT comes after it.
    let padding = bytes(tags::PIXEL_PADDING_VALUE, Vr::Ss, [0; 2]);
    let set = set_of([pixels(0), padding, mask()]);
    assert_eq!(findings(&set, &explicit()).len(), 1);
}

#[test]
fn an_item_that_may_have_an_attribute_unread_hides_the_one_around_it() {
    // Covers: REQ-VAL-0004
    let velocity = bytes(tags::ZERO_VELOCITY_PIXEL_VALUE, Vr::Us, [0; 2]);
    let count = |from| {
        let item = marked(set_of([velocity.clone()]), from);
        let set = set_of([pixels(1), sq(tags::REFERENCED_IMAGE_SEQUENCE, item)]);
        findings(&set, &explicit()).len()
    };
    assert_eq!(count(tags::PIXEL_REPRESENTATION), 0);
    assert_eq!(count(tags::RESCALE_INTERCEPT), 1);

    // Signed values to which 2047 is added are negative in part if they have 12 bits.
    let bits_from = |from| {
        let own = [vec![pixels(1), voi()], rescaling("1 ", "2047").to_vec()].concat();
        let softcopy = sq(tags::SOFTCOPY_VOILUT_SEQUENCE, set_of(own));
        let item = marked(set_of([softcopy]), from);
        selected(&set_of([bits(12), sq(tags::BLENDING_SEQUENCE, item)]))
    };
    assert_eq!(bits_from(tags::BITS_STORED), [None]);
    assert_eq!(bits_from(tags::PIXEL_REPRESENTATION), [SS]);
}

#[test]
fn nothing_is_selected_in_private_sequences_nor_under_implicit_vr() {
    // Covers: REQ-VAL-0004
    let image = || {
        with(
            set_of(rescaling("1 ", "-1024 ")),
            [pixels(0), bits(12), voi()],
        )
    };
    assert_eq!(selected(&image()), [SS]);
    let private = Tag::new(0x0009, 0x1002);
    let nested = set_of([sq(tags::SOFTCOPY_VOILUT_SEQUENCE, image())]);
    for item in [image(), nested] {
        assert_eq!(selected(&set_of([sq(private, item)])), [None]);
    }
    let un = DataElement::new(
        tags::SOFTCOPY_VOILUT_SEQUENCE,
        Vr::Un,
        Value::Sequence(vec![image()]),
    );
    assert_eq!(selected(&set_of([un])), [None]);
    for options in [
        ValidateOptions::new(),
        ValidateOptions::new().with_transfer_syntax(TransferSyntax::ImplicitVrLittleEndian),
    ] {
        assert_eq!(selected_by(&image(), &options), [None]);
    }
}

// ---- Data sets read in part ----

#[test]
fn what_may_be_unread_selects_nothing() {
    // Covers: REQ-VAL-0004
    let rescaled = with(
        set_of([
            slope("1 "),
            intercept("0 "),
            sop_class(uids::MR_IMAGE_STORAGE),
        ]),
        [pixels(0), bits(12), voi()],
    );
    let signed = with(
        set_of([
            slope("1 "),
            intercept("-1"),
            sop_class(uids::CT_IMAGE_STORAGE),
        ]),
        [pixels(0), bits(12), voi()],
    );
    for (why, set, from, expected) in [
        ("whole header", &rescaled, tags::PIXEL_DATA, US),
        // It may be HU.
        ("type", &rescaled, tags::RESCALE_TYPE, None),
        ("type, below 0", &signed, tags::RESCALE_TYPE, None),
        // A Modality LUT there may be gives US, as this rescaling does.
        ("Modality LUT", &signed, tags::MODALITY_LUT_SEQUENCE, None),
        (
            "groups",
            &signed,
            tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE,
            None,
        ),
        ("whole header", &signed, tags::PIXEL_DATA, SS),
    ] {
        assert_eq!(selected(&marked(set.clone(), from)), [expected], "{why}");
        let stopped = explicit().with_stopped_before(from);
        assert_eq!(
            selected_by(set, &stopped),
            [expected],
            "{why}, by the option"
        );
    }
    // The SOP Class of an image without a type.
    let mut set = rescaled;
    set.remove(tags::SOP_CLASS_UID);
    assert_eq!(selected(&marked(set, tags::SOP_CLASS_UID)), [None]);
}

#[test]
fn a_read_that_stops_leaves_functional_groups_unread() {
    // Covers: REQ-VAL-0004
    let class = sop_class(uids::ENHANCED_CT_IMAGE_STORAGE);
    let instance = bytes(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3\0");
    let data = bytes(tags::PIXEL_DATA, Vr::Ow, [0; 2]);
    let set = set_of([class, instance, pixels(1), voi(), data]);
    let file = dcmkit::object::DicomFile::new(dcmkit::object::FileMeta::default(), set);
    let file = write_file(&file, EXPLICIT, WriteOptions::new())
        .expect("writes")
        .bytes;
    let count = |stop| {
        let options = ReadOptions::new().with_stop_before(stop);
        let read = read_file_with(&file, options).expect("reads");
        findings(&read.dataset, &explicit()).len()
    };
    assert_eq!(count(tags::PIXEL_DATA), 1);
    assert_eq!(count(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE), 0);
}

// ---- Functional groups ----

/// A functional group item with a Pixel Value Transformation to this Rescale Intercept, and a VOI LUT
/// if `has_voi`.
fn group(intercept: Option<&str>, has_voi: bool) -> Dataset<'static> {
    let item = intercept.map(rescaled_to);
    group_of(item, has_voi)
}

/// A functional group item with this Pixel Value Transformation, and a VOI LUT if `has_voi`.
fn group_of(transformation: Option<Dataset<'static>>, has_voi: bool) -> Dataset<'static> {
    let transformation =
        transformation.map(|item| sq(tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, item));
    let voi = has_voi.then(|| sq(tags::FRAME_VOILUT_SEQUENCE, set_of([voi()])));
    set_of(transformation.into_iter().chain(voi))
}

fn frames_of(frames: Vec<Dataset<'static>>) -> DataElement<'static> {
    DataElement::sequence(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, frames)
}

/// An image of 12 bits, of Pixel Representation `representation`, with these functional groups.
fn enhanced(
    representation: u16,
    shared: Dataset<'static>,
    frames: Vec<Dataset<'static>>,
) -> Dataset<'static> {
    set_of([
        pixels(representation),
        bits(12),
        sq(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, shared),
        frames_of(frames),
    ])
}

/// Rescale Intercepts for a Rescale Slope of 1, of 12 bits stored: negative in part.
const BELOW: Option<&str> = Some("-1024 ");
/// Never negative for unsigned stored values.
const ABOVE: Option<&str> = Some("0 ");
/// Never negative for signed stored values either.
const FROM_0: Option<&str> = Some("2048");
const MALFORMED: Option<&str> = Some("x ");

/// The rescaling of a Rescale Slope of 1 and this Rescale Intercept.
fn rescaled_to(intercept: &str) -> Dataset<'static> {
    set_of(rescaling("1 ", intercept))
}

#[test]
fn a_frame_goes_by_its_own_or_the_shared_transformation() {
    // Covers: REQ-VAL-0004
    for (why, pixels, shared, frames, expected) in [
        ("its own", 0, None, [BELOW, ABOVE], [SS, US]),
        ("its own, or stored", 1, None, [FROM_0, None], [US, SS]),
        (
            "its own, malformed",
            0,
            None,
            [MALFORMED, BELOW],
            [None, SS],
        ),
        ("shared", 0, BELOW, [None, None], [SS; 2]),
        ("shared, never negative", 1, FROM_0, [None, None], [US; 2]),
        ("shared, malformed", 0, MALFORMED, [None, None], [None; 2]),
        // §C.7.6.16.1.1 forbids it in both: certain only where they agree.
        ("both", 0, BELOW, [ABOVE, BELOW], [None, SS]),
        (
            "both, one malformed",
            0,
            MALFORMED,
            [BELOW, None],
            [None; 2],
        ),
        ("none", 0, None, [None, None], [US; 2]),
    ] {
        let frames = frames.map(|frame| group(frame, true)).to_vec();
        let set = enhanced(pixels, group(shared, false), frames);
        assert_eq!(selected(&set), expected, "{why}");
    }
}

#[test]
fn a_shared_voi_lut_goes_by_the_shared_transformation_or_those_of_all_frames() {
    // Covers: REQ-VAL-0004
    for (why, pixels, shared, frames, expected) in [
        ("shared", 0, BELOW, vec![None, None], SS),
        ("both, apart", 0, BELOW, vec![ABOVE], None),
        ("both, alike", 0, ABOVE, vec![ABOVE], US),
        ("one negative", 0, None, vec![ABOVE, BELOW, ABOVE], SS),
        (
            "one negative, one unknown",
            0,
            None,
            vec![MALFORMED, BELOW],
            SS,
        ),
        ("none negative", 0, None, vec![ABOVE, ABOVE], US),
        (
            "none negative, one unknown",
            0,
            None,
            vec![ABOVE, MALFORMED],
            None,
        ),
        // A frame without one has its stored values.
        ("one stored, signed", 1, None, vec![FROM_0, None], SS),
        ("one stored, unsigned", 0, None, vec![ABOVE, None], US),
        ("none", 1, None, vec![None, None], SS),
    ] {
        let frames = frames.into_iter().map(|frame| group(frame, false));
        let set = enhanced(pixels, group(shared, true), frames.collect());
        assert_eq!(selected(&set), [expected], "{why}");
    }
}

#[test]
fn groups_that_may_lack_a_transformation_select_nothing() {
    // Covers: REQ-VAL-0004
    let transformation = tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE;
    let empty = || {
        let none = DataElement::sequence(transformation, vec![]);
        with(group(None, true), [none])
    };
    let two = || {
        let items = vec![rescaled_to("-1024 "); 2];
        with(
            group(None, true),
            [DataElement::sequence(transformation, items)],
        )
    };
    let unread = || marked(group(None, true), transformation);
    for frame in [empty(), two(), unread()] {
        let set = enhanced(0, Dataset::new(), vec![frame, group(BELOW, true)]);
        assert_eq!(selected(&set), [None, SS], "its frame");
        let set = enhanced(0, group(None, true), vec![unread(), group(ABOVE, false)]);
        assert_eq!(
            selected(&set),
            [None; 2],
            "the shared VOI LUT, and its frame"
        );
    }

    // Frames that are not all there: one that is negative is enough, all others are not.
    let stopped = |frame| {
        let set = enhanced(0, group(None, true), vec![group(frame, false)]);
        marked(set, tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE)
    };
    assert_eq!(selected(&stopped(BELOW)), [SS]);
    assert_eq!(selected(&stopped(ABOVE)), [None]);
    assert_eq!(selected(&stopped(None)), [None]);
    // Two items of shared groups, where there is to be one.
    let mut set = enhanced(0, Dataset::new(), vec![group(None, true)]);
    set.insert(DataElement::sequence(
        tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE,
        vec![group(None, false); 2],
    ));
    assert_eq!(selected(&set), [None]);
}

#[test]
fn a_voi_lut_outside_the_groups_goes_by_no_transformation_in_them() {
    // Covers: REQ-VAL-0004
    let outside = |shared, frame| {
        let set = enhanced(1, shared, vec![frame]);
        with(
            set,
            [voi(), sq(tags::SOFTCOPY_VOILUT_SEQUENCE, set_of([voi()]))],
        )
    };
    let none = || group(None, false);
    // Groups without one do not matter.
    assert_eq!(selected(&outside(none(), none())), [SS; 2]);
    let unread = || marked(none(), tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE);
    for (shared, frame) in [
        (group(BELOW, false), none()),
        (none(), group(ABOVE, false)),
        (unread(), none()),
        (none(), unread()),
    ] {
        assert_eq!(selected(&outside(shared, frame)), [None; 2]);
    }
    let empty = DataElement::sequence(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, vec![]);
    assert_eq!(selected(&set_of([pixels(1), voi(), empty])), [SS]);
    // Groups that were not read as items.
    let opaque = bytes(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, Vr::Un, [0; 4]);
    assert_eq!(selected(&set_of([pixels(1), voi(), opaque])), [None]);
    // Nor does a rescaling beside the groups decide; one of the item itself does.
    let beside = with(
        outside(none(), group(ABOVE, false)),
        rescaling("1 ", "-1024 "),
    );
    assert_eq!(selected(&beside), [None; 2]);
    let own = with(set_of(rescaling("1 ", "-1024 ")), [voi()]);
    let set = with(
        enhanced(0, none(), vec![group(ABOVE, false)]),
        [sq(tags::SOFTCOPY_VOILUT_SEQUENCE, own)],
    );
    assert_eq!(selected(&set), [SS]);
}

// ---- Variable Modality LUTs ----

#[test]
fn variable_modality_luts_give_ss_for_all_images_only() {
    // Covers: REQ-VAL-0004
    let set = |items: Vec<Dataset<'static>>, softcopy: Dataset<'static>| {
        set_of([
            DataElement::sequence(tags::VARIABLE_MODALITY_LUT_SEQUENCE, items),
            sq(tags::SOFTCOPY_VOILUT_SEQUENCE, softcopy),
        ])
    };
    let all = || set_of([voi()]);
    let below = || rescaled_to("-1024 ");
    let lut = || set_of([modality()]);
    let hounsfield = || set_of([slope("1 "), intercept("0 "), unit("HU")]);
    for (why, items, expected) in [
        ("below 0", vec![below()], SS),
        ("one below 0", vec![lut(), below()], SS),
        ("one below 0", vec![below(), lut()], SS),
        ("HU", vec![lut(), hounsfield()], SS),
        // Never as US.
        ("Modality LUTs", vec![lut(), lut()], None),
        ("no items", vec![], None),
        ("nothing in the item", vec![Dataset::new()], None),
        ("malformed", vec![rescaled_to("x ")], None),
    ] {
        assert_eq!(selected(&set(items, all())), [expected], "{why}");
    }
    // For some of the images, or perhaps.
    let referencing = |images| {
        let images = DataElement::sequence(tags::REFERENCED_IMAGE_SEQUENCE, images);
        with(all(), [images])
    };
    for softcopy in [
        referencing(vec![Dataset::new()]),
        referencing(vec![]),
        marked(all(), tags::REFERENCED_IMAGE_SEQUENCE),
    ] {
        assert_eq!(selected(&set(vec![below()], softcopy)), [None]);
    }
    // An item with a rescaling of its own goes by that, whatever images it is for.
    let own = with(referencing(vec![Dataset::new()]), rescaling("1 ", "-1"));
    assert_eq!(selected(&set(vec![lut()], own)), [SS]);
    // Elsewhere than in the Softcopy VOI LUT Sequence beside it, no one says which images it is for.
    let variable = || sq(tags::VARIABLE_MODALITY_LUT_SEQUENCE, below());
    assert_eq!(selected(&set_of([variable(), voi()])), [None]);
    let blending = set_of([sq(tags::SOFTCOPY_VOILUT_SEQUENCE, all())]);
    let set = set_of([variable(), sq(tags::BLENDING_SEQUENCE, blending)]);
    assert_eq!(selected(&set), [None]);
}

// ---- What a finding says ----

#[test]
fn the_message_names_what_decides() {
    // Covers: REQ-VAL-0004, REQ-VAL-0007
    let [by, to, us] = rescaling("1 ", "-1024 ");
    let image = vec![pixels(0), bits(12), by, to, us];
    assert_eq!(
        message(image, Vr::Us),
        "LUT Descriptor (0028,3002) is encoded with VR US; with Rescale Slope (0028,1053) of 1 and \
         Rescale Intercept (0028,1052) of -1024, the output for stored values of 0 to 4095 can be \
         negative, which selects SS (PS3.3 §C.11.2.1.1)"
    );
    let rescaled = |known: Vec<DataElement<'static>>, by, to, vr| {
        message([known, rescaling(by, to).to_vec()].concat(), vr)
    };
    for (found, part) in [
        (
            rescaled(vec![pixels(1), bits(64)], "1e-300", "1 ", Vr::Ss),
            "of 1e-300 and Rescale Intercept (0028,1052) of 1, the output for stored values of \
             -9223372036854775808 to 9223372036854775807 is never negative, which selects US",
        ),
        (
            rescaled(vec![bits(8)], "1 ", "128 ", Vr::Ss),
            "the output for stored values of 8 bits, signed or unsigned, is never negative",
        ),
        (
            rescaled(vec![pixels(0)], "1 ", "0 ", Vr::Ss),
            "the output for unsigned stored values is never negative",
        ),
        (
            rescaled(vec![], "1 ", "-1", Vr::Us),
            "the output for a stored value of 0 can be negative",
        ),
        (
            message(vec![modality()], Vr::Ss),
            "; the output of the Modality LUT (0028,3000) applied before it is never negative, \
             which selects US (PS3.3 §C.11.1.1.1, §C.11.2.1.1)",
        ),
        (
            message(vec![slope("1 "), intercept("0 "), unit("HU")], Vr::Us),
            "; Rescale Type (0028,1054) of HU, Hounsfield Units, which are always signed, selects \
             SS (PS3.3 §C.11.2.1.1)",
        ),
        (
            message(vec![pixels(1)], Vr::Us),
            "; Pixel Representation (0028,0103) of 1 selects SS (PS3.3 §C.11.2.1.1)",
        ),
    ] {
        assert!(found.contains(part), "{found}");
    }

    let in_groups = |frame, vr| {
        let set = enhanced(0, group(None, true), vec![group(frame, false)]);
        let set = encode(&set, vr, "", &mut Vec::new());
        findings(&set, &explicit()).remove(0).message
    };
    for (found, part) in [
        (
            in_groups(BELOW, Vr::Us),
            "; the output of the Pixel Value Transformation (0028,9145) applied before it can be \
             negative in at least one frame, which selects SS (PS3.3 §C.7.6.16.2.9, §C.11.2.1.1)",
        ),
        (
            in_groups(ABOVE, Vr::Ss),
            " applied before it is negative in no frame, which selects US ",
        ),
    ] {
        assert!(found.contains(part), "{found}");
    }
    let variable = set_of([
        sq(tags::VARIABLE_MODALITY_LUT_SEQUENCE, rescaled_to("-1024 ")),
        sq(tags::SOFTCOPY_VOILUT_SEQUENCE, set_of([voi()])),
    ]);
    let found = findings(&variable, &explicit());
    assert!(
        found[0].message.ends_with(
            "; the output of an item of the Variable Modality LUT Sequence (0028,3001) applied \
             before it can be negative, which selects SS (PS3.3 §C.11.35, §C.11.2.1.1)"
        ),
        "{found:#?}"
    );
}

// ---- Bounds ----

#[test]
fn many_frames_and_many_voi_luts_are_looked_at_once_by_the_validator() {
    // Covers: REQ-VAL-0004
    // Were each VOI LUT to look at every frame, this would take minutes.
    let count = if cfg!(miri) { 20 } else { 20_000 };
    let luts = |tag| DataElement::sequence(tag, vec![set_of([voi()]); count]);
    let options = explicit().with_max_findings(usize::MAX);
    let count_of = |set: &Dataset<'_>| findings(set, &options).len();

    let mut frames = vec![group(ABOVE, false); count];
    frames.push(group(BELOW, false));
    let set = enhanced(0, set_of([luts(tags::FRAME_VOILUT_SEQUENCE)]), frames);
    assert_eq!(count_of(&set), count, "functional groups");

    let items = vec![rescaled_to("-1024 "); count];
    let set = set_of([
        DataElement::sequence(tags::VARIABLE_MODALITY_LUT_SEQUENCE, items),
        luts(tags::SOFTCOPY_VOILUT_SEQUENCE),
    ]);
    assert_eq!(count_of(&set), count, "Variable Modality LUTs");
}

// ---- Properties ----

/// An image or presentation state with VOI LUTs wherever the standard has them.
fn images() -> impl Strategy<Value = Dataset<'static>> {
    let number = || prop::sample::select(&["1 ", "-1", "0 ", "2048", "-1024 ", "x ", ""][..]);
    let rescaled = move || {
        let kind = prop::option::of(prop::sample::select(&["HU", "US", ""][..]));
        (number(), number(), kind).prop_map(|(by, to, kind)| {
            set_of([slope(by), intercept(to)].into_iter().chain(kind.map(unit)))
        })
    };
    let group = move || prop::option::of(rescaled()).prop_map(|item| group_of(item, true));
    let own = (
        prop::option::of(0_u16..3),
        prop::option::of(prop::sample::select(&[0_u16, 8, 12, 16][..])),
        prop::option::of(rescaled()),
        prop::option::of(Just(())),
        prop::sample::select(&[uids::CT_IMAGE_STORAGE, uids::MR_IMAGE_STORAGE][..]),
    )
        .prop_map(|(representation, stored, rescaled, lut, class)| {
            let attributes = representation.map(pixels).into_iter();
            let attributes = attributes.chain(stored.map(bits));
            let attributes = attributes.chain(lut.map(|()| modality()));
            let set = with(rescaled.unwrap_or_default(), attributes);
            let instance = bytes(tags::SOP_INSTANCE_UID, Vr::Ui, *b"1.2.3\0");
            with(set, [sop_class(class), instance, voi()])
        });
    (
        own,
        prop::option::of(group()),
        prop::collection::vec(group(), 0..3),
        prop::collection::vec(rescaled(), 0..3),
        any::<bool>(),
    )
        .prop_map(|(set, shared, frames, variable, state)| {
            if state {
                let softcopy = sq(tags::SOFTCOPY_VOILUT_SEQUENCE, set_of([voi()]));
                let tag = tags::VARIABLE_MODALITY_LUT_SEQUENCE;
                return with(set, [DataElement::sequence(tag, variable), softcopy]);
            }
            let shared = shared.map(|item| sq(tags::SHARED_FUNCTIONAL_GROUPS_SEQUENCE, item));
            with(set, shared.into_iter().chain([frames_of(frames)]))
        })
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 2))]

    /// What the reader gives under Implicit VR, and `transcode` writes, the validator never reports.
    #[test]
    fn a_transcoded_voi_lut_has_the_vr_the_validator_expects(set in images()) {
        // Covers: REQ-VAL-0004, REQ-PARSE-0010, REQ-PARSE-0019
        let meta = dcmkit::object::FileMeta::default();
        let file = dcmkit::object::DicomFile::new(meta, set);
        let implicit = TransferSyntax::ImplicitVrLittleEndian;
        let pass = WriteOptions::pass_through();
        let file = write_file(&file, implicit, pass).expect("writes").bytes;
        let read = read_file(&file).expect("reads");
        let file = transcode(&read, EXPLICIT, pass).expect("transcodes").bytes;
        let read = read_file(&file).expect("reads");
        prop_assert_eq!(findings(&read.dataset, &explicit()), vec![]);
    }
}
