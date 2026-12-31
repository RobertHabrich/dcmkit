# Storing from the command line

`dcmkit store` sends DICOM files to an application entity by C-STORE, as a Storage SCU (PS3.4
Annex B); `dcmkit listen --output-dir` is the other side, a Storage SCP that writes each instance
it receives into a directory. They are `dcmkit::services::storage` on the command line:
`StoreScu` sends, and `Storage` with its default handler `Directory` receives.

```text
dcmkit store [--ae-title T] [--called-ae T] [--priority low|medium|high] [--stop-on-failure]
             [--transfer-syntaxes TS[,TS...] [--allow-lossy] [--jpeg-quality 1-100]]
             [--connect-timeout S] [--acse-timeout S] [--dimse-timeout S]
             [--format text|json] [--] <host> <port> <path>...
dcmkit listen [...] --output-dir DIR [--sop-classes AS[,AS...]]
              [--transfer-syntaxes TS[,TS...]] [--on-collision replace|keep|unique]
              [--naming LAYOUT] <port>
```

```bash
dcmkit listen --output-dir incoming 11112
dcmkit store localhost 11112 study/
dcmkit store --called-ae PACS --format json pacs.example.org 104 ct1.dcm ct2.dcm
```

## dcmkit store

Each path is a file or a directory. A directory is walked with its subdirectories, the entries of
each in the order of their names; a symbolic link to a directory is not followed, one to a file
is. In a directory, a file without `DICM` after the File Preamble (PS3.10 §7.1), and a DICOMDIR
(Media Storage Directory Storage), are skipped: reported, and no failure. A file in a directory
that has the prefix but whose File Meta Information cannot be read, and an entry or a
subdirectory that cannot be read, are failures. A file named on the command line is sent
whatever it is, if its File Meta Information can be read; one that cannot, or a path that cannot
be read, is a failure.

Only the File Meta Information of each file is read: its Media Storage SOP Class UID, Media
Storage SOP Instance UID and Transfer Syntax UID (PS3.10 §7.1) are those of the C-STORE request.
The data set is sent as it is stored, byte for byte, in its own transfer syntax, not decoded or
converted: a file that is not conformant arrives as it is. `store` proposes one presentation
context for each SOP Class and transfer syntax among the files, over as many associations as
that takes, at most 128 contexts each (PS3.8 §9.3.2.2). An instance whose transfer syntax the
peer does not accept for its SOP Class is not sent (`not-accepted`), unless
[`--transfer-syntaxes`](#transcoding) says what to transcode it into.

A Media Storage SOP Instance UID that is malformed (PS3.5 §9.1), such as one with an empty
component, is sent as it is stored, as long as it is still digits and periods, 64 at most (PS3.5
Table 6.2-1), which a peer can still read; the file's line ends with that UID and why it is
malformed:

```text
study/old.dcm: Success; with malformed SOP Instance UID 1.2.826.0.1.3680043.2.1143..20060209004943657.84 as stored: empty component at offset 27
```

Any other malformed UID, and a malformed Media Storage SOP Class UID, which has to match the
abstract syntax of a presentation context, make a file that cannot be opened (`unreadable`).

The options `echo` has are the same: `--ae-title` (the calling AE title, `DCMKIT` unless given),
`--called-ae` (`ANY-SCP`), the timeouts and `--format`
([Checking a connection from the command line](echo-listen-commands.md)); `--dimse-timeout`
bounds the wait for each response. `--priority` is the Priority (0000,0700) of the requests
(PS3.7 §9.1.1.1), `medium` unless given. Without `--stop-on-failure` every instance is sent,
whatever became of those before it; with it, `store` stops at the first instance that is not
stored and reports the rest as not sent (`stopped`), and a file that cannot be opened, named
or in a directory, stops it before anything is sent.

### Transcoding

```bash
dcmkit store --transfer-syntaxes JPEGLosslessSV1,ExplicitVRLittleEndian pacs.example.org 104 study/
dcmkit store --transfer-syntaxes JPEGBaseline8Bit,ExplicitVRLittleEndian --allow-lossy \
             --jpeg-quality 90 viewer.example.org 104 study/
```

`--transfer-syntaxes` names the transfer syntaxes to transcode into where the peer does not accept
an instance's own, each a UID or a registry keyword, the preferred one first. They are proposed for
every SOP Class beside those of the files. An instance whose own is accepted is still sent as it is
stored; any other is sent as a copy, in the first of the list that is accepted for its SOP Class and
that can hold its image. JPEG Baseline holds 8 bits, and no compressed transfer syntax takes a
structured report, so an uncompressed one at the end of the list is a good idea. The files are never
changed. The list takes the uncompressed transfer syntaxes, `RLELossless`, `JPEGLossless`,
`JPEGLosslessSV1`, `JPEGLSLossless`, `JPEG2000Lossless` and `JPEGBaseline8Bit`, as [`dcmkit conv`](writing.md#compressing-and-decompressing-the-images-of-a-file) does; any other is a usage
error.

One that compresses with a loss, JPEG Baseline, is taken only with `--allow-lossy`. The copy is then a
new instance, with a new SOP Instance UID (PS3.3 §C.7.6.1.1.5); a structured report or a presentation
state that refers to the original keeps naming the original. `--jpeg-quality` is the quality of JPEG
Baseline, 1 to 100. Both need `--transfer-syntaxes`.

The line of a copy says what was sent, and what the conversion noted:

```text
study/1.dcm: Success; sent in JPEGLosslessSV1 (1.2.840.10008.1.2.4.70)
study/2.dcm: Success; sent in JPEGBaseline8Bit (1.2.840.10008.1.2.4.50), compressed with loss, as new SOP Instance UID 2.25.27182818284590452353602874713526624977
study/3.dcm: no response: the peer aborted the association by the service-user before it responded; the copy it began to send is in JPEGLosslessSV1 (1.2.840.10008.1.2.4.70)
study/4.dcm: not sent: for 1.2.840.10008.5.1.4.1.1.7, of the transfer syntaxes to transcode into only lossy ones were accepted (1.2.840.10008.1.2.4.50), and lossy compression is not allowed; --allow-lossy allows it
```

`no response` is a copy whose sending had begun, but to which no valid response came: the association
ended, the time ran out, or the peer sent another message or a faulty one instead. The peer may have the
copy or not. In JSON its `result` is `not-sent`, as for every instance without a valid response, and
`sent_transfer_syntax` tells it from one of which nothing went out.

The peer waits while an instance is transcoded, which takes long for a large one, and may give up:
DCMTK's `storescp` does after 60 seconds, unless its `-ts` says otherwise. If it has, `store` opens the
association once more for that instance and sends the finished copy there, and what follows. The timeouts
of `store` itself do not run meanwhile.

### The report

It prints a line per file as it goes, then the counts:

```text
study/b.txt: skipped: not a Part-10 file: no DICM prefix
study/c/DICOMDIR: skipped: a DICOMDIR
study/a/1.dcm: Success
study/x.dcm: not sent: no presentation context was accepted for 1.2.840.10008.5.1.4.1.1.4 in 1.2.840.10008.1.2.4.50
study/y.dcm: Failure A700H Refused: Out of resources: disk full
study/z.dcm: Warning B000H Coercion of Data Elements
3 stored (1 with a warning), 1 failed, 1 not sent, 2 skipped
```

A status other than Success is its class, its code and its name in PS3.4 Table B.2-1 (or PS3.7
§9.1.1.1.9), and the Error Comment of the response after a colon. Files that are skipped are
reported while the paths are walked, before the instances are sent; the instances are reported
association by association. Unless every instance was stored, the failure goes to stderr as
`dcmkit store: <kind>: <detail>`:

| Exit status | Kind | When |
|-------------|------|------|
| 0 | | every instance was stored, with Success or a Warning; skipped files do not count |
| 1 | `failed` | an instance was not stored: answered with a Failure, not accepted, not transcoded, not readable, or not sent after `--stop-on-failure` |
| 2 | | a usage error, such as no path |
| 3 | `rejected` | an association was rejected (A-ASSOCIATE-RJ) |
| 4 | `aborted` | an association was aborted (A-ABORT), the peer broke the protocol, closed the connection or released the association before it answered, or the connection failed |
| 5 | `refused` | the connection could not be opened: refused, unreachable, or a host name that does not resolve |
| 6 | `timed out` | a timeout ran out |

3 to 6 are about the associations, and come before 1: the first one met is the exit status. The
instances of an association that could not be established, or that was lost, are each reported
as not sent, with the reason.

```text
dcmkit store: rejected: rejected-permanent by the service-user: called-AE-title-not-recognized
dcmkit store: failed: 2 of 6 not stored
```

The text is for people to read, not a stable format to parse. `--format json` prints a JSON
object per line (JSON Lines), and nothing on stderr: an `instance` event per file as it goes,
then a `summary` event:

```json
{"event":"instance","path":"study/b.txt","result":"skipped","reason":"not-part-10","message":"not a Part-10 file: no DICM prefix"}
{"event":"instance","path":"study/a/1.dcm","sop_class":"1.2.840.10008.5.1.4.1.1.2","sop_instance":"1.2.826.0.1.3680043.9.9999.545.4","transfer_syntax":"1.2.840.10008.1.2","result":"stored","status":0}
{"event":"summary","result":"success","peer":"localhost:11112","ae_title":"DCMKIT","called_ae":"ANY-SCP","counts":{"stored":1,"warning":0,"failed":0,"not_sent":0,"skipped":1}}
```

| Key of `instance` | Value |
|-------------------|-------|
| `path` | the file, as given or as found in a directory |
| `sop_class`, `sop_instance`, `transfer_syntax` | the UIDs of its File Meta Information, once it is opened |
| `result` | `stored` (Success), `warning` (stored, with a Warning), `failed` (a Failure, or another status that does not say it was stored), `not-sent` or `skipped` |
| `status` | once a response has come: its status, an integer |
| `error_comment`, `offending_elements` | the Error Comment and the Offending Elements (as `(gggg,eeee)`) of the response, if it has them |
| `sent_transfer_syntax` | of an instance sent as a transcoded copy: the transfer syntax the copy was sent in; `transfer_syntax` stays that of the file |
| `sent_sop_instance` | of a copy compressed with a loss: its new SOP Instance UID; `sop_instance` stays that of the file |
| `issues`, `warnings` | of a transcoded copy: what the conversion of the image found, and what the writer warned of, each an array of texts, if there are any |
| `malformed_sop_instance` | of an instance sent with a malformed SOP Instance UID, as it is stored: why it is malformed |
| `reason` | of a file not sent or skipped, as below |
| `rejection`, `abort` | of an association rejected or aborted, the objects `echo` prints |
| `message` | of a file not sent or skipped, what went wrong |

| `reason` | Why |
|----------|-----|
| `not-accepted` | no presentation context was accepted for the instance's SOP Class in its transfer syntax |
| `no-target-accepted` | neither its own transfer syntax was accepted for its SOP Class, nor one of `--transfer-syntaxes` |
| `lossy-not-allowed` | of those of `--transfer-syntaxes`, only ones that compress with a loss were accepted, without `--allow-lossy` |
| `not-decodable` | its own transfer syntax was not accepted, and is one the library cannot decode to transcode it |
| `transcoding-failed` | its data set or image is damaged, or no transfer syntax accepted can hold the image |
| `unreadable` | the file cannot be read, or has a File Meta Information that cannot be read; or an entry or a subdirectory of a directory cannot be read |
| `rejected` | its association was rejected |
| `aborted` | its association was aborted, or failed, as it was sent or opened |
| `refused` | the connection could not be opened |
| `timeout` | a timeout ran out |
| `association-lost` | its association ended with an instance before it, whose line says why; that instance decides the exit status |
| `stopped` | `--stop-on-failure` stopped before it |
| `protocol` | the peer sent another message than the response |
| `error` | another failure to send it |
| `not-part-10` | skipped: a file in a directory without the `DICM` prefix |
| `dicomdir` | skipped: a DICOMDIR in a directory |

The `summary` has `result` (`success`, `failed`, `rejected`, `aborted`, `refused` or `timeout`,
as the exit status), `peer`, `ae_title`, `called_ae`, `counts` (`stored`, `warning`, `failed`,
`not_sent`, `skipped`, each counting the files of that `result`) and, unless the result is
`success`, a `message`. A key is absent where it does not apply. Match on `result`, `reason` and
the codes, not on `message`, whose wording may change.

## Storage in dcmkit listen

`dcmkit listen --output-dir DIR` is a Storage SCP beside the Verification SCP: it accepts the
Storage SOP Classes of the registry, retired ones included, in every transfer syntax of the
registry (Explicit VR Little Endian preferred, then Implicit VR Little Endian), and writes each
instance it receives into `DIR`, made if it does not exist, as `<SOP Instance UID>.dcm`. The file
has a File Meta Information (PS3.10 §7.1), with the SOP Class, SOP Instance and transfer syntax
of the request, `listen`'s implementation, and the calling AE title as Source Application Entity
Title, and then the data set as it arrived, byte for byte: what was not conformant stays so. A
transfer that breaks off leaves no file under the name. Without `--output-dir`, `listen` is the
Verification SCP alone.

| Option | What it does |
|--------|--------------|
| `--sop-classes AS,...` | accept only these SOP Classes, each a UID or a registry keyword such as `CTImageStorage` |
| `--transfer-syntaxes TS,...` | accept the SOP Classes only in these transfer syntaxes, the preferred one first |
| `--on-collision replace` | where the file exists already, replace it (the default) |
| `--on-collision keep` | keep the file there, and drop the instance received; it is answered with Success all the same, and the log says the existing file was kept |
| `--on-collision unique` | write `<name>-1.dcm`, `<name>-2.dcm` and so on, the first that is free |
| `--naming flat` | `<SOP Instance UID>.dcm` in `DIR` (the default) |
| `--naming sop-class` | `<SOP Class UID>/<SOP Instance UID>.dcm` |
| `--naming calling-ae` | `<calling AE title>/<SOP Instance UID>.dcm` |
| `--naming called-ae` | `<called AE title>/<SOP Instance UID>.dcm` |
| `--naming calling-ae-sop-class` | `<calling AE title>/<SOP Class UID>/<SOP Instance UID>.dcm` |
| `--naming study` | `<Study Instance UID>/<SOP Instance UID>.dcm`, as storescp's `--sort-on-study-uid` |
| `--naming patient` | `<Patient's Name, escaped>/<SOP Instance UID>.dcm`, as storescp's `--sort-on-patientname` |

An AE title is the peer's word, so it is escaped to a directory name: letters, digits, `_` and
`-` stay, every other character (a space, a dot, a `/`, a `:`) becomes `%` and its two
hexadecimal digits, and a name Windows reserves for a device, such as `CON`, has its first
character escaped as well (`%43ON`). So a title never leaves `DIR`, and two titles never share a
directory, except on a case-insensitive file system, where titles that differ only in case do
(the files in it are named by their SOP Instance UIDs). With a layout other than `flat`, the
text `listening` line says `named by <layout>`; the JSON `listening` event always has `naming`
with `--output-dir`.

`study` and `patient` name the directory from the data set. The start of each data set is read,
up to the attribute and at most 1 MiB, and the file is written byte for byte all the same. The
Study Instance UID (0020,000D) must be a well-formed UID. The Patient's Name (0010,0010) is
escaped as a whole, its `^` and `=` included: trailing spaces are cut, letters and digits of any
script, `_` and `-` stay, every other character becomes `%` and the hexadecimal digits of each
of its UTF-8 bytes, so `Doe^John` is `Doe%5EJohn` and two names never share a directory on a case-sensitive file system (trailing spaces
and NULs are padding, not part of the name; names
Windows reserves for a device, such as `CON`, get their first character escaped as well). An
instance whose attribute is absent, blank or no safe name (too long, or no UID), or whose
attribute is not within the first 1 MiB of the data set, goes to the directory `unsorted`; a
patient named `unsorted` is `%75nsorted`, so no name collides with it.

In every layout, a SOP Instance UID that is malformed (PS3.5 §9.1) but still digits and periods,
64 at most (PS3.5 Table 6.2-1), such as one with an empty component that `dcmkit store` sends as
its file has it, names the file by its bytes as received, with `.dcm` after them: `1.2..3`
gives `1.2..3.dcm`, and `.` or `..` give `..dcm` and `...dcm`, so no name is `.` or `..` or ends
with a period. A name made from a UID that starts with a period, such as `..dcm` or `.1.2.dcm`,
is a hidden file on Unix. Any other malformed UID is refused (Invalid SOP Instance, 0117H) and nothing is
written; so is a malformed SOP Class UID in a layout that names a directory from it (Processing
failure, 0110H).

These four options need `--output-dir`. A presentation context of a SOP Class or in transfer
syntaxes not accepted is rejected in the association (PS3.8 §9.3.3.2), so the peer cannot send
such an instance: `store` reports it as `not-accepted`. A file that cannot be written is answered
with Refused: Out of resources, A700H.

Each C-STORE is a line, with the status as `store` prints it, and, for a stored instance, its
file, or the existing file that was kept:

```text
listening on 0.0.0.0:11112 as DCMKIT, storing into incoming
[1] 127.0.0.1:50512 opened: STORESCU -> DCMKIT
[1] C-STORE 1.2.826.0.1.3680043.9.9999.545.4: Success, stored in incoming/1.2.826.0.1.3680043.9.9999.545.4.dcm
[1] ended: released by the peer
```

The line of an instance stored with a malformed SOP Instance UID says why it is malformed, before
the file:

```text
[1] C-STORE 1.2.826.0.1.3680043.2.1143..20060209004943657.84: Success, with malformed SOP Instance UID (empty component at offset 27), stored in incoming/1.2.826.0.1.3680043.2.1143..20060209004943657.84.dcm
```

With `--format json`, the `listening` event has an `output_dir`, and each C-STORE is a `stored`
event, whatever its status, with the `connection`, `peer`, `sop_class`, `sop_instance` and
`transfer_syntax` of the request, and the `status` of the response with its `error_comment` if
it has one. The event of a stored instance also has `path`, its file, and `kept`, `true` where
the existing file was kept, and, where its SOP Instance UID is malformed,
`malformed_sop_instance`, why, as `dcmkit store` has it; that of an instance not stored has none
of them. A malformed `sop_instance` that is digits and periods is printed as it is; any other is
escaped, in quotes:

```json
{"event":"stored","connection":1,"peer":"127.0.0.1:50512","sop_class":"1.2.840.10008.5.1.4.1.1.2","sop_instance":"1.2.826.0.1.3680043.9.9999.545.4","transfer_syntax":"1.2.840.10008.1.2","status":0,"path":"incoming/1.2.826.0.1.3680043.9.9999.545.4.dcm","kept":false}
```

`listen` exits with 1 when it cannot make the output directory, as when it cannot listen.
