# Architecture decision records

One file per decision, numbered in order, never renumbered. A record states the context, the
decision, its consequences, and the alternatives rejected. A later decision that changes an
earlier one supersedes it with a new record and marks the old one `superseded by NNNN`.

| ADR | Decision | Status |
|---|---|---|
| [0001](0001-conformance-corpus.md) | Conformance test corpus: sources, admission, distribution, manifest | accepted |
| [0002](0002-retired-enumerated-values.md) | Retired Enumerated Values stay errors (V0401) | accepted |
| [0003](0003-retired-storage-sop-classes.md) | Retired storage SOP Classes without an IOD in the pinned edition: reported (V0009), replacement as data | accepted |
| [0004](0004-standard-editions.md) | Following the DICOM standard's editions: one pinned edition, bumps reviewed by what changed, behavior changes as own issues | accepted |
| [0005](0005-private-dictionary-findings.md) | Findings from a caller's private dictionary are warnings (V0209); in-band definitions stay errors | accepted |
| [0006](0006-storage-sop-class-uid-types.md) | The UID types follow PS3.6 Table A-1: Storage and Image Storage SOP Class variants, nesting by predicates | accepted |
| [0007](0007-async-traits.md) | Async traits: native `async fn` with `Send` futures, boxed only inside the library | accepted |
| [0008](0008-codec-strategy.md) | Pixel codecs: our own RLE, JPEG and JPEG-LS; pure-Rust crates for JPEG 2000 and JPEG XL; no C | accepted; point 5 changed by 0009, points 2 and 5 by 0013 |
| [0009](0009-one-library-crate.md) | One published library crate, `dcmkit`: today's crates become its modules, features only for third-party dependencies | accepted; point 4 changed by 0013 |
| [0010](0010-browser-tools.md) | Browser tools: one React app with five tools over an unpublished WASM package, in a worker bound by the page's security policy | accepted; point 5 changed by 0013 |
| [0011](0011-attributes-beyond-table-e-1-1.md) | De-identification beyond PS3.15 Table E.1-1: a second table of our own, on by default, each row treated as a counterpart in the standard's | accepted |
| [0012](0012-pixel-data-not-examined.md) | Patient Identity Removed stays `YES`; the copy says that its pixel data was not examined, and a caller can ask what a file declares of it | accepted |
| [0013](0013-jpeg-2000-of-our-own.md) | JPEG 2000 and HTJ2K are our own as well, in place of `openjp2`; the feature `jpeg2000` goes before 0.6 | accepted |
