//! Proves that streaming through a large data set with values skipped does not allocate in
//! proportion to the value sizes (REQ-PARSE-0005).
//!
//! A counting global allocator measures every byte allocated while the token loop runs; the loop
//! must stay far below the size of the values it walks past.

// A global allocator can only be written with `unsafe`; it forwards to `System` unchanged.
#![allow(unsafe_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use dicom_core::Vr;
use dicom_dictionary::{tags, uids};
use dicom_encoding::{Length, RawElement, TransferSyntax, encode_element};
use dicom_parser::{Token, TokenReader};

/// Wraps the system allocator and totals the bytes handed out.
struct CountingAllocator;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every method forwards to `System` unchanged; the counter is a side effect only.
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: same contract as the caller's.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` was returned by `System.alloc` with this `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
        // SAFETY: `ptr` was returned by this allocator with `layout`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: CountingAllocator = CountingAllocator;

/// Bytes allocated so far, as seen by this thread.
fn allocated_bytes() -> usize {
    ALLOCATED.load(Ordering::SeqCst)
}

/// Builds a data set with a few small header elements and `pixel_data_len` bytes of (7FE0,0010).
fn build_large_dataset(pixel_data_len: usize) -> Vec<u8> {
    let elements = [
        RawElement::new(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            format!("{}\0", uids::CT_IMAGE_STORAGE).into_bytes(),
        ),
        RawElement::new(tags::PATIENT_NAME, Vr::Pn, b"DOE^JOHN".to_vec()),
        RawElement::new(tags::ROWS, Vr::Us, 512_u16.to_le_bytes().to_vec()),
        RawElement::new(tags::PIXEL_DATA, Vr::Ow, vec![0x5A; pixel_data_len]),
    ];
    let mut buf = Vec::with_capacity(pixel_data_len + 128);
    for element in &elements {
        encode_element(element, TransferSyntax::ExplicitVrLittleEndian, &mut buf).expect("encodes");
    }
    buf
}

#[test]
fn skipping_values_allocates_nothing_proportional_to_their_size() {
    // Covers: REQ-PARSE-0005
    // 64 MiB; under Miri 64 KiB, still far above the 4 KiB allocation bound.
    const PIXEL_DATA_LEN: usize = if cfg!(miri) {
        64 * 1024
    } else {
        64 * 1024 * 1024
    };
    let bytes = build_large_dataset(PIXEL_DATA_LEN);

    let before = allocated_bytes();
    let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
    let mut count = 0_usize;
    let mut pixel_data_length = None;
    while let Some(token) = tokens.next_token().expect("token") {
        count += 1;
        if let Token::Element { header, .. } = token
            && header.tag == tags::PIXEL_DATA
        {
            pixel_data_length = header.length.defined();
        }
        tokens.skip_value().expect("skips");
    }
    let allocated_during = allocated_bytes() - before;

    assert_eq!(count, 4);
    assert_eq!(
        pixel_data_length,
        Some(u32::try_from(PIXEL_DATA_LEN).expect("fits"))
    );
    assert!(
        allocated_during < 4096,
        "walking {PIXEL_DATA_LEN} bytes of values allocated {allocated_during} bytes"
    );
}

#[test]
fn reading_values_borrows_instead_of_copying() {
    // Covers: REQ-PARSE-0005
    // 16 MiB; under Miri 16 KiB, still far above the 4 KiB allocation bound.
    const PIXEL_DATA_LEN: usize = if cfg!(miri) {
        16 * 1024
    } else {
        16 * 1024 * 1024
    };
    let bytes = build_large_dataset(PIXEL_DATA_LEN);

    let before = allocated_bytes();
    let mut tokens = TokenReader::new(&bytes, TransferSyntax::ExplicitVrLittleEndian);
    let mut total_value_bytes = 0_usize;
    while let Some(Token::Element { header, .. }) = tokens.next_token().expect("token") {
        let value = tokens.read_value().expect("value");
        assert_eq!(
            header.length,
            Length::Defined(u32::try_from(value.len()).expect("fits"))
        );
        total_value_bytes += value.len();
    }
    let allocated_during = allocated_bytes() - before;

    assert!(total_value_bytes > PIXEL_DATA_LEN);
    assert!(
        allocated_during < 4096,
        "borrowing {total_value_bytes} bytes of values allocated {allocated_during} bytes"
    );
}
