# Parser requirements

## REQ-PARSE-0001 — Part-10 preamble and DICM magic
- status: accepted
- reference: PS3.10 §7.1
- statement: The file reader shall accept a 128-byte preamble followed by the four-byte "DICM" magic, and reject input lacking the magic.

## REQ-PARSE-0002 — File Meta Information parsing
- status: accepted
- reference: PS3.10 §7.1
- statement: The file reader shall parse the File Meta Information group (0002), always encoded as Explicit VR Little Endian, including the transfer syntax UID (0002,0010).

## REQ-PARSE-0003 — Reject unsupported transfer syntaxes
- status: accepted
- reference: PS3.5 §10
- statement: The file reader shall reject a data set whose declared transfer syntax is not supported with a typed error, never a panic.
