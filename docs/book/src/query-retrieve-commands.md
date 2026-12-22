# Querying and retrieving from the command line

`dcmkit find` queries a DICOM application entity by C-FIND, `dcmkit move` has it send what a
query selects to an application entity by C-MOVE, and `dcmkit get` retrieves that by C-GET into a
directory: the Query/Retrieve Service Class of PS3.4 Annex C, as an SCU of the Patient Root and
Study Root Information Models. They are `dcmkit::services::query_retrieve` on the command line,
with the queries of `dcmkit::query` ([Querying](query.md)): `find_with`, `move_to_with` and
`get_with`, and for `get` the presentation contexts of `GetContexts` and the `Directory` handler
of `dcmkit listen --output-dir`.

```text
dcmkit find [--model study|patient] [--level L] [-k KEY[=VALUE]]... [OPTIONS] [--] <host> <port>
dcmkit move --destination T [--model study|patient] [--level L] [-k KEY=VALUE]... [OPTIONS]
            [--] <host> <port>
dcmkit get [--model study|patient] [--level L] [-k KEY=VALUE]... [--output-dir DIR]
           [--sop-classes AS[,AS...]] [--transfer-syntaxes TS[,TS...]]
           [--on-collision replace|keep|unique] [--naming LAYOUT] [OPTIONS] [--] <host> <port>
```

`OPTIONS` are those of `dcmkit store` ([Storing from the command line](store-command.md)):
`--ae-title` (the calling AE title, `DCMKIT` unless given), `--called-ae` (`ANY-SCP`),
`--priority low|medium|high` (`medium`), `--connect-timeout`, `--acse-timeout`,
`--dimse-timeout` and `--format text|json`. `--dimse-timeout`, how long to wait for each
response, is 60 seconds for `find` and `get`, and has no limit for `move` unless given: a peer
need not send Pending responses while it stores at the destination (PS3.4 §C.4.2.3.1), and may
send nothing until the final response.

```bash
cargo run -p dcmkit-cli -- find -k PatientName='DOE^*' -k StudyDate pacs.example.org 104
cargo run -p dcmkit-cli -- find --level SERIES -k StudyInstanceUID=1.2.3 -k Modality pacs 104
cargo run -p dcmkit-cli -- move --destination WORKSTATION -k StudyInstanceUID=1.2.3 pacs 104
cargo run -p dcmkit-cli -- get --output-dir study -k StudyInstanceUID=1.2.3 pacs 104
```

## The query

`--model` is the information model: `study`, Study Root (PS3.4 §C.6.2), the default, or
`patient`, Patient Root (PS3.4 §C.6.1). `--level` is the Query/Retrieve Level (0008,0052):
`PATIENT` (Patient Root only), `STUDY` (the default), `SERIES` or `IMAGE`, in any case.

Each `-k KEY[=VALUE]` (or `--key`) is a key: `KEY` a keyword of the dictionary, `PatientName`,
or a tag, `0010,0010`, `(0010,0010)` or `00100010`; `VALUE` what it matches, the kind of
matching read from it as PS3.4 §C.2.2.2 tells:

| `VALUE` | Matching |
|---------|----------|
| none, as in `-k StudyDate` | Universal Matching: the key is asked for, and matches anything |
| `DOE^*`, `C?` (PN, LO, SH, CS and the other VRs that allow them) | Wild Card Matching |
| `20240101-20240331`, `20240101-`, `-1200` (DA, TM, DT) | Range Matching |
| `1.2.3\1.2.4` (UI) | List of UID Matching |
| any other | Single Value Matching |

A key given again replaces the one before. A sequence key, or one of a binary VR, takes no
value: Universal Matching only, and so does an attribute whose VR depends on the instance, such
as US or SS. `QueryRetrieveLevel` is `--level`, and `SpecificCharacterSet` is the command's: a
value that is not ASCII makes it `ISO_IR 192`, UTF-8 (of the VRs that Specific Character Set
applies to; the others take ASCII only). `QueryRetrieveView` is refused: it needs Enhanced
Multi-Frame Image Conversion negotiated (PS3.4 §C.4.1.1.3.1), which none of the commands
proposes.

The query is checked against the hierarchical rules of the baseline behavior (PS3.4
§C.4.1.2.1) before anything is sent: the Unique Key of each level above the query level is there
with a single value, and no other key of those levels; the Unique Key of the query level is
there; no key of a level below it. A query that breaks them is a usage error, exit status 2,
which says how:

```text
dcmkit find: not a query of the Patient Root model at the STUDY level: …
```

`find` adds the Unique Key of the query level, for Universal Matching, unless a key gives it, so
that each match says which entity it is.

`move` and `get` add nothing, and ask more: the Identifier of a C-MOVE or C-GET names what is
retrieved by Unique Keys alone (PS3.4 §C.4.2.1.4.1, §C.4.3.1.3.1). Its keys are the Unique Key
of the query level, with one value, or at the STUDY, SERIES and IMAGE levels a list of UIDs, and
the Unique Key of each level above it, with one value (PS3.4 §C.4.2.2.1, §C.4.3.2.1). Any other
key, or a value that names no entity, such as a wild card or none at all, is a usage error:

```text
dcmkit move: -k PatientName (0010,0010): not a Unique Key of the STUDY level or of a level above it; …
dcmkit get: -k PatientID (0010,0020): the Unique Key of the PATIENT level needs one value to name what is retrieved, not Wild Card Matching …
```

To retrieve what a query of other keys selects, `find` it first, and retrieve the UIDs of the
matches.

## dcmkit find

`find` proposes the FIND SOP Class of the model in Explicit VR Little Endian and Implicit VR
Little Endian, sends the query, and prints each match as its Pending response comes: `# match
<n>` and its Identifier, listed as `dcmkit dump` lists a data set; then the number of matches and
the final status, `Success`, or its class, code and name in PS3.4 Table C.4-1, with the Error
Comment of the response:

```text
# match 1
(0008,0020) DA StudyDate                    #8      [20240315]
(0008,0052) CS QueryRetrieveLevel           #6      [STUDY]
(0010,0010) PN PatientName                  #8      [DOE^JANE]
(0020,000D) UI StudyInstanceUID             #32     [1.2.826.0.1.3680043.9.9999.548.1]
1 match; Success
```

No match is no failure: `0 matches; Success`, exit status 0. The same goes for `move` and `get`
of UIDs the peer does not have: `Success; 0 completed, 0 failed, 0 warning`.

## dcmkit move

`move` proposes the MOVE SOP Class of the model and sends a C-MOVE whose Move Destination
(0000,0600) is `--destination`, the AE title of a Storage SCP the peer knows: the peer sends the
instances there, over associations of its own. To receive them here, run `dcmkit listen
--output-dir` under an AE title the peer knows, or use `get`. `move` prints a line per Pending
response with the numbers of sub-operations, a number the response lacks as `?`; then the final
status (PS3.4 Table C.4-2) and the numbers, and a line per instance of the Failed SOP Instance
UID List (0008,0058):

```text
1 remaining, 1 completed, 0 failed, 0 warning
0 remaining, 1 completed, 1 failed, 0 warning
Warning B000H Sub-operations Complete - Some or all yielding Warning and/or some Failure; 1 completed, 1 failed, 0 warning
failed: 1.2.826.0.1.3680043.9.9999.548.1.1.1
```

## dcmkit get

`get` proposes the GET SOP Class of the model, and the Storage SOP Classes of the instances to
receive with an SCP/SCU Role Selection that makes it their SCP (PS3.4 §C.5.3, PS3.7 Annex
D.3.3.4): the instances come back on the same association, by C-STORE sub-operations, and each
is written into `--output-dir` (the current directory unless given, made if it does not exist)
as `dcmkit listen --output-dir` writes it: a Part-10 file, `<SOP Instance UID>.dcm`, its data
set as it arrived, byte for byte. `--on-collision` and `--naming` (with `study` and `patient`)
are those of `listen`
([Storing from the command line](store-command.md)). This side requested the association: the
calling AE title of `--naming calling-ae` is ours, `--ae-title`, and the called one of
`called-ae` the peer's, `--called-ae`.

By default it proposes the 63 common Storage SOP Classes of
`GetContexts::DEFAULT_STORAGE_SOP_CLASSES`, each in a context in Explicit VR Little Endian and
Implicit VR Little Endian, of which the peer accepts one. An instance of another SOP Class, or
one the peer cannot send in the transfer syntax accepted for its SOP Class, such as one it has
compressed and does not decompress, or one stored in the other Little Endian transfer syntax by
a peer that does not convert it, fails at the peer, and counts as a failed sub-operation.
`--sop-classes` names the SOP Classes to propose, UIDs or registry keywords, and
`--transfer-syntaxes` proposes each of them in each of its transfer syntaxes, a context each,
for instances the peer has in them:

```bash
cargo run -p dcmkit-cli -- get --sop-classes CTImageStorage,MRImageStorage \
    --transfer-syntaxes ExplicitVRLittleEndian,ImplicitVRLittleEndian,JPEGLossless \
    --output-dir incoming -k StudyInstanceUID=1.2.3 pacs 104
```

An association has at most 128 presentation contexts (PS3.8 §9.3.2.2), one of them the GET SOP
Class's: more SOP Classes times transfer syntaxes is a usage error. `get` prints a line per
instance received, with the status it answered and, for a stored instance, its file, or the
existing file that was kept, as `listen` does; then the progress and the final status (PS3.4
Table C.4-3) as `move` does:

```text
C-STORE 1.2.826.0.1.3680043.9.9999.548.2.1.1: Success, stored in incoming/1.2.826.0.1.3680043.9.9999.548.2.1.1.dcm
1 remaining, 1 completed, 0 failed, 0 warning
0 remaining, 1 completed, 1 failed, 0 warning
Warning B000H Sub-operations Complete - Some or all yielding Warning and/or some Failure; 1 completed, 1 failed, 0 warning
failed: 1.2.826.0.1.3680043.9.9999.548.2.1.2
```

## Ctrl-C

Ctrl-C, and SIGTERM on Unix, Ctrl-Break or closing the console on Windows, sends a C-CANCEL
request (PS3.7 §9.3.2.3, §9.3.3.3, §9.3.4.3): the matches or the progress the peer sent before it
took it are still printed, and the final status is Cancel, with the numbers of the sub-operations
performed and, as Remaining, of those not initiated; the exit status is 1. `get` sends it at once
while it waits for a message, and once the instance in hand is written while a C-STORE is, never
cutting one off halfway.

What was being read when the signal came is lost: for `find`, a match whose Identifier was
coming in; for `move` and `get`, the Failed SOP Instance UID List of the final response. A peer
that had sent its final response before it took the C-CANCEL answers as it would have, Success
too, and the exit status follows that response: 0 for Success.

A second signal aborts the association (for `get`, the instance in hand too, which leaves no
file). The abort waits up to `--acse-timeout` for the peer to close the connection; a third
signal closes it at once. A signal before the association is established gives up at once, as
there is nothing to cancel yet, and one while the release waits for the peer closes the
connection. Either way the exit status is 1.

## Exit status

The text of the three commands is for people to read, not a stable format to parse. Unless the
run succeeded, the failure goes to stderr as `dcmkit <command>: <kind>: <detail>`:

| Exit status | Kind | When |
|-------------|------|------|
| 0 | | `find`: the final status is Success, with or without matches; `move` and `get`: Success, or a Warning whose sub-operations all succeeded, some with a warning |
| 1 | `failed` | another final status; a failed sub-operation, as the numbers or the Failed SOP Instance UID List say, whatever the status; a match that cannot be read, or a message that is no response to the request; for `get`, an output directory that cannot be made |
| 1 | `cancelled` | a signal cancelled the operation, or aborted the association |
| 2 | | a usage error, such as a query that breaks the hierarchical rules, or for `move` and `get` a key other than the Unique Keys |
| 3 | `rejected` | the association was rejected (A-ASSOCIATE-RJ), or accepted without the SOP Class of the operation |
| 4 | `aborted` | the association was aborted (A-ABORT), the peer broke the protocol, closed the connection or released the association before the final response, or the connection failed |
| 5 | `refused` | the connection could not be opened: refused, unreachable, or a host name that does not resolve |
| 6 | `timed out` | a timeout ran out |

```text
dcmkit move: failed: C-MOVE answered with Warning B000H Sub-operations Complete - Some or all yielding Warning and/or some Failure; 1 completed, 1 failed, 0 warning
```

## JSON

`--format json` prints a JSON object per line (JSON Lines), and nothing on stderr; a summary
event last, whatever happened:

```json
{"event":"match","number":1,"status":65280,"identifier":{"00080052":{"vr":"CS","Value":["STUDY"]},"00100010":{"vr":"PN","Value":[{"Alphabetic":"DOE^JANE"}]},"0020000D":{"vr":"UI","Value":["1.2.826.0.1.3680043.9.9999.548.1"]}}}
{"event":"summary","result":"success","peer":"pacs:104","ae_title":"DCMKIT","called_ae":"ANY-SCP","model":"study","level":"STUDY","matches":1,"status":0}
```

| Event | Command | Keys |
|-------|---------|------|
| `match` | `find` | `number`, from 1; `status` of the Pending response, 65280 (FF00H) or 65281 (FF01H, an Optional Key not supported); `identifier`, the match as the DICOM JSON Model (PS3.18 Annex F) |
| `stored` | `get` | `sop_class`, `sop_instance`, `transfer_syntax` of the C-STORE request; `status` this side answered, and its `error_comment` if any; for a stored instance, `path`, its file, and `kept`, `true` where the existing file was kept, as `listen` has them ([Storing from the command line](store-command.md)) |
| `progress` | `move`, `get` | `remaining`, `completed`, `failed`, `warning` of a Pending response, each absent where the response lacks it |
| `cancel` | all | `signal`, such as `SIGINT` or `Ctrl-C` |
| `error` | all | `message`: something the peer sent that does not end the run, but fails it |
| `summary` | all | as below |

The `summary` has `result` (`success`, `failed`, `cancelled`, `rejected`, `aborted`, `refused`
or `timeout`, as the exit status), `peer`, `ae_title`, `called_ae`, `model` (`study` or
`patient`) and `level`; for `find`, `matches`; for `move`, `destination`; for `get`, `output_dir`,
`received` (the instances given to the directory) and `refused_sop_classes` (the Storage SOP
Classes whose SCP role the peer did not agree, whose instances it cannot send); once the final
response has come, its `status`, an integer, and `error_comment`, and for `move` and `get`
`counts` (`remaining`, `completed`, `failed`, `warning`, as the final response has them) and
`failed_instances`; and, unless the result is `success`, `rejection` and `abort` (the objects
`dcmkit echo` prints) where they apply, and a `message`. Match on `result`, `event` and the
codes, not on `message`, whose wording may change.
