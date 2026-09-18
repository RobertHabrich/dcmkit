use dicom_core::Tag;
use dicom_encoding::TransferSyntax;

use crate::data_set::DataSet;

/// Tag of the Transfer Syntax UID element (0002,0010).
const TRANSFER_SYNTAX_UID_TAG: Tag = Tag::new(0x0002, 0x0010);

/// The File Meta Information: the group-0002 elements preceding the main data set (PS3.10 §7.1).
///
/// Always encoded as Explicit VR Little Endian, regardless of the data set's transfer syntax.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileMeta {
    elements: DataSet,
}

impl FileMeta {
    /// Wraps a group-0002 data set as File Meta Information.
    #[must_use]
    pub fn new(elements: DataSet) -> Self {
        Self { elements }
    }

    /// The underlying group-0002 elements.
    #[must_use]
    pub fn elements(&self) -> &DataSet {
        &self.elements
    }

    /// The Transfer Syntax UID (0002,0010) as text, with trailing padding trimmed.
    #[must_use]
    pub fn transfer_syntax_uid(&self) -> Option<&str> {
        let value = self.elements.get(TRANSFER_SYNTAX_UID_TAG)?.value_bytes()?;
        let text = std::str::from_utf8(value).ok()?;
        Some(text.trim_end_matches(['\0', ' ']))
    }

    /// The resolved transfer syntax, or `None` if absent or unsupported.
    #[must_use]
    pub fn transfer_syntax(&self) -> Option<TransferSyntax> {
        TransferSyntax::from_uid(self.transfer_syntax_uid()?)
    }
}

#[cfg(test)]
mod tests {
    use super::FileMeta;
    use crate::data_set::DataSet;
    use crate::element::DataElement;
    use dicom_core::{Tag, Vr};
    use dicom_encoding::TransferSyntax;

    #[test]
    fn resolves_transfer_syntax_from_uid_element() {
        let mut elements = DataSet::new();
        elements.insert(DataElement::bytes(
            Tag::new(0x0002, 0x0010),
            Vr::Ui,
            b"1.2.840.10008.1.2.1\0".to_vec(),
        ));
        let meta = FileMeta::new(elements);
        assert_eq!(meta.transfer_syntax_uid(), Some("1.2.840.10008.1.2.1"));
        assert_eq!(
            meta.transfer_syntax(),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
    }
}
