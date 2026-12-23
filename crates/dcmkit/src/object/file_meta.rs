use crate::core::Vr;
use crate::dictionary::tags;
use crate::encoding::TransferSyntax;

use crate::object::dataset::Dataset;
use crate::object::text::trim_padding;

/// The File Meta Information: the group-0002 elements preceding the main data set (PS3.10 §7.1).
///
/// Always encoded as Explicit VR Little Endian, regardless of the data set's transfer syntax.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileMeta<'a> {
    elements: Dataset<'a>,
}

impl<'a> FileMeta<'a> {
    /// Wraps a group-0002 data set as File Meta Information.
    #[must_use]
    pub fn new(elements: Dataset<'a>) -> Self {
        Self { elements }
    }

    /// The underlying group-0002 elements.
    #[must_use]
    pub fn elements(&self) -> &Dataset<'a> {
        &self.elements
    }

    /// Takes the group for whole: [`Dataset::clear_unread`] on its elements.
    pub(in crate::object) fn clear_unread(&mut self) {
        self.elements.clear_unread();
    }

    /// Detaches the File Meta Information from the buffer it borrows from, copying whatever was
    /// borrowed.
    #[must_use]
    pub fn into_owned(self) -> FileMeta<'static> {
        FileMeta::new(self.elements.into_owned())
    }

    /// The Transfer Syntax UID (0002,0010) as text, with trailing padding trimmed. The element
    /// is a UID whatever VR a (malformed) file gave it, so the UI padding rules apply.
    #[must_use]
    pub fn transfer_syntax_uid(&self) -> Option<&str> {
        let value = self
            .elements
            .get(tags::TRANSFER_SYNTAX_UID)?
            .value_bytes()?;
        std::str::from_utf8(trim_padding(Vr::Ui, value)?).ok()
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
    use crate::core::Vr;
    use crate::dictionary::{tags, uids};
    use crate::encoding::TransferSyntax;
    use crate::object::dataset::Dataset;
    use crate::object::element::DataElement;

    #[test]
    fn resolves_transfer_syntax_from_uid_element() {
        let mut elements = Dataset::new();
        elements.insert(DataElement::bytes(
            tags::TRANSFER_SYNTAX_UID,
            Vr::Ui,
            format!("{}\0", uids::EXPLICIT_VR_LITTLE_ENDIAN).into_bytes(),
        ));
        let meta = FileMeta::new(elements);
        assert_eq!(
            meta.transfer_syntax_uid(),
            Some(uids::EXPLICIT_VR_LITTLE_ENDIAN)
        );
        assert_eq!(
            meta.transfer_syntax(),
            Some(TransferSyntax::ExplicitVrLittleEndian)
        );
    }
}
