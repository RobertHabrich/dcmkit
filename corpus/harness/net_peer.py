"""A pynetdicom peer for the network interop stage (`cargo xtask corpus net`).

Usage:
    python -I net_peer.py scp --ae-title T [--require-called-ae] [--abort-on-echo]
                             [--max-pdu N] [--context JSON]... [--user-identity-response]
                             [--extended-answer UID=HEX]... [--async-ops] [--common-extended]
    python -I net_peer.py scu --port P --ae-title T --called-ae T [--abort]
    python -I net_peer.py get --port P --ae-title T --called-ae T --out DIR
                             --storage UID [--storage UID]... UID...

`scp` is a Verification SCP (PS3.4 Annex A) on 127.0.0.1, at a port the operating system
chooses. It prints `{"event": "listening", "port": N}` first, then a JSON object per event of its
associations, each on its own line: `requested` (`called_ae`, `calling_ae`), `accepted`,
`rejected` (`result`, `source`, `reason`: the A-ASSOCIATE-RJ fields, PS3.8 §9.3.4), `echo`
(`message_id`), `released`, `aborted`. It answers a C-ECHO with Success, or, with
`--abort-on-echo`, aborts the association instead of answering (an A-ABORT of the service-user,
PS3.8 §9.3.8). With `--require-called-ae` it rejects a request that does not call its AE title
(rejected-permanent, service-user, called-AE-title-not-recognized). It serves until it is
stopped.

For `dcmkit probe`, `scp` can also support more than the Verification SOP Class (PS3.8 §9.3.3.2):
`--context` (repeatable) is a JSON object `{"uid": AS, "ts": [TS, ...], "scu": bool, "scp": bool}`,
a SOP Class it accepts in these transfer syntaxes (the default ones without `ts`), and, with
`scu` and `scp`, the roles it grants a requestor that proposes role selection for it (PS3.7 Annex
D.3.3.4: the requestor's SCU role and SCP role; without them it ignores a proposal). `--max-pdu N`
is its Maximum Length (PS3.8 Annex D.1). `--user-identity-response` binds a handler to the User
Identity negotiation (PS3.7 Annex D.3.3.7) that verifies every identity and answers a positive
response request with a server response; pynetdicom answers one for the Kerberos, SAML and JSON
Web Token kinds only. Without it the identity is ignored, as pynetdicom does without a handler.
`requested` then also carries `roles` (`{AS: [scu, scp]}`, the proposed role selection) and
`contexts` (`[[AS, [TS, ...]], ...]`, the presentation contexts proposed, in order), and the
handler prints `user_identity` (`user_id_type`, `positive_response_requested`).

Three more negotiation items are bound to a handler by a flag each, which prints an event and
answers as pynetdicom does. `--extended-answer UID=HEX` (repeatable) binds the SOP Class Extended
Negotiation handler (PS3.7 Annex D.3.3.5): it prints `extended` (`app_info`, `{AS: HEX}`, the
application information proposed) and answers with the information `HEX` for each `UID` given,
and for no other SOP Class. `--async-ops` binds the Asynchronous Operations Window handler (PS3.7
Annex D.3.3.3): it prints `async_ops` (`invoked`, `performed`, as proposed); pynetdicom answers a
window of 1 and 1 whatever the handler returns. `--common-extended` binds the SOP Class Common
Extended Negotiation handler (PS3.7 Annex D.3.3.6): it prints `common_extended` (`items`,
`{AS: {"service_class": UID, "related": [UID, ...]}}`) and accepts none, as nothing of it is
answered.

`scu` requests an association with the SCP at 127.0.0.1:P, proposing the Verification SOP Class,
sends a C-ECHO request, and releases the association, or, with `--abort`, aborts it after the
response. It prints one JSON object: `result` (`success`, `failed`, `rejected`, `aborted`), with
`status` once a response came, and `rejection` (`result`, `source`, `reason`) when the request
was rejected. Exits 0 when it ran, whatever the peer did; 2 for a usage error.

`scu` and `get` report a rejection from the A-ASSOCIATE-RJ PDU that arrived, not from the state
pynetdicom leaves the association in (see `associate`).

`get` is a C-GET SCU of the Study Root model (PS3.4 §C.4.3): it requests an association with the
SCP at 127.0.0.1:P, proposing the Study Root GET SOP Class and, for each `--storage` SOP Class, one
presentation context with Implicit and Explicit VR Little Endian and an SCP/SCU Role Selection that
takes the SCP role (PS3.7 Annex D.3.3.4). It sends a C-GET of the studies whose Study Instance
UIDs are given, at the STUDY level, and writes each instance a C-STORE brings into DIR as
`<SOP Instance UID>.dcm`, the data set as it arrived, answering Success. It prints a JSON object
per instance, `stored` (`sop_instance`, `transfer_syntax`), and then `result` (`result`:
`completed`, `rejected`, `aborted` or `failed`; `status`, `completed`, `failed`, `warning` of the
final response, and `failed_instances`, its Failed SOP Instance UID List). Exits 0 when it ran.

pynetdicom logs to stderr. Standard library, pydicom and pynetdicom only; Python 3.10 or later.
"""

import argparse
import json
import logging
import sys
import threading

from pydicom.dataset import Dataset
from pydicom.uid import UID, ExplicitVRLittleEndian, ImplicitVRLittleEndian
from pynetdicom import AE, build_role, evt
from pynetdicom.pdu import A_ASSOCIATE_RJ
from pynetdicom.sop_class import StudyRootQueryRetrieveInformationModelGet, Verification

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


def associate(ae, args, evt_handlers=(), **kwargs):
    """Requests an association with the SCP at 127.0.0.1:`args.port`.

    Returns it, and the A-ASSOCIATE-RJ fields (PS3.8 §9.3.4) when the request was rejected,
    else None. They are taken from the PDU as pynetdicom decodes it, not from the association:
    pynetdicom 3.0.4 closes the socket as soon as it has read the rejection, and its requestor,
    finding the socket closed before it looks for the response, aborts the association and
    never marks it rejected (`ACSE._negotiate_as_requestor`, #772). The handler runs in the
    thread that reads the PDU, before that thread closes the socket.
    """
    rejections = []

    def received(event):
        if isinstance(event.pdu, A_ASSOCIATE_RJ):
            rejections.append(rejection(event.pdu.to_primitive()))

    assoc = ae.associate(
        "127.0.0.1",
        args.port,
        ae_title=args.called_ae,
        evt_handlers=[(evt.EVT_PDU_RECV, received), *evt_handlers],
        **kwargs,
    )
    return assoc, rejections[0] if rejections else None


def scp(args):
    ae = AE(ae_title=args.ae_title)
    ae.add_supported_context(Verification)
    for spec in args.context:
        context = json.loads(spec)
        ae.add_supported_context(
            context["uid"],
            context.get("ts"),
            scu_role=context.get("scu"),
            scp_role=context.get("scp"),
        )
    if args.max_pdu is not None:
        ae.maximum_pdu_size = args.max_pdu
    ae.require_called_aet = args.require_called_ae
    answers = dict(answer.split("=", 1) for answer in args.extended_answer)
    ae.acse_timeout = 30
    ae.dimse_timeout = 30

    def requested(event):
        primitive = event.assoc.requestor.primitive
        if primitive is None:
            return
        roles = {
            str(uid): [item.scu_role, item.scp_role]
            for uid, item in event.assoc.requestor.role_selection.items()
        }
        contexts = [
            [str(context.abstract_syntax), [str(syntax) for syntax in context.transfer_syntax]]
            for context in event.assoc.requestor.requested_contexts
        ]
        emit(
            event="requested",
            called_ae=ae_title(primitive.called_ae_title),
            calling_ae=ae_title(primitive.calling_ae_title),
            roles=roles,
            contexts=contexts,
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

    def user_identity(event):
        kind = int(event.user_id_type)
        emit(
            event="user_identity",
            user_id_type=kind,
            positive_response_requested=bool(
                event.assoc.requestor.user_identity.positive_response_requested
            ),
        )
        # PS3.7 Annex D.3.3.7: a server response for the Kerberos, SAML and JWT kinds.
        return True, (b"server-response" if kind in (3, 4, 5) else None)

    def extended(event):
        emit(
            event="extended",
            app_info={str(uid): bytes(info).hex() for uid, info in event.app_info.items()},
        )
        return {UID(uid): bytes.fromhex(info) for uid, info in answers.items()}

    def async_ops(event):
        emit(event="async_ops", invoked=int(event.nr_invoked), performed=int(event.nr_performed))

    def common_extended(event):
        emit(
            event="common_extended",
            items={
                str(uid): {
                    "service_class": str(item.service_class_uid),
                    "related": [str(related) for related in item.related_general_sop_class_identification],
                }
                for uid, item in event.items.items()
            },
        )
        return {}

    handlers = [
        (evt.EVT_REQUESTED, requested),
        (evt.EVT_ACCEPTED, accepted),
        (evt.EVT_REJECTED, rejected),
        (evt.EVT_C_ECHO, echo),
        (evt.EVT_RELEASED, released),
        (evt.EVT_ABORTED, aborted),
    ]
    if args.user_identity_response:
        handlers.append((evt.EVT_USER_ID, user_identity))
    if answers:
        handlers.append((evt.EVT_SOP_EXTENDED, extended))
    if args.async_ops:
        handlers.append((evt.EVT_ASYNC_OPS, async_ops))
    if args.common_extended:
        handlers.append((evt.EVT_SOP_COMMON, common_extended))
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
    assoc, rejected = associate(ae, args)
    if rejected is not None:
        emit(result="rejected", rejection=rejected)
    elif assoc.is_established:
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
    elif assoc.is_aborted:
        emit(result="aborted")
    else:
        emit(result="failed")
    return 0


def get(args):
    ae = AE(ae_title=args.ae_title)
    ae.acse_timeout = 30
    ae.dimse_timeout = 30
    ae.network_timeout = 30
    ae.add_requested_context(StudyRootQueryRetrieveInformationModelGet)
    roles = []
    for uid in args.storage:
        ae.add_requested_context(uid, [ImplicitVRLittleEndian, ExplicitVRLittleEndian])
        roles.append(build_role(uid, scp_role=True))

    def store(event):
        uid = str(event.request.AffectedSOPInstanceUID)
        with open(f"{args.out}/{uid}.dcm", "wb") as file:
            file.write(event.encoded_dataset(include_meta=True))
        emit(event="stored", sop_instance=uid, transfer_syntax=str(event.context.transfer_syntax))
        return 0x0000

    assoc, rejected = associate(ae, args, [(evt.EVT_C_STORE, store)], ext_neg=roles)
    if rejected is not None or not assoc.is_established:
        result = "rejected" if rejected else "aborted" if assoc.is_aborted else "failed"
        emit(event="result", result=result)
        return 0
    query = Dataset()
    query.QueryRetrieveLevel = "STUDY"
    query.StudyInstanceUID = args.study
    report = {"result": "failed"}
    try:
        for status, identifier in assoc.send_c_get(query, StudyRootQueryRetrieveInformationModelGet):
            if "Status" not in status:
                break
            report["status"] = int(status.Status)
            for key, name in [
                ("completed", "NumberOfCompletedSuboperations"),
                ("failed", "NumberOfFailedSuboperations"),
                ("warning", "NumberOfWarningSuboperations"),
            ]:
                if name in status:
                    report[key] = int(getattr(status, name))
            if identifier is not None and "FailedSOPInstanceUIDList" in identifier:
                failed = identifier.FailedSOPInstanceUIDList
                # One UID is a str, several a MultiValue.
                uids = [failed] if isinstance(failed, str) else failed
                report["failed_instances"] = [str(uid) for uid in uids]
            if report["status"] not in (0xFF00, 0xFF01):
                report["result"] = "completed"
    except Exception:
        # The association's threads would keep the process alive.
        assoc.abort()
        raise
    if assoc.is_established:
        assoc.release()
    elif assoc.is_aborted:
        report["result"] = "aborted"
    emit(event="result", **report)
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
    serve.add_argument("--max-pdu", type=int)
    serve.add_argument("--context", action="append", default=[])
    serve.add_argument("--user-identity-response", action="store_true")
    serve.add_argument("--extended-answer", action="append", default=[])
    serve.add_argument("--async-ops", action="store_true")
    serve.add_argument("--common-extended", action="store_true")
    request = commands.add_parser("scu")
    request.add_argument("--port", type=int, required=True)
    request.add_argument("--ae-title", required=True)
    request.add_argument("--called-ae", required=True)
    request.add_argument("--abort", action="store_true")
    retrieve = commands.add_parser("get")
    retrieve.add_argument("--port", type=int, required=True)
    retrieve.add_argument("--ae-title", required=True)
    retrieve.add_argument("--called-ae", required=True)
    retrieve.add_argument("--out", required=True)
    retrieve.add_argument("--storage", action="append", required=True)
    retrieve.add_argument("study", nargs="+")
    args = parser.parse_args()
    return {"scp": scp, "scu": scu, "get": get}[args.command](args)


if __name__ == "__main__":
    sys.exit(main())
