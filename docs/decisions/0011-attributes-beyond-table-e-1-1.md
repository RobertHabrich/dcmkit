# ADR 0011 — De-identification beyond PS3.15 Table E.1-1: a second table of the library's own

- **Status:** accepted
- **Date:** 2026-12-25
- **Issue:** #861 · **Requirement:** REQ-DEID-0002, REQ-DEID-0004

## Context

`Deidentifier` goes by PS3.15 Table E.1-1 and keeps every standard attribute the table does not
list, and every one the dictionary does not know. Some of those identify the patient or lead back to
the original instance: Patient's Birth Date in Alternative Calendar (0010,0033), SOP Instance UID of
Concatenation Source (0020,0242), Retrieve URL (0008,1190), and free text such as Segment
Description (0062,0006) and Overlay Label (60xx,1500).

PS3.15 §E.1.1 foresees this. The listed attributes "may not be sufficient to guarantee
confidentiality of patient identity"; the section names new and retired standard attributes among
what may hold more, and makes the de-identifier responsible for removing all identifying
information. §E.2 describes the Basic Profile by its aim: to remove all information about the
patient, the persons and organizations involved, and whatever could match an instance to its
original, such as UIDs, dates and times.

Most of what the table lacks has a close relative in it: Target Frame of Reference UID beside Source
Frame of Reference UID (0064,0003), Retrieve URI beside Display URI (0040,E012), Segment Label
beside Annotation Group Label (006A,0005).

## Decision

1. **The library has a second table, applied by default beside Table E.1-1.** The two stay
   separate, in the code and in the API: `rules`, `rule_for` and `action_for` answer for the
   standard's table alone, as before.
2. **A row names a counterpart, not an action.** Each row is an attribute and the attribute of Table
   E.1-1 it is treated as. The Basic Profile's action and every option's are that row's: Retain UIDs
   keeps these UIDs too, and Clean Descriptors asks the mapping to clean these texts too. We invent
   no treatment, and an edition that changes the counterpart's row changes ours with it. Where an
   IOD requires a value, the counterpart is one whose action leaves a value.
   Two exceptions: Text Value (0040,A160) does not act on a TEXT Content Item that the Clean
   Structured Content Option goes through, which has rules of its own, and gets a dummy inside a
   sequence that is `D`; and an attribute with several values gets one dummy, or one cleaned value,
   per value.
3. **What gets a row:** an attribute that by its definition names or describes a person, an
   organization, a place, an individual device or system or its network address; a UID of an
   instance or of anything else created for the patient; a date or time of the patient or the
   examination; and text a user writes about the patient, the examination or this instance (labels,
   descriptions, comments). **What stays:** kinds of equipment, techniques, algorithms and presets;
   the standard's own vocabularies and class UIDs; codes, as in the table (PS3.15 §E.1.1).
4. **An attribute the dictionary does not know is removed:** a tag of a standard group that the
   pinned edition does not define, at any depth. Nothing can be said of what it holds. Group
   Length elements are not meant.
5. **Every unlisted attribute is reviewed, and a test holds it so.** All attributes of the
   dictionary with a text, date, time, UID, URL, AE title or opaque binary VR that Table E.1-1 does
   not list, retired ones included, are either in the second table or in a list of those reviewed
   and kept, with the reason. The attribute a new edition adds fails the test until it is reviewed
   (ADR 0004).
6. **A profile can go by Table E.1-1 alone,** for a caller who needs exactly the standard's table.
   Points 1 and 4 are then both off.
7. **The copy says so.** De-identification Method Code Sequence (0012,0064) keeps the codes of
   CID 7050: the profile applied is still the Basic Profile, whose aim the second table serves.
   De-identification Method (0012,0063) gets one more value naming the library's table and the
   edition, and no such value under point 6.

## Consequences

- The default output changes: more is removed or replaced. No call and no signature does.
- Labels a user chose, such as the "Liver" of a Segment Label, become dummies unless the caller
  selects Clean Descriptors with a mapping that cleans them. The coded meaning stays
  (Segmented Property Type Code Sequence (0062,000F)).
- Harmless attributes of an edition newer than ours are lost until the edition is bumped.
- The review is ours, and may err. The guide goes on telling users to look at the copies.
- Pixel data is not touched by this (#862).

## Alternatives rejected

- **Only report what is left** (issue, option A). Every caller would do the same review again, and
  a caller who does not look publishes the gap. With point 5 what is left is reviewed, so a report
  of it says little; it can be added later without breaking anything.
- **Remove whatever the table does not list** (option C). Most of those attributes are harmless and
  many are needed to read the image, such as Rows and Rescale Type.
- **Our rows inside `rules()`.** They would pass for the standard's.
- **Actions of our own per row.** Nothing to check them against, and ten option columns to decide
  for each.
