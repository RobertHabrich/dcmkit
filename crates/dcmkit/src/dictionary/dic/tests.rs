use crate::core::{Tag, Vr};
use proptest::prelude::*;

use super::{DicError, DicErrorKind, DicPrivateDictionary, DicTagError};
use crate::dictionary::{PrivateDictionary, Vm};

/// The entry for `(creator, group, offset)` as (keyword, VRs, VM), or `None`.
fn lookup(
    dictionary: &DicPrivateDictionary,
    creator: &str,
    group: u16,
    offset: u8,
) -> Option<(String, Vec<Vr>, Option<Vm>)> {
    dictionary
        .get(creator, group, offset)
        .map(|entry| (entry.keyword.to_owned(), entry.vrs.to_vec(), entry.vm))
}

fn parse(text: &str) -> DicPrivateDictionary {
    DicPrivateDictionary::parse(text).expect("well-formed")
}

fn error(text: &str) -> DicError {
    DicPrivateDictionary::parse(text).expect_err("malformed")
}

#[test]
fn reads_entries_comments_and_blank_lines() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "\u{feff}#\r\n\
         # Tag\t\t\tVR\tName\tVM\tVersion\r\n\
         \r\n\
         \t  \r\n\
         \x20 # indented comment\r\n\
         (0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\tPrivateTag\r\n\
         (0009,\"ACME 1.0\",0a)\tDS\tAcmeScale\t1-2\tPrivateTag\r\n\
         (0009,\"ACME 1.0\",0B)\tLO\tAcmeNames\t2-2n\r\n\
         (0011,\"ACME 1.0\",01)\tSQ\tAcmeItems\t1\tPrivateTag",
    );
    assert_eq!(dictionary.len(), 4);
    assert!(!dictionary.is_empty());
    assert_eq!(
        lookup(&dictionary, "ACME 1.0", 0x0009, 0x01),
        Some(("AcmeCount".into(), vec![Vr::Us], Some(Vm::fixed(1))))
    );
    assert_eq!(
        lookup(&dictionary, "ACME 1.0", 0x0009, 0x0A),
        Some(("AcmeScale".into(), vec![Vr::Ds], Some(Vm::range(1, 2))))
    );
    assert_eq!(
        lookup(&dictionary, "ACME 1.0", 0x0009, 0x0B),
        Some(("AcmeNames".into(), vec![Vr::Lo], Some(Vm::unbounded(2, 2)))),
        "the Version field may be left out"
    );
    assert_eq!(
        lookup(&dictionary, "ACME 1.0", 0x0011, 0x01).map(|e| e.1),
        Some(vec![Vr::Sq])
    );
    assert_eq!(dictionary.get("ACME 1.0", 0x0009, 0x01).unwrap().name, "");
    assert!(dictionary.get("ACME 1.0", 0x0009, 0x02).is_none());
    assert!(dictionary.get("ACME 1.0", 0x0013, 0x01).is_none());
    assert!(dictionary.get("acme 1.0", 0x0009, 0x01).is_none(), "case");
    assert!(dictionary.get("ACME", 0x0009, 0x01).is_none());
}

#[test]
fn the_empty_dictionary_knows_nothing() {
    // Covers: REQ-DICT-0005
    for dictionary in [
        DicPrivateDictionary::new(),
        parse(""),
        parse("# only a comment\n\n"),
    ] {
        assert!(dictionary.is_empty());
        assert_eq!(dictionary.len(), 0);
        assert!(dictionary.get("ACME 1.0", 0x0009, 0x01).is_none());
    }
}

#[test]
fn a_four_digit_element_is_that_element_by_tag_and_its_offset_alone() {
    // Covers: REQ-DICT-0005
    // A creator whose elements span two blocks, the offset 00 in both.
    let dictionary = parse(
        "(0019,\"ACME 1.0\",1000)\tDS\tFieldOfView\t1\tPrivateTag\n\
         (0019,\"ACME 1.0\",1100)\tIS\tNumberOfStacks\t1\tPrivateTag\n\
         (0019,\"ACME 1.0\",1101)\tIS\tStackType\t1-n\tPrivateTag",
    );
    assert_eq!(dictionary.len(), 3);
    let by_tag = |element| {
        dictionary
            .get_tag("ACME 1.0", Tag::new(0x0019, element))
            .map(|e| e.keyword)
    };
    assert_eq!(by_tag(0x1000), Some("FieldOfView"));
    assert_eq!(by_tag(0x1100), Some("NumberOfStacks"));
    assert_eq!(by_tag(0x1101), Some("StackType"));
    for element in [0x1001, 0x2000, 0x1200, 0x1010] {
        assert_eq!(by_tag(element), None, "{element:04X}");
    }
    // By offset, the block unknown: the later entry of the two.
    let by_offset = |offset| {
        dictionary
            .get("ACME 1.0", 0x0019, offset)
            .map(|e| e.keyword)
    };
    assert_eq!(by_offset(0x00), Some("NumberOfStacks"));
    assert_eq!(by_offset(0x01), Some("StackType"));
    assert_eq!(by_offset(0x02), None);
}

#[test]
fn public_entries_are_skipped() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "(0008,0020)\tDA\tStudyDate\t1\tDICOM\n\
         (6000-60FF,3000)\tox\tOverlayData\t1\tDICOM\n\
         (0009-o-FFFF,0010-u-00FF)\tLO\tPrivateCreator\t1\tPRIVATE\n\
         (0020,3100-31FF)\tCS\tRETIRED_SourceImageIDs\t1-n\tDICOM/retired\n\
         (FFFE,E000)\tna\tItem\t1\tDICOM\n\
         (0009,\"ACME 1.0\",01)\tUS\tAcmeCount\t1\tPrivateTag",
    );
    assert_eq!(dictionary.len(), 1);
}

#[test]
fn pseudo_vrs_stand_for_their_vrs() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "(0009,\"ACME 1.0\",01)\txs\tA\t1\n\
         (0009,\"ACME 1.0\",02)\tox\tB\t1\n\
         (0009,\"ACME 1.0\",03)\tpx\tC\t1\n\
         (0009,\"ACME 1.0\",04)\tlt\tD\t1-n\n\
         (0009,\"ACME 1.0\",05)\tup\tE\t1\n\
         (0009,\"ACME 1.0\",06)\tna\tF\t1\n\
         (0009,\"ACME 1.0\",07)\tUN\tG\t1\n\
         (0009,\"ACME 1.0\",08)\tOB\tH\t1",
    );
    let vrs = |offset| lookup(&dictionary, "ACME 1.0", 0x0009, offset).map(|e| (e.1, e.2));
    assert_eq!(vrs(1), Some((vec![Vr::Us, Vr::Ss], Some(Vm::fixed(1)))));
    assert_eq!(vrs(2), Some((vec![Vr::Ob, Vr::Ow], Some(Vm::fixed(1)))));
    assert_eq!(vrs(3), Some((vec![Vr::Ob, Vr::Ow], Some(Vm::fixed(1)))));
    assert_eq!(
        vrs(4),
        Some((vec![Vr::Us, Vr::Ss, Vr::Ow], Some(Vm::unbounded(1, 1))))
    );
    assert_eq!(vrs(5), Some((vec![Vr::Ul], Some(Vm::fixed(1)))));
    // No VR, and so no VM.
    assert_eq!(vrs(6), Some((vec![], None)));
    assert_eq!(vrs(7), Some((vec![], None)));
    assert_eq!(vrs(8), Some((vec![Vr::Ob], Some(Vm::fixed(1)))));
    // Every VR of the standard by its code.
    for &vr in Vr::ALL {
        let text = format!("(0009,\"ACME 1.0\",01)\t{}\tA\t1", vr.code());
        let expected = if vr == Vr::Un { vec![] } else { vec![vr] };
        assert_eq!(
            lookup(&parse(&text), "ACME 1.0", 0x0009, 0x01).map(|e| e.1),
            Some(expected)
        );
    }
}

#[test]
fn creators_keep_their_text_less_trailing_spaces() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "(0029,\"SIEMENS MED SP DXMG WH AWS 1\",01)\tUS\tA\t1\n\
         (0029,\"A-B.C, D \",02)\tUS\tB\t1\n\
         (0029,\" LEAD\",03)\tUS\tC\t1",
    );
    assert!(
        dictionary
            .get("SIEMENS MED SP DXMG WH AWS 1", 0x0029, 0x01)
            .is_some()
    );
    assert!(dictionary.get("A-B.C, D", 0x0029, 0x02).is_some());
    assert!(dictionary.get("A-B.C, D ", 0x0029, 0x02).is_none());
    assert!(dictionary.get(" LEAD", 0x0029, 0x03).is_some());
}

#[test]
fn group_ranges_cover_their_odd_groups() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "(7001-o-70ff,\"DLX 1\",04)\tST\tText\t1\n\
         (6001-u-6003,\"DLX 1\",05)\tST\tOther\t1",
    );
    assert_eq!(dictionary.len(), 2);
    for group in [0x7001, 0x7003, 0x70FF] {
        assert!(
            dictionary.get("DLX 1", group, 0x04).is_some(),
            "{group:04X}"
        );
    }
    for group in [0x7000, 0x7002, 0x7101, 0x6FFF] {
        assert!(
            dictionary.get("DLX 1", group, 0x04).is_none(),
            "{group:04X}"
        );
    }
    assert!(dictionary.get("DLX 1", 0x7001, 0x05).is_none());
    assert!(dictionary.get("DLX 1", 0x6001, 0x05).is_some());
    assert!(dictionary.get("DLX 1", 0x6003, 0x05).is_some());
    assert!(dictionary.get("DLX 1", 0x6002, 0x05).is_none());
}

#[test]
fn element_ranges_cover_their_offsets() {
    // Covers: REQ-DICT-0005
    let dictionary = parse(
        "(0009,\"R\",10-14)\tUS\tEven\t1\n\
         (0009,\"R\",20-o-24)\tUS\tOdd\t1\n\
         (0009,\"R\",30-u-32)\tUS\tAll\t1\n\
         (0009,\"R\",1040-u-1041)\tUS\tBlock\t1",
    );
    let keyword = |offset| dictionary.get("R", 0x0009, offset).map(|e| e.keyword);
    for (offset, expected) in [
        (0x0F, None),
        (0x10, Some("Even")),
        (0x11, None),
        (0x12, Some("Even")),
        (0x14, Some("Even")),
        (0x16, None),
        (0x20, None),
        (0x21, Some("Odd")),
        (0x23, Some("Odd")),
        (0x24, None),
        (0x30, Some("All")),
        (0x31, Some("All")),
        (0x32, Some("All")),
        (0x33, None),
        (0x40, Some("Block")),
        (0x41, Some("Block")),
    ] {
        assert_eq!(keyword(offset), expected, "{offset:02X}");
    }
}

#[test]
fn a_later_entry_wins() {
    // Covers: REQ-DICT-0005
    let keyword = |d: &DicPrivateDictionary, offset| {
        d.get("ACME 1.0", 0x0009, offset)
            .map(|e| e.keyword.to_owned())
    };
    let keyword_of = |d: &DicPrivateDictionary, element| {
        d.get_tag("ACME 1.0", Tag::new(0x0009, element))
            .map(|e| e.keyword.to_owned())
    };
    let mut dictionary = parse(
        "(0009,\"ACME 1.0\",01)\tUS\tFirst\t1\n\
         (0009,\"ACME 1.0\",01)\tUS\tFirstAgain\t1\n\
         (0009,\"ACME 1.0\",1001)\tSS\tSecond\t1",
    );
    assert_eq!(dictionary.len(), 2, "the same Tag replaced");
    assert_eq!(keyword(&dictionary, 0x01).as_deref(), Some("Second"));
    assert_eq!(keyword_of(&dictionary, 0x1001).as_deref(), Some("Second"));
    assert_eq!(
        keyword_of(&dictionary, 0x2001).as_deref(),
        Some("FirstAgain"),
        "another block"
    );

    dictionary
        .extend_from_str(
            "(0009,\"ACME 1.0\",01)\tUL\tThird\t1\n\
             (0009,\"ACME 1.0\",02)\tUL\tNew\t1",
        )
        .expect("well-formed");
    assert_eq!(dictionary.len(), 3);
    assert_eq!(keyword(&dictionary, 0x01).as_deref(), Some("Third"));
    assert_eq!(keyword_of(&dictionary, 0x1001).as_deref(), Some("Third"));
    assert_eq!(keyword(&dictionary, 0x02).as_deref(), Some("New"));

    // A range wins over the earlier entries it covers, and loses to later ones.
    dictionary
        .extend_from_str("(0009,\"ACME 1.0\",00-u-0f)\tOB\tRange\t1")
        .expect("well-formed");
    assert_eq!(keyword(&dictionary, 0x01).as_deref(), Some("Range"));
    assert_eq!(dictionary.len(), 4, "a range is one entry");
    dictionary
        .extend_from_str(
            "(0009,\"ACME 1.0\",02)\tUL\tAfter\t1\n\
             (0009,\"ACME 1.0\",00-u-0f)\tOW\tRange2\t1",
        )
        .expect("well-formed");
    assert_eq!(dictionary.len(), 4, "the same Tag replaced");
    assert_eq!(keyword(&dictionary, 0x02).as_deref(), Some("Range2"));
    dictionary
        .extend_from_str("(0009,\"ACME 1.0\",02)\tUL\tLast\t1")
        .expect("well-formed");
    assert_eq!(keyword(&dictionary, 0x02).as_deref(), Some("Last"));
    assert_eq!(keyword(&dictionary, 0x03).as_deref(), Some("Range2"));

    // A range of elements of one block covers them in that block alone.
    dictionary
        .extend_from_str("(0009,\"ACME 1.0\",1100-u-1103)\tFD\tBlockRange\t1")
        .expect("well-formed");
    assert_eq!(
        keyword_of(&dictionary, 0x1102).as_deref(),
        Some("BlockRange")
    );
    assert_eq!(keyword_of(&dictionary, 0x1002).as_deref(), Some("Last"));
    assert_eq!(keyword_of(&dictionary, 0x1003).as_deref(), Some("Range2"));
    assert_eq!(keyword(&dictionary, 0x03).as_deref(), Some("BlockRange"));
}

/// Checks that each line of `cases`, between well-formed ones, is an error on line 4 of the
/// kind given.
fn assert_malformed(cases: &[(&str, DicErrorKind)]) {
    for (line, kind) in cases {
        let text = format!("# header\n\n(0009,\"OK\",01)\tUS\tOk\t1\n{line}\n(0009,\"OK\",02)");
        let found = error(&text);
        assert_eq!(found.line, 4, "{line}");
        assert_eq!(&found.kind, kind, "{line}");
        assert!(found.to_string().starts_with("line 4: "), "{found}");
    }
}

/// Checks that each Tag field of `cases`, in an otherwise well-formed line, is the error given.
fn assert_malformed_tags(cases: &[(&str, DicTagError)]) {
    let cases: Vec<(String, DicErrorKind)> = cases
        .iter()
        .map(|&(tag, reason)| {
            (
                format!("{tag}\tUS\tName\t1"),
                DicErrorKind::Tag {
                    tag: tag.to_owned(),
                    reason,
                },
            )
        })
        .collect();
    let cases: Vec<(&str, DicErrorKind)> = cases
        .iter()
        .map(|(line, kind)| (line.as_str(), kind.clone()))
        .collect();
    assert_malformed(&cases);
}

#[test]
fn malformed_fields_are_errors_with_their_line_number() {
    // Covers: REQ-DICT-0005
    assert_malformed(&[
        (
            "(0009,\"A\",01)\tUS\tName",
            DicErrorKind::FieldCount { found: 3 },
        ),
        (
            "(0009,\"A\",01)\tUS\tName\t1\tV\textra",
            DicErrorKind::FieldCount { found: 6 },
        ),
        (
            "(0009,\"A\",01)  US  Name  1",
            DicErrorKind::FieldCount { found: 1 },
        ),
        (
            "(0009,\"A\",01)\t\tUS\tName\t1",
            DicErrorKind::UnknownVr(String::new()),
        ),
        (
            "(0009,\"A\",01)\tQQ\tName\t1",
            DicErrorKind::UnknownVr("QQ".into()),
        ),
        (
            "(0009,\"A\",01)\tus\tName\t1",
            DicErrorKind::UnknownVr("us".into()),
        ),
        (
            "(0009,\"A\",01)\tUSS\tName\t1",
            DicErrorKind::UnknownVr("USS".into()),
        ),
        ("(0009,\"A\",01)\tUS\t\t1", DicErrorKind::EmptyName),
        ("(0009,\"A\",01)\tUS\t  \t1\tV", DicErrorKind::EmptyName),
        (
            "(0009,\"A\",01)\tUS\tName\t1-",
            DicErrorKind::InvalidVm("1-".into()),
        ),
        (
            "(0009,\"A\",01)\tUS\tName\t0",
            DicErrorKind::InvalidVm("0".into()),
        ),
        (
            "(0009,\"A\",01)\tUS\tName\t0-n",
            DicErrorKind::InvalidVm("0-n".into()),
        ),
        (
            "(0009,\"A\",01)\tUN\tName\tmany",
            DicErrorKind::InvalidVm("many".into()),
        ),
    ]);
    assert_eq!(
        error("(0009,\"A\",01)\tQQ\tName\t1").to_string(),
        "line 1: unknown VR \"QQ\""
    );
    assert_eq!(
        error("(0009,\"A\",01)\tUS").to_string(),
        "line 1: 2 tab-separated field(s) where 4 or 5 are expected (Tag, VR, Name, VM, Version)"
    );
    assert_eq!(
        error("(0008,\"A\",01)\tUS\tName\t1").to_string(),
        "line 1: tag \"(0008,\\\"A\\\",01)\": the group is even, and private data elements are \
         in odd groups (PS3.5 §7.8)"
    );
}

#[test]
fn malformed_groups_and_creators_are_errors() {
    // Covers: REQ-DICT-0005
    assert_malformed_tags(&[
        ("0009,\"A\",01", DicTagError::NotInParentheses),
        ("(0009,A,01)\"", DicTagError::NotInParentheses),
        ("(0008,\"A\",01)", DicTagError::EvenGroup),
        ("(009,\"A\",01)", DicTagError::GroupNotHex),
        ("(+009,\"A\",01)", DicTagError::GroupNotHex),
        ("(7001-o-70fg,\"A\",01)", DicTagError::GroupNotHex),
        ("(7000-70FF,\"A\",01)", DicTagError::EvenGroupRange),
        ("(7011-o-7001,\"A\",01)", DicTagError::GroupRangeReversed),
        ("(7000-o-7000,\"A\",01)", DicTagError::GroupRangeEmpty),
        ("(0009,\"\",01)", DicTagError::EmptyCreator),
        ("(0009,\"  \",01)", DicTagError::EmptyCreator),
        ("(0009,\"A\\B\",01)", DicTagError::BackslashInCreator),
        ("(0009,\"A,01)", DicTagError::CreatorNotQuoted),
        ("(0009 \"A\",01)", DicTagError::CreatorNotQuoted),
        ("(\"A\",01)", DicTagError::CreatorNotQuoted),
        ("(0009\"A\"01)", DicTagError::NoCommaAfterGroup),
        ("(0009,\"A\"01)", DicTagError::NoCommaAfterCreator),
    ]);
}

#[test]
fn a_tag_without_a_creator_must_have_the_public_shape() {
    // Covers: REQ-DICT-0005
    assert_malformed_tags(&[
        ("(0009,ACME 1.0,01)", DicTagError::NotATag),
        ("(zzzz,qq)", DicTagError::NotATag),
        ("(0008)", DicTagError::NotATag),
        ("(0008,0020,0030)", DicTagError::NotATag),
        ("(008,0020)", DicTagError::NotATag),
        ("(0008,00200)", DicTagError::NotATag),
        ("(0008-,0020)", DicTagError::NotATag),
        ("()", DicTagError::NotATag),
    ]);
    // The shapes DCMTK's dictionaries give public tags are skipped.
    let dictionary = parse(
        "(0008,0020)\tDA\tStudyDate\t1\n\
         (60xx,3000)\tox\tOverlayData\t1\n\
         (6000-60FF,3000)\tox\tOverlayData\t1\n\
         (0009-o-FFFF,0010-u-00FF)\tLO\tPrivateCreator\t1\n\
         (0000-u-FFFF,0000)\tUL\tGenericGroupLength\t1\n\
         (0020,3100-31FF)\tCS\tSourceImageIDs\t1-n",
    );
    assert!(dictionary.is_empty());
}

#[test]
fn malformed_elements_are_errors() {
    // Covers: REQ-DICT-0005
    assert_malformed_tags(&[
        ("(0009,\"A\",1)", DicTagError::ElementNotHex),
        ("(0009,\"A\",xy)", DicTagError::ElementNotHex),
        ("(0009,\"A\",+1)", DicTagError::ElementNotHex),
        ("(0009,\"A\",01-1010)", DicTagError::ElementNotHex),
        ("(0009,\"A\",0010)", DicTagError::ElementBelow1000),
        (
            "(0009,\"A\",10F0-1110)",
            DicTagError::ElementRangeSpansBlocks,
        ),
        ("(0009,\"A\",14-10)", DicTagError::ElementRangeReversed),
        ("(0009,\"A\",11-11)", DicTagError::ElementRangeEmpty),
        ("(0009,\"A\",10-o-10)", DicTagError::ElementRangeEmpty),
    ]);
}

#[test]
fn groups_that_hold_no_private_elements_are_skipped() {
    // Covers: REQ-DICT-0005
    // PS3.5 §7.8.1: not 0001, 0003, 0005, 0007 or FFFF. The entries are read, then dropped.
    let dictionary = parse(
        "(0001,\"A\",01)\tUS\tA\t1\n\
         (0003,\"A\",01)\tUS\tB\t1\n\
         (0005,\"A\",1001)\tUS\tC\t1\n\
         (0007,\"A\",01)\tUS\tD\t1\n\
         (FFFF,\"A\",01)\tUS\tE\t1\n\
         (0001-o-0007,\"A\",02)\tUS\tF\t1",
    );
    assert!(dictionary.is_empty());
    for group in [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF] {
        assert!(dictionary.get("A", group, 0x01).is_none(), "{group:04X}");
    }
    assert_eq!(
        error("(0003,\"A\",01)\tQQ\tB\t1").kind,
        DicErrorKind::UnknownVr("QQ".into()),
        "the rest of the line is checked still"
    );
    // A range covering some of them covers the others alone.
    let dictionary = parse("(0001-o-FFFF,\"A\",03)\tUS\tAll\t1");
    assert_eq!(dictionary.len(), 1);
    for group in [0x0001, 0x0003, 0x0005, 0x0007, 0xFFFF, 0x0008] {
        assert!(dictionary.get("A", group, 0x03).is_none(), "{group:04X}");
    }
    for group in [0x0009, 0x7FFF, 0xFFFD] {
        assert!(dictionary.get("A", group, 0x03).is_some(), "{group:04X}");
    }
}

#[test]
fn text_in_error_leaves_the_dictionary_unchanged() {
    // Covers: REQ-DICT-0005
    let mut dictionary = parse("(0009,\"ACME 1.0\",01)\tUS\tFirst\t1");
    let found = dictionary
        .extend_from_str(
            "(0009,\"ACME 1.0\",01)\tSS\tSecond\t1\n\
             (0009,\"ACME 1.0\",02)\tSS\tOther\t1\n\
             (0009,\"ACME 1.0\",03)\tSS\tBroken",
        )
        .expect_err("malformed");
    assert_eq!(found.line, 3);
    assert_eq!(dictionary.len(), 1);
    assert_eq!(
        dictionary.get("ACME 1.0", 0x0009, 0x01).map(|e| e.keyword),
        Some("First")
    );
}

/// The DCMTK dictionaries a developer has, named by `DCMKIT_DIC_FILES` (paths separated by the
/// platform's path list separator): each must load whole. Skipped when the variable is unset,
/// as in CI, which has no DCMTK dictionary (they are not this project's to ship).
#[test]
fn dcmtk_dictionaries_named_by_the_environment_load() {
    // Covers: REQ-DICT-0005
    let Some(paths) = std::env::var_os("DCMKIT_DIC_FILES") else {
        return;
    };
    for path in std::env::split_paths(&paths) {
        let text = std::fs::read_to_string(&path).expect("a readable dictionary");
        let dictionary = DicPrivateDictionary::parse(&text)
            .unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        eprintln!("{}: {} entries", path.display(), dictionary.len());
    }
}

/// A creator as a `.dic` file may write it: no backslash, double quote, tab or line break, and
/// no trailing space.
fn creator() -> impl Strategy<Value = String> {
    "[A-Za-z0-9 ._,()-]{0,20}[A-Za-z0-9._-]"
}

/// An entry of one element: creator, odd group, block (below 10H for the two-digit form, which
/// names the offset in any block), offset, VR, VM. Half of them are drawn from few values, so
/// that entries for the same element, or the same offset in other blocks, come up.
#[derive(Debug, Clone)]
struct Element {
    creator: String,
    group: u16,
    block: u8,
    offset: u8,
    vr: Vr,
    vm: Vm,
}

fn element() -> impl Strategy<Value = Element> {
    (
        prop_oneof![
            creator(),
            prop::sample::select(vec!["A".to_owned(), "B".to_owned()])
        ],
        prop_oneof![
            // 0009 to FFFD: the odd groups that hold private data elements (PS3.5 §7.8.1).
            (0x0004u16..=0x7FFE).prop_map(|half| half * 2 + 1),
            prop::sample::select(vec![0x0009u16, 0x0011]),
        ],
        prop_oneof![any::<u8>(), prop::sample::select(vec![0x00u8, 0x10, 0x11])],
        prop_oneof![any::<u8>(), 0x00u8..2],
        prop::sample::select(Vr::ALL).prop_filter("UN gives no VR", |vr| *vr != Vr::Un),
        prop_oneof![
            (1u32..20).prop_map(Vm::fixed),
            (1u32..20, 0u32..20).prop_map(|(min, span)| Vm::range(min, min + span)),
            (1u32..5, 1u32..5).prop_map(|(min, step)| Vm::unbounded(min, step)),
        ],
    )
        .prop_map(|(creator, group, block, offset, vr, vm)| Element {
            creator,
            group,
            block,
            offset,
            vr,
            vm,
        })
}

/// `element` as a line of a `.dic` file, with the keyword `Kw<index>`.
fn line(index: usize, element: &Element) -> String {
    let Element {
        creator,
        group,
        block,
        offset,
        vr,
        vm,
    } = element;
    let tag_element = if *block < 0x10 {
        format!("{offset:02x}")
    } else {
        format!("{block:02X}{offset:02X}")
    };
    format!(
        "({group:04X},\"{creator}\",{tag_element})\t{}\tKw{index}\t{vm}\tPrivateTag",
        vr.code()
    )
}

/// The text of `elements`, a line each.
fn text(elements: &[Element]) -> Vec<String> {
    elements
        .iter()
        .enumerate()
        .map(|(index, element)| line(index, element))
        .collect()
}

/// The keyword of the entry of `elements` that a lookup of `creator`, `group` and `offset`
/// should find, in `block` or in any block: the last that covers it.
fn expected(
    elements: &[Element],
    creator: &str,
    group: u16,
    block: Option<u8>,
    offset: u8,
) -> Option<String> {
    elements
        .iter()
        .enumerate()
        .rev()
        .find(|(_, e)| {
            e.creator == creator
                && e.group == group
                && e.offset == offset
                && (e.block < 0x10 || block.is_none_or(|block| block == e.block))
        })
        .map(|(index, _)| format!("Kw{index}"))
}

proptest! {
    #![proptest_config(dcmkit_test_support::proptest_config(256, 8))]

    #[test]
    fn any_text_reads_or_fails_without_panicking(text in "(\\PC|[\t\r\n\"(),-])*") {
        // Covers: REQ-DICT-0005
        let _ = DicPrivateDictionary::parse(&text);
    }

    #[test]
    fn near_misses_read_or_fail_without_panicking(
        lines in prop::collection::vec(
            "\\(([0-9a-fA-F]{1,4}(-[ou]?-?[0-9a-fA-F]{0,4})?)?,(\"[A-Z \\\\]{0,4}\"?)?,?\
             ([0-9a-fA-F]{0,4}(-[ou]?-?[0-9a-fA-F]{0,4})?)?\\)?\t[A-Zxoplutnas]{0,3}\
             \t[a-z]{0,3}\t[0-9n-]{0,4}(\t[a-z]{0,3})?",
            0..8,
        ),
    ) {
        // Covers: REQ-DICT-0005
        let text = lines.join("\n");
        if let Ok(dictionary) = DicPrivateDictionary::parse(&text) {
            prop_assert!(dictionary.len() <= lines.len());
        }
    }

    #[test]
    fn written_entries_are_found_and_the_last_wins(
        elements in prop::collection::vec(element(), 1..24),
    ) {
        // Covers: REQ-DICT-0005
        let dictionary = DicPrivateDictionary::parse(&text(&elements).join("\r\n"))
            .expect("well-formed");
        prop_assert!(dictionary.len() <= elements.len());
        for (index, element) in elements.iter().enumerate() {
            let Element { creator, group, offset, .. } = element;
            let keyword = |entry: Option<crate::dictionary::PrivateEntry<'_>>| entry.map(|e| e.keyword.to_owned());

            let found = dictionary.get(creator, *group, *offset);
            prop_assert_eq!(keyword(found), expected(&elements, creator, *group, None, *offset));
            for block in [element.block, 0x10, 0x11, 0xFF] {
                if block < 0x10 {
                    continue;
                }
                let tag = Tag::new(*group, u16::from_be_bytes([block, *offset]));
                prop_assert_eq!(
                    keyword(dictionary.get_tag(creator, tag)),
                    expected(&elements, creator, *group, Some(block), *offset)
                );
            }
            // The entry found carries what its line gives.
            if found.is_some_and(|e| e.keyword == format!("Kw{index}")) {
                let found = found.expect("found");
                prop_assert_eq!(found.vrs, &[element.vr][..]);
                prop_assert_eq!(found.vm, Some(element.vm));
                prop_assert_eq!(found.name, "");
            }
        }
    }

    #[test]
    fn reading_in_parts_is_reading_the_whole(
        elements in prop::collection::vec(element(), 1..12),
        split in any::<prop::sample::Index>(),
    ) {
        // Covers: REQ-DICT-0005
        let text = text(&elements);
        let at = split.index(text.len() + 1);
        let whole = DicPrivateDictionary::parse(&text.join("\n")).expect("well-formed");
        let mut parts = DicPrivateDictionary::parse(&text[..at].join("\n")).expect("well-formed");
        parts.extend_from_str(&text[at..].join("\n")).expect("well-formed");
        prop_assert_eq!(whole.len(), parts.len());
        for Element { creator, group, block, offset, .. } in &elements {
            prop_assert_eq!(
                whole.get(creator, *group, *offset),
                parts.get(creator, *group, *offset)
            );
            let tag = Tag::new(*group, u16::from_be_bytes([(*block).max(0x10), *offset]));
            prop_assert_eq!(whole.get_tag(creator, tag), parts.get_tag(creator, tag));
        }
    }
}
