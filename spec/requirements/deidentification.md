# De-identification requirements

## REQ-DEID-0001 — Confidentiality profile tables
- status: implemented
- milestone: 0.3
- reference: PS3.15 Annex E (Tables E.1-1, E.3.4-1 and E.3.10-1)
- statement: The attribute actions of the Basic Application Level Confidentiality Profile and of each of its options (Table E.1-1), the Content Item concept names of the Clean Structured Content Option (Table E.3.4-1), and the safe private attributes of the Retain Safe Private Option (Table E.3.10-1) shall be generated from the vendored, edition-pinned PS3.15 DocBook XML, in the same way as the data dictionary.

## REQ-DEID-0002 — Attribute-level de-identification
- status: implemented
- milestone: 0.3
- reference: PS3.15 §E.1.1, §E.2, §E.3; PS3.6 §6 (Table 6-1); PS3.10 §7.1; PS3.5 §7.1, §7.5.1
- statement: The library shall de-identify a data set by applying the Basic Profile and a caller-selected set of the options of §E.3 that act on attributes, including attributes nested in sequences and private elements; the options that alter pixel data (Clean Pixel Data, Clean Recognizable Visual Features) are out of scope; a UID replaced is written with VR UI (PS3.6), whatever VR the input encoded it with. Elements no row of Table E.1-1 vouches for and a stored data set shall not hold — of group 0002, of the command group 0000, and of the groups 0001, 0003, 0005, 0007 and FFFF — shall be removed at every depth, under every option. An attribute that Table E.1-1 does not list but that can identify the patient or lead back to an original instance shall be treated as a row of the table named as its counterpart, by a table of the library's own that covers the pinned edition; a standard attribute the pinned edition does not define shall be removed. A caller shall be able to select Table E.1-1 alone instead of both.

## REQ-DEID-0003 — Consistent replacement
- status: implemented
- milestone: 0.3
- reference: PS3.15 §E.1.1, Annex E (action code U)
- statement: Replacement identifiers and UIDs shall come from a caller-replaceable mapping (a trait with an in-memory default), so that one original value maps to the same replacement across every data set of a de-identification run, and relationships between instances (same patient, study, and series; references between instances) are preserved.

## REQ-DEID-0004 — Recording de-identification
- status: implemented
- milestone: 0.3
- reference: PS3.15 §E.1.1; PS3.3 §C.7.1.1, §C.7.6.1; PS3.16 CID 7050
- statement: A de-identified data set shall have Patient Identity Removed set to YES, and De-identification Method and De-identification Method Code Sequence describing the profile and options applied, using the codes of CID 7050; De-identification Method shall also say whether the library's own table (REQ-DEID-0002) was applied and, for a data set that holds pixel data, that the library did not examine it. The library shall tell a caller whether a data set holds pixel data, and whether it declares burned-in annotation and recognizable visual features: YES, NO or nothing.

## REQ-DEID-0005 — Defect-preserving de-identification
- status: implemented
- milestone: 0.3
- reference: PS3.15 Annex E; PS3.5 §7.1, §7.5
- statement: De-identification shall be applicable through the minimal-change edit (REQ-PARSE-0014), so that a non-conformant input keeps every defect outside the attributes the profile changes; an input the edit cannot handle shall be reported, not repaired.
