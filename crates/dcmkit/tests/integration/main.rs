//! The integration tests of the library, in one binary (ADR 0009, point 6): a module per module
//! of `dcmkit`, and in it one per file. `cargo test -p dcmkit --test integration -- parser::json`
//! runs those of one file.
//!
//! Two are binaries of their own:
//! - `bounded_memory`, whose global allocator counts what the whole process allocates;
//! - `features`, which reads the manifest: it runs `cargo tree` with other features than those the
//!   tests are built with.

#[path = "../common/mod.rs"]
mod common;

mod codecs {
    mod color;
    mod deflated;
    mod description;
    mod encapsulate;
    mod frame_len;
    mod frame_starts;
    mod fuzz_inputs;
    mod fuzz_seeds;
    mod image_frames;
    mod jpeg;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_coded;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_encoder;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_packed;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_packets;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_peer;
    #[cfg(feature = "jpeg2000")]
    mod jpeg2000_region;
    mod jpeg_baseline_encoder;
    mod jpeg_dct;
    mod jpeg_dct_encoder;
    mod jpeg_encoder;
    mod jpeg_lossless_encoder;
    mod jpeg_ls;
    mod jpeg_ls_encoder;
    mod jpeg_ls_encoding;
    mod native_images;
    mod render;
    mod render_color;
    mod rle;
    mod transcode;
    mod transcode_lossless;
    mod transcode_lossy;
    mod transcode_reported_loss;
    mod transcode_ultrasound;
    mod transcoded_images;
}

mod deid {
    mod additional;
    mod clean_structured_content;
    mod content_references;
    mod deidentify;
    mod deidentify_bytes;
    mod no_original_remains;
    mod pixel_data;
    mod reviewed;
    mod safe_private;
    mod tables;
    mod uid_as_ui;
}

mod iod {
    mod any_and_select;
    mod corpus;
    mod functional_groups;
    mod repeating_groups;
    mod tables;
}

mod net {
    mod association;
    mod dimse_layout;
    mod dimse_properties;
    mod dimse_standard;
    mod fuzz_inputs;
    mod negotiation_answer;
    mod negotiation_layout;
    mod negotiation_memory;
    mod negotiation_properties;
    mod pdu_layout;
    mod pdu_properties;
    mod pdv_layout;
    mod pdv_properties;
    mod server;
    mod state_paths;
    mod state_properties;
    mod state_table;
}

mod parser {
    mod damaged_meta;
    mod deferred;
    mod deflate_pad;
    mod dicomdir;
    mod edit;
    mod edit_property;
    mod fuzz_inputs;
    mod illegal_elements;
    mod json;
    mod listing;
    mod private_ge;
    mod recovering;
    mod transcode;
    mod typed_setters;
    mod unread_mark;
    mod us_or_ss;
    mod value_under_sequence_tag;
}

mod query {
    mod identifier;
    mod matching;
    mod properties;
}

#[cfg(feature = "tokio")]
mod services {
    mod query_retrieve;
    mod query_retrieve_get;
    mod query_retrieve_move;
    mod scp;
    mod storage;
    mod storage_scp;
    mod storage_transcoding;
    mod verification;
}

mod validate {
    mod conditions;
    mod corpus;
    mod enumerated;
    mod file;
    mod file_meta;
    mod in_band_private;
    mod miri_smoke;
    mod photometric;
    mod photometric_transcoded;
    mod pixel_data_form;
    mod placement;
    mod presence;
    mod present_condition_false;
    mod private_vr_vm;
    mod report;
    mod stopped_before;
    mod truncation;
    mod type_overrides;
    mod unread_mark;
    mod values;
    mod vr_selected;
    mod vr_vm;
}
