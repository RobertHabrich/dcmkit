# Validation requirements

The validator is a consumer of tables generated from the vendored PS3.3 and PS3.4 sources, in
the same way the dictionary is generated from PS3.6.

## REQ-VAL-0001 — IOD, module, and attribute tables
- status: implemented
- milestone: 0.3
- reference: PS3.3 Annex A (composite IOD module tables), §A.1.3, Annex C (module attribute tables), §C.7.6.16
- statement: The library shall provide, generated from the pinned PS3.3 source, every composite IOD's module list with usage (M, C, U) and each module's attribute list with tag, type (1, 1C, 2, 2C, 3), and nesting for sequence items, and, for an IOD with functional groups, its functional group macros with usage (M, C, U) and the Functional Groups Sequence they may be placed in.

## REQ-VAL-0002 — SOP Class to IOD mapping
- status: implemented
- milestone: 0.3
- reference: PS3.4 Annex B (Table B.5-1), §B.6 (Table B.6-1), Annex GG (Table GG.3-1), Annex I (Table I.4-1); PS3.6 Annex A; PS3.10 §7.1
- statement: The library shall map a SOP Class UID to the IOD it stores, for every standard storage SOP Class of the pinned edition, so that a data set can be validated against the IOD implied by its (0008,0016) SOP Class UID, or, for a Part-10 file whose data set has none, by the Media Storage SOP Class UID (0002,0002) of its File Meta Information; a Media Storage SOP Class UID that differs from the data set's SOP Class UID shall be reported. A SOP Class UID that is a retired SOP Class of the standard with no IOD in the pinned edition shall be reported as such, as a warning, naming the SOP Class that replaced it per PS3.4 Table B.6-1 where there is one, and the data set shall not be validated against any IOD.

## REQ-VAL-0003 — Attribute presence by type
- status: implemented
- milestone: 0.3
- reference: PS3.5 §7.1, §7.4 (7.4.1–7.4.5), §7.5.1, §7.8.1, §7.8.2; PS3.2 §7.3; PS3.3 §C.1.2.3; PS3.4 §B.4.1; PS3.10 §7.1
- statement: The validator shall report a Type 1 attribute that is absent or has no value (zero length, a sequence without items, or a character string of padding alone, of value delimiters alone, or for PN of component and component group delimiters alone), a Type 2 attribute that is absent, and a sequence present with zero items where it is Type 3 (PS3.5 §7.4.5) as an error, and a standard attribute at the top level of the data set that no module of the IOD lists (a Standard Extended Attribute, PS3.4 §B.4.1) as information; Type 1C and 2C attributes shall be checked when their condition is machine-evaluable and otherwise reported as unverified conditions, and a Type 1C or 2C attribute present where its machine-evaluable condition does not hold shall be reported as an error unless its condition text says it may be present otherwise, states no requirement, or another row of the IOD allows it (PS3.5 §7.4.2, §7.4.4). Where the description of an attribute in one module of the IOD says that its Type overrides the one another module gives it (PS3.3 §C.1.2.3), the overridden row neither requires, allows nor forbids the attribute. In a data set, item or File Meta Information read in part, an attribute that may be unread, by its mark or, at the top level, by the tag the caller says reading stopped before, shall not be reported as absent, a sequence or encapsulated Pixel Data that its mark says was read in part shall not be reported as empty, and a condition that what was not read decides is not evaluated. For a Part-10 file, the elements of its File Meta Information shall be checked so by their types in PS3.10 Table 7.1-1, and a file without the File Preamble and DICM Prefix of its Part-10 header shall be reported as an error. A data element of group 0002 at the top level of the data set shall be reported as an error (PS3.10 §7.1), and not as a Standard Extended Attribute; a data element of group 0000, 0002 or 0006 in a sequence item, at any depth, shall be reported as an error (PS3.5 §7.5.1); and a data element of group 0001, 0003, 0005, 0007 or FFFF, at the top level or in a sequence item at any depth, shall be reported as an error (PS3.5 §7.1, §7.8.1). Pixel Data (7FE0,0010), Float Pixel Data (7FE0,0008), Double Float Pixel Data (7FE0,0009), Waveform Data (5400,1010) or Overlay Data (60xx,3000) in an item of a private sequence, or of a standard sequence nested at any depth in one, shall be reported as an error where the SOP Class UID of the data set, or, where the data set has none, the Media Storage SOP Class UID of the file's File Meta Information, is one the standard defines, which makes the SOP Class a Standard Extended one (PS3.5 §7.8.2, PS3.2 §7.3); a private SOP Class UID, none, or one that was not read is not reported.

## REQ-VAL-0004 — VR and VM conformance
- status: implemented
- milestone: 0.3
- reference: PS3.5 §6.2, §6.2.2, §6.4, §7.8.1, §7.8.2, §8.3, Annex A; PS3.6 §6; PS3.3 §C.7.5.1, §C.7.6.3, §C.7.6.16.2.9, §C.7.6.16.2.11.1.2, §C.7.6.16.2.24.3, §C.8.2.1, §C.11.1.1.1, §C.11.2.1.1, §C.11.4.1, §C.11.5, §C.11.6.1.1, §C.11.35, §C.12.1.1.7, §C.12.1.1.7.2; PS3.10 §7.1
- statement: The validator shall report an element whose encoded VR differs from the dictionary VR (allowing the alternatives of multi-VR entries), an element of a multi-VR entry whose encoded VR is not the one the standard selects by another attribute or by the encoding of its value (Pixel Representation (0028,0103), Bits Allocated (0028,0100), Waveform Bits Allocated (5400,1004), encapsulated Pixel Data, and for the LUT Descriptor (0028,3002) of a VOI LUT the Modality LUT or rescaling applied before it) where the encoded VR is known and what selects it was read and is valid, and an element whose value multiplicity is outside the dictionary VM range, those of a Part-10 file's File Meta Information included; the values of an element encoded as UN, or with a VR that counts values as the dictionary VR does, shall be counted by the dictionary VR (PS3.5 §6.2.2). For private data elements, the definitions of the data set's Private Data Element Characteristics Sequence (0008,0300) shall count as dictionary entries; a definition the standard does not allow shall be reported, and a private sequence whose number of items is outside its definition's Private Data Element Number of Items (0008,030B) shall be reported. A VR or VM mismatch of a private data element against a private dictionary the caller gives shall be reported as a warning, a mismatch against the data set's own (0008,0300) definitions as an error. No element inside a private sequence's items, those of the standard sequences nested in them included, is reported for the VR the standard selects by another attribute: PS3.5 §7.8.2 leaves the semantics and the attribute values of standard elements there implementation dependent. Its VR still has to be one the dictionary gives.

## REQ-VAL-0005 — Value format rules per VR
- status: implemented
- milestone: 0.3
- reference: PS3.5 §6.2 Table 6.2-1, §9.1; PS3.10 §7.1
- statement: The validator shall check each value against its VR's character repertoire, maximum length, and format (including DA/TM/DT syntax, DS/IS numeric syntax, UID syntax, AE/CS/SH/LO length limits, and PN component structure), those of a Part-10 file's File Meta Information included, under the Default Character Repertoire, and shall report as an error a File Meta Information Version (0002,0001) that is present and is not two bytes or has bit 0 of its second byte clear (PS3.10 §7.1, Table 7.1-1). Text under a Specific Character Set that is not supported, or that may be unread, shall be reported as not checked.

## REQ-VAL-0006 — Enumerated values and defined terms
- status: implemented
- milestone: 0.3
- reference: PS3.5 §6.3 (Enumerated Values and Defined Terms); PS3.3 Annex C
- statement: The validator shall report a value outside the enumerated values specified for an attribute in PS3.3 as an error, and a value outside the defined terms as a warning, for every attribute whose enumerated values are machine-extractable from the pinned source.

## REQ-VAL-0007 — Structured findings
- status: implemented
- milestone: 0.3
- reference: PS3.3, PS3.5 (as cited by each rule)
- statement: Each validation finding shall carry a stable rule identifier, a severity (error, warning, info), the part of the file it is in (the data set or the File Meta Information), the tag path of the offending element within that part, a message, and the PS3.x clause the rule enforces, and shall be serializable to JSON.

## REQ-VAL-0008 — File Meta Information encoding
- status: implemented
- milestone: 0.3
- reference: PS3.10 §7.1, Table 7.1-1; PS3.5 §7.2
- statement: For a Part-10 file read from bytes, the validator shall report as an error a File Meta Information not encoded in Explicit VR Little Endian, and a File Meta Information Group Length (0002,0000) whose value is not the byte count of the group after it.

## REQ-VAL-0009 — Photometric Interpretation by transfer syntax
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2; PS3.3 §C.8.5.6.1.2, §C.8.5.6.1.16
- statement: The validator shall report as an error a standard Photometric Interpretation (0028,0004) that PS3.5 §8.2 does not allow: in native Pixel Data, one that is not encodable uncompressed; in encapsulated Pixel Data, where the transfer syntax is known, one not allowed for it; and, where the transfer syntax is known, one that the US Image Module does not allow for it in a color ultrasound image.

## REQ-VAL-0010 — Pixel Data format by transfer syntax
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2, Annex A.4
- statement: Where the transfer syntax is known to be an encapsulated one, the validator shall report as an error Pixel Data (7FE0,0010) at the top level of the data set that is not in Encapsulated Format, a sequence of items written with a defined length included, and Float Pixel Data (7FE0,0008) or Double Float Pixel Data (7FE0,0009) at the top level.
