# ADR 0006 — The UID types follow PS3.6 Table A-1, the Storage SOP Classes included

- **Status:** accepted
- **Date:** 2026-12-13
- **Issue:** #528 · **Requirement:** REQ-DICT-0004

## Context

`UidType` is the UID Type column of PS3.6 Table A-1, one variant per value, and `as_str()` gives
the value back. Up to 2026c the column typed 314 UIDs "SOP Class". PS3.6 2026e (CP 2588) splits
them: 124 are now "Storage SOP Class", 88 "Image Storage SOP Class", 102 stay "SOP Class". PS3.4
2026e §3 defines the two new types as nested, not as kinds apart from a SOP Class:

- a *Storage SOP Class* is "a SOP Class of the Storage Class Service, which is defined in Annex B";
- an *Image Storage SOP Class* is "a Storage SOP Class that is defined by an IOD that stores an
  Image".

The column is the standard's own classification, not one a name implies: Media Storage Directory
Storage (1.2.840.10008.1.3.10), Stored Print Storage (retired) and RT Beams Delivery Instruction
Storage - Trial (retired) are typed "SOP Class" in 2026e.

The bump to 2026e (#521) kept the library as it was: codegen read both new values as "SOP Class"
(`UID_TYPE_ALIASES`), so the split was invisible, to callers and to `cargo xtask standard diff`
alike. In the repository, `UidEntry::is_sop_class`, `sop_class()`, `sop_classes()`, the
validator's registered-SOP-Class test (behind V0002, V0004, V0009) and two `dcmkit-iod` tests
depend on `UidType::SopClass`. The library is unreleased (0.0.0).

## Decision

1. **`UidType` mirrors the column.** It gains `StorageSopClass` ("Storage SOP Class") and
   `ImageStorageSopClass` ("Image Storage SOP Class"); `kind` is the column's value and
   `as_str()` gives it back. Codegen drops the alias and refuses an unknown type as before.
2. **The nesting is stated once, by predicates on `UidEntry`** (PS3.4 §3):
   - `is_sop_class()`: any of the three types; Meta SOP Classes stay out, as now;
   - `is_storage_sop_class()`: Storage or Image Storage SOP Class;
   - `is_image_storage_sop_class()`: Image Storage SOP Class.

   `sop_class()` and `sop_classes()` keep covering every SOP Class, so they still find all 314.
3. **Code asks the predicates, never `kind == UidType::SopClass`.** The doc of
   `UidType::SopClass` says that it is a SOP Class of no more specific type, and points to
   `is_sop_class()`. The repository's callers switch to the predicates.
4. **Whether a UID is a storage SOP Class comes from Table A-1 alone.** The library does not
   derive it from the name or from PS3.4 Annex B; a difference between them is the standard's,
   reported upstream, not patched here.
5. **`cargo xtask standard diff` compares the column as the standard writes it,** so a bump that
   retypes a UID shows the change.

## Consequences

- A caller that tests `kind == UidType::SopClass` no longer matches the 212 storage SOP Classes:
  a breaking change of the dictionary, released with the next version and named in its notes.
  `is_sop_class()` and `sop_class()` keep their meaning.
- The validator's findings do not change: it asks `is_sop_class()`, which covers the same 314
  UIDs as before.
- A future type of the column (a further split) gets its variant the same way, under this ADR.

## Alternatives rejected

- **Keep `kind` coarse and add the storage level as a field of `UidEntry`.** Nothing matching on
  `kind` changes meaning, but `kind` stops being the column, and codegen keeps translating the
  standard instead of mirroring it.
- **Keep the alias.** A workaround: it hides the standard's classification from callers and from
  the review of every later bump.
