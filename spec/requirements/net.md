# Network requirements (Upper Layer and DIMSE)

## REQ-NET-0001 — Upper Layer PDU codec
- status: implemented
- milestone: 0.4
- reference: PS3.8 §9.3 (9.3.2–9.3.8)
- statement: The library shall encode and decode the A-ASSOCIATE-RQ, A-ASSOCIATE-AC, A-ASSOCIATE-RJ, P-DATA-TF, A-RELEASE-RQ, A-RELEASE-RP, and A-ABORT PDUs, rejecting malformed PDUs with a typed error and never panicking on untrusted input.

## REQ-NET-0002 — Association negotiation items
- status: implemented
- milestone: 0.4
- reference: PS3.8 §9.3.2, §9.3.3, Annex D.1; PS3.7 Annex D.3.3
- statement: The library shall encode and decode the Application Context, Presentation Context (abstract syntax, transfer syntaxes, result/reason), and User Information items including Maximum Length, Implementation Class UID, Implementation Version Name, Asynchronous Operations Window, SCP/SCU Role Selection, SOP Class Extended Negotiation, SOP Class Common Extended Negotiation, and User Identity, preserving unknown items for diagnostics.

## REQ-NET-0003 — Upper Layer state machine
- status: implemented
- milestone: 0.4
- reference: PS3.8 §9.2 (Table 9-10)
- statement: The library shall implement the Upper Layer protocol state machine (states Sta1–Sta13, events, and actions of Table 9-10) including the ARTIM timer, release collision handling, and abort on protocol violation, as a testable pure state table independent of I/O.

## REQ-NET-0004 — DIMSE-C message codec
- status: implemented
- milestone: 0.4
- reference: PS3.7 §6.3.1, §9.3 (9.3.1–9.3.5), Annex C
- statement: The library shall encode and decode the command sets of C-ECHO, C-STORE, C-FIND, C-GET, and C-MOVE requests and responses, and of the C-CANCEL requests of C-FIND, C-GET, and C-MOVE, in Implicit VR Little Endian with Command Group Length, Command Data Set Type, Message ID / Message ID Being Responded To, Status, and the service-specific fields of each message.

## REQ-NET-0005 — PDV fragmentation and reassembly
- status: implemented
- milestone: 0.4
- reference: PS3.8 §9.3.5.1, Annex E.1 (encapsulation rules), Annex E.2 (Message Control Header); PS3.7 §6.3
- statement: The library shall fragment command sets and data sets into Presentation Data Values that respect the peer's negotiated Maximum Length, setting the command/data and last-fragment bits of the Message Control Header, and shall reassemble received PDVs into complete messages. Fragments of different messages shall not be interleaved: the library shall never send them so, and shall abort an association on which it receives them so, as a protocol error.

## REQ-NET-0006 — Asynchronous association handling
- status: implemented
- milestone: 0.4
- reference: PS3.8 §7 (service model); design constraint
- statement: Associations shall be driven asynchronously on tokio so that an SCP can serve many concurrent associations and an SCU can hold several associations open, with cancellation on shutdown and per-association timeouts, and without blocking a runtime worker on network I/O.

## REQ-NET-0007 — DICOM over TLS
- status: draft
- milestone: 1.0
- reference: PS3.15 Annex B (BCP 195 Secure Transport Connection Profiles)
- statement: The library shall optionally establish associations over TLS as specified by the BCP 195 profiles, with configurable certificate verification and client authentication.
