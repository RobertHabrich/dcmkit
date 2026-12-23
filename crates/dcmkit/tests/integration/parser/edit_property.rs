//! Minimal-change editing, property-tested (REQ-PARSE-0014): a random edit — replace, remove,
//! insert, at any depth, of the data set or the File Meta Information — of a real file changes
//! only the element edited and the length fields enclosing it, by exactly the change in size;
//! several edits at once change each length they share by the sum of theirs; and with no edit, or
//! an edit that changes nothing, the file comes back byte for byte.
//!
//! The files are the fuzzers' committed seeds (`fuzz/seeds/`), which cover every encoding the
//! reader handles, and the conformance corpus where its cache is found: `$CORPUS_DIR`, or else
//! `target/corpus` of this checkout. A worktree's own `target/corpus` is normally empty, and a
//! missing cache is no failure — the test then edits the seeds only, says so on stderr, and
//! passes — so the corpus is exercised only with `CORPUS_DIR` set (e.g. to the main checkout's
//! `target/corpus`) or in the checkout that holds the cache (`cargo xtask corpus fetch`). The
//! corpus harness (`cargo xtask corpus test`) edits every corpus file with the same oracle, with
//! draws seeded by each file's hash. Each file may be taken with non-conformant encodings injected
//! first: an unexpected VR, an odd value length.
//!
//! Each file is edited as a bare data set too (REQ-PARSE-0007), as `ReadOptions::allow_raw` has
//! the editor take one: without its File Preamble and `DICM` prefix, and without its File Meta
//! Information or led by it, its transfer syntax inferred by the editor or given to it. A bare
//! data set whose encoding the reader does not infer is not edited with it inferred: the editor
//! must refuse it as the reader does. Given, it is edited all the same.
//!
//! Each file is edited with its File Meta Information damaged too (REQ-DEID-0005): its Group
//! Length wrong or missing, the group in Implicit VR, or no Transfer Syntax UID, as some real
//! files have it. The editor finds the end of the group where its Group Length does not give it,
//! and edits the group as it is; the oracle finds that end on its own.
//!
//! Each of these is also drawn in GE's private transfer syntax (REQ-ENC-0017): the file transcoded
//! to it, its Pixel Data values big-endian words, so that the edit property test covers it
//! without the corpus. And a file with its File Meta Information damaged is edited as a bare data
//! set too, led by the damaged group (Implicit VR, no Group Length, no Transfer Syntax UID, or its
//! Group Length wrong), the bare form the reader and the editor find the end of as they do a
//! Part-10 file's (REQ-PARSE-0007, REQ-DEID-0005).
//!
//! An edit of a bare data set must also leave the encoding the reader infers from it as it was,
//! or be refused (`EditError::EncodingChanged`): the oracle reads the output back as the reader
//! does, and where the editor refuses, the output it would have written, which the edit of the
//! file's Part-10 twin gives. Real files seldom come to that, their first elements telling their
//! encoding by several values; small data sets of mostly empty values, which read as well in the
//! other byte order of Explicit VR, come to it in a few percent of the edits drawn.
//!
//! The check is `dcmkit-edit-oracle`'s, which does not trust the editor: it walks input and output
//! with the token reader itself, works out which length fields enclose the edit, and compares the
//! bytes.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use dcmkit::core::{Tag, Vr};
use dcmkit::dictionary::tags;
use dcmkit::encoding::{TransferSyntax, swap_word_size};
use dcmkit::object::{DataElement, Dataset, DicomFile, FileMeta};
use dcmkit::parser::{WriteOptions, read_file, transcode, write_file};
use dcmkit_edit_oracle::{
    Damage, Draw, Form, Outcome, Random, damage, is_part10, no_edit, run, run_many,
};
use proptest::prelude::*;
use proptest::sample::Index;

/// Corpus files larger than this are left out, to keep a case quick.
const MAX_CORPUS_FILE: u64 = 2 * 1024 * 1024;

// ---- The files -------------------------------------------------------------------------------

/// The committed seeds, whole: every Part-10 one.
static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds");
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}; run `cargo xtask fuzz-seeds`", dir.display()))
        .map(|entry| entry.expect("listed").path())
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|path| std::fs::read(path).expect("readable"))
        .filter(|bytes| is_part10(bytes))
        .collect()
});

/// The corpus files in the cache, if there is one, up to [`MAX_CORPUS_FILE`]; read when drawn.
static CORPUS: LazyLock<Vec<PathBuf>> = LazyLock::new(|| {
    if cfg!(miri) {
        return Vec::new();
    }
    let dir = std::env::var_os("CORPUS_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/corpus"),
        PathBuf::from,
    );
    let Ok(listing) = std::fs::read_dir(&dir) else {
        eprintln!(
            "no corpus cache at {}: editing the seeds only",
            dir.display()
        );
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = listing
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() <= MAX_CORPUS_FILE)
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
});

/// File `index` of the pool, seeds first, if it is a Part-10 file.
fn file(index: usize) -> Option<Vec<u8>> {
    let bytes = match index.checked_sub(SEEDS.len()) {
        None => SEEDS[index].clone(),
        Some(corpus) => std::fs::read(&CORPUS[corpus]).ok()?,
    };
    is_part10(&bytes).then_some(bytes)
}

/// The Part-10 file `bytes` transcoded to GE's private transfer syntax, Pixel Data values kept as
/// they are (REQ-ENC-0017); `None` if it cannot be, as an encapsulated file or a directory cannot.
fn in_ge(bytes: &[u8]) -> Option<Vec<u8>> {
    let file = read_file(bytes).ok()?;
    transcode(
        &file,
        TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData,
        WriteOptions::pass_through(),
    )
    .map(|written| written.bytes)
    .ok()
}

/// File `index` of the pool, in GE's private transfer syntax if `ge`, else as it is.
fn file_in(index: usize, ge: bool) -> Option<Vec<u8>> {
    let bytes = file(index)?;
    if ge { in_ge(&bytes) } else { Some(bytes) }
}

fn pool_len() -> usize {
    SEEDS.len() + CORPUS.len()
}

// ---- Small data sets, whose encoding an edit easily changes -----------------------------------

/// The dictionary's tags of one VR other than SQ, outside the command and File Meta groups (no
/// bare data set is taken to begin with a command element, PS3.7 §6.3), whose group and element are
/// below 0100H: real tags, of which a small data set is made. Byte-swapped, they keep their order,
/// so that elements of them with empty values read as a data set in either byte order of Explicit
/// VR (PS3.5 §7.1).
static SMALL_TAGS: LazyLock<Vec<(Tag, Vr)>> = LazyLock::new(|| {
    dcmkit::dictionary::entries()
        .iter()
        .filter(|entry| entry.vrs.len() == 1 && entry.vrs[0] != Vr::Sq)
        .filter(|entry| !matches!(entry.tag.group, 0x0000 | 0x0002))
        .filter(|entry| entry.tag.group < 0x0100 && entry.tag.element < 0x0100)
        .map(|entry| (entry.tag, entry.vrs[0]))
        .collect()
});

/// The transfer syntaxes a bare data set is inferred in (REQ-PARSE-0007).
const INFERRED: [TransferSyntax; 3] = [
    TransferSyntax::ImplicitVrLittleEndian,
    TransferSyntax::ExplicitVrLittleEndian,
    TransferSyntax::ExplicitVrBigEndian,
];

/// A Part-10 file in `INFERRED[ts % 3]` of a small data set: an element of the dictionary tag
/// scaled from each of `tags`, its value empty but for the one `filled` picks, if any. Empty
/// values read as well in the other byte order of Explicit VR: what a bare data set infers, if
/// anything, turns on the one value there is, which an edit easily removes or empties, or on an
/// element the edit inserts (REQ-PARSE-0007). `None` if it cannot be written.
fn small_file(ts: u8, tags: &[usize], filled: Option<usize>) -> Option<Vec<u8>> {
    let filled = filled.map(|filled| dcmkit_edit_oracle::index(filled, tags.len()));
    let mut dataset = Dataset::new();
    for (n, &tag) in tags.iter().enumerate() {
        let (tag, vr) = SMALL_TAGS[dcmkit_edit_oracle::index(tag, SMALL_TAGS.len())];
        // A binary value in a whole 8-byte unit, which every word size divides; text in letters.
        let value = match (filled == Some(n), swap_word_size(vr) > 1) {
            (false, _) => Vec::new(),
            (true, true) => vec![1; 8],
            (true, false) => b"AB".to_vec(),
        };
        dataset.insert(DataElement::bytes(tag, vr, value));
    }
    let mut meta = Dataset::new();
    meta.insert(DataElement::bytes(
        tags::MEDIA_STORAGE_SOP_CLASS_UID,
        Vr::Ui,
        &b"1.2.3\0"[..],
    ));
    meta.insert(DataElement::bytes(
        tags::MEDIA_STORAGE_SOP_INSTANCE_UID,
        Vr::Ui,
        &b"1.2.3.4\0"[..],
    ));
    let file = DicomFile::new(FileMeta::new(meta), dataset);
    let ts = INFERRED[usize::from(ts) % INFERRED.len()];
    write_file(&file, ts, WriteOptions::new())
        .map(|written| written.bytes)
        .ok()
}

/// A small file for [`small_file`]: up to eight elements, one value filled three times in four.
fn small() -> impl Strategy<Value = Option<Vec<u8>>> {
    (
        0u8..3,
        prop::collection::vec(any::<usize>(), 1..=8),
        prop::option::weighted(0.75, any::<usize>()),
    )
        .prop_map(|(ts, tags, filled)| small_file(ts, &tags, filled))
}

/// A drawn edit whose value is short, often empty: one that makes a value empty, or keeps it so.
fn short_draw() -> impl Strategy<Value = Draw> {
    (draw(), prop::collection::vec(any::<u8>(), 0..3))
        .prop_map(|(draw, value)| Draw { value, ..draw })
}

// ---- The properties --------------------------------------------------------------------------

/// A drawn edit; its indices are `proptest`'s `Index`, as raw `usize`s the oracle scales alike.
fn draw() -> impl Strategy<Value = Draw> {
    (
        0u8..4,
        any::<usize>(),
        prop::collection::vec(any::<u8>(), 0..Draw::VALUE_LENGTHS),
        any::<usize>(),
    )
        .prop_map(|(kind, target, value, tag)| Draw {
            kind,
            target,
            value,
            tag,
        })
}

/// A bare form of a file: without File Meta Information or led by it, its transfer syntax
/// inferred or given.
fn bare() -> impl Strategy<Value = Form> {
    (any::<bool>(), any::<bool>()).prop_map(|(keep_meta, given)| Form::Bare { keep_meta, given })
}

/// A damage of the File Meta Information: its Group Length off by a few bytes either way, or
/// none, the group in Implicit VR, or no Transfer Syntax UID.
fn damaged() -> impl Strategy<Value = Damage> {
    prop_oneof![
        (-6i8..=6)
            .prop_filter("a wrong length", |off| *off != 0)
            .prop_map(Damage::GroupLengthOff),
        Just(Damage::NoGroupLength),
        Just(Damage::Implicit),
        Just(Damage::NoTransferSyntax),
    ]
}

/// A form of a file with a damaged File Meta Information: the Part-10 file, or a bare data set led
/// by the damaged group, its transfer syntax inferred or given.
fn damaged_form() -> impl Strategy<Value = Form> {
    prop_oneof![
        Just(Form::Part10),
        any::<bool>().prop_map(|given| Form::Bare {
            keep_meta: true,
            given
        }),
    ]
}

/// Draws file `file` of the pool and an edit, runs it on the file in `form`, and checks the
/// result.
fn run_one(
    file: Index,
    form: Form,
    injected: Option<u64>,
    meta: bool,
    draw: &Draw,
) -> Result<(), TestCaseError> {
    let Some(bytes) = self::file(file.index(pool_len())) else {
        return Ok(());
    };
    run(&bytes, form, injected, meta, draw).map_err(TestCaseError::fail)?;
    Ok(())
}

fn config() -> ProptestConfig {
    // The default depends on the corpus (more cases where its files give the generators more to
    // draw from); PROPTEST_CASES raises it, Miri keeps 4.
    let default_cases = if CORPUS.is_empty() { 256 } else { 1024 };
    dcmkit_test_support::proptest_config(default_cases, 4)
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn a_random_edit_changes_only_its_element_and_the_lengths_enclosing_it(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, Form::Part10, None, false, &draw)?;
    }

    #[test]
    fn so_it_does_next_to_injected_non_conformant_encodings(
        file in any::<Index>(),
        seed in any::<u64>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, Form::Part10, Some(seed), false, &draw)?;
    }

    #[test]
    fn so_does_an_edit_of_the_file_meta_information(
        file in any::<Index>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014
        run_one(file, Form::Part10, None, true, &draw)?;
    }

    #[test]
    fn several_edits_at_once_add_up_in_the_lengths_they_share(
        file in any::<Index>(),
        injected in any::<Option<u64>>(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(draw(), 2..=4),
    ) {
        // Covers: REQ-PARSE-0014
        let Some(bytes) = self::file(file.index(pool_len())) else {
            return Ok(());
        };
        run_many(&bytes, Form::Part10, injected, meta, &draws).map_err(TestCaseError::fail)?;
    }

    #[test]
    fn so_it_does_in_a_bare_data_set(
        file in any::<Index>(),
        form in bare(),
        injected in any::<Option<u64>>(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014, REQ-PARSE-0007
        run_one(file, form, injected, false, &draw)?;
    }

    #[test]
    fn so_does_an_edit_of_the_group_0002_a_bare_data_set_begins_with_or_finds_nothing(
        file in any::<Index>(),
        form in bare(),
        draw in draw(),
    ) {
        // Covers: REQ-PARSE-0014, REQ-PARSE-0007
        run_one(file, form, None, true, &draw)?;
    }

    #[test]
    fn several_edits_of_a_bare_data_set_add_up_in_the_lengths_they_share(
        file in any::<Index>(),
        form in bare(),
        injected in any::<Option<u64>>(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(draw(), 2..=4),
    ) {
        // Covers: REQ-PARSE-0014, REQ-PARSE-0007
        let Some(bytes) = self::file(file.index(pool_len())) else {
            return Ok(());
        };
        run_many(&bytes, form, injected, meta, &draws).map_err(TestCaseError::fail)?;
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn so_it_does_in_a_file_whose_file_meta_information_is_damaged(
        file in any::<Index>(),
        ge in any::<bool>(),
        damaged in damaged(),
        form in damaged_form(),
        meta in any::<bool>(),
        draws in prop::collection::vec(draw(), 1..=3),
    ) {
        // Covers: REQ-PARSE-0014, REQ-DEID-0005, REQ-PARSE-0007, REQ-ENC-0017
        let Some(bytes) = self::file_in(file.index(pool_len()), ge) else {
            return Ok(());
        };
        // Only an intact file is damaged so.
        let Some(bytes) = damage(&bytes, damaged) else {
            return Ok(());
        };
        no_edit(&bytes, form).map_err(TestCaseError::fail)?;
        match draws.as_slice() {
            [draw] => run(&bytes, form, None, meta, draw),
            draws => run_many(&bytes, form, None, meta, draws),
        }
        .map_err(TestCaseError::fail)?;
    }

    #[test]
    fn so_it_does_in_the_private_ge_syntax(
        file in any::<Index>(),
        form in prop_oneof![Just(Form::Part10), bare()],
        injected in any::<Option<u64>>(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(draw(), 1..=4),
    ) {
        // Covers: REQ-PARSE-0014, REQ-PARSE-0007, REQ-ENC-0017
        let Some(bytes) = self::file_in(file.index(pool_len()), true) else {
            return Ok(());
        };
        match draws.as_slice() {
            [draw] => run(&bytes, form, injected, meta, draw),
            draws => run_many(&bytes, form, injected, meta, draws),
        }
        .map_err(TestCaseError::fail)?;
    }
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn an_edit_of_a_bare_data_set_is_refused_exactly_where_it_changes_the_encoding_inferred(
        file in small(),
        untold in any::<bool>(),
        form in bare(),
        meta in prop::bool::weighted(0.2),
        draws in prop::collection::vec(short_draw(), 1..=3),
    ) {
        // Covers: REQ-PARSE-0014, REQ-PARSE-0007
        // Its File Meta Information naming no transfer syntax, the data set after it is inferred
        // on its own.
        let file = if untold {
            file.and_then(|bytes| damage(&bytes, Damage::NoTransferSyntax))
        } else {
            file
        };
        let Some(bytes) = file else {
            return Ok(());
        };
        match draws.as_slice() {
            [draw] => run(&bytes, form, None, meta, draw),
            draws => run_many(&bytes, form, None, meta, draws),
        }
        .map_err(TestCaseError::fail)?;
    }
}

#[test]
fn the_generators_reach_an_edit_refused_for_the_encoding_inferred() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    // Refused in a bare data set without File Meta Information, for its first elements; and in
    // one led by group-0002 elements naming no transfer syntax, for the data set after them.
    let mut random = Random::new(254);
    let (mut first, mut after_meta) = (0, 0);
    for _ in 0..if cfg!(miri) { 8 } else { 400 } {
        let tags: Vec<usize> = (0..=random.below(8)).map(|_| random.next_usize()).collect();
        let filled = (random.below(4) != 0).then(|| random.next_usize());
        let ts = u8::try_from(random.below(3)).unwrap_or(0);
        let Some(bytes) = small_file(ts, &tags, filled) else {
            continue;
        };
        let bytes = if random.below(2) == 0 {
            damage(&bytes, Damage::NoTransferSyntax).unwrap_or(bytes)
        } else {
            bytes
        };
        let keep_meta = random.below(2) == 1;
        let form = Form::Bare {
            keep_meta,
            given: random.below(2) == 1,
        };
        let mut draw = Draw::random(&mut random);
        draw.value.truncate(random.below(3));
        match run(&bytes, form, None, false, &draw) {
            Ok(Outcome::Refused("EncodingChanged")) if keep_meta => after_meta += 1,
            Ok(Outcome::Refused("EncodingChanged")) => first += 1,
            Ok(_) => {}
            Err(problem) => panic!("{form:?}, {draw:?}: {problem}"),
        }
    }
    assert!(
        cfg!(miri) || first > 0,
        "no edit of the first elements is refused"
    );
    assert!(
        cfg!(miri) || after_meta > 0,
        "no edit after group 0002 is refused"
    );
}

#[test]
fn every_file_comes_back_byte_for_byte_without_edits() {
    // Covers: REQ-PARSE-0014, REQ-PARSE-0007
    for index in 0..pool_len() {
        for ge in [false, true] {
            let Some(bytes) = file_in(index, ge) else {
                continue;
            };
            for form in Form::ALL {
                if let Err(problem) = no_edit(&bytes, form) {
                    panic!("file {index}, GE {ge}, {form:?}: {problem}");
                }
            }
        }
    }
}

#[test]
fn the_generators_reach_the_private_ge_syntax_and_a_bare_form_led_by_a_damaged_meta() {
    // Covers: REQ-ENC-0017, REQ-DEID-0005
    let led = Form::Bare {
        keep_meta: true,
        given: false,
    };
    let mut drawn = 0;
    for index in 0..SEEDS.len() {
        let Some(bytes) = file_in(index, true) else {
            continue;
        };
        let file = read_file(&bytes).expect("reads");
        assert_eq!(
            file.meta.transfer_syntax(),
            Some(TransferSyntax::PrivateGeImplicitVrLittleEndianBigEndianPixelData)
        );
        for damaged in Damage::all(-4) {
            if let Some(damaged) = damage(&bytes, damaged) {
                no_edit(&damaged, led).expect("taken");
                drawn += 1;
            }
        }
    }
    assert!(drawn > 0, "no seed in the private syntax is damaged");
}
