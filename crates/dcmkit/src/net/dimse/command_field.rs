//! The Command Field (0000,0100).

use std::fmt;

/// What command a command set is: the value of its Command Field (0000,0100), whatever it is
/// (PS3.7 Table E.1-1).
///
/// `Display` gives the name of the command, as in `C-STORE-RQ`, or else the code in hexadecimal.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct CommandField(u16);

/// The constants, and their names.
macro_rules! commands {
    ($($constant:ident = $code:literal, $name:literal;)+) => {
        impl CommandField {
            $(
                #[doc = concat!("The Command Field of ", $name, ".")]
                pub const $constant: Self = Self($code);
            )+

            /// The name of the command in the standard, or `None` if it defines none with this
            /// code.
            #[must_use]
            pub const fn name(self) -> Option<&'static str> {
                match self {
                    $(Self::$constant => Some($name),)+
                    _ => None,
                }
            }
        }
    };
}

commands! {
    C_STORE_RQ = 0x0001, "C-STORE-RQ";
    C_STORE_RSP = 0x8001, "C-STORE-RSP";
    C_GET_RQ = 0x0010, "C-GET-RQ";
    C_GET_RSP = 0x8010, "C-GET-RSP";
    C_FIND_RQ = 0x0020, "C-FIND-RQ";
    C_FIND_RSP = 0x8020, "C-FIND-RSP";
    C_MOVE_RQ = 0x0021, "C-MOVE-RQ";
    C_MOVE_RSP = 0x8021, "C-MOVE-RSP";
    C_ECHO_RQ = 0x0030, "C-ECHO-RQ";
    C_ECHO_RSP = 0x8030, "C-ECHO-RSP";
    N_EVENT_REPORT_RQ = 0x0100, "N-EVENT-REPORT-RQ";
    N_EVENT_REPORT_RSP = 0x8100, "N-EVENT-REPORT-RSP";
    N_GET_RQ = 0x0110, "N-GET-RQ";
    N_GET_RSP = 0x8110, "N-GET-RSP";
    N_SET_RQ = 0x0120, "N-SET-RQ";
    N_SET_RSP = 0x8120, "N-SET-RSP";
    N_ACTION_RQ = 0x0130, "N-ACTION-RQ";
    N_ACTION_RSP = 0x8130, "N-ACTION-RSP";
    N_CREATE_RQ = 0x0140, "N-CREATE-RQ";
    N_CREATE_RSP = 0x8140, "N-CREATE-RSP";
    N_DELETE_RQ = 0x0150, "N-DELETE-RQ";
    N_DELETE_RSP = 0x8150, "N-DELETE-RSP";
    C_CANCEL_RQ = 0x0FFF, "C-CANCEL-RQ";
}

impl CommandField {
    /// The bit that a response has and its request has not.
    const RESPONSE: u16 = 0x8000;

    /// The command with this code.
    #[must_use]
    pub const fn from_code(code: u16) -> Self {
        Self(code)
    }

    /// The code.
    #[must_use]
    pub const fn code(self) -> u16 {
        self.0
    }

    /// Whether this is a response: it has the bit 8000H.
    #[must_use]
    pub const fn is_response(self) -> bool {
        self.0 & Self::RESPONSE != 0
    }

    /// The response to this request.
    pub(super) const fn response(self) -> Self {
        Self(self.0 | Self::RESPONSE)
    }
}

impl fmt::Display for CommandField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => f.write_str(name),
            None => write!(f, "{:04X}H", self.0),
        }
    }
}

impl fmt::Debug for CommandField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CommandField({self})")
    }
}
