"""A pynetdicom peer for the network interop stage (`cargo xtask corpus net`).

Usage:
    python -I net_peer.py scp --ae-title T [--require-called-ae] [--abort-on-echo]
    python -I net_peer.py scu --port P --ae-title T --called-ae T [--abort]

`scp` is a Verification SCP (PS3.4 Annex A) on 127.0.0.1, at a port the operating system
chooses. It prints `{"event": "listening", "port": N}` first, then a JSON object per event of its
associations, each on its own line: `requested` (`called_ae`, `calling_ae`), `accepted`,
`rejected` (`result`, `source`, `reason`: the A-ASSOCIATE-RJ fields, PS3.8 §9.3.4), `echo`
(`message_id`), `released`, `aborted`. It answers a C-ECHO with Success, or, with
`--abort-on-echo`, aborts the association instead of answering (an A-ABORT of the service-user,
PS3.8 §9.3.8). With `--require-called-ae` it rejects a request that does not call its AE title
(rejected-permanent, service-user, called-AE-title-not-recognized). It serves until it is
stopped.

`scu` requests an association with the SCP at 127.0.0.1:P, proposing the Verification SOP Class,
sends a C-ECHO request, and releases the association, or, with `--abort`, aborts it after the
response. It prints one JSON object: `result` (`success`, `failed`, `rejected`, `aborted`), with
`status` once a response came, and `rejection` (`result`, `source`, `reason`) when the request
was rejected. Exits 0 when it ran, whatever the peer did; 2 for a usage error.

pynetdicom logs to stderr. Standard library, pydicom and pynetdicom only; Python 3.10 or later.
"""

import argparse
import json
import logging
import sys
import threading

from pynetdicom import AE, evt
from pynetdicom.sop_class import Verification

# PS3.8 §9.3.4: A-ASSOCIATE-RJ Result, Source, and Reason/Diag.
REJECT_RESULTS = {1: "rejected-permanent", 2: "rejected-transient"}
REJECT_SOURCES = {
    1: "service-user",
    2: "service-provider-acse",
    3: "service-provider-presentation",
}
REJECT_REASONS = {
    (1, 1): "no-reason-given",
    (1, 2): "application-context-name-not-supported",
    (1, 3): "calling-AE-title-not-recognized",
    (1, 7): "called-AE-title-not-recognized",
    (2, 1): "no-reason-given",
    (2, 2): "protocol-version-not-supported",
    (3, 1): "temporary-congestion",
    (3, 2): "local-limit-exceeded",
}

LOCK = threading.Lock()


def emit(**fields):
    """Prints one JSON object on its own line, at once."""
    with LOCK:
        print(json.dumps(fields), flush=True)


def ae_title(value):
    text = value.strip() if isinstance(value, str) else value.decode("ascii", "replace").strip()
    return text


def rejection(primitive):
    """The A-ASSOCIATE-RJ fields of a primitive, as `dcmkit` names them."""
    result, source, reason = primitive.result, primitive.result_source, primitive.diagnostic
    return {
        "result": REJECT_RESULTS.get(result, f"result {result}"),
        "source": REJECT_SOURCES.get(source, f"source {source}"),
        "reason": REJECT_REASONS.get((source, reason), f"reason {reason}"),
    }


def scp(args):
    ae = AE(ae_title=args.ae_title)
    ae.add_supported_context(Verification)
    ae.require_called_aet = args.require_called_ae
    ae.acse_timeout = 30
    ae.dimse_timeout = 30

    def requested(event):
        primitive = event.assoc.requestor.primitive
        if primitive is None:
            return
        emit(
            event="requested",
            called_ae=ae_title(primitive.called_ae_title),
            calling_ae=ae_title(primitive.calling_ae_title),
        )

    def accepted(event):
        emit(event="accepted")

    def rejected(event):
        primitive = event.assoc.acceptor.primitive
        emit(event="rejected", **(rejection(primitive) if primitive is not None else {}))

    def echo(event):
        emit(event="echo", message_id=int(event.request.MessageID))
        if args.abort_on_echo:
            event.assoc.abort()
        return 0x0000

    def released(event):
        emit(event="released")

    def aborted(event):
        emit(event="aborted")

    handlers = [
        (evt.EVT_REQUESTED, requested),
        (evt.EVT_ACCEPTED, accepted),
        (evt.EVT_REJECTED, rejected),
        (evt.EVT_C_ECHO, echo),
        (evt.EVT_RELEASED, released),
        (evt.EVT_ABORTED, aborted),
    ]
    server = ae.start_server(("127.0.0.1", 0), block=False, evt_handlers=handlers)
    emit(event="listening", port=server.server_address[1])
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        pass
    finally:
        server.shutdown()
    return 0


def scu(args):
    ae = AE(ae_title=args.ae_title)
    ae.add_requested_context(Verification)
    ae.acse_timeout = 30
    ae.dimse_timeout = 30
    ae.network_timeout = 30
    assoc = ae.associate("127.0.0.1", args.port, ae_title=args.called_ae)
    if assoc.is_established:
        status = assoc.send_c_echo()
        report = {"result": "failed"}
        if status and "Status" in status:
            report["status"] = int(status.Status)
            if report["status"] == 0x0000:
                report["result"] = "success"
        if args.abort:
            assoc.abort()
            # Only when the association was aborted by us, as asked, is the run a success.
            if report["result"] == "success":
                report["result"] = "aborted"
        elif assoc.is_established:
            assoc.release()
            if not assoc.is_released:
                report["result"] = "failed"
        else:
            # The peer ended it before the response.
            report["result"] = "aborted" if assoc.is_aborted else "failed"
        emit(**report)
    elif assoc.is_rejected:
        emit(result="rejected", rejection=rejection(assoc.acceptor.primitive))
    elif assoc.is_aborted:
        emit(result="aborted")
    else:
        emit(result="failed")
    return 0


def main():
    logging.basicConfig(
        level=logging.INFO, stream=sys.stderr, format="%(levelname)s %(name)s: %(message)s"
    )
    parser = argparse.ArgumentParser(prog="net_peer.py")
    commands = parser.add_subparsers(dest="command", required=True)
    serve = commands.add_parser("scp")
    serve.add_argument("--ae-title", required=True)
    serve.add_argument("--require-called-ae", action="store_true")
    serve.add_argument("--abort-on-echo", action="store_true")
    request = commands.add_parser("scu")
    request.add_argument("--port", type=int, required=True)
    request.add_argument("--ae-title", required=True)
    request.add_argument("--called-ae", required=True)
    request.add_argument("--abort", action="store_true")
    args = parser.parse_args()
    return scp(args) if args.command == "scp" else scu(args)


if __name__ == "__main__":
    sys.exit(main())
