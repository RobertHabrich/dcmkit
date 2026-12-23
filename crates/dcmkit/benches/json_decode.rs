//! The decoding of the DICOM JSON Model (REQ-OBJ-0015), from text held whole
//! (`JsonDecoder::dataset`) and from an `io::Read` (`JsonDecoder::read_dataset`), on documents of
//! about 10 MB of three shapes: one large `InlineBinary`, many small attributes, and one long UT.
//!
//! Run with `cargo bench -p dcmkit-object --bench json_decode`. Under `cargo test`, which runs
//! each benchmark once, as a test, the documents are a thousandth of that size.

use std::hint::black_box;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::json::{Json, JsonDecoder};
use dcmkit::object::{DataElement, Dataset};

/// Whether the benchmarks are measured (`cargo bench`), rather than run once as a test.
fn measuring() -> bool {
    std::env::args().any(|arg| arg == "--bench")
}

/// A value field of `text`, padded to an even length with `pad`.
fn padded(text: &str, pad: u8) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    if bytes.len() % 2 == 1 {
        bytes.push(pad);
    }
    bytes
}

/// One OB Pixel Data of `size` bytes, as `InlineBinary`.
fn inline_binary(size: usize) -> String {
    let bytes: Vec<u8> = (0..=250_u8).cycle().step_by(7).take(size).collect();
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ob, bytes));
    Json::dataset(&set).to_json().expect("encodes")
}

/// A sequence of `items` items of five attributes each: two UIs, a DS, an IS and a US.
fn small_attributes(items: usize) -> String {
    let items = (0..items)
        .map(|i| {
            let mut item = Dataset::new();
            item.insert(DataElement::bytes(
                tags::REFERENCED_SOP_CLASS_UID,
                Vr::Ui,
                padded(uids::CT_IMAGE_STORAGE, 0),
            ));
            item.insert(DataElement::bytes(
                tags::REFERENCED_SOP_INSTANCE_UID,
                Vr::Ui,
                padded(&format!("1.2.826.0.1.3680043.2.1125.{i}"), 0),
            ));
            item.insert(DataElement::bytes(
                tags::SLICE_THICKNESS,
                Vr::Ds,
                padded(&format!("{}.25", i % 10), b' '),
            ));
            item.insert(DataElement::bytes(
                tags::INSTANCE_NUMBER,
                Vr::Is,
                padded(&i.to_string(), b' '),
            ));
            item.insert(DataElement::bytes(
                tags::ROWS,
                Vr::Us,
                u16::try_from(i % 4096).unwrap_or(0).to_le_bytes().to_vec(),
            ));
            item
        })
        .collect();
    let mut set = Dataset::new();
    set.insert(DataElement::sequence(
        tags::REFERENCED_IMAGE_SEQUENCE,
        items,
    ));
    Json::dataset(&set).to_json().expect("encodes")
}

/// One UT value of about `size` bytes of text, a few of its characters not ASCII.
fn long_text(size: usize) -> String {
    let line = "The quick brown fox jumps over the lazy dog; Ærøskøbing, 東京.\r\n";
    let text = line.repeat(size / line.len() + 1);
    let mut set = Dataset::new();
    set.insert(DataElement::bytes(
        tags::SPECIFIC_CHARACTER_SET,
        Vr::Cs,
        padded("ISO_IR 192", b' '),
    ));
    set.insert(DataElement::bytes(
        tags::TEXT_VALUE,
        Vr::Ut,
        padded(&text, b' '),
    ));
    Json::dataset(&set).to_json().expect("encodes")
}

fn json_decode(c: &mut Criterion) {
    // About 10 MB of JSON each, measured; about 10 kB as a test.
    let scale = if measuring() { 1 } else { 1000 };
    let documents = [
        ("inline_binary", inline_binary(7_500_000 / scale)),
        ("small_attributes", small_attributes(40_000 / scale)),
        ("long_ut", long_text(10_000_000 / scale)),
    ];
    let mut group = c.benchmark_group("json_decode");
    group.sample_size(20);
    for (name, text) in &documents {
        let decoder = JsonDecoder::new();
        let whole = decoder.dataset(text).expect("decodes");
        let read = decoder.read_dataset(text.as_bytes()).expect("decodes");
        assert_eq!(whole, read, "{name}");
        group.throughput(Throughput::Bytes(text.len() as u64));
        group.bench_with_input(BenchmarkId::new("dataset", name), text, |b, text| {
            b.iter(|| decoder.dataset(black_box(text)));
        });
        group.bench_with_input(BenchmarkId::new("read_dataset", name), text, |b, text| {
            b.iter(|| decoder.read_dataset(black_box(text.as_bytes())));
        });
    }
    group.finish();
}

criterion_group!(benches, json_decode);
criterion_main!(benches);
