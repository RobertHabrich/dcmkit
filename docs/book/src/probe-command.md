# Probing a peer from the command line

`dcmkit probe` tells what a DICOM application entity accepts. It requests associations with it
(PS3.8 §7.1), proposing the presentation contexts and negotiation items you choose, and reports
the peer's answer to each: which contexts it accepted and in which transfer syntax, which it
rejected and why (PS3.8 §9.3.3.2), its implementation, its maximum PDU length, its answers to
the negotiation items (PS3.7 Annex D.3.3), and whether it answers a C-ECHO. Each accepted
association is released.

```text
dcmkit probe [--context AS[:TS[,TS...]]]... [--storage] [--contexts-file F]
             [--transfer-syntaxes TS[,TS...]] [--each-transfer-syntax] [--no-echo]
             [--max-pdu N] [--role AS:scu|scp|both]... [--async INVOKED:PERFORMED]
             [--extended AS:HEX]... [--common-extended AS:SERVICE_CLASS[:RELATED,...]]...
             [--user NAME [--passcode-file F] | --jwt-file F | --saml-file F | --kerberos-file F]
             [--positive-response]
             [--ae-title T] [--called-ae T] [--connect-timeout S] [--acse-timeout S]
             [--dimse-timeout S] [--format text|json] [--] <host> <port>
```

```bash
cargo run -p dcmkit-cli -- probe localhost 11112
cargo run -p dcmkit-cli -- probe --context CTImageStorage:JPEGBaseline8Bit pacs.example.org 104
cargo run -p dcmkit-cli -- probe --storage --each-transfer-syntax --format json localhost 11112
```

The AE titles, the timeouts, `--format` and the operands are those of
[`dcmkit echo`](echo-listen-commands.md): our AE title is `--ae-title` (`DCMKIT`), the peer's
`--called-ae` (`ANY-SCP`); `--connect-timeout` bounds each TCP connection, `--acse-timeout` the
answer to each association request and to its release, and `--dimse-timeout` the C-ECHO
response. An IPv6 address may be given in brackets, `[::1]`.

## Presentation contexts

`--context AS[:TS[,TS...]]`, repeatable, proposes one presentation context: the abstract syntax
`AS` with the transfer syntaxes `TS`. Each is a UID, or a keyword of the UID registry (PS3.6
Annex A), such as `CTImageStorage` or `ExplicitVRLittleEndian`. A context without transfer
syntaxes proposes the default list, Implicit VR Little Endian and Explicit VR Little Endian;
`--transfer-syntaxes` replaces that list.

`--storage` adds a context for every Storage SOP Class of the registry that is not retired, with
the default list. `--contexts-file F` adds one for each line of `F`, written as the value of
`--context`; blank lines and lines that start with `#` are skipped:

```text
# What our modality sends
CTImageStorage:JPEGBaseline8Bit,ExplicitVRLittleEndian
EnhancedCTImageStorage
1.2.840.10008.5.1.4.1.1.7
```

The contexts are proposed in the order the options give them, and one given twice is proposed
twice. An acceptor chooses one transfer syntax of each context (PS3.8 §9.3.3.2), so a context
with several tells only which one it prefers; `--each-transfer-syntax` splits every context into
one per transfer syntax, which tells each that it accepts.

The Verification SOP Class, in Implicit VR Little Endian and Explicit VR Little Endian, is the
first context of the first association, for the C-ECHO, unless the contexts given propose it;
without any context option it is the only one. The C-ECHO is sent once, on the first association
that accepts it. `--no-echo` leaves the Verification SOP Class out, unless given, and sends no
C-ECHO.

An association can have at most 128 presentation contexts, whose IDs are the odd numbers 1 to
255 (PS3.8 §9.3.2.2). More go to as many associations as they need, one after the other, 128 to
each but the last, each numbered 1, 3, 5 and so on (`ProposedContext::batched` in
`dcmkit::net::negotiation`). The report is one.

## Negotiation items

| Option | Item | Goes with |
|--------|------|-----------|
| `--max-pdu N` | our Maximum Length, 1 to 4294967295 (PS3.8 Annex D.1); 1048576 unless given | every association |
| `--async INVOKED:PERFORMED` | an Asynchronous Operations Window, each number 0 to 65535, 0 for unlimited (PS3.7 Annex D.3.3.3) | every association |
| `--role AS:scu\|scp\|both` | our roles for `AS` (PS3.7 Annex D.3.3.4) | the associations that propose `AS` |
| `--extended AS:HEX` | a SOP Class Extended Negotiation, its application information in hexadecimal (PS3.7 Annex D.3.3.5) | the associations that propose `AS` |
| `--common-extended AS:SERVICE_CLASS[:RELATED,...]` | a SOP Class Common Extended Negotiation (PS3.7 Annex D.3.3.6) | the associations that propose `AS` |
| `--user NAME` | a user identity, the user name (PS3.7 Annex D.3.3.7) | every association |
| `--user NAME --passcode-file F` | the user name and the passcode in `F` | every association |
| `--jwt-file F`, `--saml-file F`, `--kerberos-file F` | the JSON Web Token, SAML assertion or Kerberos service ticket in `F` | every association |
| `--positive-response` | asks for the server's response to the user identity | every association |

`--role`, `--extended` and `--common-extended` are repeatable, once for each SOP Class, and the
SOP Class must be one that a context proposes. One user identity at most: the kinds exclude each
other. A secret comes from a file only, never from the command line, which other users of the
system may see; a passcode or a JSON Web Token loses one line ending at the end of its file. It
is never printed: the report tells only whether the server responded. Our implementation
identity is the library's.

`--max-pdu 0`, which would announce no maximum, is refused: the library always bounds the PDUs it
receives.

## The report

The text, the default, is for people to read, not a stable format to parse. For each
association: its number and result, with the peer's implementation and maximum PDU length if it
accepted (`accepted, then aborted` or `accepted, then timed out` if it was lost in the C-ECHO or
the release), its answers to the negotiation items, a line per presentation context as `echo` prints
it, the C-ECHO status after the association it was sent on, and `released`. A summary ends it:

```text
association 1: accepted, implementation 1.2.826.0.1.3680043.9.9999 (ACME_2.1), max PDU length 16384
  role CT Image Storage (1.2.840.10008.5.1.4.1.1.2): SCU and SCP
  user identity: no server response
context 1: Verification SOP Class (1.2.840.10008.1.1): accepted, Implicit VR Little Endian: Default Transfer Syntax for DICOM (1.2.840.10008.1.2)
context 3: CT Image Storage (1.2.840.10008.5.1.4.1.1.2): rejected: transfer-syntaxes-not-supported
C-ECHO status 0000H (Success)
released
1 of 2 presentation contexts accepted, in 1 association
```

A failure goes to stderr as `dcmkit probe: <kind>: association <n>: <detail>`, the kind one of
`aborted`, `refused` and `timed out`:

```text
dcmkit probe: refused: association 1: cannot connect to localhost:11112: Connection refused (os error 111)
```

`--format json` prints one JSON object on one line, for a failure too, and nothing on stderr:

```json
{"result":"completed","peer":"localhost:11112","ae_title":"DCMKIT","called_ae":"ANY-SCP","echo":{"status":0},"associations":[{"result":"accepted","implementation":{"class_uid":"1.2.826.0.1.3680043.9.9999","version_name":"ACME_2.1"},"max_pdu_length":16384,"contexts":[{"id":1,"abstract_syntax":"1.2.840.10008.1.1","transfer_syntaxes":["1.2.840.10008.1.2","1.2.840.10008.1.2.1"],"result":"accepted","transfer_syntax":"1.2.840.10008.1.2"},{"id":3,"abstract_syntax":"1.2.840.10008.5.1.4.1.1.2","transfer_syntaxes":["1.2.840.10008.1.2.4.50"],"result":"transfer-syntaxes-not-supported"}]}]}
```

| Key | Value |
|-----|-------|
| `result` | the outcome of the probe, as the exit status: `completed`, `aborted`, `refused` or `timeout` |
| `peer` | the host and port as given, `host:port` |
| `ae_title`, `called_ae` | the calling and the called AE title |
| `echo` | the C-ECHO: `status` (an integer, `0` for Success) and `error_comment` if a response came; `{"result":"not-accepted"}` when no association accepted the Verification SOP Class with us as its SCU (PS3.7 Annex D.3.3.4); `{"result":"failed","message":…}` for a wrong answer, or an association that failed before it answered. Absent with `--no-echo`, or when the probe stopped before it |
| `associations` | an object for each association, in order |

Each association has:

| Key | Value |
|-----|-------|
| `result` | `accepted`, `rejected`, `aborted`, `timeout`, `refused`, or `not-tried` after a failure of an earlier one |
| `rejection` | of an A-ASSOCIATE-RJ: its `result`, `source` and `reason`, as `echo` prints them (PS3.8 §9.3.4) |
| `abort` | of the peer's A-ABORT: its `source` and, but for the service-user, its `reason` (PS3.8 §9.3.8) |
| `message` | for a failure, what went wrong |
| `implementation` | once accepted: the peer's `class_uid` and, if it sent one, `version_name` |
| `max_pdu_length` | once accepted: the peer's Maximum Length, `0` for no maximum |
| `asynchronous_operations` | the peer's answer, `invoked` and `performed`, if it gave one |
| `roles` | if roles were proposed: the peer's answers, each with `sop_class`, `scu` and `scp` (`true` or `false`); a role not answered is not accepted |
| `extended` | if extended negotiations were proposed: the peer's answers, each with `sop_class` and `information` in lowercase hexadecimal |
| `user_identity` | if a user identity was proposed: `server_response`, whether the peer sent one |
| `contexts` | always: each proposed context with its `id`, `abstract_syntax`, `transfer_syntaxes` (those proposed), `result` (`accepted`; `user-rejection`, `no-reason`, `abstract-syntax-not-supported`, `transfer-syntaxes-not-supported`; `result <code>` for a code the standard does not define; `no-answer` when the acceptance has none; `not-negotiated` for an association that was not accepted) and, if accepted, its `transfer_syntax` |

A key is absent where it does not apply. Match on `result` and the codes, not on `message`, whose
wording may change.

## Exit status

The exit status is the outcome of the probe, not the peer's answers: rejected contexts, a
rejected association, and a C-ECHO answered with another status than Success, or wrongly, are in
the report only.

| Exit status | Kind | When |
|-------------|------|------|
| 0 | | every association was answered: accepted and released, or rejected |
| 2 | | a usage error, a context file or a secret file that cannot be read among them |
| 4 | `aborted` | an association was aborted (A-ABORT), the peer broke the protocol, or the connection failed, a failed release included |
| 5 | `refused` | the connection could not be opened: refused, unreachable, or a host name that does not resolve |
| 6 | `timed out` | a timeout ran out |

After a 4, 5 or 6 the associations left are not tried: they are reported `not-tried`, with their
contexts. After a rejection the next association is still tried.
