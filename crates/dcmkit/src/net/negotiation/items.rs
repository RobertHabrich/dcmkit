//! The User-Data sub-items (PS3.7 Annex D.3.3).

use std::fmt;

use crate::core::Uid;
use crate::parser::Implementation;

use super::Name;
use crate::net::text::Text;

/// Bytes of which a `Debug` output shows only the length.
struct Redacted<'a>(&'a [u8]);

impl fmt::Debug for Redacted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} bytes", self.0.len())
    }
}

/// Which implementation one side of an association says it is (PS3.7 Annex D.3.3.2).
///
/// Our own is made from an [`Implementation`], which is always well-formed. That of a peer is kept
/// as received: it is there to be logged, and a malformed one is no reason to refuse the peer.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "PS3.7 Annex D.3.3.2 identifies an implementation by these two"
)]
pub struct ImplementationIdentity {
    /// The Implementation Class UID.
    pub class_uid: Name,
    /// The Implementation Version Name, which is optional. If it is well-formed, it is 1 to 16
    /// characters of printable ASCII.
    pub version_name: Option<Vec<u8>>,
}

impl From<Implementation> for ImplementationIdentity {
    fn from(implementation: Implementation) -> Self {
        Self {
            class_uid: implementation.class_uid().into(),
            version_name: Some(implementation.version_name().as_bytes().to_vec()),
        }
    }
}

impl fmt::Debug for ImplementationIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImplementationIdentity")
            .field("class_uid", &self.class_uid)
            .field("version_name", &self.version_name.as_deref().map(Text))
            .finish()
    }
}

/// How many operations may be outstanding at once (PS3.7 Annex D.3.3.3). 0 means unlimited.
///
/// In both directions the numbers are about what the requestor invokes and performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the sub-item has these two numbers (PS3.7 §D.3.3.3.1)"
)]
pub struct AsynchronousOperations {
    /// Maximum-number-operations-invoked.
    pub invoked: u16,
    /// Maximum-number-operations-performed.
    pub performed: u16,
}

impl AsynchronousOperations {
    /// One operation at a time: the default where nothing is negotiated.
    pub const SYNCHRONOUS: Self = Self {
        invoked: 1,
        performed: 1,
    };
}

/// Roles of the association-requestor (PS3.7 Annex D.3.3.4). The acceptor has the opposite ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a service class has two roles, SCU and SCP (PS3.7 §D.3.3.4)"
)]
pub struct Roles {
    /// Service class user.
    pub scu: bool,
    /// Service class provider.
    pub scp: bool,
}

impl Roles {
    /// The requestor is SCU only: the default where nothing is negotiated.
    pub const SCU: Self = Self {
        scu: true,
        scp: false,
    };
    /// The requestor is SCP only.
    pub const SCP: Self = Self {
        scu: false,
        scp: true,
    };
    /// The requestor is both.
    pub const BOTH: Self = Self {
        scu: true,
        scp: true,
    };

    /// The roles that are in `self` and in `other`.
    pub(super) const fn and(self, other: Self) -> Self {
        Self {
            scu: self.scu && other.scu,
            scp: self.scp && other.scp,
        }
    }
}

/// An SCP/SCU Role Selection (PS3.7 Annex D.3.3.4): the roles the requestor proposes for a SOP
/// Class, or which of them the acceptor accepts.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the sub-item has a SOP Class and its two roles (PS3.7 §D.3.3.4.1)"
)]
pub struct RoleSelection {
    /// The SOP Class or Meta SOP Class: the abstract syntax of a presentation context.
    pub sop_class: Name,
    /// The roles of the requestor.
    pub roles: Roles,
}

/// A SOP Class Extended Negotiation (PS3.7 Annex D.3.3.5).
///
/// Its `Debug` output shows only the length of the application information.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the sub-item has a SOP Class and bytes its service class defines (PS3.7 §D.3.3.5.1)"
)]
pub struct ExtendedNegotiation {
    /// The SOP Class or Meta SOP Class.
    pub sop_class: Name,
    /// The Service-class-application-information. Its meaning is the service class's to define.
    pub information: Vec<u8>,
}

impl fmt::Debug for ExtendedNegotiation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ExtendedNegotiation")
            .field("sop_class", &self.sop_class)
            .field("information", &Redacted(&self.information))
            .finish()
    }
}

/// A SOP Class Common Extended Negotiation (PS3.7 Annex D.3.3.6): what kind of SOP Class it is,
/// for an acceptor that does not know it. It is never answered.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommonExtendedNegotiation {
    /// The Sub-Item-version, 0 in this edition of the standard. A later version may add fields,
    /// which are skipped when read. Only version 0 can be sent.
    pub version: u8,
    /// The SOP Class.
    pub sop_class: Name,
    /// Its service class.
    pub service_class: Name,
    /// The more general SOP Classes it is related to, if any.
    pub related_general_sop_classes: Vec<Name>,
}

impl CommonExtendedNegotiation {
    /// A negotiation of version 0 that says `sop_class` belongs to `service_class`, and is
    /// related to these more general SOP Classes.
    #[must_use]
    pub fn new(
        sop_class: Uid,
        service_class: Uid,
        related_general_sop_classes: impl IntoIterator<Item = Uid>,
    ) -> Self {
        Self {
            version: 0,
            sop_class: sop_class.into(),
            service_class: service_class.into(),
            related_general_sop_classes: related_general_sop_classes
                .into_iter()
                .map(Name::from)
                .collect(),
        }
    }
}

/// A user identity (PS3.7 Annex D.3.3.7).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the sub-item has a type with its fields, which `Credentials` holds, and this flag (PS3.7 §D.3.3.7.1)"
)]
pub struct UserIdentity {
    /// Who the user is, and what proves it.
    pub credentials: Credentials,
    /// Whether the requestor asks to hear that the identity was accepted. If it does not, it
    /// cannot tell an acceptor that ignores user identities from one that checked this one.
    pub positive_response_requested: bool,
}

/// The fields of a user identity, by its type (PS3.7 Annex D.3.3.7.1).
///
/// They are the bytes received: a user name should be UTF-8, but is not checked. `Debug` output
/// shows only their lengths, as any of them may be a secret. Nothing is erased from memory.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Credentials {
    /// 1: a user name in UTF-8.
    Username(Vec<u8>),
    /// 2: a user name in UTF-8, and a passcode.
    UsernameAndPasscode {
        /// The user name.
        username: Vec<u8>,
        /// The passcode, for which the standard names no encoding.
        passcode: Vec<u8>,
    },
    /// 3: a Kerberos service ticket.
    KerberosTicket(Vec<u8>),
    /// 4: a SAML assertion.
    SamlAssertion(Vec<u8>),
    /// 5: a JSON Web Token.
    JsonWebToken(Vec<u8>),
    /// A reserved type. It is read, but cannot be sent.
    Other {
        /// The User-Identity-Type. Decoding never gives it one of 1 to 5.
        identity_type: u8,
        /// The Primary-field.
        primary: Vec<u8>,
        /// The Secondary-field.
        secondary: Vec<u8>,
    },
}

impl Credentials {
    /// The User-Identity-Type.
    #[must_use]
    pub const fn identity_type(&self) -> u8 {
        match self {
            Self::Username(_) => 1,
            Self::UsernameAndPasscode { .. } => 2,
            Self::KerberosTicket(_) => 3,
            Self::SamlAssertion(_) => 4,
            Self::JsonWebToken(_) => 5,
            Self::Other { identity_type, .. } => *identity_type,
        }
    }

    /// The Primary-field and the Secondary-field.
    pub(super) fn fields(&self) -> (&[u8], &[u8]) {
        match self {
            Self::Username(primary)
            | Self::KerberosTicket(primary)
            | Self::SamlAssertion(primary)
            | Self::JsonWebToken(primary) => (primary, &[]),
            Self::UsernameAndPasscode { username, passcode } => (username, passcode),
            Self::Other {
                primary, secondary, ..
            } => (primary, secondary),
        }
    }
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (primary, secondary) = self.fields();
        let (primary, secondary) = (Redacted(primary), Redacted(secondary));
        match self {
            Self::Username(_) => f.debug_tuple("Username").field(&primary).finish(),
            Self::UsernameAndPasscode { .. } => f
                .debug_struct("UsernameAndPasscode")
                .field("username", &primary)
                .field("passcode", &secondary)
                .finish(),
            Self::KerberosTicket(_) => f.debug_tuple("KerberosTicket").field(&primary).finish(),
            Self::SamlAssertion(_) => f.debug_tuple("SamlAssertion").field(&primary).finish(),
            Self::JsonWebToken(_) => f.debug_tuple("JsonWebToken").field(&primary).finish(),
            Self::Other { identity_type, .. } => f
                .debug_struct("Other")
                .field("identity_type", identity_type)
                .field("primary", &primary)
                .field("secondary", &secondary)
                .finish(),
        }
    }
}

/// The Server-response that confirms a user identity (PS3.7 Annex D.3.3.7.2): a Kerberos server
/// ticket, a SAML response, or nothing for a user name.
///
/// Its `Debug` output shows only the length.
#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the sub-item has this one field (PS3.7 §D.3.3.7.2)"
)]
pub struct ServerResponse(pub Vec<u8>);

impl fmt::Debug for ServerResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ServerResponse")
            .field(&Redacted(&self.0))
            .finish()
    }
}
