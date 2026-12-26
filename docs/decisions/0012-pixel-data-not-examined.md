# ADR 0012 — Patient Identity Removed stays YES, and the copy says that its pixel data was not examined

- **Status:** accepted
- **Date:** 2026-12-26
- **Issue:** #862 · **Requirement:** REQ-DEID-0004

## Context

`Deidentifier` writes Patient Identity Removed (0012,0062) `YES` into every data set it
de-identifies. PS3.3 §C.7.1.1 defines that value as the identity having been removed from "the
Attributes and the Pixel Data", and the library does not look at pixel data (REQ-DEID-0002): a name
burned into an ultrasound image stays, and the copy says `YES`.

PS3.15 §E.1.1 leaves no choice about the value: a de-identifier "shall" write `YES`, whatever the
options, while Clean Pixel Data (§E.3.1) and Clean Recognizable Visual Features (§E.3.2) are options
a de-identifier need not have. The same section also says that it "should ensure" that nothing
identifying is burned in, and leaves the means open. Which copies need a look is something the
library can help with, but not decide.

What files say of themselves is little. Burned In Annotation (0028,0301) and Recognizable Visual
Features (0028,0302) are Type 3 in most images, and where they are absent the image "may or may not"
have such content (PS3.3 §C.7.6.1). Of the 475 files of the conformance corpus none has Burned In
Annotation `YES`, 15 have `NO`, and 460 say nothing, among them 35 of the 37 ultrasound files.

## Decision

1. **Patient Identity Removed is always `YES`,** as PS3.15 §E.1.1 requires.
2. **The copy says what was not checked.** De-identification Method (0012,0063), which may describe
   "the extent or thoroughness of the de-identification" (PS3.3 §C.7.1.1), gets one more value,
   `dcmkit: pixel data not examined`, without a code: CID 7050 has none for it.
3. **It is there when the data set holds pixel data:** Pixel Data (7FE0,0010), Float Pixel Data
   (7FE0,0008) or Double Float Pixel Data (7FE0,0009) at any depth, loaded or left unread, or when
   the data set was read in part, so that it may have some. It does not depend on what the file
   declares, nor on the profile: also with Table E.1-1 alone (ADR 0011, point 6), and also where
   Burned In Annotation is `NO`, which is the file's claim and not ours.
4. **A caller can ask what a data set declares:** of burned-in annotation and of recognizable
   visual features each `YES`, `NO` or nothing, and whether it holds pixel data as in point 3.
   "Nothing" is an answer of its own, since a report of `YES` alone would be silent on nearly
   every file that needs a look. De-identification changes neither attribute, so original and copy
   answer alike.

## Consequences

- The default output changes: a copy with pixel data has one more value in De-identification
  Method. No existing call or signature changes.
- `dcmkit deidentify` (#851) and the browser page can list the images to look at by point 4.
- Whoever receives a copy sees the limit in the file. A program that reads only Patient Identity
  Removed does not.
- If the library gets the Clean Pixel Data Option one day, the value is left out where that option
  was applied.

## Alternatives rejected

- **Only document it.** The file would go on claiming more than was done, to people who never see
  our documentation.
- **Let the caller leave `YES` out.** Such a copy does not follow the profile it names, and other
  systems may take it for not de-identified.
- **Report from `Deidentifier::deidentify` itself,** by a return value or a warning. It breaks every
  caller for what the data set says as well before as after.
- **Refuse a file with Burned In Annotation `YES`.** The caller may be about to clean it, and the
  files that say nothing would still pass.
