//! The Verification Service Class (PS3.4 Annex A): C-ECHO, which verifies that two application
//! entities can talk to each other on an association.
//!
//! - As SCU, [`echo`] sends a C-ECHO request on an association, and returns the response.
//! - As SCP, [`VerificationScp`] is a [`Handler`](dcmkit_net::server::Handler) for the
//!   [`Server`](dcmkit_net::server::Server): it accepts the Verification SOP Class, and answers
//!   each C-ECHO request with the status an [`EchoHandler`] gives, [`Success`] by default.
//!   [`serve`] is its loop, for an application's own `Handler` to call.
//!
//! The SCP refuses what it does not perform, and the association goes on (PS3.7 §9.1.5.1.4,
//! PS3.7 §C.5.23):
//!
//! | Request | Response |
//! |---------|----------|
//! | C-ECHO for the Verification SOP Class, on a context for it | the [`EchoHandler`]'s status |
//! | C-ECHO for another SOP Class | Refused: SOP Class not supported, 0122H |
//! | C-ECHO for the Verification SOP Class, on a context for another | Mistyped argument, 0212H |
//! | any other request: C-STORE, C-FIND, C-GET, C-MOVE, or one without a type here | Unrecognized operation, 0211H, its data set skipped |
//! | a request with a faulty field | Processing failure, 0110H, if it has a Message ID |
//! | a response, or a C-CANCEL request | none: they are ignored |
//!
//! See the [crate documentation](crate) for an example of both roles.

mod scp;
mod scu;

pub use scp::{EchoHandler, Success, VerificationScp, serve};
pub use scu::{EchoError, echo};

use dcmkit_core::Uid;
use dcmkit_dictionary::uids;

/// The Verification SOP Class (PS3.4 §A.4).
const VERIFICATION: Uid = standard_uid(uids::VERIFICATION);

/// A UID of the registry. Evaluated at compile time: an invalid one fails the build.
const fn standard_uid(uid: &str) -> Uid {
    match Uid::new(uid) {
        Ok(uid) => uid,
        Err(_) => panic!("not a UID"),
    }
}
