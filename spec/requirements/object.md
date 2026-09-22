# Object-model requirements

## REQ-OBJ-0001 — Data set preserves ascending tag order
- status: accepted
- milestone: 0.0
- reference: PS3.5 §7.1
- statement: A decoded data set shall present its elements in ascending tag order, matching the order required on encoding.

## REQ-OBJ-0002 — Typed access to binary numeric VRs
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2 Table 6.2-1, §7.3
- statement: The object model shall expose the values of the binary VRs (AT, FD, FL, SL, SS, SV, UL, US, UV, OD, OF, OL, OV, OW) as typed values or slices with the transfer syntax's byte order applied, treating a value field whose length is not a multiple of the VR's fixed size as an error.

## REQ-OBJ-0003 — Multi-valued character strings
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.4, §6.2
- statement: For the character-string VRs the object model shall split the value field on the backslash delimiter (5CH) into its individual values, strip the trailing padding character of the VR (SPACE, or NULL for UI), and report the value multiplicity.

## REQ-OBJ-0004 — Decimal String and Integer String parsing
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2 Table 6.2-1 (DS, IS)
- statement: The object model shall parse DS values (fixed-point or exponential notation, at most 16 bytes per value) to floating point and IS values (at most 12 bytes, within the range of a signed 32-bit integer) to integers, and expose the original text unchanged.

## REQ-OBJ-0005 — Date, Time, and Date Time parsing
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2 Table 6.2-1 (DA, TM, DT)
- statement: The object model shall parse DA (YYYYMMDD), TM (HHMMSS.FFFFFF with optional trailing components), and DT (YYYYMMDDHHMMSS.FFFFFF&ZZXX with optional trailing components and UTC offset) into structured values that preserve the precision actually present.

## REQ-OBJ-0006 — Person Name component groups and components
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2 Table 6.2-1 (PN), §6.2.1
- statement: The object model shall decompose a PN value into its alphabetic, ideographic, and phonetic component groups (delimited by "=") and each group into family, given, middle, prefix, and suffix components (delimited by "^"), tolerating omitted trailing delimiters.

## REQ-OBJ-0007 — Specific Character Set: single-byte and UTF-8
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.1.2, §6.1.2.3; PS3.3 §C.12.1.1.2
- statement: The object model shall decode character-string values to Unicode according to (0008,0005) Specific Character Set for the default repertoire (ISO_IR 6), the ISO 8859 single-byte repertoires (ISO_IR 100, 101, 109, 110, 144, 127, 126, 138, 148, 203, 166, 13), and ISO_IR 192 (UTF-8), and shall not apply character-set decoding to VRs excluded from it (AE, AS, CS, DA, DS, DT, IS, TM, UI, UR).

## REQ-OBJ-0008 — Specific Character Set: ISO 2022 code extensions
- status: draft
- milestone: 0.2
- reference: PS3.5 §6.1.2.4, §6.1.2.5; PS3.3 §C.12.1.1.2
- statement: The object model shall decode and encode multi-valued Specific Character Set values using ISO 2022 escape sequences (including ISO 2022 IR 87, IR 159, IR 149, and IR 58), switching G0/G1 designations within a value as the standard specifies and resetting at the delimiters defined for PN and multi-valued strings.

## REQ-OBJ-0009 — Nested data sets
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.5
- statement: An SQ element shall hold an ordered list of items, each an independent data set with the same interface as the top-level data set, and the object model shall support addressing an element by a path of (tag, item index) steps.

## REQ-OBJ-0010 — Encapsulated pixel data model
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.4
- statement: The object model shall represent encapsulated Pixel Data as a Basic Offset Table (possibly empty) plus an ordered list of fragments, and shall provide frame boundaries when they are determinable from the offset table or from a one-fragment-per-frame layout.

## REQ-OBJ-0011 — Data set mutation and typed setters
- status: draft
- milestone: 0.2
- reference: PS3.5 §6.2, §6.4, §7.1
- statement: The object model shall support inserting, replacing, and removing elements and items, with typed setters that encode values (numeric, string, date/time, person name, UID, sequences) into correctly delimited and padded value fields, using the dictionary VR when the caller does not specify one.
