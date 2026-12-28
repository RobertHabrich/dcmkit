# Parser requirements

## REQ-PARSE-0001 — Part-10 preamble and DICM magic
- status: accepted
- milestone: 0.0
- reference: PS3.10 §7.1
- statement: The file reader shall accept a 128-byte preamble followed by the four-byte "DICM" magic, and reject input lacking the magic.

## REQ-PARSE-0002 — File Meta Information parsing
- status: accepted
- milestone: 0.0
- reference: PS3.10 §7.1
- statement: The file reader shall parse the File Meta Information group (0002), always encoded as Explicit VR Little Endian, including the transfer syntax UID (0002,0010).

## REQ-PARSE-0003 — Reject unsupported transfer syntaxes
- status: accepted
- milestone: 0.0
- reference: PS3.5 §10
- statement: The file reader shall reject a data set whose declared transfer syntax is not supported with a typed error, never a panic.

## REQ-PARSE-0004 — Transfer-syntax-driven data set decoding
- status: implemented
- milestone: 0.1
- reference: PS3.10 §7.1; PS3.5 §10, Annex A
- statement: The file reader shall decode the main data set according to the transfer syntax named in (0002,0010), supporting Implicit VR Little Endian, Explicit VR Little Endian, Explicit VR Big Endian, Deflated Explicit VR Little Endian, and GE's private Implicit VR Little Endian with big-endian Pixel Data (1.2.840.113619.5.2, REQ-ENC-0017); encapsulated transfer syntaxes shall be read with pixel data left as fragments.

## REQ-PARSE-0005 — Streaming element reader
- status: accepted
- milestone: 0.1
- reference: PS3.5 §7.1, §7.5, Annex A.4
- statement: The library shall provide a streaming reader that yields data-set tokens (element header and value, item start/end, sequence end, pixel-data fragment) from a byte stream without materializing the whole data set, so that arbitrarily large files and network-received data sets can be processed with bounded memory.

## REQ-PARSE-0006 — Robustness on untrusted input
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7 (structural rules)
- statement: For any input byte sequence the parser shall either produce a data set or return a typed error carrying the byte offset of the failure; it shall never panic, loop indefinitely, or allocate memory unbounded by the input size (lengths are validated against the remaining input before allocation).

## REQ-PARSE-0007 — Raw data sets without a Part-10 header
- status: implemented
- milestone: 0.1
- reference: PS3.10 §7.1 (informative: non-conformant legacy files)
- statement: The reader shall detect input lacking the 128-byte preamble and "DICM" magic and, on explicit opt-in, decode it as a bare data set, inferring the transfer syntax (implicit/explicit VR, byte order) from the first elements and reporting the inference in the result. Leading group-0002 elements are its File Meta Information, whose end and encoding are found as those of a Part-10 file's (REQ-PARSE-0017), with the same conformance warnings where it is damaged; a strict read refuses a damaged one with `ParseError::NonConformant` carrying that warning (P0304–P0306).

## REQ-PARSE-0008 — Part-10 file writer
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7.1 (Table 7.1-1); PS3.5 §6.2.2, §7.1, §7.1.3, §7.5.1
- statement: The writer shall emit a 128-byte preamble, the "DICM" magic, and a File Meta Information group encoded as Explicit VR Little Endian containing (0002,0000) group length computed from the encoded group, (0002,0001) version 00H 01H, (0002,0002) and (0002,0003) copied from the data set's SOP Class and SOP Instance UIDs, (0002,0010) the chosen transfer syntax, and (0002,0012)/(0002,0013) identifying this implementation, followed by the data set in that transfer syntax. It shall refuse a File Meta Information or data set marked, at any depth, as read in part, unless the caller clears the mark. In an Implicit VR frame (an Implicit VR data set, or the items of a UN), a value under a tag the dictionary gives SQ shall be written only when its VR is UN (or SQ) and its bytes are items in Implicit VR Little Endian, and otherwise refused with a typed error. By default it shall leave out of the data set, at any depth, the elements a stored data set shall not hold — those of group 0002, of the command group 0000, and of the groups 0001, 0003, 0005, 0007 and FFFF — and, on request, write them as they are; either way it shall report each one with its tag path and what it did with it.

## REQ-PARSE-0009 — Byte-exact round trip
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7; PS3.5 §7, §7.5, Annex A.5
- statement: Reading a conformant Part-10 file in a transfer syntax the library writes and writing it back in that transfer syntax, keeping its File Preamble, implementation identity, and the length form of each sequence and item as read, shall reproduce the original bytes exactly — for Deflated Explicit VR Little Endian, the bytes up to the data set and the inflated data set, the compressed stream being the compressor's choice.

## REQ-PARSE-0010 — Transcoding among uncompressed transfer syntaxes
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.2.2, §7.1.3, §7.3, §10, Annex A.1–A.3, A.5
- statement: The library shall convert a data set between any two of the uncompressed transfer syntaxes, converting byte order of binary VR values (including OW pixel data) and resolving VRs from the dictionary when converting from implicit to explicit VR, without altering the values. When converting from implicit to explicit VR, a value longer than 65534 bytes whose VR has a 16-bit length field there, and for which the dictionary lists no VR with a 32-bit one, shall be written with VR UN, its bytes unchanged and little endian in any target (PS3.5 §6.2.2), and reported with its tag path and the VR it had; a Private Creator Data Element, which shall not be UN, shall be refused with a typed error. A data-set Group Length (gggg,0000) is encoding metadata rather than a value: where present it shall be recomputed in the target encoding. For a conformant file that writes back byte for byte (REQ-PARSE-0009), converting from A to B and back to A shall reproduce its bytes when A is Implicit VR Little Endian or neither A nor B is, Deflated Explicit VR Little Endian compared as in REQ-PARSE-0009. Implicit VR holds no VR, so converting an explicit-VR file through it and back shall keep tags, order, and value bytes at every depth, may change only the VRs it cannot recover, the header width and sequence length form that follow from them, and shall be byte-identical from the second trip on. With the default options, the elements a stored data set shall not hold that REQ-PARSE-0008 names shall be left out, at any depth, and each reported, as REQ-PARSE-0008 says. Encapsulated input shall be refused with a typed error; a Media Storage Directory is written as REQ-PARSE-0018 says. In an Implicit VR frame (an Implicit VR target, or the items of a UN), a value under a tag the dictionary gives SQ shall be written only when its VR is UN (or SQ) and its bytes are items in Implicit VR Little Endian, and otherwise refused with a typed error.

## REQ-PARSE-0011 — Configurable implementation identity
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7.1 (Table 7.1-1); PS3.7 Annex D.3.3.2; PS3.5 §9.1, Table 6.2-1
- statement: The writer shall declare in (0002,0012)/(0002,0013) an implementation identity supplied by the caller, defaulting to the library's own, validated on construction as a UID of at most 64 characters and an SH of 1 to 16 characters of the basic G0 set without backslash; and, on request, shall instead keep the input's Implementation Class UID and Implementation Version Name, or the latter's absence, byte for byte.

## REQ-PARSE-0012 — Recovering read of malformed input
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.1, §7.5; PS3.10 §7.1
- statement: On explicit opt-in, when the reader meets a defect it shall return the data set decoded so far together with a list of diagnostics, each carrying a stable error code, the byte offset, and the tag path of the element being decoded; it shall continue past a defect confined to the value of an element whose length is known, and stop at a defect that leaves the following structure unknowable (e.g. a value length exceeding the remaining input), recording where it stopped and marking the File Meta Information and each data set and item it cut short with the tag from which on its content may be unread. The strict read of REQ-PARSE-0006 stays the default.

## REQ-PARSE-0013 — Deferred reading of bulk values
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.1, Annex A.4, Annex A.5; PS3.10 §7
- statement: The reader shall offer to leave values longer than a caller-given threshold, and the fragments of encapsulated Pixel Data, unread, except the short values that reading the rest of the data set depends on, recording each one's byte offset and length in the source so the value can be read on demand, while decoding the rest of the data set as usual; it shall also offer to stop reading before a given tag (e.g. Pixel Data), marking a data set it stopped in with the tag from which on its content may be unread. A deflated data set (PS3.5 Annex A.5) has no byte offsets in the source, so its values are read whatever the threshold.

## REQ-PARSE-0014 — Minimal-change value edit
- status: implemented
- milestone: 0.2
- reference: PS3.5 §7.1, §7.2, §7.5, Annex A.5; PS3.10 §7.1
- statement: The library shall replace, remove, or insert data elements of a read data set, at any nesting depth, and write it back such that every byte outside the changed elements is identical to the input (for a deflated data set, the inflated stream), except the lengths enclosing a change — defined-length sequences and items, and Group Length elements if present — which are adjusted by the change in size; non-conformant encodings elsewhere (e.g. odd value lengths, unexpected VRs) are preserved, and an edit that cannot meet this is refused with a typed error. An edited deflated data set is deflated again at a caller-chosen level, by default 6 (PS3.5 Annex A.5). It applies as well to a bare data set without the Part-10 header (REQ-PARSE-0007), in the transfer syntax inferred as the reader infers it or given by the caller; an edit of a bare data set after which the reader would infer another encoding for it than for the input — or, where the input inferred none and the caller gave the transfer syntax, one other than the given — is refused. Elements a stored data set shall not hold (group 0002, the command group 0000, the groups 0001, 0003, 0005, 0007 and FFFF; PS3.10 §7.1, PS3.5 §7.1, §7.5.1) are kept like any other, and each left in the output's data set is reported with its tag path.

## REQ-PARSE-0015 — DICOMDIR writing
- status: implemented
- milestone: 0.5
- reference: PS3.10 §8; PS3.3 Annex F; PS3.11
- statement: The library shall write a DICOMDIR for a set of files: assign File IDs conforming to PS3.10 (at most eight components of at most eight characters from uppercase letters, digits, and underscore), build patient, study, series, and instance-level directory records carrying the keys the Basic Directory IOD requires, compute the record offsets, and reference each file without changing its content.

## REQ-PARSE-0016 — Bounded inflation of deflated data sets
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.5; RFC 1951
- statement: When reading a Deflated Explicit VR Little Endian data set, the reader shall inflate it to at most a caller-configurable number of bytes, by default 256 MiB, and shall fail with a typed error naming the limit as soon as the inflated data set would exceed it, without allocating more than the limit plus a constant.

## REQ-PARSE-0017 — Damaged File Meta Information
- status: implemented
- milestone: 0.3
- reference: PS3.10 §7.1 (Table 7.1-1); PS3.5 §7.1
- statement: The file reader shall read a Part-10 file whose File Meta Information departs from PS3.10 §7.1 but whose end can be found, as the minimal-change edit (REQ-PARSE-0014) finds it: the group ends where its Group Length (0002,0000) says when it reads in Explicit VR Little Endian exactly up to there, and otherwise at the first element outside group 0002, read in Explicit VR Little Endian, or in Implicit VR Little Endian if its first element does not read as Explicit VR. A Group Length that does not end the group, a missing Group Length, and a group not in Explicit VR Little Endian shall each be accepted with a conformance warning naming the defect, the group kept as read; a strict read shall refuse such a file with the error it meets reading the group as long as its Group Length says, and a strict recovering read shall report the defect as a diagnostic and read on. A data set whose File Meta Information names no transfer syntax shall be read in one the caller gives, and refused without it.

## REQ-PARSE-0018 — Writing a Media Storage Directory
- status: implemented
- milestone: 0.4
- reference: PS3.3 §F.3.2.2; PS3.10 §7.1, §8.6
- statement: The file writer and transcoding shall write a Media Storage Directory (DICOMDIR) only in Explicit VR Little Endian, and refuse any other transfer syntax with a typed error. Each record offset, (0004,1200) and (0004,1202) of the data set and (0004,1400) and (0004,1420) of each directory record, shall name in the written file the same directory record it named in what was read, at that record's new position counted from the first byte of the File Preamble; an offset of zero stays zero. An offset that names no directory record read, or that is not a single 4-byte UL value, shall be refused with a typed error naming the record and the attribute.

## REQ-PARSE-0019 — US or SS under Implicit VR
- status: implemented
- milestone: 0.6
- reference: PS3.5 §7.1.3, Annex A.1; PS3.3 §C.7.6.3.1.5, §C.7.6.16.2.11.1.2, §C.11.1.1.1, §C.11.2.1.1, §C.11.4.1
- statement: When reading a data set, the library shall give an element encoded in Implicit VR, the items of a UN included, whose dictionary entry lists exactly US or SS, the VR that PS3.3 selects for it, and where PS3.3 states no other rule, SS if Pixel Representation (0028,0103) of the nearest enclosing data set that has it is 1, whether it comes before or after the element, and US otherwise or where it was not read. Value bytes and explicitly encoded VRs shall not change. Transcoding shall select by the same rule. The streaming reader (REQ-PARSE-0005) gives US.
