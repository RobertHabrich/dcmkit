# Reading a file

A file in Implicit VR Little Endian (`1.2.840.10008.1.2`) names the patient in
Patient's Name, `Tag::new(0x0010, 0x0010)`: prose is documentation, not code.

```toml
[dependencies]
transfer-syntax = "1.2.840.10008.1.2"
tag = "Tag::new(0x0010, 0x0010)"
```

```text
(0010,0010) PN "Doe^John"  "1.2.840.10008.1.2"
Tag::new(0x0010, 0x0010)
```

```rust
# let hidden = dcmkit::Tag::new(0x0010, 0x0010);
let name = dcmkit::dictionary::tags::PATIENT_NAME;
let t = dcmkit::Tag::new(0x0010, 0x0010);
let private = dcmkit::Tag::new(0x0009, 0x0010);
# let hidden_uid = "1.2.840.10008.1.2";
let ts = "1.2.840.10008.1.2";
let unregistered = "1.2.840.10008.99.99";
// a comment: "1.2.840.10008.1.2"
```
