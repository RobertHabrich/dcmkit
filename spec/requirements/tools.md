# Tooling requirements

## REQ-TOOL-0001 — dcmkit dump lists file elements
- status: accepted
- milestone: 0.0
- reference: PS3.10 §7 (informative)
- statement: The `dcmkit dump` command shall read a Part-10 file and print each File Meta and data-set element with its tag, VR, value length, and a value preview.

## REQ-TOOL-0002 — dcmkit dump for all supported transfer syntaxes and nesting
- status: implemented
- milestone: 0.1
- reference: PS3.5 §7.5, Annex A; PS3.6 §6
- statement: The `dcmkit dump` command shall dump files in every supported transfer syntax, render sequences and items with nesting indentation, show the dictionary keyword for known tags and mark private and unknown tags, and print encapsulated pixel data as its fragment list.

## REQ-TOOL-0003 — dcmkit conv transcodes uncompressed transfer syntaxes
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7; PS3.5 §10
- statement: The `dcmkit conv` command shall read a Part-10 file (or a raw data set) and write a Part-10 file in a chosen uncompressed transfer syntax, with a valid File Meta Information group.

## REQ-TOOL-0004 — dcmvalidate reports findings
- status: draft
- milestone: 0.3
- reference: PS3.3 Annex A, Annex C; PS3.5 §6.2, §7.4
- statement: The `dcmvalidate` tool shall validate one or more files against their IOD and print findings in a human-readable form or as JSON, exiting non-zero when any finding of severity error is present.

## REQ-TOOL-0005 — echoscu and echoscp
- status: draft
- milestone: 0.4
- reference: PS3.4 Annex A; PS3.7 §9.1.5
- statement: The `echoscu` tool shall establish an association, perform C-ECHO, and report the negotiated presentation contexts and status; the `echoscp` tool shall accept associations and respond to C-ECHO.

## REQ-TOOL-0006 — Storage and Query/Retrieve CLIs
- status: draft
- milestone: 0.5
- reference: PS3.4 Annex B, Annex C
- statement: The `storescu`, `storescp`, `findscu`, and `movescu` tools shall exercise the corresponding SCU and SCP roles with the library defaults, accepting the common options (called/calling AE titles, host, port, transfer-syntax preferences, output directory).

## REQ-TOOL-0007 — Association probe for network verification
- status: draft
- milestone: 0.5
- reference: PS3.8 §7.1, §9.3.2–9.3.4; PS3.7 Annex D.3.3
- statement: The network verification tool shall connect to a peer, propose a configurable set of abstract and transfer syntaxes and negotiation items, and report which presentation contexts were accepted or rejected (with reasons), the peer's implementation identification, maximum PDU length, role selection, and the C-ECHO result, as a structured report.
