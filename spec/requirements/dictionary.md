# Data dictionary requirements

The dictionary is **generated** from the official DICOM DocBook XML of a single, pinned edition
that is vendored in the repository; the edition is recorded in the generated crate.

## REQ-DICT-0001 — Data element registry
- status: implemented
- milestone: 0.1
- reference: PS3.6 §6 (Table 6-1)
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
