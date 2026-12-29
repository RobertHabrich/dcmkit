//! Rendering a frame for display (REQ-CODEC-0012) into a buffer that is used again, with
//! a window that is another one each time, as while a user drags it: a slice of CT, a radiograph, a
//! frame of 8 bits, and one of floating-point samples, for which there is no table. Then what it
//! takes to show a frame without a window, one of color, and to read the attributes of an image.
//!
//! Run with `cargo bench -p dcmkit --bench render`. Under `cargo test`, which runs each benchmark
//! once, as a test, the frames have a hundredth of the pixels.

use std::hint::black_box;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use dcmkit::codecs::{
    CodecRegistry, ImageFrame, ImageFrames, Renderer, Voi, VoiLutFunction, Window,
};
use dcmkit::core::Vr;
use dcmkit::dictionary::{tags, uids};
use dcmkit::object::{DataElement, Dataset};

/// Whether the benchmarks are measured (`cargo bench`), rather than run once as a test.
fn measuring() -> bool {
    std::env::args().any(|arg| arg == "--bench")
}

/// The attributes of an image of `side` by `side` pixels, with a rescale and a padding.
fn attributes(side: u16, (allocated, stored): (u16, u16)) -> Dataset<'static> {
    let mut set = Dataset::new();
    for (tag, value) in [
        (tags::SAMPLES_PER_PIXEL, 1),
        (tags::ROWS, side),
        (tags::COLUMNS, side),
        (tags::BITS_ALLOCATED, allocated),
        (tags::BITS_STORED, stored),
        (tags::HIGH_BIT, stored - 1),
        (tags::PIXEL_REPRESENTATION, 0),
        (tags::PIXEL_PADDING_VALUE, 0),
    ] {
        set.set_u16s(tag, &[value]).expect("a US");
    }
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, "MONOCHROME2")
        .expect("a CS");
    set.set_decimals(tags::RESCALE_SLOPE, &[1.0]).expect("a DS");
    set.set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])
        .expect("a DS");
    set
}

/// So many values that go up and down over the image, with some noise.
fn values(side: u16, highest: u32) -> impl Iterator<Item = u32> {
    let mut noise = 1_u32;
    (0..u32::from(side) * u32::from(side)).map(move |at| {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (at / 3 + noise % 97) % highest
    })
}

fn integers(side: u16, (allocated, stored): (u16, u16)) -> Dataset<'static> {
    let mut set = attributes(side, (allocated, stored));
    let cell = usize::from(allocated / 8);
    let values = values(side, (1 << stored) - 1);
    let bytes: Vec<u8> = values
        .flat_map(|value| value.to_le_bytes().into_iter().take(cell))
        .collect();
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    set
}

fn floats(side: u16) -> Dataset<'static> {
    let mut set = attributes(side, (32, 32));
    #[allow(clippy::cast_precision_loss, reason = "any numbers will do")]
    let bytes: Vec<u8> = values(side, 4096)
        .flat_map(|value| (value as f32 + 0.25).to_le_bytes())
        .collect();
    set.insert(DataElement::bytes(tags::FLOAT_PIXEL_DATA, Vr::Of, bytes));
    set
}

/// A frame of color, color-by-pixel, or of an index into palettes of 256 entries of 16 bits.
fn color(side: u16, term: &str, bits: u16) -> Dataset<'static> {
    let palette = term == "PALETTE COLOR";
    let samples = if palette { 1 } else { 3 };
    let mut set = integers(side, (bits, bits));
    set.set_u16s(tags::SAMPLES_PER_PIXEL, &[samples])
        .expect("a US");
    set.set_u16s(tags::PLANAR_CONFIGURATION, &[0])
        .expect("a US");
    set.set_str(tags::PHOTOMETRIC_INTERPRETATION, term)
        .expect("a CS");
    let one = set.remove(tags::PIXEL_DATA).expect("pixel data");
    let bytes = one.value_bytes().expect("bytes");
    // Three times those of one sample per pixel.
    let bytes = bytes.repeat(samples.into());
    set.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, bytes));
    if palette {
        for (descriptor, data, factor) in [
            (
                tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
                tags::RED_PALETTE_COLOR_LOOKUP_TABLE_DATA,
                0x0101_u16,
            ),
            (
                tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
                tags::GREEN_PALETTE_COLOR_LOOKUP_TABLE_DATA,
                0x0303,
            ),
            (
                tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DESCRIPTOR,
                tags::BLUE_PALETTE_COLOR_LOOKUP_TABLE_DATA,
                0x0505,
            ),
        ] {
            set.set_u16s(descriptor, &[256, 0, 16]).expect("a US");
            let entries = (0..256_u16).flat_map(|at| at.wrapping_mul(factor).to_le_bytes());
            set.insert(DataElement::bytes(
                data,
                Vr::Ow,
                entries.collect::<Vec<u8>>(),
            ));
        }
    }
    set
}

fn frame<'d>(set: &'d Dataset<'_>) -> ImageFrame<'d> {
    let codecs = CodecRegistry::new();
    let frames = ImageFrames::of(set, uids::EXPLICIT_VR_LITTLE_ENDIAN, &codecs);
    frames.and_then(|frames| frames.get(0)).expect("a frame")
}

/// An image of `frames` frames with a rescale and a window each.
fn enhanced(frames: usize) -> Dataset<'static> {
    let mut set = attributes(1, (16, 16));
    let groups = (0..frames).map(|index| {
        let mut rescale = Dataset::new();
        rescale
            .set_decimals(tags::RESCALE_SLOPE, &[1.5])
            .expect("a DS");
        rescale
            .set_decimals(tags::RESCALE_INTERCEPT, &[-1024.0])
            .expect("a DS");
        let mut window = Dataset::new();
        let center = f64::from(u32::try_from(index % 100).expect("below 100"));
        window
            .set_decimals(tags::WINDOW_CENTER, &[center])
            .expect("a DS");
        window
            .set_decimals(tags::WINDOW_WIDTH, &[400.0])
            .expect("a DS");
        let mut item = Dataset::new();
        for (tag, group) in [
            (tags::PIXEL_VALUE_TRANSFORMATION_SEQUENCE, rescale),
            (tags::FRAME_VOILUT_SEQUENCE, window),
        ] {
            item.set_sequence(tag, vec![group]).expect("an SQ");
        }
        item
    });
    set.set_sequence(tags::PER_FRAME_FUNCTIONAL_GROUPS_SEQUENCE, groups.collect())
        .expect("an SQ");
    set
}

fn benches(criterion: &mut Criterion) {
    let part = if measuring() { 1 } else { 10 };
    let images = [
        ("512x512, 16 bits", integers(512 / part, (16, 16))),
        ("512x512, 12 bits", integers(512 / part, (16, 12))),
        ("3000x3000, 16 bits", integers(3000 / part, (16, 16))),
        ("1024x1024, 8 bits", integers(1024 / part, (8, 8))),
        ("512x512, float", floats(512 / part)),
    ];
    let mut group = criterion.benchmark_group("render");
    for (name, set) in &images {
        let renderer = Renderer::of(set);
        let frame = frame(set);
        let mut pixels = vec![0; renderer.rendered_len(&frame).expect("grayscale")];
        group.throughput(Throughput::Elements(pixels.len() as u64));
        for function in [VoiLutFunction::Linear, VoiLutFunction::Sigmoid] {
            let mut center = 0.0;
            group.bench_function(format!("{name}/window, {function}"), |bencher| {
                bencher.iter(|| {
                    center = (center + 1.0) % 1000.0;
                    let window = Window::new(center, 400.0, function).expect("a window");
                    renderer
                        .render_to(&frame, &Voi::Window(window), black_box(&mut pixels))
                        .expect("renders")
                });
            });
        }
        group.bench_function(format!("{name}/values"), |bencher| {
            bencher.iter(|| {
                renderer
                    .render_to(&frame, &Voi::Values, black_box(&mut pixels))
                    .expect("renders")
            });
        });
    }
    for (name, term, bits) in [
        ("1024x1024, PALETTE COLOR, 8 bits", "PALETTE COLOR", 8),
        ("1024x1024, PALETTE COLOR, 16 bits", "PALETTE COLOR", 16),
        ("1024x1024, RGB, 8 bits", "RGB", 8),
        ("1024x1024, RGB, 16 bits", "RGB", 16),
        ("1024x1024, YBR_FULL, 8 bits", "YBR_FULL", 8),
    ] {
        let set = color(1024 / part, term, bits);
        let renderer = Renderer::of(&set);
        let frame = frame(&set);
        let mut pixels = vec![0; renderer.rendered_len(&frame).expect("color")];
        group.throughput(Throughput::Elements(pixels.len() as u64 / 3));
        group.bench_function(name, |bencher| {
            bencher.iter(|| {
                renderer
                    .render_to(&frame, &Voi::Default, black_box(&mut pixels))
                    .expect("renders")
            });
        });
    }
    group.finish();

    let mut group = criterion.benchmark_group("Renderer::of");
    for (name, set) in [
        ("one frame", integers(2, (16, 16))),
        ("2000 frames", enhanced(2000 / usize::from(part))),
    ] {
        group.bench_function(name, |bencher| {
            bencher.iter(|| Renderer::of(black_box(&set)));
        });
    }
    group.finish();
}

criterion_group!(render, benches);
criterion_main!(render);
