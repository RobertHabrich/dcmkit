//! The VR of an element the dictionary gives as `US or SS`, where the encoding holds none
//! (REQ-PARSE-0019): Implicit VR Little Endian, the items of a UN included (PS3.5 §6.2.2, §7.1.3,
//! Annex A.1).
//!
//! PS3.3 selects it by other attributes, and [`Selectors`] holds that rule. The reader applies it
//! with [`refine`] to what it read, `transcode` to a data set it converts out of Implicit VR.

use crate::core::{Tag, Vr};
use crate::dictionary::tags;
use crate::object::us_or_ss::{MAX_SELECTOR_LEN, Selectors};
use crate::object::{Dataset, Value};

/// Whether the dictionary gives `tag` exactly the VRs US and SS. Not Gray Lookup Table Data
/// (0028,1200), `US or SS or OW`.
pub(in crate::parser) fn is_us_or_ss(tag: Tag) -> bool {
    crate::dictionary::get(tag).is_some_and(|entry| entry.vrs == [Vr::Us, Vr::Ss])
}

/// Whether the value of `length` bytes of the element `tag` may select a VR, so that a read that
/// leaves values unread has to read it whatever its threshold: it is short, too.
pub(in crate::parser) fn is_selector(tag: Tag, length: u32) -> bool {
    const SELECTORS: [Tag; 5] = [
        tags::PIXEL_REPRESENTATION,
        tags::BITS_STORED,
        tags::RESCALE_INTERCEPT,
        tags::RESCALE_SLOPE,
        tags::RESCALE_TYPE,
    ];
    length <= MAX_SELECTOR_LEN && SELECTORS.contains(&tag)
}

/// Gives each `US or SS` element of `set` that was read from an Implicit VR frame the VR its
/// [`Selectors`] say. `implicit` says whether `set` itself was; the items of a UN always were, and
/// everything inside them (PS3.5 §6.2.2). An element of an explicit frame has the VR it was encoded
/// with, and keeps it.
///
/// It is for a whole data set, once it is read: an item ends before attributes of the data sets
/// around it that select the VRs in it. It goes through the elements once, as deep as the token
/// reader let them nest.
pub(in crate::parser) fn refine(set: &mut Dataset<'_>, implicit: bool) {
    refine_in(set, implicit, Selectors::default());
}

/// [`refine`] for `set`, a data set or item that `around` applies to.
fn refine_in(set: &mut Dataset<'_>, implicit: bool, around: Selectors) {
    let selectors = around.entering(set);
    for element in set.elements_mut() {
        if let Value::Sequence(items) = &mut element.value {
            let implicit = implicit || element.vr == Vr::Un;
            let selectors = selectors.within(element.tag);
            for item in items {
                refine_in(item, implicit, selectors);
            }
        } else if implicit && element.vr == Vr::Us && is_us_or_ss(element.tag) {
            element.vr = selectors.vr(element.tag);
        }
    }
}
