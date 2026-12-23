//! The answer to a request by a policy, and the requestor's check of it.

use std::num::NonZeroU32;

use dcmkit::core::Uid;
use dcmkit::dictionary::uids;
use dcmkit::net::negotiation::{
    Acceptor, AgreementError, Answer, AnsweredContext, AssociationAccept, AssociationRequest,
    AsynchronousOperations, CommonExtendedNegotiation, ContextResult, Credentials,
    ExtendedNegotiation, Name, ProposedContext, RoleSelection, Roles, ServerResponse,
    UnproposedTransferSyntax, UserIdentity,
};
use dcmkit::net::pdu::{
    Abort, AbortReason, AssociateRj, RejectResult, RejectSource, UserRejectReason,
};
use dcmkit::parser::Implementation;

const IMPLICIT: &str = uids::IMPLICIT_VR_LITTLE_ENDIAN;
const EXPLICIT: &str = uids::EXPLICIT_VR_LITTLE_ENDIAN;
const BIG: &str = uids::EXPLICIT_VR_BIG_ENDIAN;
const CT: &str = uids::CT_IMAGE_STORAGE;
const MR: &str = uids::MR_IMAGE_STORAGE;

const NO_ROLE: Roles = Roles {
    scu: false,
    scp: false,
};

fn uid(uid: &str) -> Uid {
    Uid::new(uid).expect("a UID")
}

fn identity() -> Implementation {
    Implementation::new("1.2.3", "ACME_1").expect("an identity")
}

/// A request for these abstract syntaxes, each with its transfer syntaxes.
fn request(contexts: &[(&str, &[&str])]) -> AssociationRequest {
    let contexts = contexts
        .iter()
        .map(|(name, syntaxes)| (uid(name), syntaxes.iter().map(|name| uid(name))));
    AssociationRequest::new(
        "CALLED".parse().unwrap(),
        "CALLING".parse().unwrap(),
        identity(),
        ProposedContext::numbered(contexts).unwrap(),
    )
}

/// Supports CT in Explicit and Implicit VR Little Endian, Explicit preferred.
fn acceptor() -> Acceptor {
    Acceptor::new(identity()).with_abstract_syntax(uid(CT), [uid(EXPLICIT), uid(IMPLICIT)])
}

#[track_caller]
fn accepted(answer: Answer) -> AssociationAccept {
    match answer {
        Answer::Accept(accept) => accept,
        Answer::Reject(reject) => panic!("{reject:?}"),
    }
}

fn results(accept: &AssociationAccept) -> Vec<(u8, ContextResult)> {
    let contexts = accept.contexts.iter();
    contexts
        .map(|context| (context.id, context.result.clone()))
        .collect()
}

fn rejected(reason: UserRejectReason) -> Answer {
    Answer::Reject(AssociateRj {
        result: RejectResult::Permanent,
        source: RejectSource::ServiceUser(reason),
    })
}

fn role(sop_class: &str, roles: Roles) -> RoleSelection {
    RoleSelection {
        sop_class: uid(sop_class).into(),
        roles,
    }
}

/// The name with the padding a UI value would have, which is malformed here.
fn padded(name: &str) -> Name {
    Name::Invalid([name.as_bytes(), b"\0"].concat())
}

// Covers: REQ-NET-0002
#[test]
fn every_context_gets_its_own_result() {
    let request = request(&[
        (CT, &[BIG, IMPLICIT, EXPLICIT]),
        (CT, &[BIG, IMPLICIT]),
        (CT, &[BIG]),
        (MR, &[IMPLICIT]),
    ]);
    let accept = accepted(acceptor().answer(&request));
    assert_eq!(
        results(&accept),
        [
            // Our order of preference, not the requestor's.
            (1, ContextResult::accepted(uid(EXPLICIT))),
            (3, ContextResult::accepted(uid(IMPLICIT))),
            (5, ContextResult::TransferSyntaxesNotSupported),
            (7, ContextResult::AbstractSyntaxNotSupported),
        ]
    );
    assert_eq!(accept.user_information.implementation, identity().into());

    let usable = request.accepted_contexts(&accept).unwrap();
    let usable: Vec<_> = usable
        .iter()
        .map(|c| {
            (
                c.id,
                c.abstract_syntax,
                c.transfer_syntax,
                c.requestor_roles,
            )
        })
        .collect();
    assert_eq!(
        usable,
        [
            (1, uid(CT), uid(EXPLICIT), Roles::SCU),
            (3, uid(CT), uid(IMPLICIT), Roles::SCU)
        ]
    );
}

// Covers: REQ-NET-0002
#[test]
fn an_acceptance_may_have_no_accepted_context() {
    let request = request(&[(CT, &[IMPLICIT])]);
    let accept = accepted(Acceptor::new(identity()).answer(&request));
    assert_eq!(
        results(&accept),
        [(1, ContextResult::AbstractSyntaxNotSupported)]
    );
    assert_eq!(request.accepted_contexts(&accept), Ok(Vec::new()));
    let pdu = accept.to_pdu(&request.to_pdu().unwrap()).unwrap();
    assert_eq!(AssociationAccept::from_pdu(&pdu), Ok(accept));
}

// Covers: REQ-NET-0002
#[test]
fn malformed_names_are_never_accepted() {
    let mut request = request(&[
        (CT, &[IMPLICIT, IMPLICIT]),
        (CT, &[IMPLICIT]),
        (CT, &[EXPLICIT]),
    ]);
    request.contexts[0].transfer_syntaxes[0] = padded(EXPLICIT);
    request.contexts[1].abstract_syntax = padded(CT);
    request.contexts[2].transfer_syntaxes[0] = padded(EXPLICIT);
    let expected = [
        (1, ContextResult::accepted(uid(IMPLICIT))),
        (3, ContextResult::AbstractSyntaxNotSupported),
        (5, ContextResult::TransferSyntaxesNotSupported),
    ];
    let accept = accepted(acceptor().answer(&request));
    assert_eq!(results(&accept), expected);
    assert_eq!(request.accepted_contexts(&accept).unwrap().len(), 1);

    // The choice is not asked about a malformed abstract syntax…
    let mut asked = Vec::new();
    let answer = acceptor().answer_with(&request, |context| {
        asked.push(context.id);
        acceptor().choose(context)
    });
    assert_eq!(results(&accepted(answer.unwrap())), expected);
    assert_eq!(asked, [1, 5]);
    // …and cannot take a malformed transfer syntax, even one that was proposed.
    let answer = acceptor().answer_with(&request, |context| {
        ContextResult::Accepted(context.transfer_syntaxes[0].clone())
    });
    let transfer_syntax = padded(EXPLICIT);
    let error = UnproposedTransferSyntax {
        id: 1,
        transfer_syntax,
    };
    assert_eq!(answer, Err(error));
}

// Covers: REQ-NET-0002
#[test]
fn a_choice_can_give_every_result() {
    let request = request(&[(MR, &[BIG, IMPLICIT][..]); 5]);
    let given = [
        ContextResult::accepted(uid(BIG)),
        ContextResult::UserRejection,
        ContextResult::NoReason,
        ContextResult::AbstractSyntaxNotSupported,
        ContextResult::TransferSyntaxesNotSupported,
    ];
    let mut left = given.clone().into_iter();
    let answer = acceptor().answer_with(&request, |_| left.next().unwrap());
    let accept = accepted(answer.unwrap());
    let pdu = accept.to_pdu(&request.to_pdu().unwrap()).unwrap();
    let accept = AssociationAccept::from_pdu(&pdu).unwrap();
    let expected: Vec<_> = (1..).step_by(2).zip(given).collect();
    assert_eq!(results(&accept), expected);
    assert_eq!(request.accepted_contexts(&accept).unwrap().len(), 1);

    let answer = acceptor().answer_with(&request, |_| ContextResult::accepted(uid(EXPLICIT)));
    let error = answer.expect_err("not proposed");
    assert_eq!((error.id, error.transfer_syntax), (1, uid(EXPLICIT).into()));
}

// Covers: REQ-NET-0002
#[test]
fn only_our_titles_and_the_dicom_application_context() {
    let mut request = request(&[(CT, &[IMPLICIT])]);
    let any = acceptor();
    let other = acceptor().with_called_ae_titles(["OTHER".parse().unwrap()]);
    let both =
        acceptor().with_called_ae_titles(["OTHER".parse().unwrap(), " CALLED".parse().unwrap()]);
    let not_ours = rejected(UserRejectReason::CalledAeTitleNotRecognized);
    assert_eq!(other.answer(&request), not_ours);
    let mut asked = false;
    let answer = other.answer_with(&request, |_| {
        asked = true;
        ContextResult::NoReason
    });
    assert_eq!((answer, asked), (Ok(not_ours), false));
    assert_eq!(both.answer(&request), any.answer(&request));
    accepted(both.answer(&request));

    request.application_context = uid("1.2.3");
    let reason = UserRejectReason::ApplicationContextNameNotSupported;
    assert_eq!(both.answer(&request), rejected(reason));
}

// Covers: REQ-NET-0002
#[test]
fn the_maximum_length_announced() {
    let request = request(&[(CT, &[IMPLICIT])]);
    for maximum_length in [None, NonZeroU32::new(16384)] {
        let acceptor = acceptor().with_maximum_length(maximum_length);
        let accept = accepted(acceptor.answer(&request));
        assert_eq!(accept.user_information.maximum_length, maximum_length);
    }
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.3 to D.3.3.7: what is not offered is not answered.
#[test]
fn optional_items_are_answered_only_if_offered() {
    let mut request = request(&[(CT, &[IMPLICIT])]);
    let nothing = accepted(acceptor().answer(&request)).user_information;
    assert_eq!(nothing.asynchronous_operations, None);
    assert_eq!(nothing.roles, []);

    let user_information = &mut request.user_information;
    user_information.extended = vec![ExtendedNegotiation {
        sop_class: uid(CT).into(),
        information: vec![1],
    }];
    user_information.common_extended =
        vec![CommonExtendedNegotiation::new(uid(CT), uid("1.2.3"), [])];
    user_information.user_identity = Some(UserIdentity {
        credentials: Credentials::Username(b"joe".to_vec()),
        positive_response_requested: true,
    });
    let mut answer = accepted(acceptor().answer(&request));
    assert_eq!(answer.user_information, nothing);

    for (invoked, performed) in [(0, 0), (1, 1), (7, 0)] {
        request.user_information.asynchronous_operations =
            Some(AsynchronousOperations { invoked, performed });
        answer = accepted(acceptor().answer(&request));
        assert_eq!(
            answer.user_information.asynchronous_operations,
            Some(AsynchronousOperations::SYNCHRONOUS)
        );
    }

    // The caller can add what the policy leaves out.
    answer
        .user_information
        .extended
        .clone_from(&request.user_information.extended);
    answer.user_information.server_response = Some(ServerResponse(Vec::new()));
    let pdu = answer.to_pdu(&request.to_pdu().unwrap()).unwrap();
    assert_eq!(AssociationAccept::from_pdu(&pdu), Ok(answer));
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.4: every proposal against every permission.
#[test]
fn roles_are_those_proposed_and_allowed() {
    for proposed in [Roles::SCU, Roles::SCP, Roles::BOTH, NO_ROLE] {
        let mut request = request(&[(CT, &[IMPLICIT])]);
        request.user_information.roles = vec![role(CT, proposed)];
        for allowed in [None, Some(Roles::SCU), Some(Roles::SCP), Some(Roles::BOTH)] {
            let mut acceptor = acceptor();
            if let Some(allowed) = allowed {
                acceptor = acceptor.with_requestor_roles(uid(CT), allowed);
            }
            let allowed = allowed.unwrap_or(Roles::SCU);
            let expected = Roles {
                scu: proposed.scu && allowed.scu,
                scp: proposed.scp && allowed.scp,
            };
            let accept = accepted(acceptor.answer(&request));
            assert_eq!(accept.user_information.roles, [role(CT, expected)]);
            let usable = request.accepted_contexts(&accept).unwrap();
            assert_eq!(usable[0].requestor_roles, expected);
        }
    }
}

// Covers: REQ-NET-0002
#[test]
fn roles_are_answered_for_accepted_contexts_only() {
    let mut request = request(&[(CT, &[IMPLICIT]), (MR, &[IMPLICIT])]);
    let malformed = RoleSelection {
        sop_class: padded(CT),
        roles: Roles::BOTH,
    };
    request.user_information.roles = vec![role(MR, Roles::BOTH), malformed, role(CT, Roles::BOTH)];
    let acceptor = acceptor()
        .with_requestor_roles(uid(CT), Roles::BOTH)
        .with_requestor_roles(uid(MR), Roles::BOTH);
    let accept = accepted(acceptor.answer(&request));
    assert_eq!(accept.user_information.roles, [role(CT, Roles::BOTH)]);

    // The roles allowed hold for a context that only the choice accepts.
    let answer = acceptor.answer_with(&request, |_| ContextResult::accepted(uid(IMPLICIT)));
    let roles = accepted(answer.unwrap()).user_information.roles;
    assert_eq!(roles, [role(MR, Roles::BOTH), role(CT, Roles::BOTH)]);
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.4: "The Association-requestor shall ignore the response if it has not
// proposed the role", and without a response the default roles apply.
#[test]
fn the_requestor_takes_only_roles_it_proposed() {
    let mut request = request(&[(CT, &[IMPLICIT]), (MR, &[IMPLICIT])]);
    let acceptor = acceptor().with_abstract_syntax(uid(MR), [uid(IMPLICIT)]);
    let mut accept = accepted(acceptor.answer(&request));
    let roles_of = |request: &AssociationRequest, accept: &AssociationAccept| {
        let usable = request.accepted_contexts(accept).unwrap();
        [usable[0].requestor_roles, usable[1].requestor_roles]
    };

    // Not proposed at all.
    accept.user_information.roles = vec![role(CT, Roles::SCP), role(MR, NO_ROLE)];
    assert_eq!(roles_of(&request, &accept), [Roles::SCU, Roles::SCU]);
    // Both accepted, one proposed.
    request.user_information.roles = vec![role(CT, Roles::SCP)];
    accept.user_information.roles = vec![role(CT, Roles::BOTH)];
    assert_eq!(roles_of(&request, &accept), [Roles::SCP, Roles::SCU]);
    // Proposed, without an answer.
    accept.user_information.roles.clear();
    assert_eq!(roles_of(&request, &accept), [Roles::SCU, Roles::SCU]);
}

// Covers: REQ-NET-0002
#[test]
fn an_acceptance_that_is_no_answer_to_the_request() {
    let request = request(&[(CT, &[IMPLICIT, EXPLICIT]), (MR, &[IMPLICIT])]);
    let accept = accepted(acceptor().answer(&request));
    let of = |change: &dyn Fn(&mut AssociationAccept)| {
        let mut accept = accept.clone();
        change(&mut accept);
        let error = request.accepted_contexts(&accept).expect_err("no answer");
        (error.abort(), error)
    };
    let provider = Abort::ServiceProvider(AbortReason::InvalidPduParameterValue);

    // "One to one" (PS3.8 §7.1.1.14): none is missing, and none is left.
    let missing = AgreementError::MissingResult { id: 3 };
    assert_eq!(of(&|a| a.contexts.truncate(1)), (provider, missing));
    for result in [
        ContextResult::accepted(uid(IMPLICIT)),
        ContextResult::NoReason,
    ] {
        // One that was not proposed, and a second one.
        for id in [5, 3] {
            let more = AnsweredContext::new(id, result.clone());
            assert_eq!(
                of(&|a| a.contexts.push(more.clone())),
                (provider, AgreementError::UnexpectedResult { id })
            );
        }
    }

    // Proposed for neither context, for the other one only, and no UID at all.
    for (index, name) in [
        (0, Name::from(uid(BIG))),
        (1, uid(EXPLICIT).into()),
        (0, Name::Invalid(Vec::new())),
    ] {
        let expected = AgreementError::TransferSyntax {
            id: [1, 3][index],
            transfer_syntax: name.clone(),
        };
        assert_eq!(
            of(&|a| a.contexts[index].result = ContextResult::Accepted(name.clone())),
            (provider, expected)
        );
    }

    // PS3.8 §7.1.1.2: the requestor "shall issue an A-Abort request primitive".
    for name in [Name::from(uid("1.2.3")), Name::Invalid(Vec::new())] {
        assert_eq!(
            of(&|a| a.application_context = name.clone()),
            (
                Abort::ServiceUser,
                AgreementError::ApplicationContext { name: name.clone() }
            )
        );
    }

    // The order does not matter.
    let mut reversed = accept.clone();
    reversed.contexts.reverse();
    assert_eq!(
        request.accepted_contexts(&reversed),
        request.accepted_contexts(&accept)
    );

    // An acceptor's own mistake.
    let mut received = request.clone();
    let name = Name::Invalid(b"?".to_vec());
    received.contexts[0].abstract_syntax = name.clone();
    assert_eq!(
        received.accepted_contexts(&accept),
        Err(AgreementError::MalformedAbstractSyntax { id: 1, name })
    );
}

// Covers: REQ-NET-0002
// PS3.7 Annex D.3.3.3, D.3.3.5 and D.3.3.7: an acceptance answers only what was offered.
#[test]
fn an_answer_to_what_was_not_offered() {
    let mut request = request(&[(CT, &[IMPLICIT])]);
    let accept = accepted(acceptor().answer(&request));
    let provider = Abort::ServiceProvider(AbortReason::InvalidPduParameterValue);
    let check = |request: &AssociationRequest, change: &dyn Fn(&mut AssociationAccept)| {
        let mut accept = accept.clone();
        change(&mut accept);
        request.accepted_contexts(&accept).map(|_| ())
    };
    let window = |invoked, performed| AsynchronousOperations { invoked, performed };

    // A window without an offer, and windows against offers. 0 is unlimited.
    let error = check(&request, &|a| {
        a.user_information.asynchronous_operations = Some(window(1, 1));
    })
    .unwrap_err();
    assert_eq!(error.abort(), provider);
    assert_eq!(
        error,
        AgreementError::AsynchronousOperations {
            offered: None,
            allowed: window(1, 1)
        }
    );
    for (offered, allowed, fits) in [
        (window(1, 1), window(1, 1), true),
        (window(5, 3), window(2, 3), true),
        (window(0, 0), window(0, 0), true),
        (window(0, 0), window(9, 1), true),
        (window(5, 3), window(6, 3), false),
        (window(5, 3), window(5, 4), false),
        (window(5, 3), window(0, 3), false),
        (window(5, 0), window(5, 0), true),
        (window(5, 1), window(5, 0), false),
    ] {
        request.user_information.asynchronous_operations = Some(offered);
        let result = check(&request, &|a| {
            a.user_information.asynchronous_operations = Some(allowed);
        });
        let expected = AgreementError::AsynchronousOperations {
            offered: Some(offered),
            allowed,
        };
        assert_eq!(result, if fits { Ok(()) } else { Err(expected) });
    }
    request.user_information.asynchronous_operations = None;

    // An extended negotiation for a SOP Class without an offer.
    let extended = |sop_class: &str| ExtendedNegotiation {
        sop_class: uid(sop_class).into(),
        information: vec![1, 0],
    };
    let answer_ct = |a: &mut AssociationAccept| a.user_information.extended = vec![extended(CT)];
    let error = check(&request, &answer_ct).unwrap_err();
    assert_eq!(error.abort(), provider);
    let not_offered = AgreementError::ExtendedNegotiation {
        sop_class: uid(CT).into(),
    };
    assert_eq!(error, not_offered);
    request.user_information.extended = vec![extended(MR)];
    assert_eq!(check(&request, &answer_ct), Err(not_offered));
    request.user_information.extended.push(extended(CT));
    assert_eq!(check(&request, &answer_ct), Ok(()));

    // A server response without a user identity that asks for one.
    let respond = |a: &mut AssociationAccept| {
        a.user_information.server_response = Some(ServerResponse(Vec::new()));
    };
    assert_eq!(
        check(&request, &respond),
        Err(AgreementError::ServerResponse)
    );
    assert_eq!(AgreementError::ServerResponse.abort(), provider);
    for (requested, expected) in [(false, Err(AgreementError::ServerResponse)), (true, Ok(()))] {
        request.user_information.user_identity = Some(UserIdentity {
            credentials: Credentials::Username(b"joe".to_vec()),
            positive_response_requested: requested,
        });
        assert_eq!(check(&request, &respond), expected);
    }
    // Without a server response, the identity is no fault either way.
    assert_eq!(check(&request, &|_| {}), Ok(()));
}
