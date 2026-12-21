# Checking a connection from the command line

`dcmkit echo` checks that a DICOM application entity answers: it opens an association with it,
sends a C-ECHO request, the Verification SOP Class of PS3.4 Annex A, and releases the
association. `dcmkit listen` is the other side: a Verification SCP that answers each C-ECHO with
Success, until it is stopped. They are `dcmkit::net` and `dcmkit::services` on the command line:
an association, the server, and C-ECHO as SCU and SCP.

```text
dcmkit echo [--ae-title T] [--called-ae T] [--connect-timeout S] [--acse-timeout S]
            [--dimse-timeout S] [--format text|json] [--] <host> <port>
dcmkit listen [--ae-title T] [--require-called-ae] [--bind ADDR] [--acse-timeout S]
              [--dimse-timeout S] [--shutdown-deadline S] [--max-associations-per-peer N]
              [--max-association-duration S] [--format text|json] [--] <port>
```

```bash
cargo run -p dcmkit-cli -- listen 11112
cargo run -p dcmkit-cli -- echo localhost 11112
cargo run -p dcmkit-cli -- echo --ae-title MY-SCU --called-ae PACS pacs.example.org 104
cargo run -p dcmkit-cli -- echo --format json --acse-timeout 5 localhost 11112
```

## AE titles and timeouts

`--ae-title` is our own AE title in both commands: the calling AE title of `echo`; for `listen`,
its own title, the one it announces and the one `--require-called-ae` insists on (without that
option, `listen` answers whatever AE title a request calls). It is `DCMKIT` unless given. `--called-ae` is the peer's, the called AE title
of `echo`'s request, `ANY-SCP` unless given. An AE title is 1 to 16 characters of printable ASCII
without a backslash; spaces around it do not count (PS3.8 §9.3.2). A title that is not one is a
usage error.

`listen` answers whatever AE title a request calls, unless `--require-called-ae` is given: then a
request that calls another title than its `--ae-title` is rejected, rejected-permanent by the
service-user with the reason called-AE-title-not-recognized (PS3.8 §9.3.4). It listens on
`--bind`, `0.0.0.0` unless given; port 0 lets the operating system choose a port, which its first
line tells.

The timeouts are in seconds, a positive decimal number such as `30` or `0.5`; none waits for ever.

| Option | Default | What it bounds |
|--------|---------|----------------|
| `--connect-timeout` | 30 | `echo`: opening the TCP connection |
| `--acse-timeout` | 30 | the answer to the association request and to its release; `listen`: the request to come, and the peer to close the connection afterwards (the ARTIM timer, PS3.8 §9.1.5) |
| `--dimse-timeout` | 60 | while the association is established: the response to the C-ECHO, the peer's next message |
| `--max-association-duration` | none | `listen`: how long an association may last once established; then it is aborted |

`listen` holds at most 32 associations at once, and one peer, by its IP address, at most 8:
`--max-associations-per-peer N` sets that number, `0` for no limit of its own, as hosts behind
one NAT gateway share an address. A connection beyond either limit is rejected,
rejected-transient by the service-provider with the reason local-limit-exceeded (PS3.8 §9.3.4).

## dcmkit echo

`echo` proposes one presentation context, the Verification SOP Class in Implicit VR Little Endian
or Explicit VR Little Endian, and prints a line per proposed context, whether it was accepted and
in which transfer syntax, or why not (PS3.8 §9.3.3.2); the status of the C-ECHO response, with its
name (PS3.7 §9.1.5.1.4); and `released`:

```text
context 1: Verification SOP Class (1.2.840.10008.1.1): accepted, Implicit VR Little Endian: Default Transfer Syntax for DICOM (1.2.840.10008.1.2)
C-ECHO status 0000H (Success)
released
```

A failure goes to stderr as `dcmkit echo: <kind>: <detail>`, and the exit status tells the kinds
apart:

| Exit status | Kind | When |
|-------------|------|------|
| 0 | | the peer answered with Success, and the association was released |
| 1 | `failed` | the peer answered with another status, or with a message that is no answer to the request |
| 2 | | a usage error |
| 3 | `rejected` | the association was rejected (A-ASSOCIATE-RJ), or accepted without the Verification SOP Class |
| 4 | `aborted` | the association was aborted (A-ABORT), the peer broke the protocol, closed the connection or released the association before it answered, or the connection failed |
| 5 | `refused` | the connection could not be opened: refused, unreachable, or a host name that does not resolve |
| 6 | `timed out` | a timeout ran out |

```text
dcmkit echo: rejected: rejected-permanent by the service-user: called-AE-title-not-recognized
dcmkit echo: refused: cannot connect to localhost:11112: Connection refused (os error 111)
```

A release that fails after a C-ECHO answered with Success gives the status of its failure, 4 or 6.

The text is for people to read, not a stable format to parse. `--format json` prints one JSON
object on one line, for a failure too, and nothing on stderr:

```json
{"result":"success","peer":"localhost:11112","ae_title":"DCMKIT","called_ae":"ANY-SCP","contexts":[{"id":1,"abstract_syntax":"1.2.840.10008.1.1","result":"accepted","transfer_syntax":"1.2.840.10008.1.2"}],"status":0}
```

```json
{"result":"rejected","peer":"localhost:11112","ae_title":"DCMKIT","called_ae":"PACS","rejection":{"result":"rejected-permanent","source":"service-user","reason":"called-AE-title-not-recognized"},"message":"rejected-permanent by the service-user: called-AE-title-not-recognized"}
```

| Key | Value |
|-----|-------|
| `result` | `success`, `failed`, `rejected`, `aborted`, `refused` or `timeout`, as the exit status |
| `peer` | the host and port as given, `host:port` |
| `ae_title`, `called_ae` | the calling and the called AE title |
| `contexts` | once the association is established: per proposed context its `id`, `abstract_syntax`, `result` (`accepted`, or the reason it was not: `user-rejection`, `no-reason`, `abstract-syntax-not-supported`, `transfer-syntaxes-not-supported`, or `no-answer` when the acceptance has no answer for the context) and, if accepted, its `transfer_syntax` |
| `status` | once a response has come: its status, an integer (`0` for Success) |
| `error_comment` | the Error Comment of the response, if it has one |
| `rejection` | of an A-ASSOCIATE-RJ: its `result`, `source` (`service-user`, `service-provider-acse`, `service-provider-presentation`) and `reason`, as PS3.8 §9.3.4 names them |
| `abort` | of the peer's A-ABORT: its `source` (`service-user`, `service-provider`) and, but for the service-user, its `reason` (PS3.8 §9.3.8) |
| `message` | for a failure, what went wrong |

A key is absent where it does not apply. Match on `result`, `status` and the codes, not on
`message`, whose wording may change.

## dcmkit listen

`listen` accepts associations that propose the Verification SOP Class, in Implicit VR Little
Endian or Explicit VR Little Endian, and answers each C-ECHO request with Success; any other
request is refused, and the association goes on. It prints a line per event as it happens, the
first one the address it listens on:

```text
listening on 0.0.0.0:11112 as DCMKIT
[1] 127.0.0.1:50512 opened: ECHOSCU -> DCMKIT
[1] C-ECHO: Success
[1] ended: released by the peer
[2] 127.0.0.1:50518 rejected: rejected-permanent by the service-user: called-AE-title-not-recognized
shutting down (SIGINT)
```

Each connection has a number, in brackets, that its lines share. `--format json` prints a JSON
object per event and line (JSON Lines), whose `event` is one of `listening`, `opened`, `echo`,
`rejected`, `ended`, `connection_failed`, `accept_failed`, `shutdown` and `shutdown_at_once`; the
events of a connection carry its `connection` number and `peer` address:

```json
{"event":"listening","address":"0.0.0.0:11112","ae_title":"DCMKIT"}
{"event":"opened","connection":1,"peer":"127.0.0.1:50512","calling_ae":"ECHOSCU","called_ae":"DCMKIT"}
{"event":"echo","connection":1,"peer":"127.0.0.1:50512","message_id":1,"status":0}
{"event":"ended","connection":1,"peer":"127.0.0.1:50512","reason":"peer_released","message":"released by the peer"}
{"event":"shutdown","signal":"SIGINT"}
```

A `rejected` event has a `reason` (`policy` for a request the SCP rejected, with the
`rejection` object as `echo` prints it; `limit_exceeded`, `peer_limit_exceeded`, `overloaded`,
`negotiation_timeout`, `shutting_down` or `panicked` for the server's own reasons) and a
`message`. An `ended` event has a `reason` (`released`, `peer_released`, `peer_aborted` with the
`abort` object, `aborted` for one the SCP aborted, `failed`, `panicked`, `duration_exceeded` or
`shut_down`) and a `message`; `connection_failed` and `accept_failed` have a
`message`. A reason or an event that a later version of the library adds, and this version of
`listen` does not know, is printed as `other`, with a `message` that describes it.

Ctrl-C stops `listen`, on every system; so do SIGTERM on Unix, and Ctrl-Break or closing the
console on Windows. It stops accepting connections, gives the associations still open 10 seconds
to end (`--shutdown-deadline SECONDS` sets the time; `0` aborts them at once), aborts those that
have not, and exits with status 0. A second signal while it waits, a second Ctrl-C, ends the wait:
it logs `shutting down at once (SIGINT)` (the `shutdown_at_once` event with `--format json`),
aborts every association still open with an A-ABORT at once, and exits with status 1: the status is 1
whenever a second signal was received during the shutdown. Closing the console on Windows gives the
process only about 5 seconds before Windows ends it, whatever the deadline, and there is no
second signal to give then, so associations still open may not get their time. It also exits with
1 when it cannot listen on the address, or cannot handle the signals, and with 2 for a usage
error.

With `--output-dir`, `listen` is a Storage SCP too, and writes what peers send into a directory:
see [Storing from the command line](store-command.md).
