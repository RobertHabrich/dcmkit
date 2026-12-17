//! The JSON the subcommands print (RFC 8259), written by hand: a string escaped, and an object
//! built a member at a time.

use std::fmt::Write as _;

/// Appends `value` to `out` as a JSON string (RFC 8259 §7): quoted, with `"`, `\` and the control
/// characters escaped, everything else as it is, in UTF-8.
pub(crate) fn string(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < '\u{20}' => {
                // Writing to a `String` cannot fail.
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A JSON object, its members in the order they are added.
pub(crate) struct Object {
    text: String,
    /// Whether a member has been added, which the next one is separated from.
    members: bool,
}

impl Object {
    /// An object without members.
    pub(crate) fn new() -> Self {
        Self {
            text: String::from("{"),
            members: false,
        }
    }

    /// Starts the member `key`: the separator, the key and the colon.
    fn key(&mut self, key: &str) {
        if self.members {
            self.text.push(',');
        }
        self.members = true;
        string(&mut self.text, key);
        self.text.push(':');
    }

    /// Adds the member `key` with the string `value`.
    pub(crate) fn string(&mut self, key: &str, value: &str) -> &mut Self {
        self.key(key);
        string(&mut self.text, value);
        self
    }

    /// Adds the member `key` with the number `value`.
    pub(crate) fn number(&mut self, key: &str, value: u64) -> &mut Self {
        self.key(key);
        // Writing to a `String` cannot fail.
        let _ = write!(self.text, "{value}");
        self
    }

    /// Adds the member `key` with `value`, which is JSON already.
    pub(crate) fn raw(&mut self, key: &str, value: &str) -> &mut Self {
        self.key(key);
        self.text.push_str(value);
        self
    }

    /// The object, closed.
    pub(crate) fn finish(&mut self) -> String {
        let mut text = std::mem::take(&mut self.text);
        text.push('}');
        text
    }
}

#[cfg(test)]
mod tests {
    use super::{Object, string};

    #[test]
    fn strings_are_escaped_as_json() {
        let value = "C:\\a \"b\"\n\r\t\u{1}\u{1f}\u{7f}é\u{fffd}/";
        let mut out = String::new();
        string(&mut out, value);
        assert_eq!(
            out,
            "\"C:\\\\a \\\"b\\\"\\n\\r\\t\\u0001\\u001f\u{7f}é\u{fffd}/\""
        );
        let parsed: serde_json::Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed.as_str(), Some(value));
    }

    #[test]
    fn objects_have_their_members_in_order() {
        assert_eq!(Object::new().finish(), "{}");
        let object = Object::new()
            .string("a", "x\"")
            .number("b", 7)
            .raw("c", "[1,2]")
            .finish();
        assert_eq!(object, "{\"a\":\"x\\\"\",\"b\":7,\"c\":[1,2]}");
        let parsed: serde_json::Value = serde_json::from_str(&object).expect("valid JSON");
        assert_eq!(parsed["b"], 7);
    }
}
