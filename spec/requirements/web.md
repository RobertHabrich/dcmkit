# Browser tool requirements

The decisions behind them: [ADR 0010](../../docs/decisions/0010-browser-tools.md).

## REQ-WEB-0001 — Dump in the browser
- status: draft
- milestone: 0.7
- reference: PS3.5 §7.5, Annex A; PS3.6 §6; PS3.10 §7
- statement: The dump page shall show the File Meta Information and the data set of a file the user picks, in every transfer syntax the library reads and without a Part-10 header too, as the rows of the library's listing (REQ-OBJ-0012), with sequences and items that fold, the departures from the encoding rules that reading accepted, and, for a file that cannot be read, the error and its offset; it shall offer the listing as text and the data set as the DICOM JSON Model (REQ-OBJ-0013).

## REQ-WEB-0002 — Validation in the browser
- status: draft
- milestone: 0.7
- reference: PS3.3 Annex A, Annex C; PS3.5 §6.2, §7.4
- statement: The validation page shall validate one or more files the user picks against their IOD and show each finding with its rule, severity, tag path, message and citation (REQ-VAL-0007), list a file that cannot be read with its error and validate the others still, and offer the reports in the JSON form of `dcmkit validate --format json` (REQ-TOOL-0004).

## REQ-WEB-0003 — A DICOM file from a JPEG image in the browser
- status: draft
- milestone: 0.7
- reference: PS3.5 §8.2.1, Annex A.4.1; PS3.10 §7
- statement: The JPEG page shall make a Part-10 file from a JPEG image the user picks, as REQ-CODEC-0013 says, with the patient and study attributes the user enters or takes from another DICOM file, show the validation report of the result before it is saved, and refuse an image or a value the library refuses with the library's reason.

## REQ-WEB-0004 — Nothing of a file leaves the machine
- status: draft
- milestone: 0.7
- reference: PS3.15 Annex E (informative)
- statement: The browser tools shall process files on the user's machine only: no request shall carry anything of a file, its name included; no request shall go to another origin, which the page's Content Security Policy shall enforce in the page and in its workers; and nothing of a file shall be written to the URL, the console, or storage that outlives the tab. A file is saved only where the user asks for it.

## REQ-WEB-0005 — The results of the native tools
- status: draft
- milestone: 0.7
- reference: PS3.5 §7; PS3.3 Annex A (informative)
- statement: For the same input and options, the browser tools shall give the results of the `dcmkit` commands of the same version: the listing, the DICOM JSON Model, the read warnings and errors, the validation report, the rendered frame, and the encapsulated or de-identified file, the last two but for new UIDs and other replacements chosen at random, which shall correspond one to one.

## REQ-WEB-0006 — Image preview in the browser
- status: draft
- milestone: 0.7
- reference: PS3.4 §N.2.1, §N.2.2; PS3.3 §C.11.2
- statement: The preview page shall show any frame of a file whose transfer syntax the library decodes (REQ-CODEC-0004), rendered as REQ-CODEC-0012 says, the first frame by default, with the window or VOI LUT chosen from those of the data set or set by the user, and name the reason where a file has no frame it can render; it shall state that it is not for diagnostic use.

## REQ-WEB-0007 — De-identification in the browser
- status: draft
- milestone: 0.7
- reference: PS3.15 §E.1.1, §E.2, §E.3
- statement: The de-identification page shall de-identify one or more files the user picks by the Basic Profile and the options the user selects (REQ-DEID-0002), with one mapping for all files of a run (REQ-DEID-0003), kept in memory only; shall say before a file is saved that identifying content of the pixel data stays; shall name each saved file by the SOP Instance UID it now has, or by a running number where it has none, and not by the original file's name; and shall list a file the library cannot de-identify with its reason, offering no output for it.
