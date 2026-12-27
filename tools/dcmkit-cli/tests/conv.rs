//! The `dcmkit conv` command: each uncompressed target byte for byte, the File Meta Information it
//! writes, `--raw`, `--sequence-length`, and failures that leave no output behind.
//!
//! The expected data sets are spelled out here from PS3.5 (§7.1.2, §7.1.3, §7.3, §7.5) rather than
//! taken from the library, and the whole output is compared with what
//! `dcmkit::parser::transcode` gives, which is what the tool promises to write.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::process::{Command, Output};

use dcmkit::core::Tag;
use dcmkit::dictionary::{tags, uids};
use dcmkit::encoding::{
    DeflateLevel, PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA, TransferSyntax,
    inflate,
};
use dcmkit::parser::{ReadOptions, WriteOptions, read_file, read_file_with, transcode};

/// Runs the built `dcmkit conv` with `args`.
fn conv(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_dcmkit"))
        .arg("conv")
        .args(args)
        .output()
        .expect("runs dcmkit conv")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A path for `name` in the tests' scratch directory, with nothing there yet.
fn scratch(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    if path.exists() {
        std::fs::remove_file(&path).expect("clears the scratch path");
    }
    path
}

/// How the elements of a data set are encoded.
#[derive(Clone, Copy, Debug)]
enum Encoding {
    /// Implicit VR Little Endian (PS3.5 §7.1.3).
    Implicit,
    /// Explicit VR Little Endian (PS3.5 §7.1.2).
    ExplicitLittle,
    /// Explicit VR Big Endian (PS3.5 §7.1.2, §7.3).
    ExplicitBig,
}

/// A sequence or item length form (PS3.5 §7.5.1, §7.5.2).
#[derive(Clone, Copy, Debug)]
enum Form {
    Defined,
    Undefined,
}

const UNDEFINED: u32 = 0xFFFF_FFFF;

impl Encoding {
    fn u16(self, value: u16) -> [u8; 2] {
        match self {
            Self::ExplicitBig => value.to_be_bytes(),
            Self::Implicit | Self::ExplicitLittle => value.to_le_bytes(),
        }
    }

    fn u32(self, value: u32) -> [u8; 4] {
        match self {
            Self::ExplicitBig => value.to_be_bytes(),
            Self::Implicit | Self::ExplicitLittle => value.to_le_bytes(),
        }
    }

    fn tag(self, tag: Tag) -> Vec<u8> {
        [self.u16(tag.group), self.u16(tag.element)].concat()
    }

    /// An element of a VR with a 16-bit length in explicit VR (PS3.5 Table 7.1-2).
    fn element(self, tag: Tag, vr: [u8; 2], value: &[u8]) -> Vec<u8> {
        let len = u16::try_from(value.len()).expect("short value");
        let mut out = self.tag(tag);
        match self {
            Self::Implicit => out.extend(self.u32(u32::from(len))),
            Self::ExplicitLittle | Self::ExplicitBig => {
                out.extend(vr);
                out.extend(self.u16(len));
            }
        }
        out.extend(value);
        out
    }

    /// A sequence of the items `items`, each already encoded with its own header.
    fn sequence(self, tag: Tag, form: Form, items: &[Vec<u8>]) -> Vec<u8> {
        let content = items.concat();
        let len = match form {
            Form::Defined => u32::try_from(content.len()).expect("short sequence"),
            Form::Undefined => UNDEFINED,
        };
        let mut out = self.tag(tag);
        if !matches!(self, Self::Implicit) {
            out.extend(b"SQ\0\0");
        }
        out.extend(self.u32(len));
        out.extend(content);
        if matches!(form, Form::Undefined) {
            out.extend(self.tag(tags::SEQUENCE_DELIMITATION_ITEM));
            out.extend(self.u32(0));
        }
        out
    }

    /// An item holding `content`.
    fn item(self, form: Form, content: &[u8]) -> Vec<u8> {
        let len = match form {
            Form::Defined => u32::try_from(content.len()).expect("short item"),
            Form::Undefined => UNDEFINED,
        };
        let mut out = self.tag(tags::ITEM);
        out.extend(self.u32(len));
        out.extend(content);
        if matches!(form, Form::Undefined) {
            out.extend(self.tag(tags::ITEM_DELIMITATION_ITEM));
            out.extend(self.u32(0));
        }
        out
    }

    /// The test data set: SOP Class and Instance UIDs, a Referenced Image Sequence of one item,
    /// Patient's Name, and Rows 512, which is binary and so swapped in big endian.
    fn dataset(self, sequence: Form, item: Form) -> Vec<u8> {
        let referenced = self.element(tags::REFERENCED_SOP_INSTANCE_UID, *b"UI", b"1.2.3.4.5\0");
        [
            self.element(tags::SOP_CLASS_UID, *b"UI", b"1.2.3\0"),
            self.element(tags::SOP_INSTANCE_UID, *b"UI", b"1.2.3.4\0"),
            self.sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                sequence,
                &[self.item(item, &referenced)],
            ),
            self.element(tags::PATIENT_NAME, *b"PN", b"DOE^JOHN"),
            self.element(tags::ROWS, *b"US", &self.u16(512)),
        ]
        .concat()
    }
}

/// The input: the test data set bare, without the Part-10 header, in Implicit VR Little Endian,
/// with an undefined-length sequence of a defined-length item, so that each `--sequence-length`
/// gives a form of its own.
fn raw_input(name: &str) -> PathBuf {
    let path = scratch(name);
    let bytes = Encoding::Implicit.dataset(Form::Undefined, Form::Defined);
    std::fs::write(&path, bytes).expect("writes the fixture");
    path
}

/// The data set of the Part-10 file `bytes`: what follows its File Meta Information group, whose
/// length (0002,0000) is the first element after the preamble and magic (PS3.10 §7.1).
fn dataset_bytes(bytes: &[u8]) -> &[u8] {
    let group_len = u32::from_le_bytes(bytes[140..144].try_into().expect("4 bytes"));
    &bytes[144 + usize::try_from(group_len).expect("fits")..]
}

/// What `transcode` makes of the file at `input`, read as `dcmkit conv --raw` reads it.
fn library_output(input: &PathBuf, to: TransferSyntax, options: WriteOptions) -> Vec<u8> {
    let bytes = std::fs::read(input).expect("reads the fixture");
    let file = read_file_with(&bytes, ReadOptions::new().with_allow_raw(true)).expect("reads");
    transcode(&file, to, options).expect("transcodes").bytes
}

/// The four targets, by the keyword `--ts` takes, with the encoding of their (inflated) data set.
const TARGETS: [(&str, TransferSyntax, Encoding); 4] = [
    (
        "ImplicitVRLittleEndian",
        TransferSyntax::ImplicitVrLittleEndian,
        Encoding::Implicit,
    ),
    (
        "ExplicitVRLittleEndian",
        TransferSyntax::ExplicitVrLittleEndian,
        Encoding::ExplicitLittle,
    ),
    (
        "ExplicitVRBigEndian",
        TransferSyntax::ExplicitVrBigEndian,
        Encoding::ExplicitBig,
    ),
    (
        "DeflatedExplicitVRLittleEndian",
        TransferSyntax::DeflatedExplicitVrLittleEndian,
        Encoding::ExplicitLittle,
    ),
];

#[test]
fn converts_to_each_uncompressed_transfer_syntax() {
    // Covers: REQ-TOOL-0003
    let input = raw_input("dcmkit-conv-cli-targets-in.dcm");
    for (keyword, syntax, encoding) in TARGETS {
        let out = scratch(&format!("dcmkit-conv-cli-targets-{keyword}.dcm"));
        let output = conv(&[
            "--raw".as_ref(),
            "--ts".as_ref(),
            keyword.as_ref(),
            input.as_os_str(),
            out.as_os_str(),
        ]);
        assert!(output.status.success(), "{keyword}: {output:?}");
        assert!(
            output.stdout.is_empty() && output.stderr.is_empty(),
            "{output:?}"
        );
        let bytes = std::fs::read(&out).expect("written");

        // A Part-10 file: zero preamble, magic, and a File Meta Information group with the
        // elements PS3.10 Table 7.1-1 requires, naming the target.
        assert_eq!(&bytes[..128], &[0; 128][..], "{keyword}");
        assert_eq!(&bytes[128..132], b"DICM", "{keyword}");
        let file = read_file(&bytes).expect("reads back");
        assert_eq!(file.meta.transfer_syntax(), Some(syntax), "{keyword}");
        let meta = |tag| {
            file.meta
                .elements()
                .get(tag)
                .and_then(|element| element.value_bytes())
                .unwrap_or_else(|| panic!("{keyword}: {tag} in the File Meta Information"))
        };
        assert_eq!(meta(tags::FILE_META_INFORMATION_VERSION), [0, 1]);
        assert_eq!(meta(tags::MEDIA_STORAGE_SOP_CLASS_UID), b"1.2.3\0");
        assert_eq!(meta(tags::MEDIA_STORAGE_SOP_INSTANCE_UID), b"1.2.3.4\0");
        assert!(!meta(tags::IMPLEMENTATION_CLASS_UID).is_empty());

        // The data set, defined lengths by default, byte for byte.
        let expected = encoding.dataset(Form::Defined, Form::Defined);
        let dataset = dataset_bytes(&bytes);
        if syntax.is_deflated() {
            let inflated = inflate(dataset, 1 << 20).expect("inflates");
            assert_eq!(inflated, expected, "{keyword}");
        } else {
            assert_eq!(dataset, expected, "{keyword}");
        }
        assert_eq!(
            bytes,
            library_output(&input, syntax, WriteOptions::new()),
            "{keyword}"
        );
    }
}

#[test]
fn converts_to_ges_private_transfer_syntax_by_uid() {
    // Covers: REQ-TOOL-0003
    // The test data set with Pixel Data of the words 0x0102 and 0x0304, held little endian in
    // Implicit VR Little Endian (PS3.5 §A.1).
    let input = scratch("dcmkit-conv-cli-ge-in.dcm");
    let mut bytes = Encoding::Implicit.dataset(Form::Defined, Form::Defined);
    bytes.extend(Encoding::Implicit.tag(tags::PIXEL_DATA));
    bytes.extend(4_u32.to_le_bytes());
    bytes.extend([0x02, 0x01, 0x04, 0x03]);
    std::fs::write(&input, bytes).expect("writes the fixture");

    let out = scratch("dcmkit-conv-cli-ge-out.dcm");
    let output = conv(&[
        "--raw".as_ref(),
        "--ts".as_ref(),
        PRIVATE_GE_IMPLICIT_VR_LITTLE_ENDIAN_BIG_ENDIAN_PIXEL_DATA.as_ref(),
        input.as_os_str(),
        out.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        output.stdout.is_empty() && output.stderr.is_empty(),
        "{output:?}"
    );
    let written = std::fs::read(&out).expect("written");
    let file = read_file(&written).expect("reads back");
    assert_eq!(
        file.meta.transfer_syntax(),
        Some(TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData)
    );
    assert_eq!(
        written,
        library_output(
            &input,
            TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData,
            WriteOptions::new()
        )
    );
    // The data set is Implicit VR Little Endian, but the Pixel Data value is big endian.
    let dataset = dataset_bytes(&written);
    assert_eq!(
        dataset,
        [
            Encoding::Implicit.dataset(Form::Defined, Form::Defined),
            [0xE0, 0x7F, 0x10, 0x00, 4, 0, 0, 0, 0x01, 0x02, 0x03, 0x04].to_vec(),
        ]
        .concat()
    );
}

#[test]
fn converts_part10_input_and_keeps_its_transfer_syntax_without_ts() {
    // Covers: REQ-TOOL-0003
    let input = raw_input("dcmkit-conv-cli-chain-in.dcm");
    let big = scratch("dcmkit-conv-cli-chain-big.dcm");
    let by_uid = format!("--ts={}", uids::EXPLICIT_VR_BIG_ENDIAN);
    let output = conv(&[
        "--raw".as_ref(),
        by_uid.as_ref(),
        input.as_os_str(),
        big.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");

    // A Part-10 input needs no --raw; without --ts it stays in its own transfer syntax.
    let same = scratch("dcmkit-conv-cli-chain-same.dcm");
    let output = conv(&[big.as_os_str(), same.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        std::fs::read(&same).expect("written"),
        std::fs::read(&big).expect("written")
    );

    // Big endian, deflated, and back to Implicit VR Little Endian: the direct conversion.
    let deflated = scratch("dcmkit-conv-cli-chain-deflated.dcm");
    let output = conv(&[
        "--ts".as_ref(),
        "deflatedexplicitvrlittleendian".as_ref(),
        big.as_os_str(),
        deflated.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let implicit = scratch("dcmkit-conv-cli-chain-implicit.dcm");
    let output = conv(&[
        "--ts".as_ref(),
        "ImplicitVRLittleEndian".as_ref(),
        deflated.as_os_str(),
        implicit.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        std::fs::read(&implicit).expect("written"),
        library_output(
            &input,
            TransferSyntax::ImplicitVrLittleEndian,
            WriteOptions::new()
        )
    );
}

#[test]
fn sequence_length_forms_show_in_the_output() {
    // Covers: REQ-TOOL-0003
    let input = raw_input("dcmkit-conv-cli-forms-in.dcm");
    // The input has an undefined-length sequence of a defined-length item.
    for (option, sequence, item) in [
        (None, Form::Defined, Form::Defined),
        (Some("defined"), Form::Defined, Form::Defined),
        (Some("undefined"), Form::Undefined, Form::Undefined),
        (Some("keep"), Form::Undefined, Form::Defined),
    ] {
        let out = scratch(&format!(
            "dcmkit-conv-cli-forms-{}.dcm",
            option.unwrap_or("default")
        ));
        let mut args: Vec<&OsStr> = vec!["--raw".as_ref(), "--ts".as_ref()];
        args.push("ExplicitVRLittleEndian".as_ref());
        let form = option.map(|option| format!("--sequence-length={option}"));
        args.extend(form.as_deref().map(OsStr::new));
        args.extend([input.as_os_str(), out.as_os_str()]);
        let output = conv(&args);
        assert!(output.status.success(), "{option:?}: {output:?}");
        let bytes = std::fs::read(&out).expect("written");
        assert_eq!(
            dataset_bytes(&bytes),
            Encoding::ExplicitLittle.dataset(sequence, item),
            "{option:?}"
        );
    }
}

#[test]
fn the_deflate_level_changes_only_deflated_output() {
    // Covers: REQ-TOOL-0003
    let input = raw_input("dcmkit-conv-cli-level-in.dcm");
    let convert = |ts: &str, level: Option<&str>| {
        let out = scratch(&format!(
            "dcmkit-conv-cli-level-{ts}-{}.dcm",
            level.unwrap_or("default")
        ));
        let mut args: Vec<&OsStr> = vec!["--raw".as_ref(), "--ts".as_ref(), ts.as_ref()];
        let level = level.map(|level| format!("--deflate-level={level}"));
        args.extend(level.as_deref().map(OsStr::new));
        args.extend([input.as_os_str(), out.as_os_str()]);
        let output = conv(&args);
        assert!(output.status.success(), "{output:?}");
        std::fs::read(&out).expect("written")
    };
    let deflated = "DeflatedExplicitVRLittleEndian";
    let (stored, best) = (convert(deflated, Some("0")), convert(deflated, Some("9")));
    assert!(best.len() < stored.len());
    let expected = Encoding::ExplicitLittle.dataset(Form::Defined, Form::Defined);
    for bytes in [&stored, &best] {
        let inflated = inflate(dataset_bytes(bytes), 1 << 20).expect("inflates");
        assert_eq!(inflated, expected);
    }
    for level in 0..=9_u8 {
        let options =
            WriteOptions::new().with_deflate_level(DeflateLevel::new(level).expect("0-9"));
        let library = library_output(
            &input,
            TransferSyntax::DeflatedExplicitVrLittleEndian,
            options,
        );
        assert_eq!(
            convert(deflated, Some(&level.to_string())),
            library,
            "level {level}"
        );
    }
    assert_eq!(convert(deflated, None), convert(deflated, Some("6")));

    // Accepted with any target, where it changes nothing.
    let explicit = "ExplicitVRLittleEndian";
    assert_eq!(convert(explicit, Some("0")), convert(explicit, None));
}

#[test]
fn a_bare_dataset_needs_raw() {
    // Covers: REQ-TOOL-0003
    let input = raw_input("dcmkit-conv-cli-raw-in.dcm");
    let out = scratch("dcmkit-conv-cli-raw-out.dcm");
    let output = conv(&[input.as_os_str(), out.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = text(&output.stderr);
    assert!(stderr.starts_with("dcmkit conv: "), "{stderr}");
    assert!(
        stderr
            .trim_end()
            .ends_with("to read a bare data set, use --raw"),
        "{stderr}"
    );
    assert!(!out.exists(), "nothing written");

    // With --raw, and no --ts, it is written in the encoding inferred for it.
    let output = conv(&["--raw".as_ref(), input.as_os_str(), out.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    let bytes = std::fs::read(&out).expect("written");
    let file = read_file(&bytes).expect("reads back");
    assert_eq!(
        file.meta.transfer_syntax(),
        Some(TransferSyntax::ImplicitVrLittleEndian)
    );
    assert_eq!(
        dataset_bytes(&bytes),
        Encoding::Implicit.dataset(Form::Defined, Form::Defined)
    );
}

#[test]
fn elements_a_stored_data_set_shall_not_hold_are_dropped_with_a_warning() {
    // Covers: REQ-TOOL-0003, REQ-PARSE-0008
    // A command element and a Transfer Syntax UID in an item: PS3.5 §7.5.1 has neither there.
    let e = Encoding::Implicit;
    let syntax = [uids::IMPLICIT_VR_LITTLE_ENDIAN.as_bytes(), b"\0"].concat();
    let referenced = e.element(tags::REFERENCED_SOP_INSTANCE_UID, *b"UI", b"1.2.3.4.5\0");
    let with_items = |item: &[u8]| {
        [
            e.element(tags::SOP_CLASS_UID, *b"UI", b"1.2.3\0"),
            e.element(tags::SOP_INSTANCE_UID, *b"UI", b"1.2.3.4\0"),
            e.sequence(
                tags::REFERENCED_IMAGE_SEQUENCE,
                Form::Defined,
                &[e.item(Form::Defined, item)],
            ),
        ]
        .concat()
    };
    let illegal = [
        e.element(tags::COMMAND_FIELD, *b"US", &e.u16(1)),
        e.element(tags::TRANSFER_SYNTAX_UID, *b"UI", &syntax),
        referenced.clone(),
    ]
    .concat();
    let input = scratch("dcmkit-conv-cli-illegal-in.dcm");
    std::fs::write(&input, with_items(&illegal)).expect("writes the fixture");
    let out = scratch("dcmkit-conv-cli-illegal-out.dcm");
    let output = conv(&["--raw".as_ref(), input.as_os_str(), out.as_os_str()]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit conv: warning: (0008,1140)[0].(0000,0100): dropped: the command group 0000 \
         belongs in a DIMSE command (PS3.5 §7.1)\n\
         dcmkit conv: warning: (0008,1140)[0].(0002,0010): dropped: group 0002 belongs in the \
         File Meta Information alone (PS3.10 §7.1)\n"
    );
    let written = std::fs::read(&out).expect("written");
    assert_eq!(dataset_bytes(&written), with_items(&referenced));
}

#[test]
fn a_value_too_long_for_explicit_vr_is_written_as_un_with_a_warning() {
    // Covers: REQ-TOOL-0003, REQ-PARSE-0010
    let e = Encoding::Implicit;
    let value = vec![b'A'; 65_536];
    let input = scratch("dcmkit-conv-cli-long-in.dcm");
    let bytes = [
        e.element(tags::SOP_CLASS_UID, *b"UI", b"1.2.3\0"),
        e.element(tags::SOP_INSTANCE_UID, *b"UI", b"1.2.3.4\0"),
        e.tag(tags::PATIENT_NAME),
        e.u32(65_536).to_vec(),
        value.clone(),
    ];
    std::fs::write(&input, bytes.concat()).expect("writes the fixture");
    let out = scratch("dcmkit-conv-cli-long-out.dcm");
    let output = conv(&[
        "--raw".as_ref(),
        "--ts".as_ref(),
        "ExplicitVRLittleEndian".as_ref(),
        input.as_os_str(),
        out.as_os_str(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(
        text(&output.stderr),
        "dcmkit conv: warning: (0010,0010): relabelled: VR PN written as UN, its value being \
         longer than 65534 bytes (PS3.5 §6.2.2)\n"
    );
    let e = Encoding::ExplicitLittle;
    let expected = [
        e.element(tags::SOP_CLASS_UID, *b"UI", b"1.2.3\0"),
        e.element(tags::SOP_INSTANCE_UID, *b"UI", b"1.2.3.4\0"),
        e.tag(tags::PATIENT_NAME),
        b"UN\0\0".to_vec(),
        e.u32(65_536).to_vec(),
        value,
    ];
    let written = std::fs::read(&out).expect("written");
    assert!(dataset_bytes(&written) == expected.concat());
}

#[test]
fn a_failed_conversion_writes_nothing() {
    // Covers: REQ-TOOL-0003
    // Without its SOP Class and Instance UIDs a data set has nothing for the File Meta
    // Information's Media Storage SOP UIDs (PS3.10 Table 7.1-1).
    let input = scratch("dcmkit-conv-cli-no-sop-in.dcm");
    let bytes = Encoding::Implicit.element(tags::PATIENT_NAME, *b"PN", b"DOE^JOHN");
    std::fs::write(&input, bytes).expect("writes the fixture");
    let out = scratch("dcmkit-conv-cli-no-sop-out.dcm");
    let output = conv(&["--raw".as_ref(), input.as_os_str(), out.as_os_str()]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        text(&output.stderr).starts_with("dcmkit conv: cannot convert "),
        "{}",
        text(&output.stderr)
    );
    assert!(!out.exists(), "nothing written");

    let missing = scratch("dcmkit-conv-cli-missing.dcm");
    let output = conv(&[missing.as_os_str(), out.as_os_str()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(text(&output.stderr).starts_with("dcmkit conv: cannot read"));
    assert!(!out.exists(), "nothing written");
}

#[test]
fn usage_errors_exit_with_status_2() {
    // Covers: REQ-TOOL-0003
    let none = conv(&[]);
    assert_eq!(none.status.code(), Some(2));
    assert!(text(&none.stderr).starts_with("usage: dcmkit conv [--raw] [--ts <name|uid>]"));

    for args in [
        &["in.dcm"][..],
        &["a.dcm", "b.dcm", "c.dcm"],
        &["--frobnicate", "a.dcm", "b.dcm"],
        &["--ts", "Morse", "a.dcm", "b.dcm"],
        &["--ts", "JPEGBaseline8Bit", "a.dcm", "b.dcm"],
        &["--ts"],
        &["--sequence-length", "sometimes", "a.dcm", "b.dcm"],
        &["--sequence-length"],
        &["--deflate-level", "10", "a.dcm", "b.dcm"],
        &["--deflate-level"],
    ] {
        let args: Vec<&OsStr> = args.iter().map(AsRef::as_ref).collect();
        let output = conv(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            text(&output.stderr).contains("usage: dcmkit conv"),
            "{args:?}"
        );
    }

    let help = conv(&["--help".as_ref()]);
    assert!(help.status.success());
    let help = text(&help.stdout);
    for option in [
        "--deflate-level 0-9",
        "--raw",
        "--ts",
        "--sequence-length keep",
        "DeflatedExplicitVRLittleEndian",
    ] {
        assert!(help.contains(option), "{option}: {help}");
    }
}
