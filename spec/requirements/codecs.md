# Pixel data and codec requirements

## REQ-CODEC-0001 — Pixel description
- status: implemented
- milestone: 0.6
- reference: PS3.3 §C.7.6.3, §C.7.6.3.1.1, §C.7.6.3.1.2, §C.7.6.3.1.3; PS3.5 §8.1.1
- statement: The library shall derive from a data set the description of its Pixel Data that the Image Pixel Module gives — Rows, Columns, Samples per Pixel, Photometric Interpretation (an unrecognized value kept as read), Planar Configuration, Bits Allocated, Bits Stored, High Bit, Pixel Representation, and Number of Frames (one when absent) — and from it the size of one frame in bytes, 1-bit pixels packed as PS3.5 §8.1.1 says. Values that contradict each other or PS3.5 §8.1.1 (Bits Stored above Bits Allocated, a Samples per Pixel its Photometric Interpretation does not allow, a frame size that overflows) shall be reported with a typed error naming the attributes, never a panic.

## REQ-CODEC-0002 — Native frame access
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.1.1, §8.2; PS3.3 §C.7.6.3.1.4
- statement: The library shall give access to each frame of native (uncompressed) Pixel Data, Float Pixel Data, and Double Float Pixel Data, from a loaded data set and, reading only that frame's bytes, from a deferred one (REQ-PARSE-0013), including frames of 1-bit pixels that do not begin on a byte boundary, in the byte order of the transfer syntax. Pixel Data shorter than the frames its description declares shall be reported with a typed error naming the frame; a trailing padding byte shall be ignored.

## REQ-CODEC-0003 — Samples and planes
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.1.1; PS3.3 §C.7.6.3.1.1, §C.7.6.3.1.2, §C.7.6.3.1.3
- statement: The library shall present a frame as typed samples (unsigned or two's complement signed integers of the stored width, or floating point), taking the Bits Stored ending at High Bit of each allocated cell and extending its sign by Pixel Representation, color-by-pixel or color-by-plane as the caller asks whatever the Planar Configuration, and the YBR_FULL_422 native layout expanded to one value per sample.

## REQ-CODEC-0004 — Codec interface
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2, Annex A.4
- statement: The library shall decode each frame of encapsulated Pixel Data through the codec registered for the data set's transfer syntax into a native frame and the pixel description that holds for it, and shall encode native frames into fragments for a transfer syntax that has an encoder, a codec that needs a third-party dependency of its own enabled by a Cargo feature, which the error for a transfer syntax without a codec names. Frame boundaries come from the offset tables (REQ-OBJ-0010) or, where they are missing, from the codestreams' own markers. A codestream whose header contradicts the data set's pixel description shall be decoded as the codestream says, the contradiction reported; untrusted codestreams shall be decoded with typed errors, no panic, and allocations bounded by a caller-configurable limit. Under a transfer syntax known to be an encapsulated one, Pixel Data (7FE0,0010) at the top level of the data set that is not in Encapsulated Format shall be refused with a typed error, not given as native frames; in an item, native Pixel Data shall be given as native frames.

## REQ-CODEC-0005 — RLE Lossless
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.2, §10.4, Annex A.4.2, Annex G
- statement: The library shall decode and encode RLE Lossless (1.2.840.10008.1.2.5): one fragment per frame, the 64-byte RLE header and at most 15 byte segments, most significant byte first, as Annex G says. Encoding and then decoding a frame shall give back its samples exactly.

## REQ-CODEC-0006 — JPEG
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.1, §10.2, §10.3, Annex A.4.1
- statement: The library shall decode JPEG Baseline (Process 1), JPEG Extended (Process 2 and 4, 12-bit), JPEG Lossless Process 14 with any selection value, and its first-order prediction form, and shall encode JPEG Baseline (Process 1) of 8-bit samples and JPEG Lossless Process 14 with selection value 1. The color components shall be returned as encoded, without a color transform the data set does not state, and the photometric interpretation of the decoded frame shall follow PS3.5 §8.2.1.

## REQ-CODEC-0007 — JPEG-LS
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.3, §10.5, Annex A.4.3
- statement: The library shall decode JPEG-LS Lossless and JPEG-LS Near-Lossless (1.2.840.10008.1.2.4.80 and .81) of 2 to 16 bits per sample in every interleave mode, and shall encode JPEG-LS Lossless.

## REQ-CODEC-0008 — JPEG 2000 and HTJ2K
- status: draft
- milestone: 0.6
- reference: PS3.5 §8.2.4, §8.2.14, §10.6, §10.18, Annex A.4.4
- statement: The library shall decode JPEG 2000 Image Compression, lossless only and lossy (1.2.840.10008.1.2.4.90 and .91), and High-Throughput JPEG 2000 (1.2.840.10008.1.2.4.201, .202 and .203), signed and unsigned samples of up to 16 bits, applying or not applying the multi-component transform as the codestream states and returning the photometric interpretation PS3.5 §8.2.4 gives the decoded frame; and shall encode JPEG 2000 lossless only (reversible transform).

## REQ-CODEC-0009 — JPEG XL
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.15, §10.19, Annex A.4.12
- statement: The library shall decode JPEG XL Lossless, JPEG XL JPEG Recompression, and JPEG XL (1.2.840.10008.1.2.4.110, .111 and .112), signed and unsigned samples of up to 16 bits, returning color images as RGB. Until the decoder library it uses limits its own memory, decoding JPEG XL is exempt from the allocation limit of REQ-CODEC-0004, and a frame of more than 29 million pixels shall be refused with a typed error.

## REQ-CODEC-0010 — Deflated Image Frame and Encapsulated Uncompressed
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.16, §10.20, Annex A.4.11, Annex A.4.13
- statement: The library shall decode Deflated Image Frame Compression (1.2.840.10008.1.2.8.1), inflating each frame to at most its declared size and the byte that can pad it to an even length, and decode and encode Encapsulated Uncompressed Explicit VR Little Endian (1.2.840.10008.1.2.1.98).

## REQ-CODEC-0011 — Compressed transcoding
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.1.1, §8.2, Annex A.4; PS3.3 §C.7.6.1.1.2, §C.7.6.1.1.5, §C.7.6.3.1.2, §C.7.6.3.1.8, §C.12.4
- statement: The library shall transcode a data set from any transfer syntax it decodes to any it writes, the uncompressed ones (REQ-PARSE-0010) and those with an encoder (REQ-CODEC-0004), keeping every element but the Pixel Data and the attributes that describe its encoding, which it shall rewrite to match: Photometric Interpretation and Planar Configuration of the result, the offset tables, and, when a lossy encoder is applied, Lossy Image Compression (0028,2110) set to 01 with its Ratio and Method appended. Lossy Image Compression once 01 shall stay 01, and an image that does not say so shall be marked 01 on conversion, with its Method and Ratio where the data set states none, where its transfer syntax is always lossy or where the decoder of one of its frames reports that the frame was compressed with a loss, as for JPEG-LS with NEAR above 0 and for JPEG 2000 with the irreversible transformation. The result of a lossy encoder is a new instance: it shall have DERIVED as Value 1 of Image Type and, by default, a new SOP Instance UID, describe the derivation and reference the original; any other result shall keep the SOP Instance UID. Where the target is the transfer syntax of the source, the compressed frames shall stay as they are. Pixel Data in items shall stay as it is where it is native, and be decoded to native where it is compressed and the transfer syntax changes. An image that the target cannot hold shall be refused with a typed error, except that native YBR_FULL_422 is written as YBR_FULL, with every chrominance value kept. A conversion that the encoder of the target makes lossy shall be refused with a typed error unless the caller allows it.

## REQ-CODEC-0012 — Rendering a frame for display
- status: implemented
- milestone: 0.6
- reference: PS3.4 §N.2.1, §N.2.2; PS3.3 §C.11.1, §C.11.2, §C.7.6.3.1.5, §C.7.6.3.1.6, §C.7.6.16.2.9, §C.7.6.16.2.10
- statement: The library shall render a frame to 8-bit grayscale or RGB for display: for grayscale, the Modality LUT or rescale, then the VOI LUT or window with its VOI LUT Function, chosen from the data set or the caller, taken per frame from the functional groups of a multi-frame instance, and MONOCHROME1 inverted; for color, PALETTE COLOR expanded through its lookup tables and YBR converted to RGB.

## REQ-CODEC-0013 — Encapsulating a JPEG image
- status: implemented
- milestone: 0.6
- reference: PS3.5 §8.2.1, Annex A.4.1; PS3.3 §A.8.1, §C.7.6.3
- statement: The library shall make a DICOM instance from a JPEG file without decoding or re-encoding it: the codestream up to its end (EOI), without its metadata segments if the caller asks for that, becomes the single fragment of the Pixel Data under the transfer syntax its frame and scan headers select, the Image Pixel Module is filled from that header (photometric interpretation per PS3.5 §8.2.1), and the instance is a Secondary Capture Image with new UIDs (REQ-CORE-0004) and the patient and study attributes the caller supplies, so that it passes validation (REQ-VAL-0003) without findings of severity Error where the attributes the caller supplies are valid. A file that is no such JPEG, of another process or cut off, shall be refused with a typed error.
