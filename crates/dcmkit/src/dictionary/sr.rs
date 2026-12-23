//! The vocabulary of structured content: the Content Items of a Structured Report's Content
//! Sequence, of Acquisition Context and of Specimen Preparation (PS3.3 §C.17.3, Table 10-2).
//!
//! [`ValueType`] is **generated** from PS3.3 Table C.17.3-7 of the pinned edition
//! ([`EDITION`](crate::dictionary::EDITION)) by `cargo xtask codegen`: one variant per Value Type the table
//! defines, in its order.
//!
//! # Examples
//! ```
//! use dcmkit::dictionary::sr::ValueType;
//!
//! let value_type = ValueType::from_code("CONTAINER").expect("an Enumerated Value");
//! assert_eq!(value_type, ValueType::Container);
//! assert!(ValueType::ALL.contains(&value_type));
//! ```

pub use crate::dictionary::generated::value_types::ValueType;

#[cfg(test)]
mod tests {
    use super::ValueType;

    #[test]
    fn every_value_type_of_table_c_17_3_7() {
        let codes: Vec<&str> = ValueType::ALL.iter().map(|t| t.as_str()).collect();
        assert_eq!(
            codes,
            [
                "TEXT",
                "NUM",
                "CODE",
                "DATETIME",
                "DATE",
                "TIME",
                "UIDREF",
                "PNAME",
                "COMPOSITE",
                "IMAGE",
                "WAVEFORM",
                "SCOORD",
                "SCOORD3D",
                "TCOORD",
                "CONTAINER",
                "TABLE"
            ]
        );
        for &value_type in ValueType::ALL {
            assert_eq!(ValueType::from_code(value_type.as_str()), Some(value_type));
        }
    }

    #[test]
    fn reads_only_the_exact_code() {
        assert_eq!(ValueType::from_code("PNAME"), Some(ValueType::PName));
        for code in ["", "pname", "PNAME ", " PNAME", "PN", "SCOORD2D"] {
            assert_eq!(ValueType::from_code(code), None, "{code:?}");
        }
    }
}
