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

## REQ-TOOL-0003 — dcmkit conv converts between transfer syntaxes
- status: implemented
- milestone: 0.2
- reference: PS3.10 §7; PS3.5 §10, Annex A.4; PS3.3 §C.7.6.1.1.5
- statement: The `dcmkit conv` command shall read a Part-10 file (or a raw data set) and write a Part-10 file, with a valid File Meta Information group, in a chosen transfer syntax the library writes: an uncompressed one, a supported private one named by its UID, or a compressed one with an encoder (REQ-CODEC-0004), decoding compressed input (REQ-CODEC-0011). Where input and target are the same compressed transfer syntax the frames shall stay as they are. A target that cannot be written, because it has no encoder or because the image does not fit it, shall end with exit status 2, say why, and write nothing. A lossy target, known before anything is encoded, shall need `--allow-lossy`: without it the command shall end with exit status 2 and write nothing, and with it the result shall be a new instance as REQ-CODEC-0011 says, with a new SOP Instance UID unless `--lossy-uid keep` is given, the UIDs being reported.

## REQ-TOOL-0004 — dcmkit validate reports findings
- status: implemented
- milestone: 0.3
- reference: PS3.3 Annex A, Annex C; PS3.5 §6.2, §7.4
- statement: The `dcmkit validate` command shall validate one or more files against their IOD and print findings in a human-readable form or as JSON, exiting non-zero when any finding of severity error is present, and, with `--header-only`, validate the header of each file, read up to Pixel Data (7FE0,0010), without judging Pixel Data.

## REQ-TOOL-0005 — dcmkit echo, and C-ECHO in dcmkit listen
- status: implemented
- milestone: 0.4
- reference: PS3.4 Annex A; PS3.7 §9.1.5
- statement: The `dcmkit echo` command shall establish an association, perform C-ECHO, and report the negotiated presentation contexts and status; the `dcmkit listen` command shall accept associations and respond to C-ECHO.

## REQ-TOOL-0006 — Storage and Query/Retrieve commands
- status: implemented
- milestone: 0.5
- reference: PS3.4 Annex B, Annex C
- statement: The `dcmkit store`, `dcmkit find`, `dcmkit move`, and `dcmkit get` commands shall exercise the corresponding SCU roles, and the `dcmkit listen` command the Storage SCP role, with the library defaults, each accepting an AE title of its own and, but for `listen`, the peer's AE title, host and port. The commands that receive instances, `dcmkit get` and `dcmkit listen`, shall also accept the transfer syntaxes they accept the instances in, in order of preference, and the output directory they write them into; `store`, `find` and `move` take neither, `store` sending each instance in its own transfer syntax (REQ-SVC-0007) and transcoding only as REQ-TOOL-0012 says.

## REQ-TOOL-0007 — Association probe for network verification
- status: implemented
- milestone: 0.5
- reference: PS3.8 §7.1, §9.3.2–9.3.4; PS3.7 Annex D.3.3
- statement: The `dcmkit probe` command shall connect to a peer, propose a configurable set of abstract and transfer syntaxes and negotiation items, and report which presentation contexts were accepted or rejected (with reasons), the peer's implementation identification, maximum PDU length, role selection, and the C-ECHO result, as a structured report.

## REQ-TOOL-0008 — dcmkit conv writes a Part-10 file from the DICOM JSON Model
- status: implemented
- milestone: 0.3
- reference: PS3.18 Annex F (§F.2, §F.2.6); PS3.10 §7.1; PS3.5 Annex A.4
- statement: The `dcmkit conv --from json` command shall read a DICOM JSON Model document — a JSON object, or a top-level array of exactly one data set, more than one being an error — and write it as a Part-10 file: group 0002 attributes of the document go into the File Meta Information, whose group length, version, Media Storage SOP Class and Instance UIDs, Transfer Syntax UID and implementation identity the writer computes (this library's identity stamped), the Media Storage SOP Class and Instance UIDs taken from the data set's SOP Class and Instance UIDs or, where the data set lacks one, from the document's (0002,0002) or (0002,0003), and a document with neither being refused rather than given generated ones; the transfer syntax is the one `--ts` names, else the document's Transfer Syntax UID (0002,0010), which must be one the command writes, else Explicit VR Little Endian; an encapsulated transfer syntax is written only for a data set whose top-level Pixel Data is encapsulated, and an uncompressed one only for a data set holding no encapsulated value, nothing being compressed or decompressed from a document (a Part-10 input is converted as REQ-TOOL-0003 says); a `BulkDataURI` that is a relative reference or a `file:` URI (RFC 3986 §5, RFC 8089) is resolved, percent-decoded segment by segment (a segment decoding to a separator being refused), against the document's directory or the one `--bulk-data-dir` names, the whole file being the value, and refused when it leads outside that directory — by name, with `..` resolved, before the file system is consulted, and after resolving symbolic links — unless `--bulk-data-anywhere` is given; one with any other scheme, naming a host, or naming a network share or a device path is refused before the file system is consulted, even with `--bulk-data-anywhere`; `--raw` with `--from json` is a usage error.

## REQ-TOOL-0009 — dcmkit validate reads private dictionaries
- status: implemented
- milestone: 0.3
- reference: PS3.5 §7.8.1; PS3.5 §6.2, §6.4
- statement: The `dcmkit validate` command shall accept `--private-dictionary FILE`, repeatable, reading each file as a private dictionary in DCMTK's data dictionary format, in the order given, an entry of a later file replacing that of an earlier one for the same element, and check the VR and VM of the private data elements the merged dictionary describes; a dictionary file that cannot be read or holds a malformed line shall be an error (exit status 2) naming the file and, for a malformed line, its line number, reported before any file is validated.

## REQ-TOOL-0010 — dcmkit encapsulate
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.1, Annex A.4.1; PS3.10 §7
- statement: The `dcmkit encapsulate` command shall write a Part-10 file holding a JPEG file's codestream as its Pixel Data, made as REQ-CODEC-0013 says, taking its attributes from `-s KEY=VALUE` (a keyword or a tag, several values separated by a backslash, no sequences), `--modality`, `--photometric` and `--remove-metadata`, from the patient and study of a Part-10 or DICOM JSON file (`--patient-study-of`, told apart by its content and not its name, a `BulkDataURI` being refused) and from the attributes of a DICOM JSON file, sequences included (`--attributes`, `-s` winning over it); it shall report on standard error, in words that name the consequence and the remedy, what was assumed, kept, left out or noticed (the colors, a new study, metadata, a thumbnail, an orientation other than upright, bytes after the image) and that no Modality was given, validate the result before writing it, and never print a patient's ID, name or issuer's value; a usage error, a JPEG file that is not one the library can encapsulate, an attribute that contradicts it, two sources that differ in patient, study or time zone, and a result with a finding of Error severity shall be an error (exit status 2) naming the file and the reason, with nothing written, an unreadable file or a failed write being exit status 1.

## REQ-TOOL-0011 — dcmkit render
- status: implemented
- milestone: 0.6
- reference: PS3.4 §N.2.1, §N.2.2
- statement: The `dcmkit render` command shall write a frame of a file, the first by default, as a PNG image rendered as REQ-CODEC-0012 says, the frame, the window, and the VOI LUT chosen by options.

## REQ-TOOL-0012 — dcmkit store transcodes as the caller asks
- status: implemented
- milestone: 0.6
- reference: PS3.4 Annex B; PS3.8 §9.3.2.2
- statement: The `dcmkit store` command shall accept `--transfer-syntaxes TS[,TS...]`, transfer syntaxes by name or UID in order of preference, and with it send as REQ-SVC-0008 says, lossy targets only with `--allow-lossy` and JPEG Baseline at the quality `--jpeg-quality` gives, reporting each instance it transcoded with the transfer syntax it was sent in, the new SOP Instance UID of each lossily compressed one, and each instance it did not send with the reason; `--allow-lossy` or `--jpeg-quality` without `--transfer-syntaxes` shall be a usage error (exit status 2); without the option it shall send each instance unchanged (REQ-SVC-0007). A transfer syntax the command does not know, or one the library cannot transcode into, shall be a usage error (exit status 2).

## REQ-TOOL-0013 — dcmkit deidentify
- status: draft
- milestone: 0.7
- reference: PS3.15 §E.1.1, §E.2, §E.3; PS3.10 §7
- statement: The `dcmkit deidentify` command shall de-identify one or more files, and the files under the directories it is given, by the Basic Profile and the options of PS3.15 §E.3 the caller selects (REQ-DEID-0002), through the minimal-change edit (REQ-DEID-0005) and with one mapping for all files of a run (REQ-DEID-0003), and write each result into an output directory, named by the SOP Instance UID it now has or by a running number where it has none, never by the original file's name; it shall never change an input file nor overwrite an existing one, shall state that identifying content of the pixel data stays, and shall report each file it cannot de-identify with the reason, writing nothing for it, and then exit with status 1; a usage error shall be exit status 2, before any file is read.
