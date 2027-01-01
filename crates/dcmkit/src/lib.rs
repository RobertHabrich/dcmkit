//! `dcmkit`: a correctness-first DICOM library, implemented from the standard (PS3.x).
//!
//! It reads and writes Part-10 files (PS3.10) and bare data sets, and gives typed access to their
//! values. Its typed setters refuse values that do not conform, and it never repairs a value
//! silently.
//!
//! It is one crate, and each layer of it is a module:
//!
//! | Module | What it holds |
//! |--------|---------------|
//! | [`core`] | Primitives: tags (`Tag`), Value Representations (`Vr`), UIDs |
//! | [`dictionary`] | The data dictionary of PS3.6, with the command elements of PS3.7: a constant for every tag (`tags::PATIENT_NAME`) and UID (`uids::CT_IMAGE_STORAGE`); the context groups of PS3.16 the library uses (`cid::DEIDENTIFICATION_METHOD`); the Value Types of SR Content Items (`sr::ValueType`); private dictionaries, keyed by private creator (`PrivateDictionary`), one read from DCMTK's `.dic` format (`DicPrivateDictionary`) |
//! | [`encoding`] | Transfer syntaxes (`TransferSyntax`), element headers, deflate (`DeflateLevel`) |
//! | [`object`] | The in-memory model: `Dataset`, `DataElement`, `DicomFile`; typed values, character sets, the DICOM JSON Model, DICOMDIR |
//! | [`parser`] | Reading and writing files: `read_file`, `write_file`, `transcode`, `transcode_dataset`, `edit_file`, `read_for_edit` |
//! | [`codecs`] | What the pixel data of an image is, by the attributes that describe it, checked: its size, how its samples are stored and what they mean, and the size of a frame (`PixelDescription`, `PhotometricInterpretation`); the frames of native pixel data, in memory or left unread (`NativeFrames`), and those of any image, compressed ones decoded or as they are stored (`ImageFrames`); the samples of a frame as numbers, color by pixel or by plane (`FrameSamples`); a frame, in gray or in color, as the 8-bit picture a screen shows (`Renderer`); the codecs by transfer syntax, which also encode frames (`CodecRegistry`), and the traits for an application's own (`Decoder`, `Encoder`); files and data sets transcoded to and from compressed transfer syntaxes (`Transcoder`), and a JPEG file made a DICOM instance as it is (`JpegEncapsulator`) |
//! | [`iod`] | The IODs of PS3.3 with their modules and attributes, the IOD of each storage SOP Class (`iod_for_sop_class`), and the levels and keys of the Query/Retrieve Information Models (`query`) |
//! | [`query`] | Queries of the Query/Retrieve Service Class, without the network: the Patient and Study Root models and their levels (`Model`, `Level`), typed matching keys read from and written to Identifiers (`Query`, `Key`, `Matching`), and a matcher that applies a query to a data set and builds the response (`Query::matches`, `Query::response`) |
//! | [`validate`] | Validation of a data set or file against the IOD of its SOP Class (`validate`, `validate_file`), with findings by rule, severity and tag path, as JSON too |
//! | [`deid`] | De-identification by PS3.15's Basic Application Level Confidentiality Profile and its options, except the two that alter pixel data (`Deidentifier`, `Profile`), in memory or through the minimal-change edit, which keeps a file's defects (`deidentify_bytes`), with replacements consistent across a run (`Mapping`); the actions per attribute (`action_for`) and per SR concept name (`content_rules_for`), and the safe private attributes (`safe_private_tag`) |
//! | [`fileset`] | File-sets: the directory records of a DICOMDIR filled from the instances of a set of files, by the record types and keys of PS3.3 Annex F (`FileSetBuilder`), and the record type of each SOP Class (`record_type_for_sop_class`) |
//! | [`net`] | The network protocol of PS3.7 and PS3.8: the PDUs, the negotiation of associations (`negotiation::Acceptor`), the state machine of the DICOM Upper Layer, the DIMSE-C command sets and their fragments, without any I/O; with the feature `tokio`, associations over tokio as requestor and acceptor (`association::Association`), and a server of many at once (`server::Server`) |
//! | `services` | With the feature `tokio`: the service classes of PS3.4 over those associations, as SCU and SCP; the frame of an SCP (`scp::Scp`, with its `Service`, `AcceptancePolicy` and `ContextSelector` hooks), the Verification Service Class, C-ECHO (`verification::echo`, `verification::Verification`), and the Storage Service Class as SCU, which sends stored data sets unchanged (`storage::Instance`, `storage::store`, `storage::StoreScu`), and as SCP, which gives received instances to an asynchronous handler (`storage::Storage`, `storage::StoreHandler`), by default one that writes Part-10 files (`storage::Directory`); C-FIND of the Query/Retrieve Service Class as SCU, which streams the matches (`query_retrieve::find`, `query_retrieve::FindRun`), and as SCP, which gives typed queries to an asynchronous handler (`query_retrieve::Find`, `query_retrieve::FindHandler`), by default one that matches records in memory (`query_retrieve::Records`); C-MOVE as SCU, which streams the progress of the sub-operations (`query_retrieve::move_to`, `query_retrieve::MoveRun`), and as SCP, which sends the instances an asynchronous handler names to the destination an AE registry resolves (`query_retrieve::Move`, `query_retrieve::RetrieveHandler`, `query_retrieve::AeRegistry`); C-GET as SCU, which gives the instances received on the same association to the Storage SCP's handler (`query_retrieve::get`, `query_retrieve::GetRun`, `query_retrieve::GetContexts`), and as SCP, which sends those an asynchronous handler names back on it, converting between Explicit and Implicit VR Little Endian where the peer accepted only the other (`query_retrieve::Get`, `query_retrieve::Conversion`) |
//!
//! Each module uses only those above it in the table.
//!
//! # Features
//!
//! A feature is there only where it brings a dependency. All are off by default:
//!
//! - `jiff` turns on the conversions between `object::{Date, Time, DateTime}` and the `jiff`
//!   crate's date-time types (see the documentation of [`object`]).
//! - `jpeg-xl` turns on the decoder of JPEG XL, `codecs::JpegXlDecoder`, which every
//!   `codecs::CodecRegistry` then has. Its memory is not within the limits of the caller, as its
//!   documentation says.
//! - `tokio` turns on `net::association`, associations driven over tokio, `net::server`, a
//!   server of them over TCP, and the module `services`, the service classes on them. Without it,
//!   `net` has the protocol without any I/O, there is no `services`, and an application that
//!   reads and writes files has no async runtime among its dependencies.
//!
//! The [user guide](https://roberthabrich.github.io/dcmkit/) walks through reading, inspecting,
//! building and writing files. The guide and the
//! [API docs beside it](https://roberthabrich.github.io/dcmkit/api/dcmkit/) are those of the
//! repository's `main` branch, which can be ahead of the release you use.
//!
//! # Examples
//!
//! Build a data set, write it as a Part-10 file, and read it back:
//!
//! ```
//! use dcmkit::dictionary::{tags, uids};
//! use dcmkit::encoding::TransferSyntax;
//! use dcmkit::object::{DatasetBuilder, DicomFile, FileMeta};
//! use dcmkit::parser::{WriteOptions, read_file, write_file};
//!
//! let dataset = DatasetBuilder::new()
//!     .sop_class_uid(uids::SECONDARY_CAPTURE_IMAGE_STORAGE)
//!     .sop_instance_uid("1.2.826.0.1.3680043.9.9999.1")
//!     .patient_name("Doe^John")
//!     .build()?;
//! let file = DicomFile::new(FileMeta::default(), dataset);
//! let bytes = write_file(&file, TransferSyntax::ExplicitVrLittleEndian, WriteOptions::new())?.bytes;
//!
//! let file = read_file(&bytes)?;
//! let name = file.dataset.get(tags::PATIENT_NAME).expect("written above");
//! assert_eq!(name.strings()?, ["Doe^John"]);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

// docs.rs, which builds with a nightly toolchain and `--cfg docsrs`, then shows at each item the
// feature it needs. No other build sees the attribute.
#![cfg_attr(docsrs, feature(doc_cfg))]
// A public type can grow, unless the standard or logic closes it and it says so in an `#[expect]`.
#![warn(clippy::exhaustive_enums, clippy::exhaustive_structs)]

pub mod codecs;
pub mod core;
pub mod deid;
pub mod dictionary;
pub mod encoding;
pub mod fileset;
pub mod iod;
pub mod net;
pub mod object;
pub mod parser;
pub mod query;
#[cfg(feature = "tokio")]
pub mod services;
pub mod validate;

/// The example of the package's README, compiled and run as a doc test.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;
