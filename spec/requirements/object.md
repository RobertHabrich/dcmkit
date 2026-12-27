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
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.1.2.4, §6.1.2.5, §6.1.2.5.4; PS3.3 §C.12.1.1.2
- statement: The object model shall decode and encode multi-valued Specific Character Set values using ISO 2022 escape sequences (including ISO 2022 IR 87, IR 159, IR 149, and IR 58), switching G0/G1 designations within a value as the standard specifies and resetting at the delimiters defined for PN and multi-valued strings. Under a single-valued ISO 2022 term it shall encode no escape sequence, refusing a character the G0 and G1 in effect at the start of a value do not have (for a multi-byte term ASCII in G0, and for IR 149 and IR 58 their set in G1), since a single value allows no Code Extension (PS3.5 §6.1.2.5.4).

## REQ-OBJ-0016 — Specific Character Set: GB18030 and GBK
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.1.2.3, §6.1.2.5.4, Annex J; PS3.3 §C.12.1.1.2 Table C.12-5
- statement: The object model shall decode and encode character-string values under the single-valued Specific Character Set `GB18030` (one-, two- and four-byte codes, the supplementary planes included) and `GBK` (the one- and two-byte codes only), refusing on decoding a byte sequence that is no code of the set and on encoding a character the set cannot encode, and shall split multi-valued strings only at a 05/12 byte that is a character of its own, not at a 05/12 trail byte of a multi-byte character.

## REQ-OBJ-0009 — Nested data sets
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.5
- statement: An SQ element shall hold an ordered list of items, each an independent data set with the same interface as the top-level data set, and the object model shall support addressing an element by a path of (tag, item index) steps.

## REQ-OBJ-0010 — Encapsulated pixel data model
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.4; PS3.3 §C.7.6.3.1.8
- statement: The object model shall represent encapsulated Pixel Data as a Basic Offset Table (possibly empty) plus an ordered list of fragments, and shall provide frame boundaries when they are determinable from the Basic Offset Table, from the Extended Offset Table with its lengths, or from a one-fragment-per-frame layout. Offset tables that contradict the standard, each other, the fragments, or the Number of Frames shall be reported with a typed error.

## REQ-OBJ-0011 — Data set mutation and typed setters
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.2, §6.4, §7.1
- statement: The object model shall support inserting, replacing, and removing elements and items, with typed setters that encode values (numeric, string, date/time, person name, UID, sequences) into correctly delimited and padded value fields, using the dictionary VR when the caller does not specify one.

## REQ-OBJ-0012 — Data set rendering
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7 (informative); PS3.6 §6
- statement: The library shall provide, as public API, a human-readable rendering of a data set — one line per element with tag, VR, value length, dictionary keyword, and a value preview; sequences and items indented by nesting depth; private and unknown tags and tags of illegal groups marked; encapsulated Pixel Data as its fragment list — so that `dcmkit dump` and other consumers share one implementation.

## REQ-OBJ-0013 — DICOM JSON Model encoding
- status: implemented
- milestone: 0.1
- reference: PS3.18 Annex F (§F.2)
- statement: The library shall encode a data set as the DICOM JSON Model: one attribute object per element keyed by its tag as eight uppercase hexadecimal digits, carrying its `vr` and its values in the JSON data type PS3.18 Table F.2.3-1 maps the VR to (SV and UV as strings) — string values without their padding, the leading spaces of AE, CS, LO and SH included (PS3.5 Table 6.2-1), and, departing leniently from PS3.5 §6.2, which pads only UI with NUL, without a NUL that ends a value of any other VR and the spaces around it, in strict mode too; person names by component group, each component without its leading and trailing spaces, which PS3.5 Table 6.2-1 (PN) considers insignificant, a group of component delimiters alone being empty (PS3.5 §7.4.1), multiple values as array members with empty values as `null`, an empty element without `Value` and so an element whose values are all empty (PS3.5 §6.4; §F.2.5), where under ISO 2022 code extensions a value of escape sequences alone is empty (in strict mode only when they designate declared character sets), its escape sequences dropped, since they are not characters and go in only before the first use of a character set (PS3.5 §6.2, §6.1.2.5.3), sequences as arrays of nested objects with empty items as empty objects, private elements included — and bulk values either inline as `InlineBinary` (base64, the default) or replaced by a `BulkDataURI` the caller supplies. By default every value is still encoded — a DS or IS that is not a JSON number as a string, which §F.2.3 permits, and an element whose text cannot be decoded in its character set, or decodes only through an ISO 2022 escape sequence of a character set Specific Character Set (0008,0005) does not declare (PS3.5 §6.1.2.4, §6.1.2.5.4) and cannot be encoded back in the declared ones, or whose binary value field is not a whole number of values (§F.2.3) as VR `UN` with its whole value field as `InlineBinary`, which §F.2.2 and §F.2.7 allow, keeping its bytes but not its VR; a strict option instead fails on the first value the model cannot carry in its VR's JSON data type, whose text cannot be decoded, or that holds an escape sequence of a character set (0008,0005) does not declare, whether or not its text encodes back. A lossless option writes those elements as `InlineBinary` under their own VR, and so a text field other than UI with a value that ends with a NUL, which the `Value` form drops, and a PN field with a value whose bytes the `Value` form drops: one that ends with an empty component group (PS3.5 §6.2; §F.2.5), that has a component group of component delimiters `^` alone, which is empty (PS3.5 §7.4.1; §F.2.2 encodes the non-empty name components only), or that has a component with leading or trailing spaces other than the padding at the end of the value, which PS3.5 Table 6.2-1 considers insignificant and the `Value` form drops — while padding, the leading spaces of AE, CS, LO and SH included, is not kept — a documented departure from §F.2.2, which allows `InlineBinary` only for OB, OD, OF, OL, OV, OW and UN; strict mode takes precedence over it. Checking a value against its VR's format, repertoire, and length is validation (REQ-VAL-0005), not part of the encoding.

## REQ-OBJ-0014 — DICOMDIR directory model
- status: implemented
- milestone: 0.2
- reference: PS3.3 Annex F; PS3.10 §8
- statement: The library shall expose the directory records of a DICOMDIR as a tree by following the Offset of the First Directory Record of the Root Directory Entity, Offset of the Next Directory Record, and Offset of Referenced Lower-Level Directory Entity, giving each record's type, Referenced File ID, and referenced SOP Class, SOP Instance, and Transfer Syntax UIDs; offsets that point outside the file or at no record, cycles, and records unreachable from the root shall be reported as diagnostics alongside the records that could be resolved, not as a failure.

## REQ-OBJ-0015 — DICOM JSON Model decoding
- status: implemented
- milestone: 0.2
- reference: PS3.18 Annex F (§F.2); PS3.5 Annex A.4
- statement: The library shall decode the DICOM JSON Model into data sets, from text or, with the same results, from an `io::Read` through a buffer of bounded size (bytes that are not UTF-8 being rejected, RFC 8259 §8.1), the inverse of REQ-OBJ-0013: a JSON object as one data set and a top-level array as multiple results (§F.2.1), which from an `io::Read` may be decoded one at a time, with one result's data set held at a time; text values encoded in the Specific Character Set (0008,0005) the data set or its enclosing data set declares (§F.2.2 Note), with escape sequences of the character sets it declares only (PS3.5 §6.1.2.4), so that what REQ-OBJ-0013 writes decodes, the bulk data of LT, ST, UC and UT included, which is read as UTF-8; DS and IS values keeping their digits as written, and SV and UV exact over their full range; `InlineBinary` as the value field, encapsulated Pixel Data recognized by its item structure (PS3.5 Annex A.4); and `BulkDataURI` values resolved through a caller-supplied resolver. A document that does not conform to §F.2 — keys that are not eight-digit tags in ascending order, a Group Length or an item or delimitation tag, a value of the wrong JSON type for its VR, an empty `Value`, sequences nested deeper than 128 — is rejected with a typed error — giving the line and column of the value or key at fault and, for multiple results, the result's index — except for the forms REQ-OBJ-0013 writes for values the model cannot carry (FL and FD NaN and infinities as strings, a PN `Phonetic` group holding further `=` delimiters, and `InlineBinary` under any VR but SQ, taken as the value field without character set translation, the inverse of the lossless option and a documented departure from §F.2.2). Checking a value against its VR's format, repertoire, and length is validation (REQ-VAL-0005), not part of the decoding.
