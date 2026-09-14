# Encoding requirements

## REQ-ENC-0001 — Explicit VR Little Endian element decoding
- status: accepted
- reference: PS3.5 §7.1.2
- statement: The decoder shall decode data elements encoded with Explicit VR Little Endian, reading tag, VR, length, and value.

## REQ-ENC-0002 — VR length forms
- status: accepted
- reference: PS3.5 §7.1.2
- statement: The decoder shall use the 2-byte length form for short VRs and the reserved-plus-4-byte length form for the long VRs (OB, OD, OF, OL, OV, OW, SQ, UC, UN, UR, UT).

## REQ-ENC-0003 — Transfer syntax identification
- status: accepted
- reference: PS3.5 §10; PS3.6
- statement: The library shall identify the Explicit VR Little Endian transfer syntax by its UID 1.2.840.10008.1.2.1.
