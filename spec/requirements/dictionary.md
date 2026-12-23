# Data dictionary requirements

The dictionary is **generated** from the official DICOM DocBook XML of a single, pinned edition
that is vendored in the repository; the edition is recorded in the generated tables.

## REQ-DICT-0001 — Data element registry
- status: implemented
- milestone: 0.1
- reference: PS3.6 §6 (Table 6-1), §9 (Table 9-1)
- statement: The dictionary shall provide, for every data element of the pinned edition, its tag, keyword, name, VR (including the multi-VR entries such as US or SS and OB or OW), VM, and retired flag, generated reproducibly from the vendored PS3.6 source with the edition identifier exposed at run time.

## REQ-DICT-0002 — Repeating-group tags
- status: implemented
- milestone: 0.1
- reference: PS3.6 §6 (Table 6-1 note on "xx"); PS3.5 §7.6
- statement: Dictionary lookup shall resolve tags in the repeating groups (e.g. (60xx,3000) overlay data, (50xx,xxxx) curve data) by matching the "xx" placeholders against the ranges defined in the standard.

## REQ-DICT-0003 — File Meta and Directory structuring elements
- status: implemented
- milestone: 0.1
- reference: PS3.6 §7 (Table 7-1), §8 (Table 8-1)
- statement: The dictionary shall include the File Meta Information elements (group 0002) and the Directory structuring elements (group 0004) with the same fields as the data element registry.

## REQ-DICT-0004 — UID registry
- status: implemented
- milestone: 0.1
- reference: PS3.6 Annex A (Table A-1)
- statement: The dictionary shall provide, for every UID of the pinned edition, its value, name, keyword, UID type (Transfer Syntax, SOP Class, Well-known SOP Instance, …), and retired flag, and shall provide lookups by value and by keyword.

## REQ-DICT-0005 — Private dictionary from DCMTK's dictionary format
- status: implemented
- milestone: 0.3
- reference: PS3.5 §7.8, §7.8.1; PS3.6 §6 (VM notation); the file format is DCMTK's data dictionary format (`.dic`), an interoperability format, not part of the standard
- statement: The dictionary shall read a private dictionary from text in DCMTK's data dictionary format — entries of tab-separated Tag, VR, Name, VM and optional Version, the Tag naming a group or a range of odd groups, a private creator, and an offset (in any block the creator reserves), an element (in its block alone), or a range of them — into a private dictionary keyed by private creator, odd group, and offset or element, mapping DCMTK's pseudo-VRs to the VRs they stand for, skipping entries of public data elements (a Tag without a private creator, which shall still have the shape of a tag) and, once checked, entries in the groups that hold no private data elements (0001, 0003, 0005, 0007, FFFF), an entry read later replacing an earlier one for the same element, whether from the same text or text read later; and it shall report a malformed line as a typed error carrying its 1-based line number, adding none of that text's entries.

## REQ-DICT-0006 — Command elements
- status: implemented
- milestone: 0.4
- reference: PS3.7 Annex E (Tables E.1-1, E.2-1)
- statement: The dictionary shall include the command elements (group 0000), the retired ones included, with the same fields as the data element registry.
