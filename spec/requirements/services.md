# Service class requirements

## REQ-SVC-0001 — Verification Service Class
- status: implemented
- milestone: 0.4
- reference: PS3.4 Annex A; PS3.7 §9.1.5, §9.3.5, §C.5.23
- statement: The library shall implement the Verification SOP Class (1.2.840.10008.1.1) as SCU and SCP, issuing and answering C-ECHO with status Success.

## REQ-SVC-0002 — Storage Service Class
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex B (B.2, B.4, Table B.2-1)
- statement: The library shall implement the Storage Service Class as SCU and SCP for every standard storage SOP Class, delivering each received instance to a caller-supplied asynchronous handler that returns the C-STORE status (Success, Warning, or Failure with the status codes of Table B.2-1), with a default handler that writes Part-10 files.

## REQ-SVC-0003 — Query/Retrieve C-FIND
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex C (C.2.2.2, C.4.1, C.6)
- statement: The library shall implement C-FIND as SCU and SCP for the Patient Root and Study Root information models with hierarchical query levels, supporting single-value, list-of-UID, universal, wild-card, range, and sequence matching on the SCP side through a caller-supplied query handler, and streaming pending responses on the SCU side.

## REQ-SVC-0004 — Query/Retrieve C-MOVE
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex C (C.4.2)
- statement: The library shall implement C-MOVE as SCU and SCP, where the SCP opens a separate Storage association to the requested destination AE (resolved through a caller-supplied AE registry), reports sub-operation counts in pending and final responses, and honors C-CANCEL.

## REQ-SVC-0005 — Query/Retrieve C-GET
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex C (C.4.3, C.5.3); PS3.7 Annex D.3.3.4
- statement: The library shall implement C-GET as SCU and SCP, negotiating SCP/SCU Role Selection so that instances are returned on the same association, with sub-operation reporting and C-CANCEL as for C-MOVE. The SCP shall send each instance as stored where a presentation context in its transfer syntax is accepted, and otherwise, unless configured not to, convert it between Explicit and Implicit VR Little Endian for a context accepted in the other, reporting the transfer syntax it was sent in.

## REQ-SVC-0006 — Trait-based extensibility with defaults
- status: implemented
- milestone: 0.5
- reference: PS3.7 Annex D.3 (negotiation policy); design constraint
- statement: SCP and SCU behavior shall be supplied through traits, asynchronous where they wait (association acceptance policy, per-service handlers) and ordinary methods where they only compute (presentation-context selection, ADR 0007), with batteries-included default implementations, such that the common case is a few lines of configuration and any behavior can be replaced without forking the library.

## REQ-SVC-0007 — Sending stored data sets unchanged
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex B; PS3.7 §9.1.1; PS3.8 §9.3.2.2; PS3.5 §9.1, Table 6.2-1
- statement: The Storage SCU shall send a data set read from a file as its encoded bytes, without decoding and re-encoding, when the file's transfer syntax is accepted for a presentation context of its SOP Class, taking the Affected SOP Class and Instance UIDs from the File Meta Information, and including content that is not conformant; a Media Storage SOP Instance UID that is malformed (PS3.5 §9.1) but still UI text, 1 to 64 digits and periods (PS3.5 Table 6.2-1), shall be sent as it is stored and reported with the instance's outcome, while any other malformed UID, and a malformed SOP Class UID, shall be refused before anything is sent; when no suitable presentation context was accepted it shall report that instead of converting silently.

## REQ-SVC-0008 — Transcoding while sending, as the caller opts in
- status: implemented
- milestone: 0.6
- reference: PS3.4 §B.2.1, §B.4.2; PS3.7 §9.1.1; PS3.8 §9.3.2.2, §9.3.3.2; PS3.3 §C.7.6.1.1.5
- statement: The Storage SCU shall accept, as an option the caller opts into, transfer syntaxes in order of preference, and shall then propose for each SOP Class it sends both the transfer syntaxes its instances are stored in and those of the option. An instance whose own transfer syntax is accepted for its SOP Class shall still be sent unchanged (REQ-SVC-0007); an instance whose own is not shall be transcoded as REQ-CODEC-0011 says, into the first transfer syntax of the option that is accepted for its SOP Class, that can hold its image and that the library reaches without lossy compression, or with it when the caller also allows lossy compression, a second opt-in, and sent in it, its Lossy Image Compression (0028,2110) being what REQ-CODEC-0011 makes it, 01 staying 01. A losslessly transcoded instance shall keep its SOP Instance UID; a lossily compressed one is a new instance, given Lossy Image Compression 01 with its Ratio and Method (REQ-CODEC-0011), DERIVED as Value 1 of Image Type (0008,0008), and a new SOP Instance UID, as PS3.3 §C.7.6.1.1.5 requires, sent under that UID and reported with the UID of the instance it was made from, the stored file staying unchanged. An instance for which nothing fits shall not be sent, the other instances still being sent, and the SCU shall report it with a typed reason that says which: no transfer syntax of the option accepted for its SOP Class, only lossy ones accepted while lossy compression is not allowed, its own transfer syntax one the library does not decode, or a transcoding that failed. Without the option the Storage SCU shall not transcode.
