//! The Verification Service Class (PS3.4 Annex A): C-ECHO, which verifies that two application
//! entities can talk to each other on an association.
//!
//! - As SCU, [`echo`] sends a C-ECHO request on an association, and returns the response.
//! - As SCP, [`Verification`] is the [`Service`](crate::services::scp::Service) of an
//!   [`Scp`](crate::services::scp::Scp) that answers each C-ECHO request with the status an
//!   [`EchoHandler`] gives, [`Success`] by default. [`Scp::new`](crate::services::scp::Scp::new)
//!   has it already: `Scp::new(identity)` is a Verification SCP.
//!
//! The SCP refuses what it does not perform, and the association goes on, as the [frame of the
//! SCP](crate::services::scp) does (PS3.7 §9.1.5.1.4, PS3.7 §C.5.23):
//!
//! | Request | Response |
//! |---------|----------|
//! | C-ECHO for the Verification SOP Class, on a context for it | the [`EchoHandler`]'s status |
//! | C-ECHO for another SOP Class, on a context for Verification | Refused: SOP Class not supported, 0122H |
//! | C-ECHO for the Verification SOP Class, on a context for another | Mistyped argument, 0212H |
//! | any other request on a context for Verification: C-STORE, C-FIND, C-GET, C-MOVE, or one without a type here | Unrecognized operation, 0211H, its data set skipped |
//! | a request with a faulty field | Processing failure, 0110H, if it has a Message ID |
//! | a response, or a C-CANCEL request | none: they are ignored |
//!
//! See the [module documentation](crate::services) for an example of both roles.

mod scp;
mod scu;

pub use scp::{EchoHandler, Success, Verification};
pub use scu::{EchoError, echo};

use crate::core::Uid;
use crate::dictionary::uids;

use crate::services::standard_uid;

/// The Verification SOP Class (PS3.4 §A.4).
pub(in crate::services) const VERIFICATION: Uid = standard_uid(uids::VERIFICATION);
