# The DICOM JSON Model

`dcmkit::object::json` encodes a data set as the DICOM JSON Model of PS3.18 Annex F, the form
DICOMweb services exchange, and decodes it back. Unlike [the listing](reading.md#showing-a-file-to-people),
it is a stable, machine-readable form.

## Encoding

`Json::dataset` encodes a data set; `to_json` returns the text, `write_to` streams it into any
`io::Write`:

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::json::Json;
use dcmkit::object::{DataElement, Dataset};

let mut dataset = Dataset::new();
dataset.set_str(tags::PATIENT_NAME, "Doe^John")?;
dataset.set_u16s(tags::ROWS, &[512])?;
dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 6]));

assert_eq!(
    Json::dataset(&dataset).to_json()?,
    r#"{"00100010":{"vr":"PN","Value":[{"Alphabetic":"Doe^John"}]},"00280010":{"vr":"US","Value":[512]},"7FE00010":{"vr":"OW","InlineBinary":"AAAAAAAA"}}"#
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Text values go without what PS3.5 Table 6.2-1 makes insignificant: the padding at the end of
each value, the leading spaces of AE, CS, LO and SH, and the spaces around each person name
component (` Doe ^ John ` is `Doe^John`). A NUL that ends a value of any VR but UI goes too, as
padding, though PS3.5 §6.2 pads only UI with NUL: a DS `10.00\0` is the number `10.00`.

Bulk data is inline as `InlineBinary` by default. `bulk_data` lets a callback replace any value
by a `BulkDataURI` of its choosing (PS3.18 §F.2.6), with the path of the item that holds it:

```rust
# use dcmkit::core::Vr;
# use dcmkit::dictionary::tags;
# use dcmkit::object::json::Json;
# use dcmkit::object::{DataElement, Dataset};
# let mut dataset = Dataset::new();
# dataset.insert(DataElement::bytes(tags::PIXEL_DATA, Vr::Ow, vec![0; 4096]));
let text = Json::dataset(&dataset)
    .bulk_data(&|path, element| {
        (path.is_empty() && element.value_len() > 1024)
            .then(|| format!("https://example.com/bulk/{:08X}", element.tag.as_u32()))
    })
    .to_json()?;
assert_eq!(
    text,
    r#"{"7FE00010":{"vr":"OW","BulkDataURI":"https://example.com/bulk/7FE00010"}}"#
);
# Ok::<(), Box<dyn std::error::Error>>(())
```

### Values the model cannot carry

The encoding is lenient by default: a value that does not conform to its VR is still encoded as
faithfully as the model allows (a DS that is no number becomes a string). `strict()` fails on it
instead, with a `JsonError` naming the attribute and the reason; that includes any escape sequence
of a character set (0008,0005) does not declare, which decoding reads all the same.

Some values have no JSON form at all: text that does not decode in its character set, text that
decodes only through an ISO 2022 escape sequence of a set Specific Character Set (0008,0005) does
not declare and that the declared sets cannot encode back (PS3.5 §6.1.2.4), and a binary value
whose length is not a whole number of values. By default these are written as VR
`UN` with their bytes as `InlineBinary` (PS3.18 §F.2.2), which loses their VR. `lossless()` keeps
it: they are written as `InlineBinary` under their own VR, and so is text whose value ends with a
NUL (`ACME\0`; by default the NUL goes as padding, which PS3.5 §6.2 makes it for UI only), and a
person name the `Value` form drops bytes of, one with an empty trailing component group, a
component with leading or trailing spaces (` DOE ^JOHN`, insignificant, PS3.5 Table 6.2-1), or a
group of `^` delimiters alone (empty, PS3.5 §7.4.1). Padding stays out in either mode: the
trailing spaces of a value, and the leading spaces of AE, CS, LO and SH, which PS3.5 Table 6.2-1
makes insignificant there. This departs from §F.2.2, which allows
`InlineBinary` only for the binary VRs and UN, so a consumer that follows it to the letter
rejects such attributes; `JsonDecoder` accepts them and gives back the value field byte for
byte:

```rust
use dcmkit::core::Vr;
use dcmkit::dictionary::tags;
use dcmkit::object::json::{Json, JsonDecoder};
use dcmkit::object::{DataElement, Dataset};

let mut dataset = Dataset::new();
// No ASCII, under the default repertoire.
dataset.insert(DataElement::bytes(tags::PATIENT_ID, Vr::Lo, b"ID\xFC".to_vec()));

let default = Json::dataset(&dataset).to_json()?;
assert_eq!(default, r#"{"00100020":{"vr":"UN","InlineBinary":"SUT8"}}"#);

let lossless = Json::dataset(&dataset).lossless().to_json()?;
assert_eq!(lossless, r#"{"00100020":{"vr":"LO","InlineBinary":"SUT8"}}"#);
assert_eq!(JsonDecoder::new().dataset(&lossless)?, dataset);
# Ok::<(), Box<dyn std::error::Error>>(())
```

`dcmkit dump --format json --lossless` prints a file in this form. In strict mode, which takes
precedence, these values still fail: `strict().lossless()`, like `dcmkit dump --strict --lossless`,
fails on them as `strict()` alone does.

## Decoding

`JsonDecoder` reads the model back: `dataset` decodes one JSON object, `datasets` the array of
results a DICOMweb search returns. Text is encoded in the Specific Character Set the JSON
declares; each `BulkDataURI` is fetched through a resolver the caller supplies (`bulk_data`), and
without one it is an error. `read_dataset` and `read_datasets` decode the same from an
`io::Read` through a buffer of a fixed size, without holding the text whole; to bound how much
they read, give them a reader that ends there, such as `Read::take`. `read_results` reads the
results of a search one at a time, so that only one result's data set is held at once: it is an
iterator of the data sets, which ends at the first error (text held whole is read with
`text.as_bytes()`).

```rust
use dcmkit::dictionary::tags;
use dcmkit::object::json::JsonDecoder;

let results = JsonDecoder::new().datasets(
    r#"[{"0020000D":{"vr":"UI","Value":["1.2.3"]}},{"0020000D":{"vr":"UI","Value":["1.2.4"]}}]"#,
)?;
assert_eq!(results.len(), 2);
let uid = results[1].get(tags::STUDY_INSTANCE_UID).ok_or("missing")?;
assert_eq!(uid.strings()?, ["1.2.4"]);

// The same results, one at a time from an `io::Read`.
let text = br#"[{"0020000D":{"vr":"UI","Value":["1.2.3"]}},{"0020000D":{"vr":"UI","Value":["1.2.4"]}}]"#;
let mut count = 0;
for result in JsonDecoder::new().read_results(&text[..]) {
    let set = result?;
    assert!(set.get(tags::STUDY_INSTANCE_UID).is_some());
    count += 1;
}
assert_eq!(count, 2);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Decoding is strict about the model: keys in ascending order, each value of the JSON type its VR
maps to, integers in range, padded base64. A `DecodeError` names the attribute and the item it is
in, the line and column of the value or key at fault in the text, and, from `datasets`,
`read_datasets` or `read_results`, the index of the result: `$[2] > (0008,1140)[0] > (0008,1155):
Value[0]: expected a string or null, found a number at line 1, column 72`. What the encoder writes
decodes to the same elements, with one exception: a sequence item encoded on its own does not
carry the character set it inherited, so its text is encoded back in the default repertoire.
