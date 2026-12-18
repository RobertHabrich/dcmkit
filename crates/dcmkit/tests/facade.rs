//! The facade re-exports each library crate as a module, and the types through it are the very
//! types of the crate, not copies: a value made through one path is accepted through the other.

use std::any::TypeId;

#[test]
fn each_module_is_its_crate() {
    assert_eq!(
        TypeId::of::<dcmkit::core::Tag>(),
        TypeId::of::<dcmkit_core::Tag>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::dictionary::Vm>(),
        TypeId::of::<dcmkit_dictionary::Vm>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::encoding::TransferSyntax>(),
        TypeId::of::<dcmkit_encoding::TransferSyntax>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::object::Dataset<'static>>(),
        TypeId::of::<dcmkit_object::Dataset<'static>>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::parser::ParseError>(),
        TypeId::of::<dcmkit_parser::ParseError>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::fileset::FileSetBuilder>(),
        TypeId::of::<dcmkit_fileset::FileSetBuilder>()
    );
    assert_eq!(
        TypeId::of::<dcmkit::query::Query>(),
        TypeId::of::<dcmkit_query::Query>()
    );
}

#[test]
fn values_cross_between_the_paths() {
    // A tag constant through the facade is the dictionary's, and a function reached through
    // the facade takes the direct crate's types.
    assert_eq!(
        dcmkit::dictionary::tags::PATIENT_NAME,
        dcmkit_dictionary::tags::PATIENT_NAME
    );
    let dataset = dcmkit::object::DatasetBuilder::new()
        .sop_class_uid(dcmkit_dictionary::uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
        .sop_instance_uid("1.2.826.0.1.3680043.9.9999.2")
        .build()
        .expect("both UIDs are valid");
    let file = dcmkit_object::DicomFile::new(dcmkit_object::FileMeta::default(), dataset);
    let bytes = dcmkit::parser::write_file(
        &file,
        dcmkit_encoding::TransferSyntax::ExplicitVrLittleEndian,
        dcmkit_parser::WriteOptions::new(),
    )
    .expect("the data set writes")
    .bytes;
    let read: dcmkit_object::DicomFile<'_> =
        dcmkit::parser::read_file(&bytes).expect("what was written reads");
    assert_eq!(read.dataset, file.dataset);
}
