# Core requirements

## REQ-CORE-0001 — Complete Value Representation set
- status: implemented
- milestone: 0.1
- reference: PS3.5 §6.2 Table 6.2-1
- statement: The library shall define every VR of the current edition (AE, AS, AT, CS, DA, DS, DT, FD, FL, IS, LO, LT, OB, OD, OF, OL, OV, OW, PN, SH, SL, SQ, SS, ST, SV, TM, UC, UI, UL, UN, UR, US, UT, UV) with its character repertoire class, fixed-size or maximum length, padding character, and whether it is subject to Specific Character Set.

## REQ-CORE-0002 — Private data elements and private creators
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.1, §7.8, §7.8.1
- statement: The library shall identify tags with an odd group number other than 0001, 0003, 0005, 0007 and FFFF as private (PS3.5 §7.1, §7.8.1), identify those five groups as illegal, identify private creator elements (gggg,0010–00FF), and map a private element (gggg,xxyy) to its creator element (gggg,00xx) so that private dictionaries can be attached by creator string.

## REQ-CORE-0003 — UID syntax validation
- status: implemented
- milestone: 0.1
- reference: PS3.5 §9.1
- statement: The library shall validate a UID as a sequence of numeric components separated by "." with a total length of at most 64 characters, where each component is a non-negative integer without leading zeros (a single "0" is permitted), and the first component is 0, 1, or 2.

## REQ-CORE-0004 — UID generation
- status: implemented
- milestone: 0.2
- reference: PS3.5 §9, Annex B
- statement: The library shall generate globally unique UIDs, by default in the UUID-derived form "2.25.<decimal UUID>" (PS3.5 §B.2) and otherwise under a caller-supplied organization root with a random suffix (PS3.5 §B.1), never exceeding 64 characters, with a suffix that is unique across processes and time.
