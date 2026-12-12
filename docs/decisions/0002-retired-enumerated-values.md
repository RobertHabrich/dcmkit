# ADR 0002 — Retired Enumerated Values stay errors (V0401)

- **Status:** accepted
- **Date:** 2026-12-12
- **Issue:** #323 · **Requirement:** REQ-VAL-0006

## Context

PS3.5 §6.3 makes a value that is none of an attribute's Enumerated Values invalid, and the
validator reports it as `V0401`, an error. PS3.3 also lists, in prose, values that *were*
Enumerated Values and have been retired. In PS3.3 2026c, the notes under Directory Record Type
(0004,1430) in Table F.3-3 (§F.3.2.2) say that:

- PRINT QUEUE, FILM SESSION, FILM BOX and IMAGE BOX "were previously defined. They have been
  retired. See PS3.3-1998";
- OVERLAY, MODALITY LUT, VOI LUT, CURVE, TOPIC, VISIT, RESULTS, INTERPRETATION, STUDY COMPONENT
  and STORED PRINT were retired in PS3.3-2004, as was MRDR;
- HL7 STRUC DOC was retired in PS3.3-2018b.

The corpus DICOMDIR `gdcm/dicomdir_Pms_WithVisit_WithPrivate_WithStudyComponents` has VISIT
and STUDY COMPONENT records, and gets two `V0401` errors for them.

That is the only attribute in 2026c whose retired values are Enumerated Values. The other retired
values of PS3.3 raise no finding, or must not be relaxed:

- retired Defined Terms ("Retired Defined Terms" of Modality, §C.7.3.1.1.1; HSV, ARGB and CMYK
  of Photometric Interpretation, §C.7.6.3.1.2) are among the Defined Terms of the tables;
- values the standard says "shall never be present" (FFFFH of File-set Consistency Flag
  (0004,1212), 0000H of Record In-use Flag (0004,1410)) are forbidden, not retired.

Retired *elements* are treated leniently: `V0205`, a warning, by validator policy.

dciodvfy (dicom3tools 20261125) reports the retired values as errors. On this file rewritten in
tag order (`dcmkit conv`), `dciodvfy -new` prints `Error - … DirectoryRecordType(0004,1430)[1]> -
Unrecognized enumerated value = <VISIT>`, and the same for STUDY COMPONENT.

## Decision

1. A retired Enumerated Value is none of the attribute's Enumerated Values, and stays `V0401`,
   an error: PS3.5 §6.3 read literally, in agreement with dciodvfy.
2. The tables (`dcmkit-iod`) do not record retired values; no rule of its own is added.
3. REQ-VAL-0006 is unchanged.

## Consequences

- The corpus expectations do not change: the two `V0401` of
  `gdcm/dicomdir_Pms_WithVisit_WithPrivate_WithStudyComponents` stay, with the note in
  `corpus-enums.tsv` that the values are retired.
- The validator keeps a difference between retired elements (`V0205`, a warning) and retired
  values (`V0401`, an error). A retired element's value is still read as the standard defined it;
  a retired value no longer has a meaning in the current edition.

## Alternatives rejected

- **A warning of its own (`V0403`), with the retired values read from the notes by codegen.**
  It was implemented and passed the gate, then dropped: it departs from PS3.5 §6.3 and from
  dciodvfy for one attribute of one corpus file.
- **A list of retired values in the validator.** A workaround: not derived from the pinned edition,
  it drifts at the next one.
