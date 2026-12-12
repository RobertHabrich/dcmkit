# ADR 0005 — Findings from a caller's private dictionary are warnings (V0209)

- **Status:** accepted
- **Date:** 2026-12-12
- **Issue:** #434 · **Requirement:** REQ-VAL-0004

## Context

Since #423 the validator checks the VR and VM of private data elements against a private
dictionary the caller gives (`ValidateOptions::with_private_dictionary`, `dcmkit validate
--private-dictionary FILE`, DCMTK's `.dic` format), and since #433 against the data set's own
Private Data Element Characteristics Sequence (0008,0300) (PS3.3 §C.12.1.1.7). Both report a
mismatch as `V0201` to `V0203`, errors, as for a standard element.

The two sources are not alike. PS3.5 §7.8.1 leaves the meaning of a private data element to the
implementer that reserved its block. A definition in (0008,0300) is that implementer's own
statement in the file, which the standard asks it to make correctly. A dictionary the caller
gives is a third party's description of what one vendor wrote in some versions of some products:
no part of the standard, and not necessarily of the version that wrote the file.

With DCMTK 3.7.0's `private.dic`, 40 of the 475 corpus files gain 258 private findings at main
`384add5` (213 `V0202`, 39 `V0201`, 6 `V0203`). Triaged by hand:

- about 228 are inaccuracies of the dictionary or differences between vendor versions: 188 come
  from GE's `GEMS_PARM_01` block (group 0043) in 11 CT files, where the dictionary gives one fixed
  VM (4, 3, 5, 6) and the files hold another count; others are Siemens and Philips list elements of
  dictionary VM 1 holding 2 to 16 values, signed against unsigned VRs (SS/US, SL/UL), LO against LT,
  an `ELSCINT1` block in a Marconi file, and 2-byte values of an ACR-NEMA Siemens file where the
  dictionary gives UL;
- about 29, in 4 files, are defects of the file: a converter wrote private elements as OB where
  their VR is known (DS, IS, CS, LO, UL, SQ) instead of as UN (PS3.5 §6.2.2), and one wrote the
  Siemens CSA headers as OW.

The validator already treats a non-normative source of VRs and VMs as a warning: `V0205`
(`RetiredMismatch`), because PS3.6 §6 gives those of the retired ACR-NEMA elements as a
recommendation only.

## Decision

1. A VR or VM mismatch against an entry of a private dictionary the caller gives is reported as
   a rule of its own, `V0209` (`Rule::PrivateDictionaryMismatch`), a **warning**. It covers what
   `V0201` and `V0202` would report against that entry, and a value length that is no whole number
   of values only where the values are counted by the entry's VR, not by the VR the element is
   encoded with (an element encoded as UN, or read as UN under Implicit VR).
2. A mismatch against a definition of the data set's own (0008,0300) stays `V0201` to `V0203`,
   errors: it is the file's own statement.
3. What does not depend on the dictionary keeps its rule: a binary value of the encoded VR that is
   no whole number of values stays `V0203`; a known private element encoded as UN stays `V0204`,
   information; a Private Creator stays checked as LO, VM 1 (PS3.5 §7.8.1).
4. REQ-VAL-0004 says so: a mismatch against a caller's private dictionary is a warning.

## Consequences

- A caller matching `Rule::VrMismatch` or `Rule::VmMismatch` for a private element checked
  against its own dictionary now gets `Rule::PrivateDictionaryMismatch`: a breaking change of the
  validator's findings, released with 0.3.
- The genuine defects among them are reported as warnings too, but still reported, with the
  dictionary's VR or VM in the message.
- The corpus expectations do not change: the corpus runs without a private dictionary. The policy
  is covered by unit tests with a small `.dic` text.

## Alternatives rejected

- **Document the mismatches as expected, keep them errors.** A deferral: every user of DCMTK's
  dictionary keeps seeing errors that are mostly not defects of the file.
- **A switch per dictionary entry, or a correcting overlay dictionary** (the later entry already
  wins, #423). It moves the triage to every user and leaves the dictionary's mismatches errors out
  of the box; the overlay stays available for a caller who wants a corrected entry.
- **A severity option.** One more option for a policy the validator can state once.
