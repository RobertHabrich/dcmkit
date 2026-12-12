# ADR 0003 — Retired storage SOP Classes without an IOD in the pinned edition

- **Status:** accepted
- **Date:** 2026-12-12
- **Issue:** #252 · **Requirement:** REQ-VAL-0002

## Context

`dcmkit_iod::iod_for_sop_class` (#45) maps the storage SOP Classes of PS3.4 2026c (Tables B.5-1,
GG.3-1, I.4-1) to the IODs of PS3.3 2026c. Files of retired storage SOP Classes still occur. The
corpus holds eight, of four classes:

| SOP Class | UID | Corpus files |
|---|---|---|
| Ultrasound Image Storage (Retired) | 1.2.840.10008.5.1.4.1.1.6 | 5 |
| Ultrasound Multi-frame Image Storage (Retired) | 1.2.840.10008.5.1.4.1.1.3 | 1 |
| Nuclear Medicine Image Storage (Retired) | 1.2.840.10008.5.1.4.1.1.5 | 1 (via (0002,0002)) |
| Hardcopy Color Image Storage SOP Class (Retired) | 1.2.840.10008.5.1.1.30 | 1 |

What the pinned edition says about them:

- PS3.4 §B.6, Table B.6-1 lists the retired Nuclear Medicine, Ultrasound, Ultrasound
  Multi-frame and X-Ray Angiographic Bi-plane Image Storage SOP Classes: they "have been retired
  and have been replaced by new Standard SOP Classes shown in Table B.5-1". For the first three a
  class of the same name stands in Table B.5-1 (1.2.840.10008.5.1.4.1.1.20, …1.1.6.1,
  …1.1.3.1); for X-Ray Angiographic Bi-plane none does. "Usage of the retired SOP Classes is
  permitted by DICOM."
- PS3.3 keeps only stubs of their IODs and modules: "Retired. See PS3.3-1993" for the Nuclear
  Medicine, Ultrasound and Ultrasound Multi-frame Image IODs (§A.5, §A.6, §A.7 module tables and
  the NM/US modules), "Retired. See PS3.3-2004" for the Hardcopy Color Image IOD and the Hardcopy
  Modules. No module row is left to validate against.
- Hardcopy Color Image Storage is not in Table B.6-1: it has no replacement either.

Before this decision the validator reported such a data set with `V0002 UnknownSopClass`, a
warning, as for a private or non-storage UID, and ran only the checks that need no IOD.
dciodvfy (dicom3tools) reports `Error - Information Object Not found` on all eight files and runs
its generic checks only. DCMTK has no IOD validator.

## Decision

1. **Reported, not validated.** A data set whose SOP Class is a retired SOP Class of the standard
   (PS3.6 Annex A marks it retired) and names no IOD of the tables gets its own finding,
   **`V0009 RetiredSopClass`**, a **warning** (clause PS3.4 §B.6), in place of `V0002`. Only the
   checks that need no IOD follow, as before. `V0002` stays for UIDs that are no SOP Class of the
   standard, or a current SOP Class that stores no composite IOD. The dictionary does not tell a
   retired storage class from a retired non-storage one, so any retired SOP Class gets `V0009`.
   - A warning, not an error: PS3.4 §B.6 permits these classes. Not information: the user must
     see that no IOD was checked.
   - The message names the replacing SOP Class of Table B.6-1 where there is one.
2. **The replacement as data.** The IOD generator (`cargo xtask codegen`) also reads PS3.4
   Table B.6-1 and pairs each retired class with the Table B.5-1 class of the same name. A
   retired class that no class of Table B.5-1 names has no replacement, and the generator lists
   it in `UNPARSED.md`; a table it cannot read, or a name two classes share, fails it. `dcmkit-iod` exposes it as
   `replacement_sop_class(uid) -> Option<&'static str>`, the UID of the replacing SOP Class;
   `iod_for_sop_class` of that UID gives its IOD.
3. **Never applied implicitly.** The validator does not validate a retired class against the
   replacement's IOD. A caller who wants a best-effort check does so explicitly, with
   `validate_against(dataset, iod)`, knowing that the replacement IOD postdates the data set.

## Consequences

- The eight corpus files expect `V0009` instead of `V0002`; nothing else in the corpus moves.
  `gdcm-CR-DCMTK-16-NonSamplePerPix.dcm` (a private DCMTK UID) keeps `V0002`.
- REQ-VAL-0002 adds the retired-class finding and cites PS3.4 §B.6.
- The pairing follows the vendored standard: a later edition that changes Table B.6-1 changes it
  through codegen alone.

## Alternatives rejected

- **Keep `V0002` for all.** No change, but a caller cannot tell a legacy object the standard
  permits from an unknown UID without parsing the message.
- **Validate against the replacement IOD automatically.** Table B.6-1 says "replaced", not
  "equivalent": the 1993 IODs had modules of their own, now retired. Validating a 1994 file
  against today's IOD reports Type 1 attributes added since, false positives on files the
  corpus holds as good (0.3 exit: no false positives on known-good files), and reads the file
  other than PS3.3 says. Hardcopy Color has no replacement at all.
- **Vendor the IODs of an older edition.** PS3.3-1993 and PS3.3-2004 exist as PDF only, not in
  the DocBook XML the generator reads; their tables would be transcribed by hand, against #45's
  "vendored unmodified, generated" rule, for eight files. Not filed as a deferral; to be revisited
  only on a downstream need.
