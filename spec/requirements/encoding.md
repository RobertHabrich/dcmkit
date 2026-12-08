# Encoding requirements

## REQ-ENC-0001 — Explicit VR Little Endian element decoding
- status: accepted
- milestone: 0.0
- reference: PS3.5 §7.1.2
- statement: The decoder shall decode data elements encoded with Explicit VR Little Endian, reading tag, VR, length, and value.

## REQ-ENC-0002 — VR length forms
- status: accepted
- milestone: 0.0
- reference: PS3.5 §7.1.2 (Tables 7.1-1, 7.1-2), §6.2
- statement: The decoder shall use the 2-byte length form for the VRs PS3.5 §7.1.2 lists for it (AE, AS, AT, CS, DA, DS, DT, FL, FD, IS, LO, LT, PN, SH, SL, SS, ST, TM, UI, UL, US) and the reserved-plus-4-byte length form for all other VRs (OB, OD, OF, OL, OV, OW, SQ, SV, UC, UN, UR, UT, UV).

## REQ-ENC-0003 — Transfer syntax identification
- status: accepted
- milestone: 0.0
- reference: PS3.5 §10; PS3.6
- statement: The library shall identify the Explicit VR Little Endian transfer syntax by its UID 1.2.840.10008.1.2.1.

## REQ-ENC-0004 — Implicit VR Little Endian decoding
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.1.3, Annex A.1
- statement: The decoder shall decode data elements encoded with Implicit VR Little Endian (UID 1.2.840.10008.1.2), resolving each element's VR from the data dictionary and assigning VR UN to tags not in the dictionary.

## REQ-ENC-0005 — Explicit VR Big Endian decoding (retired)
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.3 (retired)
- statement: The decoder shall decode data elements encoded with Explicit VR Big Endian (UID 1.2.840.10008.1.2.2), byte-swapping tag, length, and the values of binary VRs.

## REQ-ENC-0006 — Undefined-length sequences and items
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.5.1, §7.5.2 (Tables 7.5-1 to 7.5-3)
- statement: The decoder shall decode SQ values of undefined length terminated by a Sequence Delimitation Item (FFFE,E0DD), and items (FFFE,E000) of undefined length terminated by an Item Delimitation Item (FFFE,E00D), as well as items of defined length.

## REQ-ENC-0007 — Nested data set encoding rules
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.5.1, §7.5.3
- statement: Item contents shall be decoded as a nested data set using the transfer syntax of the enclosing data set; item and delimitation tags shall be decoded as tag plus 4-byte length with no VR field regardless of the enclosing transfer syntax.

## REQ-ENC-0008 — Encapsulated pixel data fragments
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.4 (Tables A.4-1, A.4-2)
- statement: The decoder shall decode undefined-length Pixel Data (7FE0,0010) as a Basic Offset Table item followed by one or more fragment items delimited by a Sequence Delimitation Item, exposing the offset table and each fragment's bytes without decoding the compressed bit stream.

## REQ-ENC-0009 — Lenient odd-length values on input
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.1 (even-length rule); §6.2 Table 6.2-1
- statement: When reading, the decoder shall accept a value field of odd length from a non-conformant producer and record a conformance warning rather than failing; when writing, values shall always be padded to even length (see REQ-ENC-0014).

## REQ-ENC-0010 — Deflated Explicit VR Little Endian decoding
- status: implemented
- milestone: 0.1
- reference: PS3.5 Annex A.5
- statement: The decoder shall inflate a data set encoded with the Deflated Explicit VR Little Endian transfer syntax (UID 1.2.840.10008.1.2.1.99) using the RFC 1951 deflate algorithm and decode the result as Explicit VR Little Endian; the File Meta Information remains uncompressed. The trailing NULL byte that pads a deflated stream of odd length shall be ignored. The end of the stream shall be found from the stream itself, and two departures from Annex A.5 after it shall be accepted with a conformance warning located where the stream ends in the file: a stream of odd length without that pad, and bytes after the stream other than that single pad.

## REQ-ENC-0011 — UN with undefined length is an implicit VR sequence
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2.2 (Note), §7.5
- statement: A data element with VR UN and undefined length shall be decoded as a sequence of items encoded in Implicit VR Little Endian, regardless of the enclosing transfer syntax.

## REQ-ENC-0012 — Implicit VR Little Endian encoding
- status: implemented
- milestone: 0.2
- reference: PS3.5 §7.1.3, Annex A.1
- statement: The encoder shall encode data elements as Implicit VR Little Endian (tag, 4-byte length, value) such that decoding per REQ-ENC-0004 reproduces the element.

## REQ-ENC-0013 — Sequence encoding with defined or undefined length
- status: implemented
- milestone: 0.2
- reference: PS3.5 §7.5.1, §7.5.2
- statement: The encoder shall encode SQ elements and their items with either defined lengths (computed from the encoded item contents) or undefined lengths with delimitation items, selectable by the caller, with defined lengths as the default.

## REQ-ENC-0014 — Value padding on encode
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.2 Table 6.2-1, §7.1
- statement: The encoder shall pad every odd-length value to even length using the padding character of its VR: a trailing NULL (00H) for UI, OB, and UN, and a trailing SPACE (20H) for the character-string VRs.

## REQ-ENC-0015 — Deflated Explicit VR Little Endian encoding
- status: implemented
- milestone: 0.2
- reference: PS3.5 Annex A.5
- statement: The encoder shall produce a Deflated Explicit VR Little Endian data set by encoding as Explicit VR Little Endian and deflating the result (RFC 1951), leaving the File Meta Information uncompressed; if the deflated stream has an odd number of bytes, a single trailing NULL byte shall be added after its last byte.

## REQ-ENC-0016 — Explicit VR Big Endian encoding (retired)
- status: implemented
- milestone: 0.2
- reference: PS3.5 §6.2.2, §7.3, Annex A.3 (retired)
- statement: The encoder shall encode data elements in Explicit VR Big Endian (UID 1.2.840.10008.1.2.2), byte-swapping tag, length, and the values of binary VRs, the inverse of REQ-ENC-0005; the value of a UN element, and the items of an undefined-length UN element, stay Implicit VR Little Endian.

## REQ-ENC-0017 — GE private Implicit VR Little Endian with big-endian Pixel Data
- status: implemented
- milestone: 0.3
- reference: PS3.5 §10 (private transfer syntaxes), §7.1.3, §7.3, Annex A.1
- statement: The library shall decode and encode data elements in GE's private transfer syntax 1.2.840.113619.5.2, which no part of the standard defines, as Implicit VR Little Endian (REQ-ENC-0004, REQ-ENC-0012), except that the value of Pixel Data (7FE0,0010), at any nesting depth, is OW of big-endian 16-bit words, whatever VR it is held as: byte-swapped to little endian on decoding, and back on encoding, a trailing odd byte left as it is. The one exception is a Pixel Data inside an undefined-length sequence of unknown VR, whose items are Implicit VR Little Endian (PS3.5 §6.2.2) and not swapped.
