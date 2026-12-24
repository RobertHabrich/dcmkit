//! The codes of A-ASSOCIATE-RJ (PS3.8 §9.3.4) and A-ABORT (PS3.8 §9.3.8).

/// An enum of one-byte codes with `Other` for those without a name.
macro_rules! codes {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$variant_meta:meta])* $variant:ident = $code:literal,)+ }
    ) => {
        $(#[$meta])*
        ///
        /// [`from_code`](Self::from_code) gives `Other` only for a code without a name here, and
        /// so does decoding. An `Other` built by hand with the code of a named variant is sent
        /// as that code and received as the named variant, but is not equal to it.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[expect(
            clippy::exhaustive_enums,
            reason = "PS3.8 §9.3.4 and §9.3.8 list the codes, and `Other` holds any other"
        )]
        pub enum $name {
            $($(#[$variant_meta])* $variant,)+
            /// A code the standard reserves or does not define.
            Other(u8),
        }

        impl $name {
            /// The variant for `code`: the named one if there is one.
            #[must_use]
            pub const fn from_code(code: u8) -> Self {
                match code {
                    $($code => Self::$variant,)+
                    _ => Self::Other(code),
                }
            }

            /// The code that is sent.
            #[must_use]
            pub const fn code(self) -> u8 {
                match self {
                    $(Self::$variant => $code,)+
                    Self::Other(code) => code,
                }
            }
        }
    };
}

codes! {
    /// The Result of an A-ASSOCIATE-RJ PDU (PS3.8 §9.3.4).
    RejectResult {
        /// 1, rejected-permanent.
        Permanent = 1,
        /// 2, rejected-transient: the same request may be accepted later.
        Transient = 2,
    }
}

codes! {
    /// Why the UL service-user, the application, rejected an association (PS3.8 §9.3.4).
    UserRejectReason {
        /// 1, no-reason-given.
        NoReasonGiven = 1,
        /// 2, application-context-name-not-supported.
        ApplicationContextNameNotSupported = 2,
        /// 3, calling-AE-title-not-recognized.
        CallingAeTitleNotRecognized = 3,
        /// 7, called-AE-title-not-recognized.
        CalledAeTitleNotRecognized = 7,
    }
}

codes! {
    /// Why the UL service-provider rejected an association, in its ACSE related function (PS3.8
    /// §9.3.4).
    AcseRejectReason {
        /// 1, no-reason-given.
        NoReasonGiven = 1,
        /// 2, protocol-version-not-supported.
        ProtocolVersionNotSupported = 2,
    }
}

codes! {
    /// Why the UL service-provider rejected an association, in its Presentation related function
    /// (PS3.8 §9.3.4).
    PresentationRejectReason {
        /// 1, temporary-congestion.
        TemporaryCongestion = 1,
        /// 2, local-limit-exceeded.
        LocalLimitExceeded = 2,
    }
}

codes! {
    /// Why the UL service-provider aborted an association (PS3.8 §9.3.8).
    AbortReason {
        /// 0, reason-not-specified.
        NotSpecified = 0,
        /// 1, unrecognized-PDU.
        UnrecognizedPdu = 1,
        /// 2, unexpected-PDU.
        UnexpectedPdu = 2,
        /// 4, unrecognized-PDU parameter.
        UnrecognizedPduParameter = 4,
        /// 5, unexpected-PDU parameter.
        UnexpectedPduParameter = 5,
        /// 6, invalid-PDU-parameter value.
        InvalidPduParameterValue = 6,
    }
}

/// The Source of an A-ASSOCIATE-RJ PDU with the Reason/Diag. that belongs to it (PS3.8 §9.3.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.8 §9.3.4 has three sources, and `Other` holds any other code"
)]
pub enum RejectSource {
    /// 1, DICOM UL service-user: the application.
    ServiceUser(UserRejectReason),
    /// 2, DICOM UL service-provider (ACSE related function).
    ProviderAcse(AcseRejectReason),
    /// 3, DICOM UL service-provider (Presentation related function).
    ProviderPresentation(PresentationRejectReason),
    /// A source the standard does not define. Decoding never gives it a `source` of 1 to 3; one
    /// built by hand is sent as that source and received as the variant above, but is not equal
    /// to it.
    Other {
        /// The Source field.
        source: u8,
        /// The Reason/Diag. field.
        reason: u8,
    },
}

impl RejectSource {
    /// The variant for the Source and Reason/Diag. fields: a named one if the source has one.
    #[must_use]
    pub const fn from_codes(source: u8, reason: u8) -> Self {
        match source {
            1 => Self::ServiceUser(UserRejectReason::from_code(reason)),
            2 => Self::ProviderAcse(AcseRejectReason::from_code(reason)),
            3 => Self::ProviderPresentation(PresentationRejectReason::from_code(reason)),
            _ => Self::Other { source, reason },
        }
    }

    /// The Source and Reason/Diag. fields that are sent, in this order.
    #[must_use]
    pub const fn codes(self) -> (u8, u8) {
        match self {
            Self::ServiceUser(reason) => (1, reason.code()),
            Self::ProviderAcse(reason) => (2, reason.code()),
            Self::ProviderPresentation(reason) => (3, reason.code()),
            Self::Other { source, reason } => (source, reason),
        }
    }
}

/// An A-ABORT PDU (PS3.8 §9.3.8): who aborted the association, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "PS3.8 §9.3.8 has two sources, and `Other` holds any other code"
)]
pub enum Abort {
    /// 0, DICOM UL service-user: the application. It has no reason: the field is not significant
    /// then, sent as 0 and not tested when received.
    ServiceUser,
    /// 2, DICOM UL service-provider.
    ServiceProvider(AbortReason),
    /// A source the standard reserves (1) or does not define. Decoding never gives it a `source`
    /// of 0 or 2; one built by hand is sent as that source (of 0, with the reason 0) and received
    /// as the variant above, but is not equal to it.
    Other {
        /// The Source field.
        source: u8,
        /// The Reason/Diag. field.
        reason: u8,
    },
}

impl Abort {
    /// The variant for the Source and Reason/Diag. fields: a named one if the source has one.
    #[must_use]
    pub const fn from_codes(source: u8, reason: u8) -> Self {
        match source {
            0 => Self::ServiceUser,
            2 => Self::ServiceProvider(AbortReason::from_code(reason)),
            _ => Self::Other { source, reason },
        }
    }

    /// The Source and Reason/Diag. fields that are sent, in this order. The reason of source 0
    /// is always 0.
    #[must_use]
    pub const fn codes(self) -> (u8, u8) {
        match self {
            Self::ServiceUser | Self::Other { source: 0, .. } => (0, 0),
            Self::ServiceProvider(reason) => (2, reason.code()),
            Self::Other { source, reason } => (source, reason),
        }
    }
}
