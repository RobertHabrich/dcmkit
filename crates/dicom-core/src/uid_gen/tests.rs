use std::collections::HashSet;

use proptest::prelude::*;

use super::{MIN_SUFFIX_BITS, UidGenerator, UidRootError, mask, suffix_bits};
use crate::{Uid, UidError};

/// How many UIDs a uniqueness check generates.
const MANY: usize = if cfg!(miri) { 16 } else { 2_000 };

/// Checks that `uid` is valid per PS3.5 §9.1 (REQ-CORE-0003) by re-parsing its text.
fn assert_valid(uid: Uid) {
    assert_eq!(Uid::new(uid.as_str()), Ok(uid), "{uid}");
    assert!(uid.as_str().len() <= Uid::MAX_LEN, "{uid}");
}

/// The suffix of a UUID-derived UID, checked to be a version 4, RFC 9562 variant UUID.
fn assert_uuid_v4(uid: Uid) {
    let suffix = uid
        .as_str()
        .strip_prefix("2.25.")
        .unwrap_or_else(|| panic!("{uid} is not under 2.25"));
    assert!(suffix.len() <= 39, "{uid}");
    let value: u128 = suffix.parse().unwrap_or_else(|e| panic!("{uid}: {e}"));
    assert_eq!((value >> 76) & 0xF, 4, "version nibble of {uid}");
    assert_eq!((value >> 62) & 0b11, 0b10, "variant bits of {uid}");
}

/// The generated suffix of `uid` under `root`, as an integer.
fn suffix_value(uid: Uid, root: &str) -> u128 {
    let suffix = uid
        .as_str()
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or_else(|| panic!("{uid} is not under {root}"));
    suffix.parse().unwrap_or_else(|e| panic!("{uid}: {e}"))
}

#[test]
fn default_form_is_a_unique_uuid_derived_uid() {
    // Covers: REQ-CORE-0004
    let mut seen = HashSet::new();
    for _ in 0..MANY {
        let uid = Uid::generate().unwrap();
        assert_valid(uid);
        assert_uuid_v4(uid);
        assert!(uid.as_str().len() <= 44, "{uid}");
        assert!(seen.insert(uid), "duplicate {uid}");
    }
}

#[test]
fn root_2_25_generates_the_uuid_form() {
    // Covers: REQ-CORE-0004
    let generator = UidGenerator::new("2.25").unwrap();
    assert_eq!(generator.root().as_str(), "2.25");
    for _ in 0..MANY.min(100) {
        let uid = generator.generate().unwrap();
        assert_valid(uid);
        assert_uuid_v4(uid);
    }
}

#[test]
fn a_root_under_2_25_is_an_ordinary_root() {
    // Covers: REQ-CORE-0004
    // Only the root "2.25" itself means "the suffix is a UUID".
    let generator = UidGenerator::new("2.25.1234").unwrap();
    let uid = generator.generate().unwrap();
    assert_valid(uid);
    assert!(uid.as_str().starts_with("2.25.1234."), "{uid}");
}

#[test]
fn a_root_at_the_length_limit_fills_64_characters_at_most() {
    // Covers: REQ-CORE-0004
    let root = format!("1.{}", "2".repeat(UidGenerator::MAX_ROOT_LEN - 2));
    assert_eq!(root.len(), 34);
    let generator = UidGenerator::new(&root).unwrap();
    let mut seen = HashSet::new();
    let mut longest = 0;
    for _ in 0..MANY {
        let uid = generator.generate().unwrap();
        assert_valid(uid);
        let value = suffix_value(uid, &root);
        assert!(value < 1 << 96, "{uid}");
        longest = longest.max(uid.as_str().len());
        assert!(seen.insert(uid), "duplicate {uid}");
    }
    // A 96-bit value has 29 digits with probability about 0.87, so 2000 draws (or 16 under
    // Miri) reach the full 64 characters all but certainly.
    assert_eq!(longest, Uid::MAX_LEN);
}

#[test]
fn a_short_root_gets_128_random_bits() {
    // Covers: REQ-CORE-0004
    let generator = UidGenerator::new("1.2.3").unwrap();
    // The chance that 128 uniform 128-bit draws all stay below 2^127 is 2^-128.
    let high_bit_seen = (0..128)
        .map(|_| suffix_value(generator.generate().unwrap(), "1.2.3"))
        .any(|value| value >> 127 == 1);
    assert!(high_bit_seen);
}

#[test]
fn suffix_bits_fit_the_digits_and_never_drop_below_96() {
    // Covers: REQ-CORE-0004
    assert_eq!(suffix_bits(29), 96);
    assert_eq!(suffix_bits(30), 99);
    assert_eq!(suffix_bits(38), 126);
    assert_eq!(suffix_bits(39), 128);
    for digits in 29..=39 {
        let bits = suffix_bits(digits);
        assert!(bits >= MIN_SUFFIX_BITS, "{digits} digits: {bits} bits");
        // The largest value drawn has at most `digits` digits.
        assert!(mask(bits).to_string().len() <= digits, "{digits} digits");
    }
    assert_eq!(mask(128), u128::MAX);
    assert_eq!(mask(96), (1 << 96) - 1);
}

#[test]
fn longest_root_is_34_characters() {
    // Covers: REQ-CORE-0004
    assert_eq!(UidGenerator::MAX_ROOT_LEN, 34);
    let ok = format!("1.{}", "2".repeat(32));
    assert!(UidGenerator::new(&ok).is_ok());
    let too_long = format!("{ok}3");
    assert_eq!(
        UidGenerator::new(&too_long),
        Err(UidRootError::TooLong { len: 35, max: 34 })
    );
    // A root that is a valid UID of up to 64 characters is still too long to leave room.
    let way_too_long = format!("1.{}", "2".repeat(62));
    assert_eq!(
        UidGenerator::new(&way_too_long),
        Err(UidRootError::TooLong { len: 64, max: 34 })
    );
}

#[test]
fn invalid_roots_are_rejected() {
    // Covers: REQ-CORE-0004
    assert_eq!(
        UidGenerator::new(""),
        Err(UidRootError::Invalid(UidError::Empty))
    );
    assert_eq!(
        UidGenerator::new("1.02"),
        Err(UidRootError::Invalid(UidError::LeadingZero { offset: 2 }))
    );
    assert_eq!(
        UidGenerator::new("1.2."),
        Err(UidRootError::Invalid(UidError::EmptyComponent {
            offset: 4
        }))
    );
    assert_eq!(
        UidGenerator::new("3.1"),
        Err(UidRootError::Invalid(UidError::InvalidFirstComponent))
    );
    let sixty_five = format!("1.{}", "2".repeat(63));
    assert_eq!(
        UidGenerator::new(&sixty_five),
        Err(UidRootError::Invalid(UidError::TooLong { len: 65 }))
    );
}

#[test]
fn the_dicom_root_and_roots_under_it_are_rejected() {
    // Covers: REQ-CORE-0004
    for root in ["1.2.840.10008", "1.2.840.10008.999", "1.2.840.10008.0.1.2"] {
        assert_eq!(
            UidGenerator::new(root),
            Err(UidRootError::DicomRoot),
            "{root}"
        );
    }
    // Component-wise: these share a textual prefix, not the root's components.
    for root in ["1.2.840.100081", "1.2.840.1000", "1.2.840.100080.1"] {
        assert!(UidGenerator::new(root).is_ok(), "{root}");
    }
}

#[test]
fn errors_display() {
    assert_eq!(
        UidRootError::TooLong { len: 35, max: 34 }.to_string(),
        "UID root is 35 characters long, more than the maximum of 34"
    );
    assert_eq!(
        UidRootError::Invalid(UidError::Empty).to_string(),
        "invalid UID root: UID is empty"
    );
    let random = super::UidGenError::Random(std::io::Error::other("no entropy"));
    assert_eq!(
        random.to_string(),
        "the operating system's random number generator failed: no entropy"
    );
    assert!(std::error::Error::source(&random).is_some());
}

/// A valid `<org root>` of exactly `len` characters (`len` is 1 or at least 3): a root arc, then
/// nonzero digits, with some split into components by dots.
fn root_of_len(len: usize) -> impl Strategy<Value = String> {
    let body = len.saturating_sub(2);
    (
        0..=2u8,
        prop::collection::vec(1..=9u8, body),
        prop::collection::vec(prop::bool::weighted(0.2), body),
    )
        .prop_map(move |(arc, digits, dots)| {
            let mut root = arc.to_string();
            if len == 1 {
                return root;
            }
            root.push('.');
            for (i, (digit, dot)) in digits.iter().zip(&dots).enumerate() {
                let can_split = i > 0 && i + 1 < body && !root.ends_with('.');
                if *dot && can_split {
                    root.push('.');
                } else {
                    root.push(char::from(b'0' + digit));
                }
            }
            root
        })
}

/// A valid root of 1 or 3..=34 characters, the 34-character limit drawn often.
fn valid_root() -> impl Strategy<Value = String> {
    prop_oneof![
        1 => Just(1usize),
        6 => 3..=UidGenerator::MAX_ROOT_LEN,
        3 => Just(UidGenerator::MAX_ROOT_LEN),
    ]
    .prop_flat_map(root_of_len)
    .prop_filter("the DICOM root is rejected", |root| {
        !super::is_dicom_root(root)
    })
}

/// How many UIDs each proptest case generates.
const PER_CASE: usize = if cfg!(miri) { 4 } else { 200 };

proptest! {
    #![proptest_config(ProptestConfig::with_cases(if cfg!(miri) { 4 } else { 64 }))]

    #[test]
    fn generated_uids_under_any_valid_root_are_valid_and_unique(root in valid_root()) {
        // Covers: REQ-CORE-0004
        prop_assert!(root.len() == 1 || root.len() >= 3, "{}", root);
        prop_assert!(Uid::new(&root).is_ok(), "{}", root);
        let generator = UidGenerator::new(&root).unwrap();
        prop_assert_eq!(generator.root().as_str(), root.as_str());
        let mut seen = HashSet::new();
        for _ in 0..PER_CASE {
            let uid = generator.generate().unwrap();
            prop_assert_eq!(Uid::new(uid.as_str()), Ok(uid));
            prop_assert!(uid.as_str().len() <= Uid::MAX_LEN, "{}", uid);
            if root == "2.25" {
                assert_uuid_v4(uid);
            } else {
                // The random bits fit the room this root leaves.
                let value = suffix_value(uid, &root);
                let digits = (Uid::MAX_LEN - 1 - root.len()).min(39);
                prop_assert!(value <= mask(suffix_bits(digits)), "{}", uid);
            }
            prop_assert!(seen.insert(uid), "duplicate {}", uid);
        }
    }

    #[test]
    fn default_uids_are_valid_and_unique(_case in 0..1u8) {
        // Covers: REQ-CORE-0004
        let mut seen = HashSet::new();
        for _ in 0..PER_CASE {
            let uid = Uid::generate().unwrap();
            prop_assert_eq!(Uid::new(uid.as_str()), Ok(uid));
            assert_uuid_v4(uid);
            prop_assert!(seen.insert(uid), "duplicate {}", uid);
        }
    }

    #[test]
    fn over_long_valid_roots_are_rejected(len in UidGenerator::MAX_ROOT_LEN + 1..=Uid::MAX_LEN) {
        // Covers: REQ-CORE-0004
        let root = format!("2.{}", "7".repeat(len - 2));
        prop_assert_eq!(
            UidGenerator::new(&root),
            Err(UidRootError::TooLong { len, max: UidGenerator::MAX_ROOT_LEN })
        );
    }

    #[test]
    fn roots_under_the_dicom_root_are_rejected(rest in prop::collection::vec("0|[1-9][0-9]{0,5}", 0..4)) {
        // Covers: REQ-CORE-0004
        let mut root = "1.2.840.10008".to_owned();
        for component in rest {
            root.push('.');
            root.push_str(&component);
        }
        prop_assume!(root.len() <= Uid::MAX_LEN);
        prop_assert_eq!(UidGenerator::new(&root), Err(UidRootError::DicomRoot));
    }

    #[test]
    fn arbitrary_strings_never_panic(root in ".{0,80}") {
        // Covers: REQ-CORE-0004
        match UidGenerator::new(&root) {
            Ok(generator) => {
                let uid = generator.generate().unwrap();
                prop_assert_eq!(Uid::new(uid.as_str()), Ok(uid));
            }
            Err(UidRootError::Invalid(e)) => prop_assert_eq!(Uid::new(&root), Err(e)),
            Err(UidRootError::TooLong { len, max }) => {
                prop_assert_eq!(len, root.len());
                prop_assert!(len > max);
            }
            Err(UidRootError::DicomRoot) => prop_assert!(super::is_dicom_root(&root)),
        }
    }
}
