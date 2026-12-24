//! The UID registry: PS3.6 Annex A, Table A-1.

use crate::dictionary::generated;

/// One UID of the registry (PS3.6 Annex A, Table A-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct UidEntry {
    /// The UID value, e.g. `"1.2.840.10008.1.2.1"`.
    pub value: &'static str,
    /// The UID name as the standard writes it, e.g. `"Explicit VR Little Endian"`. Retired UIDs
    /// carry the standard's `"(Retired)"` suffix.
    pub name: &'static str,
    /// The keyword, e.g. `"ExplicitVRLittleEndian"`. Empty for the two retired SOP Classes the
    /// standard lists without one.
    pub keyword: &'static str,
    /// The UID Type column: what the UID identifies.
    pub kind: UidType,
    /// Whether the UID is retired.
    pub retired: bool,
}

impl UidEntry {
    /// Returns `true` if this UID identifies a transfer syntax.
    #[must_use]
    pub fn is_transfer_syntax(&self) -> bool {
        self.kind == UidType::TransferSyntax
    }

    /// Returns `true` if this UID identifies a SOP Class of any type: a [`UidType::SopClass`],
    /// [`UidType::StorageSopClass`] or [`UidType::ImageStorageSopClass`]. A Meta SOP Class is not
    /// one.
    ///
    /// PS3.4 §3.9 defines a Storage SOP Class as a SOP Class and an Image Storage SOP Class as a
    /// Storage SOP Class, so this is the test for "is a SOP Class", not `kind ==
    /// UidType::SopClass`.
    #[must_use]
    pub fn is_sop_class(&self) -> bool {
        matches!(
            self.kind,
            UidType::SopClass | UidType::StorageSopClass | UidType::ImageStorageSopClass
        )
    }

    /// Returns `true` if this UID identifies a Storage SOP Class, a SOP Class of the Storage
    /// Service Class (PS3.4 §3.9, Annex B): a [`UidType::StorageSopClass`] or
    /// [`UidType::ImageStorageSopClass`].
    ///
    /// The answer is the UID Type column of PS3.6 Table A-1 alone, not the UID's name.
    #[must_use]
    pub fn is_storage_sop_class(&self) -> bool {
        matches!(
            self.kind,
            UidType::StorageSopClass | UidType::ImageStorageSopClass
        )
    }

    /// Returns `true` if this UID identifies an Image Storage SOP Class, a Storage SOP Class
    /// defined by an IOD that stores an Image (PS3.4 §3.9): a [`UidType::ImageStorageSopClass`].
    #[must_use]
    pub fn is_image_storage_sop_class(&self) -> bool {
        self.kind == UidType::ImageStorageSopClass
    }
}

/// What a registered UID identifies — the `UID Type` column of PS3.6 Table A-1.
///
/// The enum is `#[non_exhaustive]`: a later edition of the standard may introduce a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum UidType {
    /// A transfer syntax (PS3.5 §10, Annex A).
    TransferSyntax,
    /// A SOP Class of no more specific type (PS3.4), e.g. Verification.
    ///
    /// A Storage SOP Class and an Image Storage SOP Class are SOP Classes too, typed
    /// [`StorageSopClass`](Self::StorageSopClass) and
    /// [`ImageStorageSopClass`](Self::ImageStorageSopClass): to ask whether a UID is a SOP Class,
    /// use [`UidEntry::is_sop_class`].
    SopClass,
    /// A Storage SOP Class of no more specific type: "a SOP Class of the Storage Class Service,
    /// which is defined in Annex B" (PS3.4 §3.9), e.g. Basic Text SR Storage. See
    /// [`UidEntry::is_storage_sop_class`].
    StorageSopClass,
    /// An Image Storage SOP Class: "a Storage SOP Class that is defined by an IOD that stores an
    /// Image" (PS3.4 §3.9), e.g. CT Image Storage. See [`UidEntry::is_image_storage_sop_class`].
    ImageStorageSopClass,
    /// A Meta SOP Class: a named group of SOP Classes, used by the print management service
    /// classes (PS3.4 Annex H).
    MetaSopClass,
    /// A well-known SOP Instance, e.g. the Printer or Storage Commitment Push Model instance.
    WellKnownSopInstance,
    /// A Service Class (PS3.4).
    ServiceClass,
    /// The DICOM Application Context Name used in association negotiation (PS3.7 Annex A).
    ApplicationContextName,
    /// A coding scheme designated by UID (PS3.16 §8).
    CodingScheme,
    /// The coding scheme whose codes are DICOM UIDs themselves (PS3.16 §8, `DCMUID`).
    DicomUidsAsCodingScheme,
    /// An Application Hosting model (PS3.19).
    ApplicationHostingModel,
    /// A mapping resource (PS3.16 §8).
    MappingResource,
    /// An LDAP object identifier of the DICOM configuration schema (PS3.15 Annex H).
    LdapOid,
    /// A synchronization frame of reference, e.g. Coordinated Universal Time (PS3.3 §C.7.4.2).
    SynchronizationFrameOfReference,
}

impl UidType {
    /// The type's name as it appears in the `UID Type` column of PS3.6 Table A-1, e.g.
    /// `"Transfer Syntax"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TransferSyntax => "Transfer Syntax",
            Self::SopClass => "SOP Class",
            Self::StorageSopClass => "Storage SOP Class",
            Self::ImageStorageSopClass => "Image Storage SOP Class",
            Self::MetaSopClass => "Meta SOP Class",
            Self::WellKnownSopInstance => "Well-known SOP Instance",
            Self::ServiceClass => "Service Class",
            Self::ApplicationContextName => "Application Context Name",
            Self::CodingScheme => "Coding Scheme",
            Self::DicomUidsAsCodingScheme => "DICOM UIDs as a Coding Scheme",
            Self::ApplicationHostingModel => "Application Hosting Model",
            Self::MappingResource => "Mapping Resource",
            Self::LdapOid => "LDAP OID",
            Self::SynchronizationFrameOfReference => "Synchronization Frame of Reference",
        }
    }
}

/// All registered UIDs, sorted by value.
#[must_use]
pub fn uid_entries() -> &'static [UidEntry] {
    &generated::UIDS
}

/// Looks up a UID by its value, e.g. `"1.2.840.10008.1.2.1"`.
///
/// The match is exact: strip the trailing NUL that pads a UI value to even length (PS3.5 §6.2)
/// before looking it up.
#[must_use]
pub fn uid(value: &str) -> Option<&'static UidEntry> {
    let table = uid_entries();
    table
        .binary_search_by_key(&value, |e| e.value)
        .ok()
        .map(|i| &table[i])
}

/// Looks up a UID by its keyword, e.g. `"ExplicitVRLittleEndian"`. Case-sensitive.
#[must_use]
pub fn uid_by_keyword(keyword: &str) -> Option<&'static UidEntry> {
    let index = &generated::UID_KEYWORD_INDEX;
    index
        .binary_search_by_key(&keyword, |(k, _)| k)
        .ok()
        .map(|i| &uid_entries()[usize::from(index[i].1)])
}

/// Looks up `value` as a transfer syntax UID: `None` if it is not registered or registered as
/// something else.
#[must_use]
pub fn transfer_syntax(value: &str) -> Option<&'static UidEntry> {
    uid(value).filter(|e| e.is_transfer_syntax())
}

/// Looks up `value` as a SOP Class UID, of any SOP Class type ([`UidEntry::is_sop_class`]):
/// `None` if it is not registered or registered as something else (a Meta SOP Class does not
/// count).
#[must_use]
pub fn sop_class(value: &str) -> Option<&'static UidEntry> {
    uid(value).filter(|e| e.is_sop_class())
}

/// All registered transfer syntaxes, in UID order.
pub fn transfer_syntaxes() -> impl Iterator<Item = &'static UidEntry> {
    uid_entries().iter().filter(|e| e.is_transfer_syntax())
}

/// All registered SOP Classes, in UID order: those of every SOP Class type
/// ([`UidEntry::is_sop_class`]).
pub fn sop_classes() -> impl Iterator<Item = &'static UidEntry> {
    uid_entries().iter().filter(|e| e.is_sop_class())
}

#[cfg(test)]
mod tests {
    use super::{
        UidEntry, UidType, sop_class, sop_classes, transfer_syntax, transfer_syntaxes, uid,
        uid_by_keyword, uid_entries,
    };
    use crate::dictionary::uids;

    #[test]
    fn looks_up_by_value() {
        // Covers: REQ-DICT-0004
        let ts = uid("1.2.840.10008.1.2.1").unwrap();
        assert_eq!(ts.name, "Explicit VR Little Endian");
        assert_eq!(ts.keyword, "ExplicitVRLittleEndian");
        assert_eq!(ts.kind, UidType::TransferSyntax);
        assert!(!ts.retired);

        let ct = uid("1.2.840.10008.5.1.4.1.1.2").unwrap();
        assert_eq!(ct.keyword, "CTImageStorage");
        assert_eq!(ct.name, "CT Image Storage");
        assert_eq!(ct.kind, UidType::ImageStorageSopClass);

        let printer = uid("1.2.840.10008.5.1.1.17").unwrap();
        assert_eq!(printer.keyword, "PrinterInstance");
        assert_eq!(printer.kind, UidType::WellKnownSopInstance);

        assert!(uid("1.2.840.10008.1.2.1\0").is_none(), "exact match only");
        assert!(uid("1.2.840.10008.1").is_none(), "a prefix is not a UID");
        assert!(uid("1.2.3.4").is_none());
    }

    #[test]
    fn retired_uids_are_flagged() {
        // Covers: REQ-DICT-0004
        let be = uid("1.2.840.10008.1.2.2").unwrap();
        assert!(be.retired);
        assert_eq!(be.keyword, "ExplicitVRBigEndian");
        assert_eq!(be.name, "Explicit VR Big Endian (Retired)");
        assert_eq!(be.kind, UidType::TransferSyntax);

        // A retired SOP Class the standard lists with neither name nor keyword.
        let blank = uid("1.2.840.10008.5.1.4.1.1.40").unwrap();
        assert!(blank.retired);
        assert_eq!(blank.keyword, "");
        assert_eq!(blank.name, "(Retired)");
        assert!(blank.is_sop_class());

        assert!(!uid("1.2.840.10008.1.2").unwrap().retired);
    }

    #[test]
    fn keyword_lookup_round_trips_every_keyword() {
        // Covers: REQ-DICT-0004
        for entry in uid_entries().iter().filter(|e| !e.keyword.is_empty()) {
            let found =
                uid_by_keyword(entry.keyword).unwrap_or_else(|| panic!("{}", entry.keyword));
            assert_eq!(found.value, entry.value);
            assert_eq!(uid(entry.value), Some(entry));
        }
        assert!(uid_by_keyword("NoSuchKeyword").is_none());
        assert!(uid_by_keyword("ctimagestorage").is_none(), "case-sensitive");
        assert_eq!(
            uid_entries()
                .iter()
                .filter(|e| e.keyword.is_empty())
                .count(),
            2,
            "the two retired SOP Classes without a keyword"
        );
    }

    #[test]
    fn every_transfer_syntax_resolves() {
        // Covers: REQ-DICT-0004
        let mut count = 0;
        for entry in transfer_syntaxes() {
            assert_eq!(transfer_syntax(entry.value), Some(entry));
            assert!(sop_class(entry.value).is_none());
            assert!(
                entry.value.starts_with("1.2.840.10008.1.2"),
                "{}",
                entry.value
            );
            count += 1;
        }
        assert!(count >= 60, "expected the full list, got {count}");
        assert!(transfer_syntaxes().any(|e| e.retired));
        assert!(transfer_syntaxes().any(|e| !e.retired));
    }

    #[test]
    fn typed_accessors_reject_other_kinds() {
        // Covers: REQ-DICT-0004
        assert!(transfer_syntax(uids::CT_IMAGE_STORAGE).is_none());
        assert!(sop_class(uids::EXPLICIT_VR_LITTLE_ENDIAN).is_none());
        assert_eq!(
            sop_class(uids::CT_IMAGE_STORAGE).map(|e| e.keyword),
            Some("CTImageStorage")
        );
        // A Meta SOP Class is not a SOP Class.
        let meta = uid(uids::BASIC_GRAYSCALE_PRINT_MANAGEMENT_META).unwrap();
        assert_eq!(meta.kind, UidType::MetaSopClass);
        assert!(sop_class(meta.value).is_none());
        assert!(sop_classes().count() > 300);
        assert!(sop_classes().all(UidEntry::is_sop_class));
    }

    #[test]
    fn sop_class_predicates_follow_the_uid_type() {
        // Covers: REQ-DICT-0004
        // (kind, is_sop_class, is_storage_sop_class, is_image_storage_sop_class)
        let cases = [
            (
                uids::CT_IMAGE_STORAGE,
                UidType::ImageStorageSopClass,
                true,
                true,
                true,
            ),
            (
                uids::BASIC_TEXT_SR_STORAGE,
                UidType::StorageSopClass,
                true,
                true,
                false,
            ),
            (uids::VERIFICATION, UidType::SopClass, true, false, false),
            (
                uids::BASIC_GRAYSCALE_PRINT_MANAGEMENT_META,
                UidType::MetaSopClass,
                false,
                false,
                false,
            ),
            (
                uids::EXPLICIT_VR_LITTLE_ENDIAN,
                UidType::TransferSyntax,
                false,
                false,
                false,
            ),
        ];
        for (value, kind, sop, storage, image) in cases {
            let entry = uid(value).unwrap();
            assert_eq!(entry.kind, kind, "{}", entry.name);
            assert_eq!(entry.is_sop_class(), sop, "{}", entry.name);
            assert_eq!(entry.is_storage_sop_class(), storage, "{}", entry.name);
            assert_eq!(entry.is_image_storage_sop_class(), image, "{}", entry.name);
            assert_eq!(sop_class(value).is_some(), sop, "{}", entry.name);
        }

        // The column, not the name, decides: Media Storage Directory Storage is typed "SOP
        // Class" in PS3.6 Table A-1.
        let dicomdir = uid(uids::MEDIA_STORAGE_DIRECTORY_STORAGE).unwrap();
        assert_eq!(dicomdir.kind, UidType::SopClass);
        assert!(dicomdir.is_sop_class() && !dicomdir.is_storage_sop_class());
    }

    #[test]
    fn sop_class_types_nest_and_count() {
        // Covers: REQ-DICT-0004
        // PS3.4 §3.9: an Image Storage SOP Class is a Storage SOP Class, which is a SOP Class.
        for entry in uid_entries() {
            if entry.is_image_storage_sop_class() {
                assert!(entry.is_storage_sop_class(), "{}", entry.name);
            }
            if entry.is_storage_sop_class() {
                assert!(entry.is_sop_class(), "{}", entry.name);
            }
        }
        // The counts of PS3.6 2026e Table A-1.
        let of_kind = |kind| uid_entries().iter().filter(|e| e.kind == kind).count();
        assert_eq!(of_kind(UidType::SopClass), 102);
        assert_eq!(of_kind(UidType::StorageSopClass), 124);
        assert_eq!(of_kind(UidType::ImageStorageSopClass), 88);
        assert_eq!(sop_classes().count(), 314);
        assert_eq!(
            sop_classes().filter(|e| e.is_storage_sop_class()).count(),
            212
        );
        assert_eq!(
            sop_classes()
                .filter(|e| e.is_image_storage_sop_class())
                .count(),
            88
        );
    }

    #[test]
    fn table_is_sorted_and_unique_by_value() {
        // Covers: REQ-DICT-0004
        let table = uid_entries();
        assert!(
            table.len() > 400,
            "expected the full registry, got {}",
            table.len()
        );
        for pair in table.windows(2) {
            assert!(
                pair[0].value < pair[1].value,
                "{} before {}",
                pair[0].value,
                pair[1].value
            );
        }
        for entry in table {
            assert!(
                entry.value.starts_with("1.2.840.10008."),
                "{} is not under the DICOM root",
                entry.value
            );
            assert_eq!(
                entry.retired,
                entry.name.ends_with("(Retired)"),
                "{}",
                entry.value
            );
        }
    }

    #[test]
    fn uid_constants_match_the_registry() {
        // Covers: REQ-DICT-0004
        assert_eq!(uids::IMPLICIT_VR_LITTLE_ENDIAN, "1.2.840.10008.1.2");
        assert_eq!(uids::EXPLICIT_VR_LITTLE_ENDIAN, "1.2.840.10008.1.2.1");
        assert_eq!(uids::EXPLICIT_VR_BIG_ENDIAN, "1.2.840.10008.1.2.2");
        assert_eq!(uids::JPEG_BASELINE8_BIT, "1.2.840.10008.1.2.4.50");
        assert_eq!(uids::JPEG2000_LOSSLESS, "1.2.840.10008.1.2.4.90");
        assert_eq!(uids::HTJ2K_LOSSLESS, "1.2.840.10008.1.2.4.201");
        assert_eq!(uids::RLE_LOSSLESS, "1.2.840.10008.1.2.5");
        assert_eq!(uids::VERIFICATION, "1.2.840.10008.1.1");
        assert_eq!(uids::CT_IMAGE_STORAGE, "1.2.840.10008.5.1.4.1.1.2");
        assert_eq!(uids::DICOM_APPLICATION_CONTEXT, "1.2.840.10008.3.1.1.1");

        // One constant per keyword, each equal to its entry's value.
        let with_keyword = uid_entries()
            .iter()
            .filter(|e| !e.keyword.is_empty())
            .count();
        assert_eq!(uids::ALL.len(), with_keyword);
        for (keyword, value) in &uids::ALL {
            let entry = uid_by_keyword(keyword).unwrap_or_else(|| panic!("{keyword}"));
            assert_eq!(*value, entry.value, "{keyword}");
        }
    }

    #[test]
    fn uid_type_names_match_the_standards_column() {
        // Covers: REQ-DICT-0004
        assert_eq!(UidType::TransferSyntax.as_str(), "Transfer Syntax");
        assert_eq!(
            UidType::WellKnownSopInstance.as_str(),
            "Well-known SOP Instance"
        );
        assert_eq!(UidType::LdapOid.as_str(), "LDAP OID");
        assert_eq!(UidType::SopClass.as_str(), "SOP Class");
        assert_eq!(UidType::StorageSopClass.as_str(), "Storage SOP Class");
        assert_eq!(
            UidType::ImageStorageSopClass.as_str(),
            "Image Storage SOP Class"
        );
    }
}
