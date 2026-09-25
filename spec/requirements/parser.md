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
- statement: The file reader shall decode the main data set according to the transfer syntax named in (0002,0010), supporting Implicit VR Little Endian, Explicit VR Little Endian, Explicit VR Big Endian, and Deflated Explicit VR Little Endian; encapsulated transfer syntaxes shall be read with pixel data left as fragments.

## REQ-PARSE-0005 — Streaming element reader
- status: accepted
- milestone: 0.1
- reference: PS3.5 §7.1, §7.5, Annex A.4
- statement: The library shall provide a streaming reader that yields data-set tokens (element header and value, item start/end, sequence end, pixel-data fragment) from a byte stream without materializing the whole data set, so that arbitrarily large files and network-received data sets can be processed with bounded memory.

## REQ-PARSE-0006 — Robustness on untrusted input
- status: draft
- milestone: 0.1
- reference: PS3.5 §7 (structural rules)
- statement: For any input byte sequence the parser shall either produce a data set or return a typed error carrying the byte offset of the failure; it shall never panic, loop indefinitely, or allocate memory unbounded by the input size (lengths are validated against the remaining input before allocation).

## REQ-PARSE-0007 — Raw data sets without a Part-10 header
- status: implemented
- milestone: 0.1
- reference: PS3.10 §7.1 (informative: non-conformant legacy files)
- statement: The reader shall detect input lacking the 128-byte preamble and "DICM" magic and, on explicit opt-in, decode it as a bare data set, inferring the transfer syntax (implicit/explicit VR, byte order) from the first elements and reporting the inference in the result.

## REQ-PARSE-0008 — Part-10 file writer
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7.1 (Table 7.1-1)
- statement: The writer shall emit a 128-byte preamble, the "DICM" magic, and a File Meta Information group encoded as Explicit VR Little Endian containing (0002,0000) group length computed from the encoded group, (0002,0001) version 00H 01H, (0002,0002) and (0002,0003) copied from the data set's SOP Class and SOP Instance UIDs, (0002,0010) the chosen transfer syntax, and (0002,0012)/(0002,0013) identifying this implementation, followed by the data set in that transfer syntax.

## REQ-PARSE-0009 — Byte-exact round trip
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7; PS3.5 §7, §7.5, Annex A.5
- statement: Reading a conformant Part-10 file in a transfer syntax the library writes and writing it back in that transfer syntax, keeping its File Preamble, implementation identity, and the length form of each sequence and item as read, shall reproduce the original bytes exactly — for Deflated Explicit VR Little Endian, the bytes up to the data set and the inflated data set, the compressed stream being the compressor's choice.

## REQ-PARSE-0010 — Transcoding among uncompressed transfer syntaxes
- status: draft
- milestone: 0.2
- reference: PS3.5 §7.3, §10, Annex A.1–A.3, A.5
- statement: The library shall convert a data set between any two of the uncompressed transfer syntaxes, converting byte order of binary VR values (including OW pixel data) and resolving VRs from the dictionary when converting from implicit to explicit VR, without altering the values.

## REQ-PARSE-0011 — Configurable implementation identity
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7.1 (Table 7.1-1); PS3.7 Annex D.3.3.2, D.3.3.3; PS3.5 §9.1, Table 6.2-1
- statement: The writer shall declare in (0002,0012)/(0002,0013) an implementation identity supplied by the caller, defaulting to the library's own, validated on construction as a UID of at most 64 characters and an SH of 1 to 16 characters of the basic G0 set without backslash; and, on request, shall instead keep the input's Implementation Class UID and Implementation Version Name, or the latter's absence, byte for byte.
