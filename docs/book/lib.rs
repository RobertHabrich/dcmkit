//! The user guide of `dcmkit`, as doc tests.
//!
//! The guide is an mdBook (`docs/book/src`, rendered by `mdbook build docs/book`). Each chapter is
//! the documentation of one module here, so that `cargo test --doc` compiles and runs every Rust
//! block of it against the library of this workspace: an example that no longer matches the API
//! fails the tests instead of misleading a reader. The modules hold nothing else.

#![allow(
    clippy::doc_markdown,
    reason = "the chapters are prose for mdBook, where a name such as DICOMweb is no code"
)]

#[doc = include_str!("src/getting-started.md")]
pub mod getting_started {}

#[doc = include_str!("src/reading.md")]
pub mod reading {}

#[doc = include_str!("src/typed-values.md")]
pub mod typed_values {}

#[doc = include_str!("src/writing.md")]
pub mod writing {}

#[doc = include_str!("src/dicomdir.md")]
pub mod dicomdir {}

#[doc = include_str!("src/json.md")]
pub mod json {}

#[doc = include_str!("src/validation.md")]
pub mod validation {}

#[doc = include_str!("src/deidentification.md")]
pub mod deidentification {}

#[doc = include_str!("src/query.md")]
pub mod query {}

#[doc = include_str!("src/validate-command.md")]
pub mod validate_command {}

#[doc = include_str!("src/echo-listen-commands.md")]
pub mod echo_listen_commands {}

#[doc = include_str!("src/networking.md")]
pub mod networking {}

#[doc = include_str!("src/writing-an-scp.md")]
pub mod writing_an_scp {}

#[doc = include_str!("src/query-retrieve-services.md")]
pub mod query_retrieve_services {}

#[doc = include_str!("src/errors.md")]
pub mod errors {}

#[doc = include_str!("src/images.md")]
pub mod images {}
