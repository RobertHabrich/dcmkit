//! The evaluation of conditions: of Type 1C and 2C attributes ([`iod::Attribute::condition`],
//! PS3.5 §7.4.2, §7.4.4), of macro inclusions ([`iod::Inclusion::condition`], PS3.3 §5.4)
//! and of Conditional modules ([`iod::Usage::Conditional`], PS3.3 §A.1.3.2).
//!
//! A condition is the standard's text. This evaluator [reads](read) a few forms of it, and gives
//! [`Truth::Unknown`] for every other text. A text is read whole, or, where its joints are sure,
//! with clauses not read in it ([Clauses not read](#clauses-not-read)), or not at all.
//!
//! # The forms read
//! `"<lead> <clauses>."`:
//! - `<lead>` is "if and only if", "Required if", "Required only if", "Required when",
//!   "Required, if", "Shall be present if", "Include if" or "if";
//! - `<clauses>` is one clause, or clauses joined by "and", "or", ", and", ", or", "and if",
//!   "or if", ", and if" or ", or if" (see [Clauses](#clauses));
//! - a clause is `<subject> <test>`, a subject being an attribute, a module or a section:
//!   - `[the] <Name> (gggg,eeee)`, where `<Name>` must be the data dictionary's name of the
//!     tag, or another name of that attribute that PS3.3 gives it ([`names_tag`]: the same words
//!     in another case, with a hyphen, the last word in the singular, "Delivery Type" for
//!     "Treatment Delivery Type"; but not the name of another attribute), optionally followed
//!     by `Value <n>` or `, Value <n>`, or preceded by `Value <n> of`, `the Value of`, `Value
//!     of`, `any Value of` or `a Value of`: "Image Type (0008,0008) Value 1", "Value 3 of Image
//!     Type (0008,0008)". With `Value <n>`, the test is of the attribute's
//!     n-th value; with `any Value of` or `a Value of`, of any of its values (but not with a
//!     test of none of the values, `is not <values>`, which may mean one value or every value:
//!     unknown); otherwise, of its one value;
//!   - after an attribute's name, where it is ([Levels](#levels)): `within [the] <Name>
//!     (gggg,eeee)`, a sequence; `in the <Name> Module` or `in the Section <section>`; `at the
//!     image level` or `of the SOP Instance including this Module`, the top level;
//!   - `<Name>`, the data dictionary's name of an attribute, directly before a test, without its
//!     tag ("Channel Sample Skew is not present", PS3.3 Table C.10-9): the one attribute of the
//!     level of that name, see [Levels](#levels); for its one value only;
//!   - `[the] <Name> Module` or `[the] Section <section>`, a module of the IOD;
//!   - `the Value` or `Value <n>` after a clause, the attribute of that clause: "Selector
//!     Attribute VR (0072,0050) is present and the Value is AE";
//! - `<test>` is one of
//!   - `is present`, `are present`, `exists`, `is included`; `is not present`, `are not present`,
//!     `is absent`, `are absent`;
//!   - `is <values>`, `equals <values>`, `is equal to <values>`, `= <values>`, `is set to
//!     <values>`, `has a Value of <values>`, `has the Value <values>`, `has Value <values>`,
//!     `Value is <values>`: the value is one of `<values>`;
//!   - `is not <values>`, `Value is not <values>`, `does not equal <values>`, `does not have a
//!     Value of <values>`, `is not equal to <values>`, `is other than <values>`, `equals other
//!     than <values>`, `is not any of <values>`: the value is none of them; `is absent or not
//!     <values>`: the same, but an absent attribute makes the clause true;
//!   - `is present and has [the] Value <values>`, `is present and has a Value of <values>`, `is
//!     present with [a] Value [of] <values>`, `is present and equals <values>`: as `is`, but an
//!     absent attribute makes the clause false;
//!   - `is absent, or is present and has [the] Value <values>`, `is absent or has [the] Value
//!     <values>`: as `is`, but an absent attribute makes the clause true;
//!   - `includes [the] Value <values>`, `contains the Value <values>`, `has Values of <values>`;
//!     for an attribute of VR AT, `points to <tags>`, `contains the Tag for <tags>`, `includes
//!     the Tag for <tags>`: any of the values is one of `<values>`;
//!   - `contains an Item of Coded Entry Value <codes>`, `contains an Item with the Coded Entry
//!     Value <codes>`, `contains an Item with the value [of] <codes>` (PS3.3 Table C.8.28.2-1),
//!     `contains Coded Entry Value <codes>`, `contains a value of <codes>`, `contains <codes>`,
//!     and the tests of one of `<values>` above with `<codes>`, as `is <codes>`: an item of the
//!     code sequence has the Code Value (0008,0100) and Coding Scheme Designator (0008,0102) of
//!     one of `<codes>`;
//!   - `is non-zero`, `is not zero`, `has a non-zero value`, `is zero`, `is greater than <n>`,
//!     `is less than <n>`, `has a Value greater than <n>`, `has a Value of more than <n>`, and
//!     `is present and has a non-zero value`, `is present and has a Value greater than <n>`,
//!     false when the attribute is absent: the number compared with `<n>`, digits, "zero" or
//!     "one";
//!   - `has a Value`, `is present and has a Value`, `is present with a Value`, `is non-zero
//!     length`, `is not zero length`, `is non-null`: the attribute is present with a value,
//!     false when it is absent; `is empty`, `is zero length`, `is zero-length`: present without a
//!     value, unknown when it is absent;
//!   - of a sequence, its items counted ([Items and frames](#items-and-frames)): `has more than
//!     one Item`, `has multiple Items`, `contains multiple Items`, `is present and contains more
//!     than one Item`, which are false when the sequence is absent, and `is not present or has
//!     zero Items`; and, as a clause of their own, `there is more than one Item in <Name>
//!     (gggg,eeee)` and `the number of Items in <Name> (gggg,eeee) is greater than <n>`;
//!   - after `is [not] present` and its kin, `in this Sequence Item`, `in this Item` or `in this
//!     Item of the <Name> (gggg,eeee)`: the attribute of the item the condition is in;
//! - `<values>` is a list, `A`, `A or B`, `A, B or C`, `A, B, or C`, optionally after "either",
//!   of values, each a code of capital letters, digits, `_` and single spaces, optionally in
//!   quotes (`"01"`) and followed by its meaning in parentheses (`DF (Digitized Film)`), or a UID
//!   in quotes, optionally followed by its name in parentheses (`"1.2.840.10008.5.1.4.1.1.4.4"
//!   (Legacy Converted MR Image Storage)`), or, for VR AT, an attribute `<Name> (gggg,eeee)`;
//! - `<codes>` is a list of coded entries in the same way, each `PS3.16 DCM_<code>`, a code of
//!   the DICOM Controlled Terminology (Coding Scheme Designator `DCM`, PS3.16 Annex D), as the
//!   tables render a link to it, or `(<code>, <scheme>, "<meaning>")`.
//!
//! The clauses may be followed by a sentence that leaves them what they are: "May be present
//! otherwise.", "May also be present otherwise.", "Shall not be present otherwise." or "It shall
//! not be present otherwise.", or by ", may be present otherwise" or "; may be present
//! otherwise"; and by sentences that refer elsewhere, each starting "See " ("See Section
//! C.8.8.25.8."), which are informative. In the place of the first of these may be a sentence that
//! says where what the condition is about may be present besides, `May be present if <clauses>.`
//! or `Otherwise may be present if <clauses>.` ([A second condition](#a-second-condition)). The
//! final period may be missing, as in the module conditions of the IOD tables. Anything else, such
//! as another sentence, a name that is not the tag's, or a value that is no code, makes the text
//! unknown, or, in a clause the text may be read without, that clause ([Clauses not
//! read](#clauses-not-read)).
//!
//! # A second condition
//! "Required if X. May be present if Y.", Y being clauses as X is, has two conditions: X is the
//! condition, evaluated as if its sentence stood alone, and Y says where the attribute may be
//! present although X does not hold, which so forbids it only where Y does not hold either
//! ([Presence where a condition does not hold](#presence-where-a-condition-does-not-hold)): Plan
//! Overview Sequence (300C,0116), `Required if Dose Summation Type (3004,000A) is PLAN_OVERVIEW.
//! May be present if Dose Summation Type (3004,000A) is PLAN, MULTI_PLAN or RECORD.` (PS3.3 Table
//! C.8-39). Also read are "May be present, if" (3D Line Coordinates (0068,65D0), Table
//! C.29.1.5-3), "May also be present if" (Window Center (0028,1050), Table C.8-70), and a first
//! sentence without its period (Diffusion Gradient Direction Sequence (0018,9076), Table C.8-96).
//!
//! Where Y is no clauses read, it is unknown, and X is evaluated all the same: whether the
//! attribute may be present is then not known, so that it is never forbidden. Where X is not
//! read, the whole is not. Nor is it where Y is more than one sentence, or has a word that states
//! a requirement ("shall", "must", "required"), which X alone would be read without.
//!
//! A sentence that says "otherwise" and a condition at once means the same, and is read the same:
//! "Otherwise may be present if" (Coverage of k-Space (0018,9094), PS3.3 §C.8.14.2), "May be
//! present otherwise if" (Table Speed (0018,9309), Table C.8-120), "May be present otherwise, if"
//! (Detector Geometry (0018,9725), §C.8.22.2) and "May be present otherwise only if" (Pixel Padding
//! Value (0028,0120), §C.7.5.1). "May be present otherwise unless …" (Filter Low Frequency
//! Characteristics Sequence (003A,0318), §C.10.9) says where the attribute may not be present, not
//! where it may: it is not read, nor is the text that has it.
//!
//! # Clauses
//! A joint between clauses is where one of the words that join them is followed by a subject,
//! so that "is MANUAL or PDR" stays one list of values. Clauses whose subjects share one test are
//! distributed: "X and Y are not present" is "X is not present and Y is not present", "X or Y is
//! present" is "X is present or Y is present"; the joints between the subjects of such a list
//! must all be "and" or all be "or". A negated test (`is not present` and its kin, `is not
//! <values>` and its kin) that subjects joined by "or" share negates their disjunction, whether
//! its verb is singular or plural: "X or Y is not present" is "neither X nor Y is present", "X
//! is not present and Y is not present". PS3.3 writes so the alternatives none of which is
//! there: "Required if … Image Laterality (0020,0062) or Frame Laterality (0020,9072) or
//! Measurement Laterality (0024,0113) are not present" (Laterality (0020,0060), Table C.7-5a,
//! whose note has the three as the more comprehensive mechanisms), and "Required if STOW-RS
//! Storage Sequence (0040,4072) or XDS Storage Sequence (0040,4074) is not present" (DICOM
//! Storage Sequence (0040,4071), Table 10-3c, beside "Required if DICOM Storage Sequence
//! (0040,4071) and XDS Storage Sequence (0040,4074) are not present" of the others). "either"
//! before the list distributes the test each way instead: "Required if either Exposure Time
//! (0018,1150) or X-Ray Tube Current (0018,1151) are not present" (Exposure (0018,1152), Table
//! C.8-27) is "X is not present or Y is not present", the one missing being derived from the
//! others. A test of a number compared as not equal (`is non-zero`, `is not zero`, `has a
//! non-zero value`, `is present and has a non-zero value`), of a value in negated words (`is not
//! zero length`) or of a sequence absent or without items (`is not present or has zero Items`)
//! that subjects joined by "or" share is not read, but after "either" (any of them): the test
//! read does not keep its words, and "X or Y is non-zero" is any of them while "X or Y is not
//! zero" may be none, as "X or Y is not present" is; `is non-zero length`, `has a Value`,
//! `is zero length` and `is empty`, whose words are not negated, are read as any of them. PS3.3 has
//! no such text (in 2026e, each condition that uses these tests has one subject), so leaving
//! them unread costs nothing, and a text that has one changes the counts of the texts read.
//!
//! A list of values of VR AT ends where its tags do: "Frame Increment Pointer (0028,0009) is
//! Frame Time (0018,1063) or Frame Time Vector (0018,1065)".
//!
//! The clauses are joined all by "and" or all by "or"; or, where both join them, those with a
//! comma all one way and those without all the other way, the comma joining loosest: "A is
//! present, or if B is present and C is not present" is "A, or (B and C)". Other mixes are
//! unknown. The truth of the whole is Kleene's three-valued one: "and" is false when a clause is
//! false, whatever the others; "or" is true when a clause is true.
//!
//! # Clauses not read
//! A clause of no form above is unknown, and may leave the whole known: "Required if the Patient
//! is a non-human organism and if Patient Species Code Sequence (0010,2202) is not present"
//! (PS3.3 Table C.7-1) is false when the sequence is present. As a joint is found only where a
//! subject follows the word, a clause not read, which may be any prose, is one of its own only
//! first or where it starts with a subject; elsewhere it is part of the one before. It is read as
//! one only where nothing in it may be a joint that was not found or reach past it, so that the
//! joints found are the text's and join as above:
//! - it is a clause of its own: a word of a verb ("is", "are", "was", "were", "has", "have",
//!   "does", "do", "equals", "contains", "exists", "includes") follows its last tag, or its first
//!   word where it has none, so that it is no subject sharing the test of a later clause ("X and
//!   Y are not present"), nor a subject of a test within it ("derived from an Instance where X
//!   (gggg,eeee) or Y (gggg,eeee) is present");
//! - it has no comma (but that of a tag), semicolon or colon, nor a word that may reach past it,
//!   its words apart at spaces, slashes, parentheses and hyphens: "if", "unless", "except",
//!   "otherwise", "only", "both", "either" (but as its first word), "neither", "nor",
//!   "respectively", "but", "whether", "when", "where", "while", "whereas", "then", "that",
//!   "which", "whose", "whom", "whereby", "wherein", "whereupon", "whereof", "whence", "case",
//!   "so", "provided", "because", "since", "until", "although", "though", "given", "once",
//!   "long", "after", "before", "whenever", "wherever", "whilst", "till", "lest", "than", "as"
//!   (but in "as a result of"), "how", "what", "who", "whoever", "whomever", "whatever",
//!   "whichever", "why", "providing", "assuming", "supposing", "considering" ("an Instance in
//!   which X is present and Y is present", "it is not the case that …", "as long as …",
//!   "derived after ECG or X is not present", "created as the Patient moves and X is not
//!   present"). Each may open a clause, as a conjunction or a word that starts a noun or relative
//!   clause, whose end may be a subject sharing a later test. A preposition opens none: it takes
//!   a noun phrase, which holds no verb, and a clause within that phrase starts with a word above
//!   ("that", "which", "where", "whose"). So "for", "from", "of", "in", "like" and their kin do
//!   not reach past it ("defined for the Treatment Delivery Device", "used for treatment"), nor
//!   "as" where it starts the preposition "as a result of" ("created as a result of a procedure
//!   step request", PS3.3 Tables C.36.3-1 and C.36.4-1);
//! - an "and" or "or" in it, which may be a joint that no subject follows or a word of a list of
//!   values, is only where every joint of the text is of that word, so that "and" or "or" joins
//!   all alike however the clauses are grouped; "and/or" is both, so never;
//! - it does not end a list of subjects that share its test ("X and Y are not present"), nor
//!   follow a clause whose values are tags, which it may continue (see above); and a subject
//!   that shares a later test follows it only when it names no tag, which may be a value of it;
//! - where it holds an "and" or "or", its last words may be subjects that share the test after
//!   it, with the subjects, if any, between: in "Required if the image is derived or ECG or
//!   Graphic Filled (0070,0024) are not present", "ECG or Graphic Filled (0070,0024) are not
//!   present" may be "neither is present" ([Clauses](#clauses)), so that Graphic Filled absent
//!   does not make the whole true. That test is then not read where it is negated and the word
//!   is "or", whatever its verb ("X or Y is not present" is singular in PS3.3 Table 10-3c), nor
//!   where it is one whose sharing after "or" is not read (`is not zero` and its kin, `is not
//!   zero length`, `is not present or has zero Items`, see [Clauses](#clauses)).
//!   Other tests the hidden subjects share as the clauses are joined: "… or ECG or X is Y" is
//!   "… or ECG is Y or X is Y", and "… and ECG and X are not present" is "… and ECG is not
//!   present and X is not present", which the clause read decides alike. A plural test ("are")
//!   is not read there either, as a precaution only: its verb says that a list of subjects
//!   shares it, and that list may start in the clause not read; no PS3.3 text uses it. A clause
//!   not read without "and" or "or" ends in no such subject: a subject that starts a clause of
//!   its own needs a word before it that joins or opens one, which it may not hold (above);
//! - it is not last where it names a tag: words at the end of the text may be about every
//!   clause ("… and Y (gggg,eeee) is Z in the Referenced Image");
//! - the text has a clause read.
//!
//! These guards list what is known to reach past a clause; a text they miss is read wrongly, so
//! the texts read with a clause not read are counted, to be looked at when the counts change.
//!
//! Such a clause is unknown, and the whole is read with it: `A and <prose>` is false where A is,
//! and unknown otherwise; `A or <prose>` is true where A is, and unknown otherwise.
//!
//! # Truth of a clause
//! What the value tests give, on the attribute where the clause is ([Levels](#levels)):
//! - absent: unknown, but for the tests above that say otherwise. An attribute required under
//!   the condition of one that is absent may be required regardless, the absent one being
//!   wrongly so, and its own type is checked apart;
//! - present without a value (zero length, padding alone): no value, so none of the values, and
//!   no number: `is not <values>` holds, and a comparison does not. So `is not 0`, a test of
//!   values, is true of it, and `is not zero`, `is non-zero` and `is zero`, which compare a
//!   number, are false;
//! - with `Value <n>`, a value `n` the attribute does not have: as no value; without, more than
//!   one value: unknown;
//! - a value of a character string VR: a code (padding and, as it is a code, leading spaces
//!   aside, PS3.5 §6.2) compared with the codes; any other value (NUL padding, small letters, an
//!   escape) is unknown;
//! - a value of UI, its padding aside: compared with the UIDs;
//! - a number, of IS and DS (as PS3.5 Table 6.2-1 writes them) or of US, SS, UL, SL, UV, SV, FL
//!   and FD (as `dcmkit::object` reads them, in the byte order of the data set): compared as a
//!   number with the numbers of the clause and with the values that are digits; one that does
//!   not read as its VR's is unknown;
//! - a value of AT: compared with the tags;
//! - otherwise unknown: a sequence, another VR, a value left unread, a value compared with a
//!   value of another kind (a code with a UID, a number with a code that is no number).
//!
//! The code test is unknown when the sequence is absent, is no sequence, or has an item without
//! a single Code Value (0008,0100) and Coding Scheme Designator (0008,0102) and no item of the
//! codes.
//!
//! # Levels
//! A clause about an attribute is evaluated on (see [`Context`]):
//! - the data set or item the condition is in, when the attribute is one of that level's;
//! - otherwise the top level of the data set, when the attribute is at the top level of a module
//!   of the IOD: a condition in a sequence item about SOP Class UID (0008,0016), say;
//! - otherwise nothing: unknown. An attribute of another level is not in the data set or item,
//!   and its absence there says nothing.
//!
//! Of a data set read in part, what was not read is not known either ([`Truth::CutShort`]):
//! - an attribute absent from a level, at or after the tag from which on the level may be unread:
//!   the mark of the data set or item ([`Dataset::unread_from`]), or, at the top level, the tag
//!   the caller says the reading stopped before ([`Context::stopped_before`]);
//! - the items a sequence read in part does not hold, which its data set's mark says it may lack:
//!   whether an item is the last of it, whether an attribute changes over its items, how many it
//!   has, and whether any of them is of a code or holds a value. Known is only what the items read
//!   settle whatever the rest is: that two of their values differ, that there are at least as many
//!   items, that one is of the code;
//! - the functional groups of a frame, where an item of theirs is read in part.
//!
//! An attribute named without its tag is the one attribute of the level of the condition whose
//! data dictionary name is the name written, as written ([`Context::named`]): the rows of the
//! item's level, or the attributes at the top level of the IOD's modules at the top level. Where
//! the level has none of that name, or more than one, or is not known, it is unknown: the name
//! alone says nothing of an attribute of another level.
//!
//! `within the <Name> (gggg,eeee)` names a sequence, found as above, whose items the clause is
//! evaluated on: true if it holds on an item; false if it holds on none and is known on each;
//! unknown when it holds on none but is unknown on some, or when the sequence is not known. Only
//! a test that holds when it holds on one item is read there: presence, a value, `is <values>`
//! and its kin, codes, a comparison; `is not present`, `is empty`, `is zero length`, `is not
//! <values>` and `is absent or …`, which may mean every item, make the text unknown. `in the <Name> Module` or `in the Section <section>` names a module of
//! the IOD: the clause is evaluated on the top level when the module lists the attribute there.
//! "at the image level" and "of the SOP Instance including this Module" name the top level.
//!
//! A clause about a module or section is about the IOD's module of that name or section, by what
//! [`Modules`] knows of it: [`presence`](crate::validate::presence) has a Mandatory module present,
//! and a Conditional or User Option one present or absent by whether it counts as present.
//!
//! # Items and frames
//! A condition in the items of a sequence knows where its item is ([`Context::item`]): the
//! sequence it is of, its index, and the sequence's items; and one in the functional groups
//! of a multi-frame image knows the groups of its frame ([`Context::frame`]).
//! - A count is of the sequence at the level of the condition ([Levels](#levels)); it is unknown
//!   where the attribute is no sequence, or its level is not known. A sequence that is not there
//!   has no items. A count of another Instance's sequence ("the referenced plan has more than
//!   one Fraction Group Sequence (300A,0070) Item") is not read, nor is a count with other
//!   clauses in prose after it ("… Item in X (gggg,eeee), and image is a Multi-frame Image"),
//!   which the clause read could not be told from.
//! - `<Name> (gggg,eeee) is [not] present in this Sequence Item` is evaluated on the item the
//!   condition is in, where the attribute is one of the item's rows; with `of the <Name>
//!   (gggg,eeee)`, only where the item is one of that sequence. At the top level, which is no
//!   item, or in the item of another sequence, it is unknown.
//! - `Required for first Item of <Name> [(gggg,eeee)], or if <words> changes during Beam` (also
//!   `first Item in`, `change during Beam`, and `Required for Control Point 0 of <Name>
//!   (gggg,eeee)[,] or if <words> changes during beam administration`, PS3.3 Tables C.8-57 and
//!   C.8.8.26-1) is read in the items of the sequence it names: by its tag; by its name, where one
//!   attribute of the data dictionary has it; and "Control Point Sequence" without a tag, which
//!   only the Ion tables (C.8.8.25-1, C.8.8.26-1) write so, as the item's own sequence of the Ion
//!   control points, Ion Control Point Sequence (300A,03A8) or Ion Control Point Delivery
//!   Sequence (3008,0041), whose items those tables' rows are in. In an item of another sequence,
//!   or outside an item, it is unknown. "first Item of" is true at the first item. "Control
//!   Point 0 of", in the delivered control points of a session record, names the item whose
//!   Referenced Control Point Index (300C,00F0) is 0: that attribute "Uniquely identifies Control
//!   Point specified by Control Point Index (300A,0112) within Beam referenced by Referenced Beam
//!   Number (300C,0006)" (Table C.8-57), the Control Point Index being the "Index of current
//!   Control Point, starting at 0 for first Control Point" (Table C.8-50), and "All treatment
//!   machine delivery parameters (including table angles and positions) in the RT Treatment
//!   Session Record Module shall be specified as absolute, not relative, values at the Control
//!   Point" (§C.8.8.21.1). A delivery resumed from a later control point has none: there the
//!   first delivered item is not Control Point 0. An item with another index is not; one without
//!   an index that reads as one integer, unknown. Besides, at any item the text holds where the
//!   attribute the words name, by its data dictionary name, changes during the beam: where the
//!   values that the sequence's items state of it differ, the first item's included
//!   ([`SequenceItems::changes`]). Two values that can be read and differ: it changes, and is
//!   required at every item; all the same, or stated in one item at most: it does not; none that
//!   differ beside a value that cannot be read or compared: unknown, never a guess. Numbers
//!   compare as numbers by their VR ("0" and "0.0" of a DS are one value), character strings
//!   without their padding, sequences item by item, but for Group Lengths and private elements,
//!   which decide nothing. The grounds: "All parameters that change at any control point of a
//!   given beam shall be specified explicitly at all control points (including those preceding
//!   the change)", and the static delivery of the same section, whose "Control Point 1:
//!   Cumulative Meterset Weight = 1, no other parameters defined" (PS3.3 §C.8.8.14.5): an
//!   attribute absent from a later control point has not changed there, and a change is one of
//!   the value. A value repeated unchanged at each control point, as some writers do, states no
//!   change: the condition is then false, and the absent attribute is not required (PS3.5
//!   §7.4.2, "Type 1C Data Elements have the same requirements as Type 1 Data Elements under
//!   these conditions"). Where the words name no one attribute ("Gantry Pitch Rotation Angle",
//!   for Gantry Pitch Angle (300A,014A)), or one of no level known, the change is unknown, and
//!   so is the text at a subsequent item. It is read only where the words are one attribute's
//!   name or a few words: not where more clauses follow the change, which a joint may bind to
//!   either side, or come between the sequence and the change. `Required for all but the last
//!   Item in this Sequence and for the last Item if <clauses>` is true for an item that is not the
//!   last, and where the item is the last, as the clauses.
//! - `<Name> (gggg,eeee) Value <n> of this Frame`, of Frame Type (0008,9007) or Image Type
//!   (0008,0008) only. The Frame Type is the one of the functional groups of the frame (PS3.3
//!   §C.7.6.16.1.1): of its item of the Per-Frame Functional Groups Sequence and of the one
//!   item of the Shared Functional Groups Sequence, in the one functional group sequence whose
//!   one item has it. A functional group is in one of the two sequences, not both; so where more
//!   than one group has it, or a group has more than one item with it, or none does, it is
//!   unknown which holds the frame's value, and so is the clause. Among the shared groups, which
//!   are every frame's, it is read only where the shared groups have a Frame Type; the
//!   per-frame ones may differ. The Image Type has one value for the instance, which every frame
//!   has, so "Image Type Value 1 of this Frame" is read where the condition is in a frame's
//!   groups, and is unknown elsewhere (in an attribute of the module at the top level, there is
//!   no frame).
//!
//! # Conditions of other words
//! A few conditions of Type 1C attributes are worded otherwise than with a lead above. Each is
//! one sentence, read strictly:
//! - `Either one or both of <Name> (gggg,eeee) or <Name> (gggg,eeee) are required.` (PS3.3
//!   Table C.10-5, Text Object Sequence (0070,0008) and Graphic Object Sequence (0070,0009)), the
//!   attributes joined by "or" or ", ", each named with its tag: on the row of one of them, the
//!   attribute is required when every other one is absent. It holds when they are all absent,
//!   does not when one is present, and is unknown where an attribute's level is not known
//!   ([Levels](#levels)). On a row that is none of them, or where the row is not known
//!   ([`Context::row`]), it is unknown;
//! - `Mutually exclusive with <Name> (gggg,eeee).` (Table C.10-11, Unformatted Text Value
//!   (0070,0006) and Concept Name Code Sequence (0040,A043)): the attribute is not required when
//!   the other is present. Otherwise it is unknown: the text states no requirement;
//! - `May be present if <words>.` alone, without a sentence that requires the attribute nor
//!   "shall", "must" or "required" in its words (Table C.29.3-1): it states no requirement, so
//!   the attribute is never required, and the condition never holds.
//!
//! Those of Table Top Pitch and Roll in Tables C.8-50 and C.8-57, "If required by treatment
//! delivery device, shall be present for first Item of …", and that of Referenced File ID
//! (0004,1500) in Table F.3-3 are read by their text, below.
//!
//! # The conditions read by their text
//! - The by-value condition of the Document Relationship Macro (PS3.3 Table C.17-6), "if the
//!   Target Content Item is included by-value in the Source Content Item. The Macro shall not
//!   be present if the relationship is by-reference.": a content item is by-value when it has no
//!   Referenced Content Item Identifier (0040,DB73), which the same table's row requires "if the
//!   Target Content Item is denoted by-reference".
//! - The condition of the Image Pixel Description Macro in the Image Pixel Module (PS3.3 Table
//!   C.7-11a), "Required if the IOD is not being transferred in a STOW-RS Request and is not
//!   encoded as metadata and compressed bulk pixel data. May be present otherwise.", holds by
//!   **policy of this validator**: a data set validated here is a whole one, never the metadata
//!   of a STOW-RS Request whose compressed bulk pixel data is apart (PS3.18 §10.5).
//! - The conditions of the Directory Information Module on whether "the Directory Record
//!   references a SOP Instance" (PS3.3 Table F.3-3, items of the Directory Record Sequence
//!   (0004,1220)). A record references one when any of the attributes that say which it is,
//!   Referenced File ID (0004,1500), Referenced SOP Class UID in File (0004,1510), Referenced SOP
//!   Instance UID in File (0004,1511) and Referenced Transfer Syntax UID in File (0004,1512), is
//!   present in its item, other than the attribute whose condition is evaluated
//!   ([`Context::row`]):
//!   - "Required if the Directory Record references a SOP Instance." (1510, 1511, 1512) and
//!     "When the Directory Record does not reference any SOP Instance this Attribute shall not
//!     be present." (1500), which as a Type 1C condition reads the same: on the row of one of the
//!     four, the attribute is required when any of the three others is present, and not when
//!     they are all absent;
//!   - "Required if the Directory Record references a SOP Instance that encodes the Related
//!     General SOP Class UID (0008,001A)." (Referenced Related General SOP Class UID in File
//!     (0004,151A)): not required when the four are all absent; otherwise unknown, as what the
//!     referenced instance encodes is in its file, not in the record.
//!
//!   As for "Either one or both of …" ([Conditions of other words](#conditions-of-other-words)),
//!   an attribute of no level known makes it unknown ([Levels](#levels)), and so does a row not
//!   known, or another row than the four for the first two texts and than (0004,151A) for the
//!   last.
//! - The conditions of Table Top Pitch Angle (300A,0140), Table Top Pitch Rotation Direction
//!   (300A,0142), Table Top Roll Angle (300A,0144) and Table Top Roll Rotation Direction
//!   (300A,0146) on the treatment delivery device (PS3.3 Table C.8-50, RT Beams Module, and Table
//!   C.8-57, RT Beams Session Record Module), each word for word as the tables have it: "If
//!   required by treatment delivery device, shall be present for first Item of Control Point
//!   Sequence (300A,0111). If required by treatment delivery device and if `<Name>` changes
//!   during Beam, shall be present in all subsequent Items of Control Point Sequence (300A,0111).
//!   See …", `<Name>` being the name of the row's attribute (Table C.8-57 names the sequence without
//!   its tag). The device is not in the data set, but the beam's control points say what the
//!   file states of it. A Type 1C element whose condition does not hold "shall not be included"
//!   unless the text says that it may be present otherwise (PS3.5 §7.4.2), which these do not:
//!   the attribute present in an item of the beam's control points is the file's statement that
//!   the device requires it. Whether it "changes during Beam" is read as in the other texts of
//!   the control points ([Items and frames](#items-and-frames)), from the values the items state
//!   of it (PS3.3 §C.8.8.14.5).
//!
//!   Each text is read in the items of the sequence its table puts its row in, and in no other:
//!   - Table C.8-50's, which name Control Point Sequence (300A,0111) by its tag, in the items of
//!     that sequence;
//!   - Table C.8-57's, which name "Control Point Sequence" without a tag, in the items of Control
//!     Point Delivery Sequence (3008,0040), the delivered control points of a beam of the session
//!     record, as the item's own sequence. There the untagged name is not the data dictionary's
//!     (300A,0111), nor one of the Ion control points' ([Items and frames](#items-and-frames)):
//!     the RT Beams Session Record Module has no row of Control Point Sequence (300A,0111), its
//!     rows of the four attributes are in the items of (3008,0040), and every sibling row whose
//!     condition names its sequence by a tag names that one ("Required for Control Point 0 of
//!     Control Point Delivery Sequence (3008,0040) or if Gantry Angle changes during beam
//!     administration.", Gantry Angle (300A,011E)). And "All treatment machine delivery parameters (including table angles
//!     and positions) in the RT Treatment Session Record Module shall be specified as absolute,
//!     not relative, values at the Control Point" (§C.8.8.21.1): the angle of a delivered control
//!     point is stated at that control point, so that, with PS3.5 §7.4.2, the attribute present
//!     in an item of the delivered control points is the file's statement that the device
//!     requires it, and the values stated say whether it changes, as in a beam's. §C.8.8.14.5 is
//!     of the RT Beams Module, not this one's ground.
//!
//!   On the row of the attribute the text names ([`Context::row`]), absent from an item of the
//!   text's sequence:
//!   - the first item: required when the attribute is present in another item of the sequence,
//!     the device requiring it; otherwise unknown, the device not being in the data set;
//!   - a subsequent item: required when the values the items of the sequence state of the
//!     attribute differ, the beam changing it; not required when they are the same, or one item
//!     at most states it, no change being stated; unknown when one cannot be compared
//!     ([`SequenceItems::changes`]).
//!
//!   In an item of another sequence (Table C.8-50's text in an item of (3008,0040), Table
//!   C.8-57's in one of (300A,0111), either in one of the Ion Control Point Sequence
//!   (300A,03A8)), outside an item, on another row or where the row is not known, it is unknown.
//!   The Ion tables' rows of the four attributes (Tables C.8.8.25-1 and C.8.8.26-1) are of the
//!   form of the other control point rows ([Items and frames](#items-and-frames)).
//!
//! # Presence where a condition does not hold
//! A Type 1C or 2C attribute whose condition is not met "shall not be included in the Data Set
//! unless it is specified that they may be present otherwise" (PS3.5 §7.4.2, §7.4.4). For an
//! attribute that is present, [`Condition::forbids_presence`] says whether its condition so
//! forbids it, on the data set or item it is in, its row known ([`Context::row`]):
//! - a text not read gives unknown, never a ban: "Maybe be present otherwise" (a typo of the
//!   tables) or "May be present otherwise unless …" is no form above, and so no text that says
//!   the attribute shall not be there;
//! - a text that says it "May be present otherwise" ([The forms read](#the-forms-read)) never
//!   forbids it, whatever the clauses give;
//! - a text with a [second condition](#a-second-condition), "Required if X. May be present if Y."
//!   or "Required if X. Otherwise may be present if Y.", forbids it where X and Y are both false,
//!   and not where either is true; otherwise it is unknown. A Plan Overview Sequence is so
//!   forbidden with a Dose Summation Type of BEAM; Block Transmission (300A,0102), "Required if
//!   Material ID (300A,00E1) is zero length. May be present if Material ID (300A,00E1) is non-zero
//!   length." (Table C.8-50), never is;
//! - of the [conditions of other words](#conditions-of-other-words), "Either one or both of …
//!   are required" allows both, so forbids none; "May be present if …" states no requirement,
//!   so no ban; "Mutually exclusive with `<Name> (gggg,eeee)`" forbids it where the other is
//!   present, the two then being there together;
//! - of the [conditions read by their text](#the-conditions-read-by-their-text), the four
//!   attributes that say which instance a Directory Record references are each one that it
//!   references by itself: present, none is forbidden; Referenced Related General SOP Class UID
//!   in File (0004,151A) is, where the record references no instance. The device conditions of
//!   Table Top Pitch and Roll, and the texts of the first item or a change during the beam
//!   ([Items and frames](#items-and-frames)), forbid the attribute in a subsequent control
//!   point where the values the items state of it do not change: a value repeated unchanged
//!   there is one the standard does not require, so one it does not allow. The values compared
//!   include the item's own, which so cannot make the condition false by being there: a change
//!   needs two values that differ. Where the first item does not state the attribute, what the
//!   beam starts with is not known, nor so whether it changes: unknown, whatever the subsequent
//!   items state (the first item's absence is reported apart). The first item is the one the
//!   condition names: the first of the sequence, or Control Point 0, the item whose Referenced
//!   Control Point Index (300C,00F0) is 0; where no item is known to be Control Point 0, unknown;
//! - any other text read forbids the attribute where its condition is false: the condition of
//!   Inversion Time (0018,0082), "Required if Scanning Sequence (0018,0020) has Values of IR.",
//!   with a Scanning Sequence of SE alone, PS3.5 §7.4.4's own example.
//!
//! The condition, the second as the first, is evaluated as for a requirement, but for one thing
//! ([`Context::forbidding`]):
//! a test of the values of an attribute present without a value (zero length; a sequence of no
//! items) gives unknown, not false. A Type 2 attribute of zero length has a value that "is
//! unknown" (PS3.5 §7.4.3), and a Type 1 one left empty a value that is missing: either may be
//! the value the condition needs. Required of an attribute, such a test is false, as an empty
//! Scanning Sequence has no Value IR to require Inversion Time by; forbidding it, it says
//! nothing, so an empty Scanning Sequence (reported as itself) forbids no Inversion Time, nor an
//! empty Table Motion (0018,1134) a Table Vertical Increment (0018,1135). The tests of whether
//! the attribute has a value at all, and of its presence, read the same either way.
//!
//! [`iod::Attribute::condition`]: crate::iod::Attribute::condition
//! [`iod::Inclusion::condition`]: crate::iod::Inclusion::condition
//! [`iod::Usage::Conditional`]: crate::iod::Usage::Conditional

use std::cell::RefCell;
use std::collections::HashMap;
use std::convert::identity;

use crate::core::{CharacterRepertoire, Tag, Vr};
use crate::dictionary::tags;
use crate::object::{
    DataElement, Dataset, parse_decimal_string, parse_integer_string, split_values,
};
use crate::validate::unread;

/// The by-value condition of PS3.3 Table C.17-6, as the tables have it.
const BY_VALUE: &str = "if the Target Content Item is included by-value in the Source Content \
                        Item. The Macro shall not be present if the relationship is by-reference.";

/// The condition of the Image Pixel Description Macro in PS3.3 Table C.7-11a, as the tables have
/// it.
const NOT_STOW_RS_METADATA: &str = "Required if the IOD is not being transferred in a STOW-RS \
                                    Request and is not encoded as metadata and compressed bulk \
                                    pixel data. May be present otherwise.";

/// The conditions of Referenced SOP Class UID in File (0004,1510), Referenced SOP Instance UID in
/// File (0004,1511) and Referenced Transfer Syntax UID in File (0004,1512) in PS3.3 Table F.3-3,
/// as the tables have it.
const REFERENCES_INSTANCE: &str = "Required if the Directory Record references a SOP Instance.";

/// The condition of Referenced File ID (0004,1500) in PS3.3 Table F.3-3, as the tables have it.
const REFERENCES_NO_INSTANCE: &str = "When the Directory Record does not reference any SOP \
                                      Instance this Attribute shall not be present.";

/// The condition of Referenced Related General SOP Class UID in File (0004,151A) in PS3.3 Table
/// F.3-3, as the tables have it.
const REFERENCES_RELATED_INSTANCE: &str = "Required if the Directory Record references a SOP \
                                           Instance that encodes the Related General SOP Class \
                                           UID (0008,001A).";

/// The attributes of a Directory Record that say which SOP Instance it references (PS3.3 Table
/// F.3-3): a record references one when any of them is present.
const REFERENCE: [Tag; 4] = [
    tags::REFERENCED_FILE_ID,
    tags::REFERENCED_SOP_CLASS_UID_IN_FILE,
    tags::REFERENCED_SOP_INSTANCE_UID_IN_FILE,
    tags::REFERENCED_TRANSFER_SYNTAX_UID_IN_FILE,
];

/// The conditions on the treatment delivery device of Table Top Pitch Angle (300A,0140), Table Top
/// Pitch Rotation Direction (300A,0142), Table Top Roll Angle (300A,0144) and Table Top Roll
/// Rotation Direction (300A,0146) in PS3.3 Tables C.8-50 and C.8-57, as the tables have them, each
/// with the attribute it names and the sequence whose items its table puts the row in: Control
/// Point Sequence (300A,0111) for Table C.8-50, Control Point Delivery Sequence (3008,0040) for
/// Table C.8-57 ([The conditions read by their text](self#the-conditions-read-by-their-text)).
const DEVICE_CONTROL_POINTS: [(Tag, Tag, &str); 8] = [
    // Table C.8-50, RT Beams Module.
    (
        tags::TABLE_TOP_PITCH_ANGLE,
        tags::CONTROL_POINT_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence (300A,0111). If required by treatment delivery device and if Table Top \
         Pitch Angle changes during Beam, shall be present in all subsequent Items of Control \
         Point Sequence (300A,0111). See Section C.8.8.14.12 and Section C.8.8.14.13.",
    ),
    (
        tags::TABLE_TOP_PITCH_ROTATION_DIRECTION,
        tags::CONTROL_POINT_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence (300A,0111). If required by treatment delivery device and if Table Top \
         Pitch Rotation Direction changes during Beam, shall be present in all subsequent Items \
         of Control Point Sequence (300A,0111). See Section C.8.8.14.8 and Section C.8.8.14.12.",
    ),
    (
        tags::TABLE_TOP_ROLL_ANGLE,
        tags::CONTROL_POINT_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence (300A,0111). If required by treatment delivery device and if Table Top \
         Roll Angle changes during Beam, shall be present in all subsequent Items of Control \
         Point Sequence (300A,0111). See Section C.8.8.14.12 and Section C.8.8.14.13.",
    ),
    (
        tags::TABLE_TOP_ROLL_ROTATION_DIRECTION,
        tags::CONTROL_POINT_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence (300A,0111). If required by treatment delivery device and if Table Top \
         Roll Rotation Direction changes during Beam, shall be present in all subsequent Items of \
         Control Point Sequence (300A,0111). See Section C.8.8.14.8 and Section C.8.8.14.12.",
    ),
    // Table C.8-57, RT Beams Session Record Module.
    (
        tags::TABLE_TOP_PITCH_ANGLE,
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence. If required by treatment delivery device and if Table Top Pitch Angle \
         changes during Beam, shall be present in all subsequent Items of Control Point \
         Sequence. See Section C.8.8.25.6.2.",
    ),
    (
        tags::TABLE_TOP_PITCH_ROTATION_DIRECTION,
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence. If required by treatment delivery device and if Table Top Pitch \
         Rotation Direction changes during Beam, shall be present in all subsequent Items of \
         Control Point Sequence. See Section C.8.8.14.8 and Section C.8.8.25.6.2.",
    ),
    (
        tags::TABLE_TOP_ROLL_ANGLE,
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence. If required by treatment delivery device and if Table Top Roll Angle \
         changes during Beam, shall be present in all subsequent Items of Control Point \
         Sequence. See Section C.8.8.25.6.2.",
    ),
    (
        tags::TABLE_TOP_ROLL_ROTATION_DIRECTION,
        tags::CONTROL_POINT_DELIVERY_SEQUENCE,
        "If required by treatment delivery device, shall be present for first Item of Control \
         Point Sequence. If required by treatment delivery device and if Table Top Roll Rotation \
         Direction changes during Beam, shall be present in all subsequent Items of Control \
         Point Sequence. See Section C.8.8.14.8 and Section C.8.8.25.6.2.",
    ),
];

/// How a condition of the first item of a sequence, or a change during the beam, starts, and
/// which item it names ([Items and frames](self#items-and-frames)).
const FIRST_ITEM: &[(&str, First)] = &[
    ("Required for first Item of ", First::Item),
    ("Required for first Item in ", First::Item),
    ("Required for Control Point 0 of ", First::ControlPointZero),
];

/// How the change of a condition of the first item, or a change during the beam, ends.
const CHANGES: &[&str] = &[
    " changes during Beam",
    " change during Beam",
    " changes during beam administration",
    " change during beam administration",
];

/// The sequences whose items are the control points of the Ion modules, Ion Control Point
/// Sequence (300A,03A8) of the Ion Beams Module (PS3.3 Table C.8.8.25-1) and Ion Control Point
/// Delivery Sequence (3008,0041) of the Ion Beams Session Record Module (Table C.8.8.26-1), whose
/// conditions name the item's own sequence "Control Point Sequence", without a tag.
const ION_CONTROL_POINTS: [Tag; 2] = [
    tags::ION_CONTROL_POINT_SEQUENCE,
    tags::ION_CONTROL_POINT_DELIVERY_SEQUENCE,
];

/// How a condition may start.
const LEADS: &[&str] = &[
    "if and only if ",
    "Required only if ",
    "Required if ",
    "Required when ",
    "Required, if ",
    "Shall be present if ",
    "Include if ",
    "if ",
];

/// The words after the clauses that leave them what they are, and whether they say that what the
/// condition is about may be present when it does not hold.
const OTHERWISE: &[(&str, bool)] = &[
    (" May be present otherwise.", true),
    (" May be present otherwise", true),
    (" May also be present otherwise.", true),
    (", may be present otherwise.", true),
    (", may be present otherwise", true),
    ("; may be present otherwise.", true),
    ("; may be present otherwise", true),
    (" Shall not be present otherwise.", false),
    (" It shall not be present otherwise.", false),
];

/// How the sentence starts, after the one of the condition, that says where what it is about may
/// be present although the condition does not hold ([A second
/// condition](self#a-second-condition)), in the spellings of the tables, with "otherwise" or
/// without. The words after it are clauses.
const MAY_BE_PRESENT_IF: &[&str] = &[
    " May be present if ",
    " May be present, if ",
    " May also be present if ",
    " Otherwise may be present if ",
    " May be present otherwise if ",
    " May be present otherwise, if ",
    " May be present otherwise only if ",
];

/// The words that join clauses, longest first where one starts another: the kind of joint, and
/// whether it has a comma.
const JOINTS: &[(&str, Kind, bool)] = &[
    (", and if ", Kind::And, true),
    (", or if ", Kind::Or, true),
    (", and ", Kind::And, true),
    (", or ", Kind::Or, true),
    (", ", Kind::List, true),
    (" and if ", Kind::And, false),
    (" or if ", Kind::Or, false),
    (" and ", Kind::And, false),
    (" or ", Kind::Or, false),
];

/// The tests that are the whole rest of a clause after its subject.
const WHOLE_TESTS: &[(&str, Test<'static>)] = &[
    (" is present", Test::Present),
    (" are present", Test::Present),
    (" exists", Test::Present),
    (" is included", Test::Present),
    (" is not present", Test::Absent),
    (" are not present", Test::Absent),
    (" is absent", Test::Absent),
    (" are absent", Test::Absent),
    (" has a Value", Test::HasValue { negated: false }),
    (
        " is present and has a Value",
        Test::HasValue { negated: false },
    ),
    (
        " is present with a Value",
        Test::HasValue { negated: false },
    ),
    (" is non-zero length", Test::HasValue { negated: false }),
    (" is not zero length", Test::HasValue { negated: true }),
    (" is non-null", Test::HasValue { negated: false }),
    (" is empty", Test::NoValue),
    (" is zero length", Test::NoValue),
    (" is zero-length", Test::NoValue),
    (
        " has more than one Item",
        Test::Items {
            op: Op::Gt,
            number: 1,
            absent: Truth::False,
        },
    ),
    (
        " has multiple Items",
        Test::Items {
            op: Op::Gt,
            number: 1,
            absent: Truth::False,
        },
    ),
    (
        " contains multiple Items",
        Test::Items {
            op: Op::Gt,
            number: 1,
            absent: Truth::False,
        },
    ),
    (
        " is present and contains more than one Item",
        Test::Items {
            op: Op::Gt,
            number: 1,
            absent: Truth::False,
        },
    ),
    (
        " is not present or has zero Items",
        Test::Items {
            op: Op::Eq,
            number: 0,
            absent: Truth::True,
        },
    ),
    (
        " is non-zero",
        Test::Compare {
            op: Op::Ne,
            number: 0,
            absent: Truth::Unknown,
        },
    ),
    (
        " is not zero",
        Test::Compare {
            op: Op::Ne,
            number: 0,
            absent: Truth::Unknown,
        },
    ),
    (
        " has a non-zero value",
        Test::Compare {
            op: Op::Ne,
            number: 0,
            absent: Truth::Unknown,
        },
    ),
    (
        " is present and has a non-zero value",
        Test::Compare {
            op: Op::Ne,
            number: 0,
            absent: Truth::False,
        },
    ),
    (
        " is zero",
        Test::Compare {
            op: Op::Eq,
            number: 0,
            absent: Truth::Unknown,
        },
    ),
];

/// The tests of a clause after its subject that end in a list or a number, longest first where
/// one starts another.
const TESTS: &[(&str, Form)] = &[
    (
        " is present and has a Value greater than ",
        Form::Compare(Op::Gt, Truth::False),
    ),
    (
        " has a Value greater than ",
        Form::Compare(Op::Gt, Truth::Unknown),
    ),
    (
        " has a Value of more than ",
        Form::Compare(Op::Gt, Truth::Unknown),
    ),
    (" is greater than ", Form::Compare(Op::Gt, Truth::Unknown)),
    (" is less than ", Form::Compare(Op::Lt, Truth::Unknown)),
    (
        " is absent, or is present and has the Value ",
        Form::Values(Truth::True),
    ),
    (
        " is absent, or is present and has Value ",
        Form::Values(Truth::True),
    ),
    (" is absent or has the Value ", Form::Values(Truth::True)),
    (" is absent or has Value ", Form::Values(Truth::True)),
    (" is present and has the Value ", Form::Values(Truth::False)),
    (" is present and has Value ", Form::Values(Truth::False)),
    (
        " is present and has a Value of ",
        Form::Values(Truth::False),
    ),
    (" is present with a Value of ", Form::Values(Truth::False)),
    (" is present with Value ", Form::Values(Truth::False)),
    (" is present and equals ", Form::Values(Truth::False)),
    (" is absent or not ", Form::NotValues(Truth::True)),
    (" Value is not ", Form::NotValues(Truth::Unknown)),
    (" does not equal ", Form::NotValues(Truth::Unknown)),
    (
        " does not have a Value of ",
        Form::NotValues(Truth::Unknown),
    ),
    (" is not equal to ", Form::NotValues(Truth::Unknown)),
    (" is not any of ", Form::NotValues(Truth::Unknown)),
    (" is not ", Form::NotValues(Truth::Unknown)),
    (" is other than ", Form::NotValues(Truth::Unknown)),
    (" equals other than ", Form::NotValues(Truth::Unknown)),
    (" has a Value of ", Form::Values(Truth::Unknown)),
    (" has the Value ", Form::Values(Truth::Unknown)),
    (" has Value ", Form::Values(Truth::Unknown)),
    (" Value is ", Form::Values(Truth::Unknown)),
    (" is equal to ", Form::Values(Truth::Unknown)),
    (" is set to ", Form::Values(Truth::Unknown)),
    (" equals ", Form::Values(Truth::Unknown)),
    (" = ", Form::Values(Truth::Unknown)),
    (" is ", Form::Values(Truth::Unknown)),
    (" includes the Value ", Form::AnyValue),
    (" includes Value ", Form::AnyValue),
    (" contains the Value ", Form::AnyValue),
    (" has Values of ", Form::AnyValue),
    (" points to ", Form::AnyValue),
    (" contains the Tag for ", Form::AnyValue),
    (" includes the Tag for ", Form::AnyValue),
    (" contains an Item of Coded Entry Value ", Form::Codes),
    (" contains an Item with the Coded Entry Value ", Form::Codes),
    (" contains an Item with the value of ", Form::Codes),
    (" contains an Item with the value ", Form::Codes),
    (" contains Coded Entry Value ", Form::Codes),
    (" contains a value of ", Form::Codes),
    (" contains ", Form::Codes),
];

/// What a test of [`TESTS`] compares.
#[derive(Debug, Clone, Copy)]
enum Form {
    /// The value is one of a list; the truth is the clause's when the attribute is absent.
    Values(Truth),
    /// The value is none of a list; the truth is the clause's when the attribute is absent.
    NotValues(Truth),
    /// Any of the values is one of a list.
    AnyValue,
    /// An item of the code sequence is one of a list of coded entries.
    Codes,
    /// The number compared with one by the operator; the truth is the clause's when the
    /// attribute is absent.
    Compare(Op, Truth),
}

/// What evaluating a condition gave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::validate) enum Truth {
    /// The condition holds.
    True,
    /// The condition does not hold.
    False,
    /// The condition is of no form the evaluator reads, or what it depends on is not known.
    Unknown,
    /// What it depends on may be unread, the reading of the data set having been cut short
    /// ([Levels](self#levels)): as unknown, but the whole data set may tell.
    CutShort,
}

impl From<bool> for Truth {
    fn from(holds: bool) -> Self {
        if holds { Self::True } else { Self::False }
    }
}

impl Truth {
    /// Kleene's conjunction: false if either is false, true if both are true.
    pub(in crate::validate) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, Self::True) => Self::True,
            (Self::CutShort, _) | (_, Self::CutShort) => Self::CutShort,
            _ => Self::Unknown,
        }
    }

    /// Kleene's disjunction: true if either is true, false if both are false.
    fn or(self, other: Self) -> Self {
        match (self, other) {
            (Self::True, _) | (_, Self::True) => Self::True,
            (Self::False, Self::False) => Self::False,
            (Self::CutShort, _) | (_, Self::CutShort) => Self::CutShort,
            _ => Self::Unknown,
        }
    }
}

impl std::ops::Not for Truth {
    type Output = Self;

    /// The negation, what is not known staying so.
    fn not(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
            Self::CutShort => Self::CutShort,
        }
    }
}

/// A module of the IOD as a condition names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::validate) enum ModuleRef<'c> {
    /// By its section of PS3.3, e.g. `"C.10.5"`.
    Section(&'c str),
    /// By its name, e.g. `"Graphic Annotation Module"`.
    Name(&'c str),
}

/// What the evaluator knows of the IOD's modules in the data set ([`Context`]).
pub(in crate::validate) trait Modules {
    /// Whether the IOD's module `module` is present: unknown for one the IOD does not have, or
    /// whose presence is not known.
    fn present(&self, module: ModuleRef<'_>) -> Truth;

    /// Whether the IOD's module `module` lists `tag` at its top level.
    fn lists(&self, module: ModuleRef<'_>, tag: Tag) -> bool;
}

/// Where a condition is evaluated: the data set or item it is in, the top level of the data set,
/// and the IOD's modules (see [Levels](self#levels)).
pub(in crate::validate) struct Context<'x, 'a> {
    /// The data set or item the condition is in.
    pub(in crate::validate) here: &'x Dataset<'a>,
    /// Whether an attribute is one of the level of `here`.
    pub(in crate::validate) is_of_level: &'x dyn Fn(Tag) -> bool,
    /// The top level of the data set.
    pub(in crate::validate) root: &'x Dataset<'a>,
    /// Whether an attribute is at the top level of a module of the IOD.
    pub(in crate::validate) is_top_level: &'x dyn Fn(Tag) -> bool,
    /// The IOD's modules.
    pub(in crate::validate) modules: &'x dyn Modules,
    /// The tag of the one attribute of the level of `here` that has the data dictionary name
    /// given: `None` for a name no attribute of the level has, or more than one does, or when
    /// the level is not known.
    pub(in crate::validate) named: &'x dyn Fn(&str) -> Option<Tag>,
    /// Where `here` is among the items of its sequence: `None` when it is not a sequence item
    /// (the top level), or the position is not known.
    pub(in crate::validate) item: Option<ItemPosition<'x, 'a>>,
    /// The functional groups of the frame `here` is in: `None` when it is not in the groups of a
    /// frame.
    pub(in crate::validate) frame: Option<FrameGroups<'x, 'a>>,
    /// The tag of the attribute whose condition is evaluated: `None` for the condition of an
    /// inclusion or a module, or where it is not known ([Conditions of other
    /// words](self#conditions-of-other-words)).
    pub(in crate::validate) row: Option<Tag>,
    /// Whether the condition is evaluated to tell whether it forbids an attribute present
    /// ([`Condition::forbids_presence`]): a test of the values of an attribute present without a
    /// value is then unknown, not false ([Presence where a condition does not
    /// hold](self#presence-where-a-condition-does-not-hold)).
    pub(in crate::validate) forbidding: bool,
    /// The tag the caller says the reading of the data set stopped before, if any
    /// ([`ValidateOptions::stopped_before`](crate::validate::ValidateOptions::stopped_before)): an
    /// attribute at or after it absent from the top level is not known ([Levels](self#levels)).
    /// The marks of the data set and its items ([`Dataset::unread_from`]) are read besides it.
    pub(in crate::validate) stopped_before: Option<Tag>,
}

/// Where a sequence item is: the sequence it is of, its place, and the items of the sequence (see
/// [Items and frames](self#items-and-frames)).
#[derive(Debug, Clone, Copy)]
pub(in crate::validate) struct ItemPosition<'x, 'a> {
    /// The tag of the sequence.
    pub(in crate::validate) sequence: Tag,
    /// The item's index, from 0.
    pub(in crate::validate) index: usize,
    /// The items of the sequence, the item among them at `index`.
    pub(in crate::validate) items: &'x SequenceItems<'x, 'a>,
}

impl ItemPosition<'_, '_> {
    /// Whether the item is not the first, `first` telling which that is, and the first does not
    /// state the attribute `tag`, or no item is known to be the first: as
    /// [`Condition::forbids_presence`] reads a control point condition.
    fn first_unstated(&self, tag: Tag, first: First) -> bool {
        let first = match first {
            First::Item => 0,
            First::ControlPointZero => match self.items.control_point_zero() {
                Some(zero) => zero,
                None => return true,
            },
        };
        first != self.index
            && self
                .items
                .items
                .get(first)
                .is_none_or(|first| first.get(tag).is_none())
    }

    /// The number of items of the sequence.
    fn count(&self) -> usize {
        self.items.items.len()
    }
}

/// The items of a sequence, which the conditions evaluated in each of them share, and what those
/// conditions have counted in them: counted once for the sequence, so that reading the other
/// items from each item takes no more than a pass over them all.
#[derive(Debug)]
pub(in crate::validate) struct SequenceItems<'x, 'a> {
    /// The items.
    items: &'x [Dataset<'a>],
    /// Whether the sequence may have more, unread ([`unread::is_partial`]).
    partial: bool,
    /// For each attribute counted, how many items after the first hold it.
    subsequent: RefCell<HashMap<Tag, usize>>,
    /// For each attribute compared, whether the values the items state of it differ
    /// ([`SequenceItems::changes`]).
    changed: RefCell<HashMap<Tag, Truth>>,
    /// The index of the first item that is Control Point 0 ([`is_control_point_zero`]), if any:
    /// found on the first call of [`SequenceItems::control_point_zero`] only.
    zero: std::cell::OnceCell<Option<usize>>,
    /// How many items the counts and comparisons have visited.
    #[cfg(test)]
    visited: std::cell::Cell<usize>,
}

impl<'x, 'a> SequenceItems<'x, 'a> {
    /// The items `items` of a sequence, nothing counted yet; `partial` if it may have more,
    /// unread.
    pub(in crate::validate) fn new(items: &'x [Dataset<'a>], partial: bool) -> Self {
        Self {
            items,
            partial,
            subsequent: RefCell::new(HashMap::new()),
            changed: RefCell::new(HashMap::new()),
            zero: std::cell::OnceCell::new(),
            #[cfg(test)]
            visited: std::cell::Cell::new(0),
        }
    }

    /// The index of the first item known to be Control Point 0 ([`is_control_point_zero`]), if
    /// any, found in a pass over the items on the first call only.
    fn control_point_zero(&self) -> Option<usize> {
        *self.zero.get_or_init(|| {
            #[cfg(test)]
            self.visited.set(self.visited.get() + self.items.len());
            self.items
                .iter()
                .position(|item| is_control_point_zero(item) == Truth::True)
        })
    }

    /// Whether the attribute `tag` changes over the items, the first included: whether the
    /// values that the items holding it state differ ([`same`]). True where two values that can
    /// be read ([`comparable`]) differ, which no further item can undo. Otherwise
    /// [`Truth::CutShort`] where an item, or the attribute or the rest of its value in one, may be
    /// unread; unknown where a value cannot be read or compared; and false only where every item
    /// was read, and the values are all the same or at most one item holds it. Compared on the
    /// first call for `tag` only, in a pass over the items: each value that can be read with the
    /// first such value, each other with the first other, and the two firsts with each other.
    fn changes(&self, tag: Tag) -> Truth {
        if let Some(&truth) = self.changed.borrow().get(&tag) {
            return truth;
        }
        #[cfg(test)]
        self.visited.set(self.visited.get() + self.items.len());
        let mut readable: Option<&DataElement<'_>> = None;
        let mut unreadable: Option<&DataElement<'_>> = None;
        let mut unknown = false;
        let mut cut_short = self.partial;
        let mut truth = Truth::False;
        for item in self.items {
            let Some(value) = item.get(tag) else {
                cut_short |= unread::may_hold(item, tag);
                continue;
            };
            if unread::is_partial(item, value) {
                cut_short = true;
                continue;
            }
            let can_read = comparable(value);
            let reference = if can_read {
                &mut readable
            } else {
                &mut unreadable
            };
            let Some(first) = *reference else {
                *reference = Some(value);
                continue;
            };
            match same(first, value) {
                Truth::True => {}
                // Two values that can be read, and differ: a change, whatever the others.
                Truth::False if can_read => {
                    truth = Truth::True;
                    break;
                }
                Truth::False | Truth::Unknown | Truth::CutShort => unknown = true,
            }
        }
        // Values that cannot be read, all the same, and the same bytes as those that can.
        if let (Some(readable), Some(unreadable)) = (readable, unreadable)
            && same(readable, unreadable) != Truth::True
        {
            unknown = true;
        }
        if truth != Truth::True && (unknown || cut_short) {
            // A value that cannot be read, or was not, may be any: the same as the others, or not.
            truth = if cut_short {
                Truth::CutShort
            } else {
                Truth::Unknown
            };
        }
        self.changed.borrow_mut().insert(tag, truth);
        truth
    }

    /// How many items after the first hold the attribute `tag`, counted on the first call for
    /// `tag` only.
    fn subsequent_holding(&self, tag: Tag) -> usize {
        if let Some(&count) = self.subsequent.borrow().get(&tag) {
            return count;
        }
        let rest = self.items.get(1..).unwrap_or_default();
        #[cfg(test)]
        self.visited.set(self.visited.get() + rest.len());
        let count = rest.iter().filter(|item| item.get(tag).is_some()).count();
        self.subsequent.borrow_mut().insert(tag, count);
        count
    }
}

/// The functional groups of one frame of a multi-frame image (PS3.3 §C.7.6.16.1.1): the item of
/// the Per-Frame Functional Groups Sequence (5200,9230) of the frame, if the evaluation is in it,
/// and the item of the Shared Functional Groups Sequence (5200,9229), if there is one.
#[derive(Debug, Clone, Copy)]
pub(in crate::validate) struct FrameGroups<'x, 'a> {
    /// The frame's own item of the Per-Frame Functional Groups Sequence; `None` where the
    /// evaluation is in the Shared Functional Groups Sequence, which is every frame's.
    pub(in crate::validate) per_frame: Option<&'x Dataset<'a>>,
    /// The item of the Shared Functional Groups Sequence, if the sequence has one item.
    pub(in crate::validate) shared: Option<&'x Dataset<'a>>,
}

impl<'x, 'a> FrameGroups<'x, 'a> {
    /// The item that holds the attribute `tag` for the frame: the item of the one functional
    /// group sequence of the frame whose item has it. A functional group is in the Shared or the
    /// Per-Frame Functional Groups Sequence, not both (PS3.3 §C.7.6.16.1.1), and has one item;
    /// `None` where no group has the attribute, or more than one, or a group has more than one
    /// item: it is then not known which holds the frame's value. Nor is it where the rest of an
    /// item of either sequence may be unread: [`Truth::CutShort`]'s case, told from the others by
    /// [`is_cut_short`](Self::is_cut_short).
    fn holder(&self, tag: Tag) -> Option<&'x Dataset<'a>> {
        if self.is_cut_short() {
            return None;
        }
        let mut found = None;
        for groups in [self.per_frame, self.shared].into_iter().flatten() {
            for element in groups {
                let Some(items) = element.items() else {
                    continue;
                };
                for item in items {
                    if item.get(tag).is_none() {
                        continue;
                    }
                    if found.is_some() || items.len() != 1 {
                        return None;
                    }
                    found = Some(item);
                }
            }
        }
        found
    }

    /// Whether groups of the frame may be unread.
    fn is_cut_short(&self) -> bool {
        [self.per_frame, self.shared]
            .into_iter()
            .flatten()
            .any(|groups| groups.unread_from().is_some())
    }
}

impl<'x, 'a> Context<'x, 'a> {
    /// The data set or item where the attribute `tag` is, by `at`, or what a test of it gives
    /// where that is not known: no level the context knows lists it; or it is absent from the
    /// level, where it may be unread by the level's mark, or at the top level by the tag the
    /// caller says the reading stopped before.
    fn level(&self, tag: Tag, at: At<'_>) -> Result<&'x Dataset<'a>, Truth> {
        let level = match at {
            At::Level if (self.is_of_level)(tag) => self.here,
            At::Level | At::Root if (self.is_top_level)(tag) => self.root,
            At::Module(module) if self.modules.lists(module, tag) => self.root,
            _ => return Err(Truth::Unknown),
        };
        let stopped = std::ptr::eq(level, self.root)
            && unread::reaches(self.stopped_before, tag)
            && level.get(tag).is_none();
        if stopped || unread::may_hold(level, tag) {
            Err(Truth::CutShort)
        } else {
            Ok(level)
        }
    }
}

/// A condition of a form the evaluator reads ([`read`]).
#[derive(Debug, Clone, PartialEq)]
pub(in crate::validate) struct Condition<'c> {
    expression: Expression<'c>,
    /// What the text says of the presence of what the condition is about when it does not hold.
    otherwise: Otherwise<'c>,
}

/// What a condition's text says of the presence of the attribute, macro or module it is about
/// when it does not hold ([A second condition](self#a-second-condition)).
#[derive(Debug, Clone, PartialEq)]
enum Otherwise<'c> {
    /// Nothing, or "Shall not be present otherwise.".
    NotPresent,
    /// "May be present otherwise.".
    MayBePresent,
    /// "May be present if …": it may be where the expression holds.
    MayBePresentIf(Expression<'c>),
}

/// What a [`Condition`] tests.
#[derive(Debug, Clone, PartialEq)]
enum Expression<'c> {
    /// Holds by policy (the STOW-RS condition).
    Always,
    /// Never holds: the text states no requirement ("May be present if …", [Conditions of other
    /// words](self#conditions-of-other-words)).
    Never,
    /// "Either one or both of <attributes> are required": the attribute of the row, one of these,
    /// is required when every other one is absent.
    OneOrBoth(Vec<Tag>),
    /// "Mutually exclusive with <attribute>": does not hold when that attribute is present, and
    /// is unknown otherwise.
    ExclusiveWith(Tag),
    /// "the Directory Record references a SOP Instance" ([The conditions read by their
    /// text](self#the-conditions-read-by-their-text)), on the row of one of the attributes of
    /// [`REFERENCE`]: one of the others is present.
    ReferencesInstance,
    /// "the Directory Record references a SOP Instance that encodes the Related General SOP
    /// Class UID", on the row of Referenced Related General SOP Class UID in File (0004,151A):
    /// false when no attribute of [`REFERENCE`] is present, and unknown otherwise.
    ReferencesRelatedInstance,
    /// "If required by treatment delivery device, shall be present for first Item of Control
    /// Point Sequence … and if `<attribute>` changes during Beam, shall be present in all
    /// subsequent Items …" ([`DEVICE_CONTROL_POINTS`]), on the row of the attribute (the first
    /// tag): read in an item of the sequence its table puts it in (the second tag), from the
    /// other items of that sequence ([`device_control_point`]).
    DeviceControlPoint(Tag, Tag),
    /// "Required for first Item of `<sequence>`, or if `<attribute>` changes during Beam" and its
    /// kin ([Items and frames](self#items-and-frames)): true at the first item of one of the
    /// `sequences`; at another, whether `change`, an attribute of the item's level, changes over
    /// the items of the sequence ([`SequenceItems::changes`]), unknown where the words name no
    /// one attribute (`None`); unknown in no item of `sequences`.
    FirstOrChange {
        /// The sequences whose items it is read in.
        sequences: Vec<Tag>,
        /// The item it names first.
        first: First,
        /// The attribute whose change it reads, if the words name one.
        change: Option<Tag>,
    },
    /// One clause.
    Clause(Subject<'c>, Test<'c>),
    /// A clause not read ([Clauses not read](self#clauses-not-read)): unknown.
    Unread,
    /// The item the condition is evaluated on is the last, or not the last, of the
    /// sequence given by its tag, or of the item's own sequence ([Items and
    /// frames](self#items-and-frames)).
    Item(Option<Tag>, Place),
    /// Every one holds.
    All(Vec<Expression<'c>>),
    /// One holds.
    Any(Vec<Expression<'c>>),
}

/// The item a condition of the first item, or a change during the beam, names
/// ([`Expression::FirstOrChange`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum First {
    /// "first Item of": the first item of the sequence.
    Item,
    /// "Control Point 0 of": the item whose Referenced Control Point Index (300C,00F0) is 0, the
    /// delivered control point of the plan's first (PS3.3 Tables C.8-57, C.8.8.26-1).
    ControlPointZero,
}

/// Which item of a sequence the item of a condition is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// The last.
    Last,
    /// Any but the last.
    NotLast,
}

/// What a clause is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject<'c> {
    /// An attribute: its tag, which of its values, and where it is.
    Attribute { tag: Tag, index: Index, at: At<'c> },
    /// A module of the IOD.
    Module(ModuleRef<'c>),
    /// An attribute named without its tag, by its data dictionary name, at the level of the
    /// condition: its tag is the one attribute of that level of the name ([`Context::named`]).
    Named(&'c str),
}

/// Which values of an attribute a clause tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Index {
    /// Its one value.
    One,
    /// Its value `n` (from 0).
    Nth(usize),
    /// Any of its values.
    Any,
}

/// Where the attribute of a clause is (see [Levels](self#levels)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At<'c> {
    /// On the level of the condition, or the top level.
    Level,
    /// At the top level.
    Root,
    /// In the items of the sequence, found as [`At::Level`].
    Within(Tag),
    /// At the top level of the module.
    Module(ModuleRef<'c>),
    /// In the item the condition is evaluated on, which is an item of the sequence given, if
    /// any (`in this Sequence Item`, `in this Item of the <Name> (gggg,eeee)`).
    Here(Option<Tag>),
    /// Of the frame the condition is evaluated for ("Value 1 of this Frame").
    Frame,
}

/// What a clause tests of its subject.
#[derive(Debug, Clone, PartialEq)]
enum Test<'c> {
    /// It is present.
    Present,
    /// It is absent.
    Absent,
    /// It is present with a value; `negated`: in negated words (`is not zero length`), which test
    /// the same, but which a list of subjects joined by "or" may share otherwise
    /// ([`undecided_after_or`]).
    HasValue { negated: bool },
    /// It is present without a value.
    NoValue,
    /// Its value is one of `values` (`negated`: none of them); `absent` is the truth when the
    /// attribute is absent.
    Values {
        values: Vec<Literal<'c>>,
        negated: bool,
        absent: Truth,
    },
    /// An item of the code sequence has one of `codes`, each a Code Value and a Coding Scheme
    /// Designator.
    Codes(Vec<(&'c str, &'c str)>),
    /// Its number compared with `number` by `op`; `absent` is the truth when the attribute is
    /// absent.
    Compare { op: Op, number: i128, absent: Truth },
    /// The number of items of the sequence compared with `number` by `op`; `absent` is the truth
    /// when the sequence is absent.
    Items { op: Op, number: i128, absent: Truth },
}

/// A comparison of numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    /// Equal.
    Eq,
    /// Not equal.
    Ne,
    /// Greater than.
    Gt,
    /// Less than.
    Lt,
}

impl Op {
    /// Whether `left` compares with `right` by the operator.
    fn holds(self, left: i128, right: i128) -> bool {
        match self {
            Self::Eq => left == right,
            Self::Ne => left != right,
            Self::Gt => left > right,
            Self::Lt => left < right,
        }
    }
}

/// A value a clause compares with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Literal<'c> {
    /// A code, which may be a number.
    Code(&'c str),
    /// A UID.
    Uid(&'c str),
    /// A tag.
    Tag(Tag),
}

impl Condition<'_> {
    /// Evaluates the condition in `context`.
    pub(in crate::validate) fn evaluate(&self, context: &Context<'_, '_>) -> Truth {
        self.expression.evaluate(context)
    }

    /// Whether the text says that what the condition is about may be present in `context` when
    /// the condition does not hold: true for "May be present otherwise.", false for a text that
    /// does not say so, and for "May be present if …" what its words give, evaluated as for a ban
    /// ([`Context::forbidding`]) as false is the ground of one.
    pub(in crate::validate) fn may_be_present_otherwise(&self, context: &Context<'_, '_>) -> Truth {
        match &self.otherwise {
            Otherwise::NotPresent => Truth::False,
            Otherwise::MayBePresent => Truth::True,
            Otherwise::MayBePresentIf(expression) => expression.evaluate(&Context {
                forbidding: true,
                ..*context
            }),
        }
    }

    /// Whether the condition, of a Type 1C or 2C attribute that is present in `context.here`
    /// ([`Context::row`]), forbids it there: true where the condition does not hold and the text
    /// does not say it may be present otherwise, which "shall not be included in the Data Set"
    /// (PS3.5 §7.4.2, §7.4.4); false where it holds, may be present otherwise, or states no ban;
    /// unknown where that is ([Presence where a condition does not
    /// hold](self#presence-where-a-condition-does-not-hold)).
    pub(in crate::validate) fn forbids_presence(&self, context: &Context<'_, '_>) -> Truth {
        let allowed = self.may_be_present_otherwise(context);
        if allowed == Truth::True {
            return Truth::False;
        }
        // The first item of a control point condition, as the condition tells it: the first of
        // the sequence, or Control Point 0.
        let (tag, first) = match self.expression {
            // "Either one or both": both may be present. "May be present if": no requirement,
            // so no ban. A Directory Record whose row of the four is present references an
            // instance by that row itself.
            Expression::Never | Expression::OneOrBoth(_) | Expression::ReferencesInstance => {
                return Truth::False;
            }
            Expression::DeviceControlPoint(tag, _) => (Some(tag), First::Item),
            Expression::FirstOrChange {
                change: Some(tag),
                first,
                ..
            } => (Some(tag), first),
            _ => (None, First::Item),
        };
        // A test of a value the attribute present has none of says nothing.
        let forbidding = Context {
            forbidding: true,
            ..*context
        };
        let forbids = (!self.expression.evaluate(&forbidding)).and(!allowed);
        // A subsequent item of a sequence whose first item does not state the attribute: what
        // the beam starts with is not known, nor so whether it changes.
        match (forbids, tag, context.item) {
            (Truth::True, Some(tag), Some(item)) if item.first_unstated(tag, first) => {
                Truth::Unknown
            }
            _ => forbids,
        }
    }
}

impl Expression<'_> {
    /// Evaluates the expression in `context`.
    fn evaluate(&self, context: &Context<'_, '_>) -> Truth {
        match self {
            Self::Always => Truth::True,
            Self::Never => Truth::False,
            Self::OneOrBoth(listed) => match context.row {
                Some(row) if listed.contains(&row) => listed
                    .iter()
                    .filter(|&&tag| tag != row)
                    .fold(Truth::True, |truth, &tag| {
                        truth.and(absent_at_level(context, tag))
                    }),
                _ => Truth::Unknown,
            },
            Self::ExclusiveWith(tag) => match absent_at_level(context, *tag) {
                Truth::False => Truth::False,
                Truth::True | Truth::Unknown => Truth::Unknown,
                Truth::CutShort => Truth::CutShort,
            },
            Self::ReferencesInstance => match context.row {
                Some(row) if REFERENCE.contains(&row) => references_instance(context, row),
                _ => Truth::Unknown,
            },
            Self::ReferencesRelatedInstance => references_related_instance(context),
            Self::DeviceControlPoint(tag, sequence) => match context.item {
                Some(item) if context.row == Some(*tag) && item.sequence == *sequence => {
                    device_control_point(&item, *tag)
                }
                _ => Truth::Unknown,
            },
            Self::FirstOrChange {
                sequences,
                first,
                change,
            } => first_or_change(context, sequences, *first, *change),
            Self::Unread => Truth::Unknown,
            Self::Item(of, place) => match context.item {
                Some(item) if of.is_none_or(|sequence| sequence == item.sequence) => {
                    let last = if item.index.saturating_add(1) != item.count() {
                        Truth::False
                    } else if item.items.partial {
                        Truth::CutShort
                    } else {
                        Truth::True
                    };
                    match place {
                        Place::Last => last,
                        Place::NotLast => !last,
                    }
                }
                _ => Truth::Unknown,
            },
            Self::All(all) => all
                .iter()
                .fold(Truth::True, |truth, one| truth.and(one.evaluate(context))),
            Self::Any(any) => any
                .iter()
                .fold(Truth::False, |truth, one| truth.or(one.evaluate(context))),
            Self::Clause(Subject::Module(module), test) => match test {
                Test::Present => context.modules.present(*module),
                Test::Absent => !context.modules.present(*module),
                _ => Truth::Unknown,
            },
            Self::Clause(Subject::Named(name), test) => {
                (context.named)(name).map_or(Truth::Unknown, |tag| {
                    context
                        .level(tag, At::Level)
                        .map_or_else(identity, |level| {
                            test.evaluate(level, tag, Index::One, context.forbidding)
                        })
                })
            }
            Self::Clause(Subject::Attribute { tag, index, at }, test) => {
                attribute_clause(context, *tag, *index, *at, test)
            }
        }
    }
}

/// Evaluates `test` of the attribute `tag`, its values `index`, at `at`, in `context`.
fn attribute_clause(
    context: &Context<'_, '_>,
    tag: Tag,
    index: Index,
    at: At<'_>,
    test: &Test<'_>,
) -> Truth {
    match at {
        At::Within(sequence) => {
            let level = match context.level(sequence, At::Level) {
                Ok(level) => level,
                Err(truth) => return truth,
            };
            let Some(element) = level.get(sequence) else {
                return Truth::Unknown;
            };
            let Some(items) = element.items() else {
                return Truth::Unknown;
            };
            // An item unread may be one it holds of.
            let rest = if unread::is_partial(level, element) {
                Truth::CutShort
            } else {
                Truth::False
            };
            items.iter().fold(rest, |truth, item| {
                truth.or(test.evaluate(item, tag, index, context.forbidding))
            })
        }
        At::Here(of) => match context.item {
            // The attribute is one of the item's rows: its absence is the item's.
            Some(item)
                if of.is_none_or(|sequence| sequence == item.sequence)
                    && (context.is_of_level)(tag) =>
            {
                test.evaluate(context.here, tag, index, context.forbidding)
            }
            _ => Truth::Unknown,
        },
        At::Frame => {
            let Some(frame) = context.frame else {
                return Truth::Unknown;
            };
            if tag == tags::IMAGE_TYPE {
                // There is one Image Type, of the instance, which every frame has.
                context.level(tag, At::Root).map_or_else(identity, |level| {
                    test.evaluate(level, tag, index, context.forbidding)
                })
            } else {
                let unknown = if frame.is_cut_short() {
                    Truth::CutShort
                } else {
                    Truth::Unknown
                };
                frame.holder(tag).map_or(unknown, |item| {
                    test.evaluate(item, tag, index, context.forbidding)
                })
            }
        }
        _ => context.level(tag, at).map_or_else(identity, |level| {
            test.evaluate(level, tag, index, context.forbidding)
        }),
    }
}

/// Whether the attribute `tag` is absent from the level of the condition ([Levels](self#levels)):
/// unknown where that level is not known.
fn absent_at_level(context: &Context<'_, '_>, tag: Tag) -> Truth {
    context
        .level(tag, At::Level)
        .map_or_else(identity, |level| {
            Test::Absent.evaluate(level, tag, Index::One, false)
        })
}

/// Whether the Directory Record of the item of the condition references a SOP Instance (PS3.3
/// Table F.3-3): whether an attribute of [`REFERENCE`] other than `row`, the attribute whose
/// condition it is, is present at the level of the condition; unknown where none is present and
/// the level of one is not known.
fn references_instance(context: &Context<'_, '_>, row: Tag) -> Truth {
    REFERENCE
        .iter()
        .filter(|&&tag| tag != row)
        .fold(Truth::False, |truth, &tag| {
            truth.or(!absent_at_level(context, tag))
        })
}

/// Whether the Directory Record of the item of the condition references a SOP Instance that
/// encodes the Related General SOP Class UID (0008,001A), on the row of Referenced Related General
/// SOP Class UID in File (0004,151A) (PS3.3 Table F.3-3): false where it references none, and
/// otherwise unknown, as what the instance encodes is in its file. On another row, unknown.
fn references_related_instance(context: &Context<'_, '_>) -> Truth {
    let row = tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE;
    if context.row != Some(row) {
        return Truth::Unknown;
    }
    match references_instance(context, row) {
        Truth::False => Truth::False,
        Truth::True | Truth::Unknown => Truth::Unknown,
        Truth::CutShort => Truth::CutShort,
    }
}

/// Whether the attribute `tag`, whose condition on the treatment delivery device it is
/// ([`DEVICE_CONTROL_POINTS`]), is required in the item `item` of the Control Point Sequence
/// (300A,0111) of a beam (PS3.3 §C.8.8.14.5) or of the Control Point Delivery Sequence (3008,0040)
/// of a delivered beam (§C.8.8.21.1), by what the sequence's other items state (PS3.5 §7.4.2; see
/// [The conditions read by their text](self#the-conditions-read-by-their-text)).
/// The first item: true when the attribute is present in any other item, as the device then
/// requires it, and unknown otherwise. A subsequent item: whether the beam changes it, the values
/// the items state of it differing ([`SequenceItems::changes`]). The items are read once for the
/// sequence ([`SequenceItems`]), not once per item.
fn device_control_point(item: &ItemPosition<'_, '_>, tag: Tag) -> Truth {
    if item.index == 0 {
        return if item.items.subsequent_holding(tag) > 0 {
            Truth::True
        } else {
            Truth::Unknown
        };
    }
    item.items.changes(tag)
}

/// Whether the item of the condition is the one `first` names, of one of `sequences`, or one where
/// the attribute `change`, of the item's level, changes over the items of its sequence
/// ([`Expression::FirstOrChange`]): unknown in no item of `sequences`. Whether the item is
/// Control Point 0 is unknown where it has no Referenced Control Point Index (300C,00F0) that
/// reads as one integer; the change, where the words name no one attribute (`change` is `None`)
/// or it is of no level known.
fn first_or_change(
    context: &Context<'_, '_>,
    sequences: &[Tag],
    first: First,
    change: Option<Tag>,
) -> Truth {
    let Some(item) = context
        .item
        .filter(|item| sequences.contains(&item.sequence))
    else {
        return Truth::Unknown;
    };
    let is_first = match first {
        First::Item => Truth::from(item.index == 0),
        First::ControlPointZero => is_control_point_zero(context.here),
    };
    if is_first == Truth::True {
        return Truth::True;
    }
    let changes = change
        .filter(|&tag| (context.is_of_level)(tag))
        .map_or(Truth::Unknown, |tag| item.items.changes(tag));
    is_first.or(changes)
}

/// Whether `item` is Control Point 0: whether its Referenced Control Point Index (300C,00F0)
/// is 0. Absent, empty, or not one integer: which control point it is, is not known.
fn is_control_point_zero(item: &Dataset<'_>) -> Truth {
    match item
        .get(tags::REFERENCED_CONTROL_POINT_INDEX)
        .map(|element| chosen(element, Index::One))
    {
        Some(Chosen::Values(values)) => match values.as_slice() {
            [value @ Value::Number(Number::Integer(_))] => value.compare(Op::Eq, 0),
            _ => Truth::Unknown,
        },
        None if unread::may_hold(item, tags::REFERENCED_CONTROL_POINT_INDEX) => Truth::CutShort,
        _ => Truth::Unknown,
    }
}

/// Whether the elements `a` and `b`, the values two items state of one attribute, are the same
/// value (PS3.5 §6.2): unknown where one cannot be read or compared, never a guess.
/// - Sequences: the same number of items, each with the elements of the other's at its place,
///   each the same.
/// - The same bytes of the same VR are the same value.
/// - Numbers (US, SS, UL, SL, UV, SV, FL, FD, IS, DS) are compared as numbers, value by value, so
///   that "0" and "0.0" of a DS are the same; AT as tags.
/// - Character strings of AE, AS, CS, LO, LT, SH, ST, UC, UI, UR and UT are compared value by
///   value without their padding, and without their leading spaces where PS3.5 Table 6.2-1
///   makes those insignificant (AE, CS, LO, SH); a field with an escape (ESC, an ISO 2022 code
///   extension) that differs is unknown, as two encodings may be one text, and a multi-byte set
///   may hold the delimiter's byte in a character.
/// - Any other VR (PN, whose spaces around components are insignificant; DA, DT and TM, whose
///   values of other precisions may be one time; binary values; UN), or elements of different
///   VRs, differing in their bytes: unknown.
fn same(a: &DataElement<'_>, b: &DataElement<'_>) -> Truth {
    match (a.items(), b.items()) {
        (Some(a), Some(b)) => {
            if a.len() != b.len() {
                return Truth::False;
            }
            let mut truth = Truth::True;
            for (a, b) in a.iter().zip(b) {
                truth = truth.and(same_item(a, b));
                if truth == Truth::False {
                    break;
                }
            }
            return truth;
        }
        (None, None) => {}
        // A sequence and a value of another VR, as UN: not known.
        _ => return Truth::Unknown,
    }
    let (Some(x), Some(y)) = (a.value_bytes(), b.value_bytes()) else {
        return Truth::Unknown;
    };
    if a.vr != b.vr {
        return if x == y { Truth::True } else { Truth::Unknown };
    }
    if x == y {
        return Truth::True;
    }
    match a.vr {
        Vr::Us
        | Vr::Ss
        | Vr::Ul
        | Vr::Sl
        | Vr::Uv
        | Vr::Sv
        | Vr::Fl
        | Vr::Fd
        | Vr::Is
        | Vr::Ds
        | Vr::At => same_numbers(a, b),
        Vr::Ae
        | Vr::As
        | Vr::Cs
        | Vr::Lo
        | Vr::Lt
        | Vr::Sh
        | Vr::St
        | Vr::Uc
        | Vr::Ui
        | Vr::Ur
        | Vr::Ut => same_strings(a.vr, x, y),
        _ => Truth::Unknown,
    }
}

/// Whether the items `a` and `b` hold the same elements, each the same value ([`same`]). Group
/// Lengths (gggg,0000), which say how the item is encoded, not what it states, are left out; a
/// private element, or one of an illegal group (PS3.5 §7.1, §7.8.1), that one holds and the other
/// does not, or that differs, makes it unknown, not false: what such an element means is not
/// known.
fn same_item(a: &Dataset<'_>, b: &Dataset<'_>) -> Truth {
    // What was not read of an item may differ, or be what the other one has more.
    if a.unread_from().is_some() || b.unread_from().is_some() {
        return Truth::CutShort;
    }
    // A private element, or one of an illegal group, decides nothing: what it means is not known.
    let decided = |tag: Tag, truth: Truth| {
        if (tag.is_private() || tag.is_illegal_group()) && truth == Truth::False {
            Truth::Unknown
        } else {
            truth
        }
    };
    let mut truth = Truth::True;
    let stated = |element: &&DataElement<'_>| !element.tag.is_group_length();
    for element in a.iter().filter(stated) {
        let one = b
            .get(element.tag)
            .map_or(Truth::False, |other| same(element, other));
        truth = truth.and(decided(element.tag, one));
        if truth == Truth::False {
            return truth;
        }
    }
    // The elements of `b` that `a` does not hold.
    for element in b.iter().filter(stated) {
        if a.get(element.tag).is_none() {
            truth = truth.and(decided(element.tag, Truth::False));
            if truth == Truth::False {
                return truth;
            }
        }
    }
    truth
}

/// Whether the value of `element` can be read, so that it is compared with another value of its
/// VR by more than its bytes ([`same`]): numbers that decode, and none a NaN; tags; character
/// strings of the VRs compared, without an escape (ESC, an ISO 2022 code extension); a sequence
/// whose items' elements can all be read, but for Group Lengths, private elements and those of
/// illegal groups, which [`same_item`] does not decide by.
fn comparable(element: &DataElement<'_>) -> bool {
    if let Some(items) = element.items() {
        return items.iter().all(|item| {
            item.iter()
                .filter(|element| {
                    !element.tag.is_group_length()
                        && !element.tag.is_private()
                        && !element.tag.is_illegal_group()
                })
                .all(comparable)
        });
    }
    let Some(bytes) = element.value_bytes() else {
        return false;
    };
    match element.vr {
        Vr::Us
        | Vr::Ss
        | Vr::Ul
        | Vr::Sl
        | Vr::Uv
        | Vr::Sv
        | Vr::Fl
        | Vr::Fd
        | Vr::Is
        | Vr::Ds
        | Vr::At => values(element).is_some_and(|values| {
            values.iter().all(|value| match value {
                None | Some(Value::Number(Number::Integer(_)) | Value::Tag(_)) => true,
                Some(Value::Number(Number::Float(number))) => !number.is_nan(),
                Some(_) => false,
            })
        }),
        Vr::Ae
        | Vr::As
        | Vr::Cs
        | Vr::Lo
        | Vr::Lt
        | Vr::Sh
        | Vr::St
        | Vr::Uc
        | Vr::Ui
        | Vr::Ur
        | Vr::Ut => !bytes.contains(&0x1B) && split_values(element.vr, bytes).is_some(),
        _ => false,
    }
}

/// Whether the numbers or tags `a` and `b`, of one VR, are the same values ([`values`]): an
/// empty value is the same as an empty value only, and a value that is not read, or a NaN, is
/// unknown.
fn same_numbers(a: &DataElement<'_>, b: &DataElement<'_>) -> Truth {
    let (Some(a), Some(b)) = (values(a), values(b)) else {
        return Truth::Unknown;
    };
    if a.len() != b.len() {
        return Truth::False;
    }
    let mut truth = Truth::True;
    for (a, b) in a.into_iter().zip(b) {
        let one = match (a, b) {
            (None, None) => Truth::True,
            (None, Some(_)) | (Some(_), None) => Truth::False,
            (Some(Value::Number(a)), Some(Value::Number(b))) => match (a, b) {
                (Number::Integer(a), Number::Integer(b)) => (a == b).into(),
                // The values as stated, compared exactly: "0" and "0.0" are one number.
                #[allow(clippy::float_cmp)]
                (Number::Float(a), Number::Float(b)) if !a.is_nan() && !b.is_nan() => {
                    (a == b).into()
                }
                _ => Truth::Unknown,
            },
            (Some(Value::Tag(a)), Some(Value::Tag(b))) => (a == b).into(),
            _ => Truth::Unknown,
        };
        truth = truth.and(one);
        if truth == Truth::False {
            break;
        }
    }
    truth
}

/// Whether the value fields `a` and `b` of the character string VR `vr` are the same values
/// ([`same`]).
fn same_strings(vr: Vr, a: &[u8], b: &[u8]) -> Truth {
    // Under ISO 2022 code extensions, a multi-byte set in G0 may hold the byte of the delimiter
    // within a character (PS3.5 §6.1.2.3): the values are not split right, and two encodings may
    // be one text.
    if a.contains(&0x1B) || b.contains(&0x1B) {
        return Truth::Unknown;
    }
    let (Some(a), Some(b)) = (split_values(vr, a), split_values(vr, b)) else {
        return Truth::Unknown;
    };
    if a.len() != b.len() {
        return Truth::False;
    }
    let leading = matches!(vr, Vr::Ae | Vr::Cs | Vr::Lo | Vr::Sh);
    let mut truth = Truth::True;
    for (a, b) in a.into_iter().zip(b) {
        let trim = |value: &'_ [u8]| -> usize {
            if leading {
                value.iter().take_while(|&&byte| byte == b' ').count()
            } else {
                0
            }
        };
        let (a, b) = (
            a.get(trim(a)..).unwrap_or_default(),
            b.get(trim(b)..).unwrap_or_default(),
        );
        truth = truth.and((a == b).into());
        if truth == Truth::False {
            break;
        }
    }
    truth
}

impl Test<'_> {
    /// Evaluates the test of the attribute `tag` of `dataset`, its values `index`. Where
    /// `forbidding` ([`Context::forbidding`]), a test of the attribute's values or items is
    /// unknown on an attribute present without a value: its value is then unknown (PS3.5
    /// §7.4.3), not one the test fails on. An attribute that may be unread, or the rest of a
    /// sequence that may ([`unread`]), leaves the test [`Truth::CutShort`] where that would
    /// decide it.
    fn evaluate(&self, dataset: &Dataset<'_>, tag: Tag, index: Index, forbidding: bool) -> Truth {
        let element = dataset.get(tag);
        match element {
            None if unread::may_hold(dataset, tag) => return Truth::CutShort,
            Some(element) if unread::is_partial(dataset, element) => {
                return self.of_partial(dataset, element);
            }
            _ => {}
        }
        if forbidding
            && matches!(
                self,
                Self::Values { .. } | Self::Codes(_) | Self::Compare { .. } | Self::Items { .. }
            )
            && element.is_some_and(|element| has_value(element) == Truth::False)
        {
            return Truth::Unknown;
        }
        match self {
            Self::Present => element.is_some().into(),
            Self::Absent => element.is_none().into(),
            Self::HasValue { .. } => element.map_or(Truth::False, has_value),
            Self::NoValue => element.map_or(Truth::Unknown, |element| !has_value(element)),
            Self::Values {
                values,
                negated,
                absent,
            } => element.map_or(*absent, |element| {
                let any = match chosen(element, index) {
                    Chosen::Values(chosen) => chosen.iter().fold(Truth::False, |truth, value| {
                        truth.or(value.is_one_of(values))
                    }),
                    Chosen::None => Truth::False,
                    Chosen::Unknown => Truth::Unknown,
                };
                if *negated { !any } else { any }
            }),
            Self::Codes(codes) => contains(dataset, tag, codes),
            Self::Compare { op, number, absent } => {
                element.map_or(*absent, |element| match chosen(element, index) {
                    Chosen::Values(chosen) => chosen.iter().fold(Truth::False, |truth, value| {
                        truth.or(value.compare(*op, *number))
                    }),
                    Chosen::None => Truth::False,
                    Chosen::Unknown => Truth::Unknown,
                })
            }
            Self::Items { op, number, absent } => element.map_or(*absent, |element| {
                element.items().map_or(Truth::Unknown, |items| {
                    let count = i128::try_from(items.len()).unwrap_or(i128::MAX);
                    op.holds(count, *number).into()
                })
            }),
        }
    }
}

impl Test<'_> {
    /// Evaluates the test of `element`, a sequence or encapsulated Pixel Data of `dataset` that
    /// may have more items or fragments, unread: known only where no more of them change it.
    fn of_partial(&self, dataset: &Dataset<'_>, element: &DataElement<'_>) -> Truth {
        let known = match self {
            Self::Present => return Truth::True,
            Self::Absent => return Truth::False,
            Self::HasValue { .. } => has_value(element) == Truth::True,
            Self::NoValue if has_value(element) == Truth::True => return Truth::False,
            Self::Codes(codes) => contains(dataset, element.tag, codes) == Truth::True,
            Self::Items { op, number, .. } => {
                let items = element.items().map_or(0, <[_]>::len);
                let least = i128::try_from(items).unwrap_or(i128::MAX);
                match op {
                    Op::Gt | Op::Ne => least > *number,
                    Op::Eq if least > *number => return Truth::False,
                    Op::Lt if least >= *number => return Truth::False,
                    Op::Eq | Op::Lt => false,
                }
            }
            // Neither has a value to compare.
            Self::Values { .. } | Self::Compare { .. } => return Truth::Unknown,
            Self::NoValue => false,
        };
        if known { Truth::True } else { Truth::CutShort }
    }
}

/// Evaluates `condition` on `dataset`, a data set whose every attribute counts as one of its
/// level, without modules: unknown when the condition is of no form the evaluator reads
/// ([`read`]).
#[cfg(test)]
pub(in crate::validate) fn evaluate(condition: &str, dataset: &Dataset<'_>) -> Truth {
    /// No module known.
    struct NoModules;
    impl Modules for NoModules {
        fn present(&self, _: ModuleRef<'_>) -> Truth {
            Truth::Unknown
        }
        fn lists(&self, _: ModuleRef<'_>, _: Tag) -> bool {
            false
        }
    }
    let context = Context {
        here: dataset,
        is_of_level: &|_| true,
        root: dataset,
        is_top_level: &|_| true,
        modules: &NoModules,
        named: &|name| {
            let mut found = crate::dictionary::entries()
                .iter()
                .filter(|entry| entry.name == name);
            let tag = found.next()?.tag;
            found.next().is_none().then_some(tag)
        },
        item: None,
        frame: None,
        row: None,
        forbidding: false,
        stopped_before: None,
    };
    read(condition).map_or(Truth::Unknown, |condition| condition.evaluate(&context))
}

/// Reads `condition`, if it is of a form the evaluator reads (see the module documentation).
pub(in crate::validate) fn read(condition: &str) -> Option<Condition<'_>> {
    match condition {
        BY_VALUE => {
            return Some(Condition {
                expression: Expression::Clause(
                    Subject::Attribute {
                        tag: tags::REFERENCED_CONTENT_ITEM_IDENTIFIER,
                        index: Index::One,
                        at: At::Level,
                    },
                    Test::Absent,
                ),
                otherwise: Otherwise::NotPresent,
            });
        }
        NOT_STOW_RS_METADATA => {
            return Some(Condition {
                expression: Expression::Always,
                otherwise: Otherwise::MayBePresent,
            });
        }
        REFERENCES_INSTANCE | REFERENCES_NO_INSTANCE => {
            return Some(Condition {
                expression: Expression::ReferencesInstance,
                otherwise: Otherwise::NotPresent,
            });
        }
        REFERENCES_RELATED_INSTANCE => {
            return Some(Condition {
                expression: Expression::ReferencesRelatedInstance,
                otherwise: Otherwise::NotPresent,
            });
        }
        _ => {}
    }
    if let Some(&(tag, sequence, _)) = DEVICE_CONTROL_POINTS
        .iter()
        .find(|&&(_, _, text)| text == condition)
    {
        return Some(Condition {
            expression: Expression::DeviceControlPoint(tag, sequence),
            otherwise: Otherwise::NotPresent,
        });
    }
    let text = without_references(condition);
    let (sentence, otherwise) = if let Some((sentence, may)) = OTHERWISE
        .iter()
        .find_map(|&(tail, may)| Some((text.strip_suffix(tail)?, may)))
    {
        let otherwise = if may {
            Otherwise::MayBePresent
        } else {
            Otherwise::NotPresent
        };
        (sentence, otherwise)
    } else if let Some((sentence, words)) = MAY_BE_PRESENT_IF
        .iter()
        .find_map(|lead| text.split_once(lead))
    {
        (
            sentence,
            Otherwise::MayBePresentIf(second_condition(words)?),
        )
    } else {
        (text, Otherwise::NotPresent)
    };
    let sentence = one_sentence(sentence)?;
    let expression = if let Some(found) = by_item(sentence).or_else(|| other_words(sentence)) {
        found
    } else {
        expression(LEADS.iter().find_map(|lead| sentence.strip_prefix(lead))?)?
    };
    Some(Condition {
        expression,
        otherwise,
    })
}

/// `text` without its final period, if it is one sentence.
fn one_sentence(text: &str) -> Option<&str> {
    let sentence = text.strip_suffix('.').unwrap_or(text).trim_end();
    (!sentence.contains(". ") && !sentence.ends_with('.')).then_some(sentence)
}

/// What `words`, those after "May be present if" ([`MAY_BE_PRESENT_IF`]) to the end of the text,
/// test: [`Expression::Unread`] where they are no clauses read, which leaves the condition itself
/// as it reads. `None`, the whole text then not read, where they are more than one sentence or
/// state a requirement ([`states_requirement`]), which the condition would be read without.
fn second_condition(words: &str) -> Option<Expression<'_>> {
    let words = one_sentence(words)?;
    if words.is_empty() || states_requirement(words) {
        return None;
    }
    Some(expression(words).unwrap_or(Expression::Unread))
}

/// The condition `sentence` is where it is by the place of the item among those of its sequence
/// ([Items and frames](self#items-and-frames)):
/// - `Required for first Item of <Name> [(gggg,eeee)], or if <words> changes during Beam`, and
///   its kin, the first item of the sequence or a change of the attribute the words name;
/// - `Required for all but the last Item in this Sequence and for the last Item if <clauses>`.
fn by_item(sentence: &str) -> Option<Expression<'_>> {
    if let Some((rest, first)) = FIRST_ITEM
        .iter()
        .find_map(|&(lead, first)| Some((sentence.strip_prefix(lead)?, first)))
    {
        let (sequences, after) = if let Some((tag, after)) = named_tag(rest) {
            (vec![tag], after)
        } else {
            // A name without its tag.
            let end = rest.find(" or if ")?;
            let name = rest.get(..end)?;
            let name = name.strip_suffix(',').unwrap_or(name);
            let sequences = if name == "Control Point Sequence" {
                // The tables that name it so are those of the Ion modules, whose control points
                // are the items of another sequence (see Items and frames).
                ION_CONTROL_POINTS.to_vec()
            } else {
                // One of a sequence in the data dictionary.
                vec![dictionary_tag(name)?]
            };
            (sequences, rest.get(end..)?)
        };
        let change = after
            .strip_prefix(", or if ")
            .or_else(|| after.strip_prefix(" or if "))?;
        let words = CHANGES.iter().find_map(|tail| change.strip_suffix(tail))?;
        // One attribute, or a few words of one: no joint, list or other clause.
        let plain = !words.is_empty()
            && words
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '/'))
            && !words.split(' ').any(|word| {
                matches!(
                    word,
                    "and" | "or" | "if" | "but" | "not" | "nor" | "when" | "unless" | "except"
                )
            });
        return plain.then(|| Expression::FirstOrChange {
            sequences,
            first,
            change: dictionary_tag(words),
        });
    }
    let clauses = sentence.strip_prefix(
        "Required for all but the last Item in this Sequence and for the last Item if ",
    )?;
    Some(Expression::Any(vec![
        Expression::Item(None, Place::NotLast),
        Expression::All(vec![
            Expression::Item(None, Place::Last),
            expression(clauses)?,
        ]),
    ]))
}

/// The condition `sentence`, its final period removed, of one of the forms in other words
/// ([Conditions of other words](self#conditions-of-other-words)):
/// - `Either one or both of <Name> (gggg,eeee) or <Name> (gggg,eeee) are required`, the
///   attributes joined by "or" or ", ";
/// - `Mutually exclusive with <Name> (gggg,eeee)`;
/// - `May be present if <words>`, the words without "shall", "must" or "required".
fn other_words(sentence: &str) -> Option<Expression<'_>> {
    if let Some(list) = sentence
        .strip_prefix("Either one or both of ")
        .and_then(|rest| rest.strip_suffix(" are required"))
    {
        let mut listed = Vec::new();
        for item in list.split(" or ").flat_map(|part| part.split(", ")) {
            let (tag, rest) = named_tag(item)?;
            if !rest.is_empty() || listed.contains(&tag) {
                return None;
            }
            listed.push(tag);
        }
        return (listed.len() > 1).then_some(Expression::OneOrBoth(listed));
    }
    if let Some(rest) = sentence.strip_prefix("Mutually exclusive with ") {
        let (tag, rest) = named_tag(rest)?;
        return rest.is_empty().then_some(Expression::ExclusiveWith(tag));
    }
    sentence
        .strip_prefix("May be present if ")
        .filter(|words| !words.is_empty() && !states_requirement(words))
        .map(|_| Expression::Never)
}

/// Whether `words` hold a word that states a requirement ("shall", "must", "required"), which a
/// condition "May be present if …" that requires nothing does not.
fn states_requirement(words: &str) -> bool {
    words.split(|c: char| !c.is_alphanumeric()).any(|word| {
        ["shall", "must", "required"]
            .iter()
            .any(|w| word.eq_ignore_ascii_case(w))
    })
}

/// `text` without the sentences at its end that refer elsewhere, each starting "See ", its last
/// sentence's period kept.
fn without_references(text: &str) -> &str {
    for (at, _) in text.match_indices(". See ") {
        let tail = text.get(at + 2..).unwrap_or_default();
        if tail
            .split(". ")
            .all(|sentence| sentence.starts_with("See "))
        {
            return text.get(..=at).unwrap_or(text);
        }
    }
    text
}

/// How clauses are joined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// "and".
    And,
    /// "or".
    Or,
    /// A comma alone, in a list of subjects.
    List,
}

/// A joint between two clauses or subjects.
#[derive(Debug, Clone, Copy)]
struct Joint {
    kind: Kind,
    comma: bool,
}

/// A part of the text between joints.
enum Part<'c> {
    /// A subject that shares the test of the next part, and whether "either" is before it.
    Subject(Subject<'c>, bool),
    /// A clause.
    Clause(Subject<'c>, Test<'c>),
    /// A clause not read ([Clauses not read](self#clauses-not-read)), and whether it names a tag.
    Unread { names_tag: bool },
}

/// The parts of `text` between its joints, each with the joint before it but the first, if each
/// is read, or is a clause not read where the text may be read without it ([Clauses not
/// read](self#clauses-not-read)).
fn parts(text: &str) -> Option<Vec<(Option<Joint>, Part<'_>)>> {
    let (segments, joints) = split(text);
    let mut parts: Vec<(Option<Joint>, Part<'_>)> = Vec::new();
    let mut previous: Option<Subject<'_>> = None;
    // The kinds of the words that join clauses within the clauses not read.
    let mut hidden: Vec<Kind> = Vec::new();
    // The words that join clauses within the clause not read just before, while no test has
    // followed it: its last words may be subjects that share the next test.
    let mut sharing: Option<Vec<Kind>> = None;
    for (number, segment) in segments.into_iter().enumerate() {
        let joint = number
            .checked_sub(1)
            .and_then(|before| joints.get(before).copied());
        let either = segment.strip_prefix("either ");
        let segment = either.unwrap_or(segment);
        let part = if let Some(part) = part(segment, previous) {
            match part {
                Part::Subject(subject, _) => Part::Subject(subject, either.is_some()),
                Part::Clause(_, ref shared) => {
                    // Subjects hidden in the clause not read may share this test. A negated test
                    // after "or" they share otherwise than the clauses are joined ("X or Y is not
                    // present" is "neither X nor Y is present"), and a test whose sharing after
                    // "or" is not read may be one: not read. A plural verb says a list of
                    // subjects shares it, which may start in the clause not read: kept unread as
                    // a precaution; no PS3.3 text uses it.
                    if let Some(kinds) = sharing.take()
                        && (segment.split(' ').any(|word| word == "are")
                            || (kinds.contains(&Kind::Or)
                                && (negative(shared) || undecided_after_or(shared))))
                    {
                        return None;
                    }
                    part
                }
                part @ Part::Unread { .. } => part,
            }
        } else {
            let kinds = unread(segment)?;
            sharing = (!kinds.is_empty()).then(|| kinds.clone());
            hidden.extend(kinds);
            Part::Unread {
                names_tag: last_tag_end(segment).is_some(),
            }
        };
        previous = match &part {
            Part::Subject(subject, _) | Part::Clause(subject, _) => Some(*subject),
            // The subject of a clause not read is not known: no value of it follows.
            Part::Unread { .. } => None,
        };
        parts.push((joint, part));
    }
    if parts
        .iter()
        .any(|(_, part)| matches!(part, Part::Unread { .. }))
    {
        // A clause read, for the whole to be.
        if !parts
            .iter()
            .any(|(_, part)| matches!(part, Part::Clause(..)))
        {
            return None;
        }
        // Last, one that names a tag may end in words about every clause ("… is Y in the
        // Referenced Image", "… for all Items").
        if parts.len() > 1
            && let Some((_, Part::Unread { names_tag: true })) = parts.last()
        {
            return None;
        }
        // A word that joins clauses within one not read: only where every joint is of it.
        if let Some(&first) = hidden.first()
            && !(hidden.iter().all(|&kind| kind == first)
                && joints.iter().all(|joint| joint.kind == first))
        {
            return None;
        }
    }
    Some(parts)
}

/// The expression of `text`, clauses and joints (see [Clauses](self#clauses) and [Clauses not
/// read](self#clauses-not-read)).
fn expression(text: &str) -> Option<Expression<'_>> {
    let parts = parts(text)?;

    // Distributes the test of a clause over the subjects before it, into groups.
    let mut groups: Vec<(Option<Joint>, Expression<'_>)> = Vec::new();
    let mut pending: Vec<Subject<'_>> = Vec::new();
    let mut pending_joint: Option<Joint> = None;
    // Whether "either" is before the first of the pending subjects.
    let mut pending_either = false;
    let mut kind: Option<Kind> = None;
    // Whether the part before was a clause not read that names a tag, of which a subject may be
    // a value.
    let mut after_unread_tag = false;
    for (joint, part) in parts {
        let unread_tag_before = after_unread_tag;
        after_unread_tag = matches!(part, Part::Unread { names_tag: true });
        if pending.is_empty() {
            pending_joint = joint;
        } else {
            match (joint.map(|joint| joint.kind), kind) {
                (Some(Kind::List), _) => {}
                (Some(joint), None) => kind = Some(joint),
                (Some(joint), Some(kind)) if joint == kind => {}
                _ => return None,
            }
        }
        match part {
            Part::Unread { .. } => {
                // Not the end of a list of subjects that share its test, nor a value of the
                // clause before, the last group when no subject is pending.
                if !pending.is_empty()
                    || groups
                        .last()
                        .is_some_and(|(_, expression)| ends_in_tags(expression))
                {
                    return None;
                }
                groups.push((pending_joint, Expression::Unread));
            }
            Part::Subject(..) if unread_tag_before => return None,
            Part::Subject(subject, either) => {
                // A tag that ends a list of values of VR AT.
                if pending.is_empty()
                    && let Some((_, Expression::Clause(_, Test::Values { values, .. }))) =
                        groups.last_mut()
                    && let Subject::Attribute {
                        tag,
                        index: Index::One,
                        at: At::Level,
                    } = subject
                    && values.iter().all(|value| matches!(value, Literal::Tag(_)))
                    && joint.is_some_and(|joint| joint.kind != Kind::And)
                {
                    values.push(Literal::Tag(tag));
                    continue;
                }
                if pending.is_empty() {
                    pending_either = either;
                }
                pending.push(subject);
            }
            Part::Clause(subject, shared) => {
                if pending.is_empty() {
                    groups.push((pending_joint, Expression::Clause(subject, shared)));
                } else {
                    pending.push(subject);
                    let clauses = pending
                        .drain(..)
                        .map(|subject| Expression::Clause(subject, shared.clone()))
                        .collect();
                    let group = match kind.take()? {
                        Kind::And => Expression::All(clauses),
                        // "X or Y is not present" is "neither X nor Y is present"; "either X or
                        // Y is not present", one of them is not.
                        Kind::Or if negative(&shared) && !pending_either => {
                            Expression::All(clauses)
                        }
                        // "X or Y is non-zero" is any of them, "X or Y is not zero" may be none:
                        // the test does not keep its words. "either" is any of them.
                        Kind::Or if undecided_after_or(&shared) && !pending_either => return None,
                        Kind::Or => Expression::Any(clauses),
                        Kind::List => return None,
                    };
                    groups.push((pending_joint, group));
                }
            }
        }
    }
    if !pending.is_empty() {
        return None;
    }
    join(groups)
}

/// Whether `test` is a negated one, which a list of subjects joined by "or" without "either"
/// shares as the negation of their disjunction ([Clauses](self#clauses)): `is not present` and
/// its kin, and `is not <values>` and its kin.
fn negative(test: &Test<'_>) -> bool {
    matches!(test, Test::Absent | Test::Values { negated: true, .. })
}

/// Whether `test` is one whose sharing by a list of subjects joined by "or" without "either" is
/// not read ([Clauses](self#clauses)): a number compared as not equal (`is non-zero`, `is not
/// zero`, `has a non-zero value`, `is present and has a non-zero value`), a value in negated
/// words (`is not zero length`), and a sequence absent or without items (`is not present or has
/// zero Items`). Their words may be negated or not, and the number test does not keep them: "X
/// or Y is non-zero" is any of them, but "X or Y is not zero" may be none of them, as "X or Y is
/// not present" is ([`negative`]); "X or Y is not zero length" likewise. Any comparison as not
/// equal matches, not only with zero: a form of another number that may come is then left
/// unread, which is the safe way, never a misreading made a known value. `is non-zero length`,
/// `has a Value`, `is zero length` and `is empty` are not in negated words, and are read as any of
/// them. No PS3.3 text shares these tests after "or" (each of the texts with them has one
/// subject), so a text that does is not read until one is looked at; the texts read are counted.
fn undecided_after_or(test: &Test<'_>) -> bool {
    matches!(
        test,
        Test::Compare { op: Op::Ne, .. }
            | Test::HasValue { negated: true }
            | Test::Items {
                op: Op::Eq,
                number: 0,
                absent: Truth::True,
            }
    )
}

/// `expressions` joined by `kind`.
fn combine(kind: Kind, mut expressions: Vec<Expression<'_>>) -> Option<Expression<'_>> {
    if expressions.len() == 1 {
        expressions.pop()
    } else if kind == Kind::And {
        Some(Expression::All(expressions))
    } else {
        Some(Expression::Any(expressions))
    }
}

/// The groups of clauses, each with the joint before it but the first, joined (see
/// [Clauses](self#clauses)).
fn join(groups: Vec<(Option<Joint>, Expression<'_>)>) -> Option<Expression<'_>> {
    let joints: Vec<Joint> = groups.iter().filter_map(|(joint, _)| *joint).collect();
    if joints.iter().any(|joint| joint.kind == Kind::List) {
        return None;
    }
    let Some(first) = joints.first() else {
        return groups.into_iter().next().map(|(_, expression)| expression);
    };
    if joints.iter().all(|joint| joint.kind == first.kind) {
        return combine(
            first.kind,
            groups
                .into_iter()
                .map(|(_, expression)| expression)
                .collect(),
        );
    }
    // Both kinds: those with a comma all of one, joining loosest, those without of the other.
    let loose = joints.iter().find(|joint| joint.comma)?.kind;
    if !joints
        .iter()
        .all(|joint| (joint.kind == loose) == joint.comma)
    {
        return None;
    }
    let tight = if loose == Kind::And {
        Kind::Or
    } else {
        Kind::And
    };
    let mut chunks: Vec<Vec<Expression<'_>>> = Vec::new();
    for (joint, expression) in groups {
        match chunks.last_mut() {
            Some(chunk) if joint.is_some_and(|joint| !joint.comma) => chunk.push(expression),
            _ => chunks.push(vec![expression]),
        }
    }
    let chunks = chunks
        .into_iter()
        .map(|chunk| combine(tight, chunk))
        .collect::<Option<Vec<_>>>()?;
    combine(loose, chunks)
}

/// Splits `text` at its joints: where a word that joins clauses is followed by a subject.
fn split(text: &str) -> (Vec<&str>, Vec<Joint>) {
    let mut segments = Vec::new();
    let mut joints = Vec::new();
    let (mut start, mut at) = (0, 0);
    while let Some(rest) = text.get(at..).filter(|rest| !rest.is_empty()) {
        let found = JOINTS.iter().find_map(|&(words, kind, comma)| {
            let after = rest.strip_prefix(words)?;
            starts_subject(after, kind != Kind::List)
                .then_some((words.len(), Joint { kind, comma }))
        });
        match found {
            Some((len, joint)) if at > start && !inside_name(text, start, at) => {
                segments.push(text.get(start..at).unwrap_or_default());
                joints.push(joint);
                at += len;
                start = at;
            }
            _ => at += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    segments.push(text.get(start..).unwrap_or_default());
    (segments, joints)
}

/// Whether the attribute that starts the clause at `start` of `text` is named past `at`: a word
/// in its name ("Physical and Geometric") is no joint, which a name that is not the dictionary's
/// could have ("Geometric Content Detail Flag (gggg,eeee)" for the name it ends).
fn inside_name(text: &str, start: usize, at: usize) -> bool {
    let clause = text.get(start..).unwrap_or_default();
    let clause = clause.strip_prefix("either ").unwrap_or(clause);
    matches!(
        subject(clause),
        Some((Subject::Attribute { .. }, rest)) if text.len() - rest.len() > at
    )
}

/// The words that may reach past a clause not read, which it may not hold ([Clauses not
/// read](self#clauses-not-read)).
const REACHING: &[&str] = &[
    "if",
    "unless",
    "except",
    "otherwise",
    "only",
    "both",
    "either",
    "neither",
    "nor",
    "respectively",
    "but",
    "whether",
    "when",
    "where",
    "while",
    "whereas",
    "then",
    "that",
    "which",
    "whose",
    "whom",
    "whereby",
    "wherein",
    "whereupon",
    "whereof",
    "whence",
    "case",
    "so",
    "provided",
    "because",
    "since",
    "until",
    "although",
    "though",
    "given",
    "once",
    "long",
    "after",
    "before",
    "whenever",
    "wherever",
    "whilst",
    "till",
    "lest",
    "than",
    "as",
    "how",
    "what",
    "who",
    "whoever",
    "whomever",
    "whatever",
    "whichever",
    "why",
    "providing",
    "assuming",
    "supposing",
    "considering",
];

/// The fixed phrases in which a word of [`REACHING`] is a preposition, which takes a noun phrase
/// and so opens no clause ([Clauses not read](self#clauses-not-read)).
const PREPOSITIONS: &[&[&str]] = &[&["as", "a", "result", "of"]];

/// The words of a verb, one of which a clause not read holds after its subject ([Clauses not
/// read](self#clauses-not-read)).
const VERBS: &[&str] = &[
    "is", "are", "was", "were", "has", "have", "does", "do", "equals", "contains", "exists",
    "includes",
];

/// The kinds of the words in `segment` that may join clauses, if it may be read as a clause not
/// read ([Clauses not read](self#clauses-not-read)): a clause of its own, without a comma,
/// semicolon, colon or word that may reach past it.
fn unread(segment: &str) -> Option<Vec<Kind>> {
    // A comma but that of a tag.
    let comma = segment.match_indices(',').any(|(at, _)| {
        let tag = at
            .checked_sub(5)
            .and_then(|open| segment.get(open..open + 11))
            .and_then(|tag| tag.strip_prefix('('))
            .and_then(|tag| tag.strip_suffix(')'))
            .and_then(parse_tag);
        tag.is_none()
    });
    if comma || segment.contains([';', ':']) {
        return None;
    }
    let all: Vec<&str> = words(segment).collect();
    let reaches = all.iter().enumerate().any(|(at, word)| {
        REACHING
            .iter()
            .any(|reaching| word.eq_ignore_ascii_case(reaching))
            && !PREPOSITIONS.iter().any(|phrase| {
                all.get(at..at + phrase.len()).is_some_and(|these| {
                    these
                        .iter()
                        .zip(phrase.iter())
                        .all(|(word, fixed)| word.eq_ignore_ascii_case(fixed))
                })
            })
    });
    if reaches {
        return None;
    }
    // A verb after its last tag, or after its first word: its own subject and test.
    let tail = match last_tag_end(segment) {
        Some(end) => segment.get(end..)?,
        None => segment.split_once(' ')?.1,
    };
    if !words(tail).any(|word| VERBS.contains(&word)) {
        return None;
    }
    // "and/or" is both, so that a clause not read that holds it is never read.
    Some(
        words(segment)
            .filter_map(|word| {
                if word.eq_ignore_ascii_case("and") {
                    Some(Kind::And)
                } else if word.eq_ignore_ascii_case("or") {
                    Some(Kind::Or)
                } else {
                    None
                }
            })
            .collect(),
    )
}

/// The words of `text`, apart at spaces, slashes, parentheses and hyphens: "and/or", "(if",
/// "only)" and "unless-shaded" hold the words "and", "or", "if", "only" and "unless".
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split([' ', '/', '(', ')', '-'])
        .filter(|word| !word.is_empty())
}

/// Where the last tag `(gggg,eeee)` in `text` ends, if it has one.
fn last_tag_end(text: &str) -> Option<usize> {
    text.match_indices('(')
        .filter_map(|(open, _)| {
            parse_tag(text.get(open + 1..open + 10)?)?;
            text.get(open + 10..)?.starts_with(')').then_some(open + 11)
        })
        .next_back()
}

/// Whether `expression` ends in a clause whose values are tags, or of an attribute of VR AT,
/// which an attribute after it may be a value of.
fn ends_in_tags(expression: &Expression<'_>) -> bool {
    match expression {
        // An attribute named without a tag may be of VR AT.
        Expression::Clause(Subject::Named(_), Test::Values { .. }) => true,
        Expression::Clause(Subject::Attribute { tag, .. }, Test::Values { values, .. }) => {
            values.iter().any(|value| matches!(value, Literal::Tag(_)))
                || crate::dictionary::get(*tag).is_some_and(|entry| entry.vrs.contains(&Vr::At))
        }
        Expression::All(expressions) | Expression::Any(expressions) => {
            expressions.last().is_some_and(ends_in_tags)
        }
        _ => false,
    }
}

/// Whether `text` starts with a subject, or, if `continues`, a subject's value after a clause
/// about it.
fn starts_subject(text: &str, continues: bool) -> bool {
    let text = text.strip_prefix("either ").unwrap_or(text);
    subject(text).is_some() || (continues && continuation(text).is_some())
}

/// The value of the subject before, `the Value` or `Value <n>` (from 1), at the start of `text`,
/// followed by a test: its index and the rest.
fn continuation(text: &str) -> Option<(Index, &str)> {
    let (index, rest) = if let Some(rest) = text
        .strip_prefix("the Value")
        .or_else(|| text.strip_prefix("the value"))
    {
        (Index::One, rest)
    } else {
        let rest = text.strip_prefix("Value ")?;
        let end = rest.find(' ')?;
        (Index::Nth(value_index(rest.get(..end)?)?), rest.get(end..)?)
    };
    [" is ", " equals ", " has "]
        .iter()
        .any(|test| rest.starts_with(test))
        .then_some((index, rest))
}

/// The part that `segment` is, the subject of the part before being `previous`.
fn part<'c>(segment: &'c str, previous: Option<Subject<'c>>) -> Option<Part<'c>> {
    if let Some(clause) = item_count(segment) {
        return Some(clause);
    }
    let (subject, rest) = match (subject(segment), previous) {
        (Some(found), _) => found,
        (
            None,
            Some(Subject::Attribute {
                tag,
                index: Index::One | Index::Nth(_),
                at,
            }),
        ) => {
            let (index, rest) = continuation(segment)?;
            (Subject::Attribute { tag, index, at }, rest)
        }
        (None, _) => return None,
    };
    let (subject, rest) = this_item(subject, rest)?;
    if rest.is_empty() {
        return Some(Part::Subject(subject, false));
    }
    let (test, any) = test(rest)?;
    let subject = match (subject, any) {
        (_, false) => subject,
        (
            Subject::Attribute {
                tag,
                index: Index::One,
                at,
            },
            true,
        ) => Subject::Attribute {
            tag,
            index: Index::Any,
            at,
        },
        _ => return None,
    };
    match (&subject, &test) {
        (Subject::Module(_), Test::Present | Test::Absent)
        | (
            Subject::Attribute {
                index: Index::One, ..
            },
            Test::Codes(_),
        ) => {}
        (Subject::Module(_), _)
        | (Subject::Attribute { .. } | Subject::Named(_), Test::Codes(_)) => return None,
        _ if ambiguous(&subject, &test) => return None,
        _ => {}
    }
    Some(Part::Clause(subject, test))
}

/// A clause that counts the items of a sequence in words of its own, that is not a test of a
/// subject: `there is more than one Item in <Name> (gggg,eeee)`, `the number of Items in <Name>
/// (gggg,eeee) is greater than <n>`.
fn item_count(segment: &str) -> Option<Part<'_>> {
    let (tag, test) = if let Some(rest) = segment.strip_prefix("there is more than one Item in ") {
        let (tag, after) = named_tag(rest)?;
        if !after.is_empty() {
            return None;
        }
        (
            tag,
            Test::Items {
                op: Op::Gt,
                number: 1,
                absent: Truth::False,
            },
        )
    } else if let Some(rest) = segment.strip_prefix("the number of Items in ") {
        let (tag, after) = named_tag(rest)?;
        let number = number(after.strip_prefix(" is greater than ")?)?;
        (
            tag,
            Test::Items {
                op: Op::Gt,
                number,
                absent: Truth::False,
            },
        )
    } else {
        return None;
    };
    let subject = Subject::Attribute {
        tag,
        index: Index::One,
        at: At::Level,
    };
    Some(Part::Clause(subject, test))
}

/// The subject placed in the item of the condition, where `rest`, what follows it, ends in `in
/// this Sequence Item`, `in this Item` or `in this Item of the <Name> (gggg,eeee)` after a test of
/// presence or absence; the subject and the rest unchanged for any other.
fn this_item<'c>(subject: Subject<'c>, rest: &'c str) -> Option<(Subject<'c>, &'c str)> {
    let Some(at) = rest.rfind(" in this ") else {
        return Some((subject, rest));
    };
    let (head, tail) = (rest.get(..at)?, rest.get(at + " in this ".len()..)?);
    let of = if tail == "Sequence Item" || tail == "Item" {
        None
    } else if let Some((sequence, "")) = tail.strip_prefix("Item of the ").and_then(named_tag) {
        Some(sequence)
    } else {
        return Some((subject, rest));
    };
    let Subject::Attribute {
        tag,
        index: Index::One,
        at: At::Level,
    } = subject
    else {
        return None;
    };
    match test(head)? {
        (Test::Present | Test::Absent, false) => Some((
            Subject::Attribute {
                tag,
                index: Index::One,
                at: At::Here(of),
            },
            head,
        )),
        _ => None,
    }
}

/// Whether `test` of `subject` may mean more than one thing, so that it is not read: "any value
/// is not A", which may mean that one value is not A or that none is; and, within a sequence,
/// whose test holds when it holds on an item, a test that is negative or about absence, which
/// may mean that it holds on every item instead.
fn ambiguous(subject: &Subject<'_>, test: &Test<'_>) -> bool {
    let Subject::Attribute { index, at, .. } = subject else {
        // A name without a tag is read for the one value, at the level, only.
        return false;
    };
    let negative = matches!(test, Test::Values { negated: true, .. });
    let about_absence = matches!(
        test,
        Test::Absent
            | Test::NoValue
            | Test::Values {
                absent: Truth::True,
                ..
            }
            | Test::Items {
                absent: Truth::True,
                ..
            }
    );
    (matches!(index, Index::Any) && negative)
        || (matches!(at, At::Within(_)) && (negative || about_absence))
}

/// The test that `rest`, what follows a subject, is, and whether it is of any of the values.
fn test(rest: &str) -> Option<(Test<'_>, bool)> {
    if let Some((_, test)) = WHOLE_TESTS.iter().find(|(words, _)| *words == rest) {
        return Some((test.clone(), false));
    }
    let (form, list) = TESTS
        .iter()
        .find_map(|&(words, form)| rest.strip_prefix(words).map(|list| (form, list)))?;
    let list = list.strip_prefix("either ").unwrap_or(list);
    Some(match form {
        // A code sequence that "is" a coded entry: an item of it is.
        Form::Values(Truth::Unknown) if literals(list).is_none() => {
            (Test::Codes(codes(list)?), false)
        }
        Form::Values(absent) => (
            Test::Values {
                values: literals(list)?,
                negated: false,
                absent,
            },
            false,
        ),
        Form::NotValues(absent) => (
            Test::Values {
                values: literals(list)?,
                negated: true,
                absent,
            },
            false,
        ),
        Form::AnyValue => (
            Test::Values {
                values: literals(list)?,
                negated: false,
                absent: Truth::Unknown,
            },
            true,
        ),
        Form::Codes => (Test::Codes(codes(list)?), false),
        Form::Compare(op, absent) => (
            Test::Compare {
                op,
                number: number(list)?,
                absent,
            },
            false,
        ),
    })
}

/// A number written as digits, "zero" or "one".
fn number(text: &str) -> Option<i128> {
    match text {
        "zero" => Some(0),
        "one" => Some(1),
        _ if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) => text.parse().ok(),
        _ => None,
    }
}

/// The subject that starts `text`, and what follows it (see the module documentation).
fn subject(text: &str) -> Option<(Subject<'_>, &str)> {
    if let Some(found) = attribute(text) {
        return Some(found);
    }
    let (module, rest) = module(text.strip_prefix("the ").unwrap_or(text))?;
    Some((Subject::Module(module), rest))
}

/// The module `[the] <Name> Module` or section `Section <section>` that starts `text`, and what
/// follows it.
fn module(text: &str) -> Option<(ModuleRef<'_>, &str)> {
    if let Some(rest) = text.strip_prefix("Section ") {
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.'))
            .unwrap_or(rest.len());
        let section = rest.get(..end)?;
        let starts = section
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_uppercase());
        if !starts || section.ends_with('.') || !section.contains('.') {
            return None;
        }
        return Some((ModuleRef::Section(section), rest.get(end..)?));
    }
    let end = text
        .match_indices(" Module")
        .map(|(at, words)| at + words.len())
        .find(|&end| {
            text.get(end..)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
        })?;
    let name = text.get(..end)?;
    let capitalized = name.bytes().next().is_some_and(|b| b.is_ascii_uppercase());
    (capitalized && name.contains(' ') && !name.contains('(') && !name.contains(','))
        .then(|| (ModuleRef::Name(name), text.get(end..).unwrap_or_default()))
}

/// The attribute subject that starts `text`, its values and where it is, and what follows it.
fn attribute(text: &str) -> Option<(Subject<'_>, &str)> {
    let (index, text) = if let Some(rest) = text
        .strip_prefix("the Value of ")
        .or_else(|| text.strip_prefix("Value of "))
    {
        (Index::One, rest)
    } else if let Some(rest) = text
        .strip_prefix("any Value of ")
        .or_else(|| text.strip_prefix("a Value of "))
    {
        (Index::Any, rest)
    } else if let Some((index, rest)) = text
        .strip_prefix("Value ")
        .and_then(|rest| rest.split_once(" of "))
        .and_then(|(number, rest)| Some((value_index(number)?, rest)))
    {
        (Index::Nth(index), rest)
    } else {
        (Index::One, text)
    };
    let Some((tag, mut after)) = named_tag(text).or_else(|| named_tag(text.strip_prefix("the ")?))
    else {
        // Without a tag: the plain name, for the one value, at the level.
        return (index == Index::One)
            .then(|| plain_name(text.strip_prefix("the ").unwrap_or(text)))
            .flatten();
    };
    let mut index = index;
    // "<Name> (gggg,eeee) Value <n> …", "<Name> (gggg,eeee), Value <n> …"
    if index == Index::One
        && let Some(rest) = after
            .strip_prefix(" Value ")
            .or_else(|| after.strip_prefix(", Value "))
    {
        let end = rest.find(' ').unwrap_or(rest.len());
        if let Some(n) = rest.get(..end).and_then(value_index) {
            index = Index::Nth(n);
            after = rest.get(end..)?;
        }
    }
    let (at, after) = place(after)?;
    // "of this Frame" is read for the two attributes that carry the types of a frame, and for
    // one of their values.
    if at == At::Frame
        && !(matches!(index, Index::Nth(_)) && [tags::FRAME_TYPE, tags::IMAGE_TYPE].contains(&tag))
    {
        return None;
    }
    Some((Subject::Attribute { tag, index, at }, after))
}

/// Where the attribute is, by the words that start `text`, what follows its name, and the rest.
fn place(text: &str) -> Option<(At<'_>, &str)> {
    for root in [
        " at the image level",
        " of the SOP Instance including this Module",
    ] {
        if let Some(rest) = text.strip_prefix(root) {
            return Some((At::Root, rest));
        }
    }
    if let Some(rest) = text.strip_prefix(" of this Frame") {
        return Some((At::Frame, rest));
    }
    if let Some(rest) = text
        .strip_prefix(" within the ")
        .or_else(|| text.strip_prefix(" within "))
    {
        let (sequence, rest) = named_tag(rest)?;
        return Some((At::Within(sequence), rest));
    }
    if let Some(rest) = text.strip_prefix(" in the ") {
        let (module, rest) = module(rest)?;
        return Some((At::Module(module), rest));
    }
    Some((At::Level, text))
}

/// The tag of the attribute `<Name> (gggg,eeee)` that starts `text`, and what follows it.
fn named_tag(text: &str) -> Option<(Tag, &str)> {
    // The first " (gggg,eeee)" ends the name, which may hold parentheses of its own ("Image
    // Position (Patient) (0020,0032)").
    let (open, tag) = text.match_indices(" (").find_map(|(open, _)| {
        let tag = parse_tag(text.get(open + 2..open + 11)?)?;
        text.get(open + 11..)?
            .starts_with(')')
            .then_some((open, tag))
    })?;
    let name = text.get(..open)?;
    if crate::dictionary::get(tag).is_none_or(|entry| !names_tag(name, entry.name)) {
        return None;
    }
    Some((tag, text.get(open + 12..)?))
}

/// The attribute `<Name> <test>` that starts `text`, named without its tag, where `<Name>` is
/// the data dictionary's name of an attribute and `<test>` is a test of one of the forms read,
/// to the end of `text`; and what follows it, the test.
///
/// Which attribute it is, is known where the condition is evaluated: the one attribute of the
/// level of that name ([`Subject::Named`]). A text that is not a clause of this form, such as
/// "the Patient is a non-human organism", has no name of the dictionary at its start, or no test
/// after it.
fn plain_name(text: &str) -> Option<(Subject<'_>, &str)> {
    text.match_indices(' ').find_map(|(end, _)| {
        let (name, rest) = (text.get(..end)?, text.get(end..)?);
        (is_dictionary_name(name) && test(rest).is_some()).then_some((Subject::Named(name), rest))
    })
}

/// The tag of the one attribute whose data dictionary name is `name`, as written: `None` where
/// none has it, or more than one, or the attribute is of a repeating group.
fn dictionary_tag(name: &str) -> Option<Tag> {
    let mut found = crate::dictionary::entries()
        .iter()
        .filter(|entry| entry.name == name);
    let entry = found.next()?;
    (found.next().is_none() && !entry.is_repeating()).then_some(entry.tag)
}

/// Whether `name` is the data dictionary's name of an attribute, as written.
fn is_dictionary_name(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::HashSet<&'static str>> =
        std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| {
            crate::dictionary::entries()
                .iter()
                .map(|entry| entry.name)
                .collect()
        })
        .contains(name)
}

/// The words of an attribute's name, in small letters, apart at anything but a letter, a digit
/// or an apostrophe, and between a small letter and a capital: "Multi-Planar" is "multi
/// planar", `GenerationModes` is "generation modes" (a capital after a small letter).
fn name_words(name: &str) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut previous_small = false;
    for c in name.chars() {
        if !(c.is_alphanumeric() || c == '\'') {
            previous_small = false;
            words.push(String::new());
            continue;
        }
        if previous_small && c.is_uppercase() {
            words.push(String::new());
        }
        previous_small = c.is_lowercase();
        if let Some(word) = words.last_mut() {
            word.extend(c.to_lowercase());
        }
    }
    words.retain(|word| !word.is_empty());
    words
}

/// Whether `written`, the name before a tag in a condition, is a name of the attribute whose name
/// in the data dictionary is `dictionary`: [`is_name_of`], and not the dictionary's name of
/// another attribute ("Frame Time (0018,1065)", the tag of Frame Time Vector, is a misprint, Frame
/// Time being another attribute's name).
fn names_tag(written: &str, dictionary: &str) -> bool {
    static KEYS: std::sync::OnceLock<std::collections::HashSet<String>> =
        std::sync::OnceLock::new();
    if written == dictionary {
        return true;
    }
    let key = name_words(written).join(" ");
    is_name_of(written, dictionary)
        && (key == name_words(dictionary).join(" ")
            || !KEYS
                .get_or_init(|| {
                    crate::dictionary::entries()
                        .iter()
                        .map(|entry| name_words(entry.name).join(" "))
                        .collect()
                })
                .contains(&key))
}

/// Whether `written`, the name a condition gives an attribute that it also gives the tag of, is
/// the name of the attribute whose name in the data dictionary is `dictionary`. The tag decides
/// which attribute it is; the name only has to be of the same attribute, so that a tag that is
/// misprinted is not taken. The names of the conditions of PS3.3 differ from the data
/// dictionary's (PS3.6) in these ways, and only these match:
/// - the same words, whatever the case, hyphens and spaces inside a word ("Number Of Beams",
///   "Multi Planar Reconstruction Style" for "Multi-Planar ...", and a word of the dictionary's
///   name that is two words here, "Radiation Generation Modes", or the other way around), and
///   the last word in the singular or the plural ("Scan Option" for "Scan Options");
/// - the dictionary's name followed by the word "Sequence" ("Data Path Assignment Sequence" for
///   "Data Path Assignment"), the dictionary's name having at least two words;
/// - the dictionary's name without some of its words: at least two words, and half of the
///   name, among them its first or its last ("Delivery Type" for "Treatment Delivery Type",
///   "Annotation Generation Type" for "Annotation Group Generation Type");
/// - the same words, four or more, in another order ("Patient's Alternative Death Date in
///   Calendar" for "Patient's Death Date in Alternative Calendar").
///
/// A name with a word the dictionary's has not ("Cornea Measurement Type Code Sequence" for
/// "Cornea Measurement Method Code Sequence"), or a single word of it, is another attribute's.
fn is_name_of(written: &str, dictionary: &str) -> bool {
    if written == dictionary {
        return true;
    }
    words_match(&name_words(written), &name_words(dictionary))
}

/// [`is_name_of`] of the words of the names ([`name_words`]).
fn words_match(written: &[String], dictionary: &[String]) -> bool {
    let (w, d) = (written.len(), dictionary.len());
    // The same words, the last one perhaps in the plural.
    if w == d
        && let (Some((last_w, rest_w)), Some((last_d, rest_d))) =
            (written.split_last(), dictionary.split_last())
        && rest_w == rest_d
        && (last_w == last_d
            || last_w.strip_suffix('s') == Some(last_d.as_str())
            || last_d.strip_suffix('s') == Some(last_w.as_str()))
    {
        return true;
    }
    // The dictionary's name and "Sequence".
    if d >= 2
        && w == d + 1
        && written.last().is_some_and(|word| word == "sequence")
        && written.iter().zip(dictionary).all(|(a, b)| a == b)
    {
        return true;
    }
    // Some words of the dictionary's name, in its order.
    if w >= 2 && w < d && 2 * w >= d {
        let mut rest = dictionary.iter();
        let in_order = written
            .iter()
            .all(|word| rest.by_ref().any(|other| other == word));
        let ends = written.first() == dictionary.first() || written.last() == dictionary.last();
        if in_order && ends {
            return true;
        }
    }
    // The same words of four or more, in another order.
    if w == d && w >= 4 {
        let (mut a, mut b) = (written.to_vec(), dictionary.to_vec());
        a.sort();
        b.sort();
        return a == b;
    }
    false
}

/// The index from 0 of value `number`, a number from 1 without a sign or leading zero.
fn value_index(number: &str) -> Option<usize> {
    if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse::<usize>().ok()?.checked_sub(1)
}

/// A tag written `gggg,eeee` in hexadecimal.
fn parse_tag(text: &str) -> Option<Tag> {
    let (group, element) = text.split_once(',')?;
    let hex = |part: &str| {
        (part.len() == 4 && part.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u16::from_str_radix(part, 16).ok())
            .flatten()
    };
    Some(Tag::new(hex(group)?, hex(element)?))
}

/// Splits `list` at its separators, ", or ", " or " and ", ", into at least one item.
fn items(list: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut rest = list;
    loop {
        let next = [", or ", " or ", ", "]
            .iter()
            .filter_map(|separator| rest.find(separator).map(|at| (at, separator.len())))
            .min_by_key(|&(at, _)| at);
        let Some((at, len)) = next else {
            items.push(rest);
            return items;
        };
        items.push(rest.get(..at).unwrap_or_default());
        rest = rest.get(at + len..).unwrap_or_default();
    }
}

/// The values of `list` (see the module documentation), if each item reads as one.
fn literals(list: &str) -> Option<Vec<Literal<'_>>> {
    items(list).into_iter().map(literal).collect()
}

/// The value `item` is: a code or a UID, optionally in quotes, followed by its meaning in
/// parentheses, or an attribute.
fn literal(item: &str) -> Option<Literal<'_>> {
    if let Some((tag, "")) = named_tag(item) {
        return Some(Literal::Tag(tag));
    }
    let (value, meaning) = match item.split_once(" (") {
        Some((value, meaning)) => (value, Some(meaning)),
        None => (item, None),
    };
    if meaning.is_some_and(|meaning| !meaning.ends_with(')') || meaning.contains('(')) {
        return None;
    }
    match value
        .strip_prefix('"')
        .and_then(|quoted| quoted.strip_suffix('"'))
    {
        Some(quoted) if is_uid(quoted) => Some(Literal::Uid(quoted)),
        Some(quoted) => is_code(quoted).then_some(Literal::Code(quoted)),
        None => is_code(value).then_some(Literal::Code(value)),
    }
}

/// The coded entries of `list`, each `PS3.16 DCM_<code>` or `(<code>, <scheme>, "<meaning>")`,
/// as a Code Value and a Coding Scheme Designator.
fn codes(list: &str) -> Option<Vec<(&str, &str)>> {
    let mut codes = Vec::new();
    let mut rest = list;
    loop {
        let (code, after) = if let Some(after) = rest.strip_prefix("PS3.16 DCM_") {
            let end = after
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(after.len());
            ((after.get(..end)?, "DCM"), after.get(end..)?)
        } else {
            let after = rest.strip_prefix('(')?;
            let end = after.find("\")")?;
            let mut parts = after.get(..end)?.splitn(3, ", ");
            let (value, scheme, meaning) = (parts.next()?, parts.next()?, parts.next()?);
            if !meaning.starts_with('"') {
                return None;
            }
            ((value, scheme), after.get(end + 2..)?)
        };
        let (value, scheme) = code;
        if value.is_empty() || value.contains(' ') || !is_code(scheme) {
            return None;
        }
        codes.push(code);
        let after = after.trim_start_matches(' ');
        if after.is_empty() {
            return Some(codes);
        }
        rest = after
            .strip_prefix(", or ")
            .or_else(|| after.strip_prefix("or "))
            .or_else(|| after.strip_prefix(", "))?;
    }
}

/// Whether `value` reads as one code: capital letters, digits and `_`, in words a single space
/// apart.
fn is_code(value: &str) -> bool {
    !value.is_empty()
        && value.split(' ').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
}

/// Whether `value` reads as a UID: components of digits, at least two, a dot apart (PS3.5 §9.1).
fn is_uid(value: &str) -> bool {
    value.contains('.')
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// A value of an attribute, as the value tests see it.
#[derive(Debug, Clone, Copy)]
enum Value<'v> {
    /// A code.
    Code(&'v str),
    /// A UID.
    Uid(&'v str),
    /// A number.
    Number(Number),
    /// A tag.
    Tag(Tag),
    /// A value that is not known to be any of those.
    Unknown,
}

/// A number of an attribute.
#[derive(Debug, Clone, Copy)]
enum Number {
    /// An integer.
    Integer(i128),
    /// A floating-point number.
    Float(f64),
}

/// The values of an attribute that a test is of.
enum Chosen<'v> {
    /// These, at least one.
    Values(Vec<Value<'v>>),
    /// No value.
    None,
    /// Not known.
    Unknown,
}

/// The values `index` of `element` (see the module documentation).
fn chosen<'v>(element: &'v DataElement<'_>, index: Index) -> Chosen<'v> {
    let Some(values) = values(element) else {
        return Chosen::Unknown;
    };
    let one = |value: Option<Option<Value<'v>>>| match value {
        Some(Some(value)) => Chosen::Values(vec![value]),
        Some(None) | None => Chosen::None,
    };
    match index {
        Index::One => match values.as_slice() {
            [] => Chosen::None,
            [value] => one(Some(*value)),
            _ => Chosen::Unknown,
        },
        Index::Nth(n) => one(values.get(n).copied()),
        Index::Any => {
            let values: Vec<Value<'v>> = values.into_iter().flatten().collect();
            if values.is_empty() {
                Chosen::None
            } else {
                Chosen::Values(values)
            }
        }
    }
}

/// The values of `element`, each `None` when empty, or `None` when they are not known.
fn values<'v>(element: &'v DataElement<'_>) -> Option<Vec<Option<Value<'v>>>> {
    /// Each of `numbers` as an integer.
    fn integers<T: Copy + Into<i128>>(numbers: &[T]) -> Vec<Option<Value<'static>>> {
        numbers
            .iter()
            .map(|&n| Some(Value::Number(Number::Integer(n.into()))))
            .collect()
    }
    /// Each of `numbers` as a floating-point number.
    fn floats<T: Copy + Into<f64>>(numbers: &[T]) -> Vec<Option<Value<'static>>> {
        numbers
            .iter()
            .map(|&n| Some(Value::Number(Number::Float(n.into()))))
            .collect()
    }
    if element.items().is_some() {
        return None;
    }
    let vr = element.vr;
    match vr {
        Vr::Us => element.as_u16s().ok().map(|n| integers(&n)),
        Vr::Ss => element.as_i16s().ok().map(|n| integers(&n)),
        Vr::Ul => element.as_u32s().ok().map(|n| integers(&n)),
        Vr::Sl => element.as_i32s().ok().map(|n| integers(&n)),
        Vr::Uv => element.as_u64s().ok().map(|n| integers(&n)),
        Vr::Sv => element.as_i64s().ok().map(|n| integers(&n)),
        Vr::Fl => element.as_f32s().ok().map(|n| floats(&n)),
        Vr::Fd => element.as_f64s().ok().map(|n| floats(&n)),
        Vr::At => element
            .as_tags()
            .ok()
            .map(|tags| tags.into_iter().map(|tag| Some(Value::Tag(tag))).collect()),
        _ if vr.repertoire() == CharacterRepertoire::NotApplicable => None,
        _ => {
            let values = split_values(vr, element.value_bytes()?)?;
            Some(
                values
                    .into_iter()
                    .map(|value| text_value(vr, value))
                    .collect(),
            )
        }
    }
}

/// One value of a character string VR `vr`, `None` when empty.
fn text_value(vr: Vr, value: &[u8]) -> Option<Value<'_>> {
    let start = value.iter().position(|&b| b != b' ').unwrap_or(value.len());
    let text = value
        .get(start..)
        .and_then(|text| std::str::from_utf8(text).ok());
    match (vr, text) {
        (_, Some("")) => None,
        (Vr::Is, Some(text)) => Some(
            parse_integer_string(text)
                .map_or(Value::Unknown, |n| Value::Number(Number::Integer(n.into()))),
        ),
        (Vr::Ds, Some(text)) => Some(
            parse_decimal_string(text).map_or(Value::Unknown, |n| Value::Number(Number::Float(n))),
        ),
        (Vr::Ui, Some(uid)) => Some(Value::Uid(uid)),
        (_, Some(code)) if is_code(code) => Some(Value::Code(code)),
        // Not a code (NUL padding, small letters, an escape): what it means is not known.
        _ => Some(Value::Unknown),
    }
}

impl Value<'_> {
    /// Whether the value is one of `literals`.
    fn is_one_of(self, literals: &[Literal<'_>]) -> Truth {
        literals
            .iter()
            .fold(Truth::False, |truth, literal| truth.or(self.is(*literal)))
    }

    /// Whether the value is `literal`: unknown for values of different kinds.
    fn is(self, literal: Literal<'_>) -> Truth {
        match (self, literal) {
            (Self::Code(code), Literal::Code(other)) => (code == other).into(),
            (Self::Uid(uid), Literal::Uid(other)) => (uid == other).into(),
            (Self::Tag(tag), Literal::Tag(other)) => (tag == other).into(),
            (Self::Number(_), Literal::Code(code)) => {
                number(code).map_or(Truth::Unknown, |n| self.compare(Op::Eq, n))
            }
            _ => Truth::Unknown,
        }
    }

    /// Whether the value is a number that compares with `number` by `op`.
    fn compare(self, op: Op, number: i128) -> Truth {
        use std::cmp::Ordering;
        // The numbers of the conditions are small: exact as floating-point numbers.
        #[allow(clippy::cast_precision_loss)]
        let float = number as f64;
        let ordering = match self {
            Self::Number(Number::Integer(n)) => Some(n.cmp(&number)),
            Self::Number(Number::Float(n)) => n.partial_cmp(&float),
            _ => None,
        };
        ordering.map_or(Truth::Unknown, |ordering| {
            match op {
                Op::Eq => ordering == Ordering::Equal,
                Op::Ne => ordering != Ordering::Equal,
                Op::Gt => ordering == Ordering::Greater,
                Op::Lt => ordering == Ordering::Less,
            }
            .into()
        })
    }
}

/// Whether the present `element` has a value: a sequence with an item, a character string of
/// more than padding, any other value of non-zero length (unread or not).
fn has_value(element: &DataElement<'_>) -> Truth {
    if let Some(items) = element.items() {
        return (!items.is_empty()).into();
    }
    if element.value_len() == 0 {
        return Truth::False;
    }
    if element.vr.repertoire() == CharacterRepertoire::NotApplicable {
        return Truth::True;
    }
    match element
        .value_bytes()
        .and_then(|bytes| split_values(element.vr, bytes))
    {
        Some(values) => (!values.is_empty()).into(),
        None => Truth::Unknown,
    }
}

/// Whether an item of the code sequence `tag` of `dataset` has one of `codes`.
fn contains(dataset: &Dataset<'_>, tag: Tag, codes: &[(&str, &str)]) -> Truth {
    let Some(items) = dataset.get(tag).and_then(DataElement::items) else {
        return Truth::Unknown;
    };
    let mut known = true;
    for item in items {
        match (
            text(item, tags::CODE_VALUE),
            text(item, tags::CODING_SCHEME_DESIGNATOR),
        ) {
            (Some(value), Some(scheme)) => {
                if codes.contains(&(value, scheme)) {
                    return Truth::True;
                }
            }
            _ => known = false,
        }
    }
    if known { Truth::False } else { Truth::Unknown }
}

/// The one value of the text element `tag` of `item`, without its leading and trailing spaces,
/// if it has one.
fn text<'v>(item: &'v Dataset<'_>, tag: Tag) -> Option<&'v str> {
    let element = item.get(tag)?;
    if element.vr.repertoire() == CharacterRepertoire::NotApplicable {
        return None;
    }
    let values = split_values(element.vr, element.value_bytes()?)?;
    let [one] = values.as_slice() else {
        return None;
    };
    let one = std::str::from_utf8(one).ok()?.trim_matches(' ');
    (!one.is_empty()).then_some(one)
}

#[cfg(test)]
mod tests {
    use crate::core::Vr;
    use crate::object::DataElement;

    use super::*;

    /// A data set of the text elements `elements`.
    fn dataset(elements: &[(Tag, Vr, &[u8])]) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        for &(tag, vr, value) in elements {
            dataset.insert(DataElement::bytes(tag, vr, value.to_vec()));
        }
        dataset
    }

    /// A code sequence `tag` of one item per code, each a Code Value and a Coding Scheme
    /// Designator.
    fn coded(tag: Tag, codes: &[(&str, &str)]) -> Dataset<'static> {
        let items = codes
            .iter()
            .map(|&(value, scheme)| {
                dataset(&[
                    (tags::CODE_VALUE, Vr::Sh, value.as_bytes()),
                    (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, scheme.as_bytes()),
                ])
            })
            .collect();
        let mut dataset = Dataset::new();
        dataset.insert(DataElement::sequence(tag, items));
        dataset
    }

    #[test]
    fn what_may_be_unread_is_cut_short() {
        // Covers: REQ-VAL-0003
        let evaluate_marked = |condition, mut set: Dataset<'static>, from| {
            set.set_unread_from(Some(from));
            evaluate(condition, &set)
        };
        let present = "Required if Modality (0008,0060) is present.";
        let empty = Dataset::new();
        assert_eq!(evaluate(present, &empty), Truth::False);
        for (from, expected) in [
            (tags::MODALITY, Truth::CutShort),
            (tags::SOP_CLASS_UID, Truth::CutShort),
            (tags::PATIENT_NAME, Truth::False),
        ] {
            assert_eq!(evaluate_marked(present, empty.clone(), from), expected);
        }
        // Held: read whole, as it is no sequence.
        let ct = dataset(&[(tags::MODALITY, Vr::Cs, b"CT")]);
        assert_eq!(evaluate_marked(present, ct, tags::MODALITY), Truth::True);
    }

    #[test]
    fn a_sequence_read_in_part_tells_what_more_items_cannot_change() {
        // Covers: REQ-VAL-0003
        let tag = tags::PRESCRIPTION_OVERVIEW_SEQUENCE;
        let of = |count: usize, mark: bool| {
            let mut set = Dataset::new();
            set.insert(DataElement::sequence(tag, vec![Dataset::new(); count]));
            set.set_unread_from(mark.then_some(tag));
            set
        };
        let more = "Required if Prescription Overview Sequence (300C,0114) has more than one \
                    Item.";
        assert_eq!(evaluate(more, &of(1, false)), Truth::False);
        assert_eq!(evaluate(more, &of(1, true)), Truth::CutShort);
        assert_eq!(evaluate(more, &of(2, true)), Truth::True);
        // The number of items by each operator, known once no more items can change it.
        let count = |op, held, number| {
            let set = of(held, true);
            let absent = Truth::Unknown;
            Test::Items { op, number, absent }.evaluate(&set, tag, Index::One, false)
        };
        assert_eq!(count(Op::Eq, 1, 1), Truth::CutShort);
        assert_eq!(count(Op::Eq, 2, 1), Truth::False);
        assert_eq!(count(Op::Ne, 1, 1), Truth::CutShort);
        assert_eq!(count(Op::Ne, 2, 1), Truth::True);
        assert_eq!(count(Op::Gt, 0, 0), Truth::CutShort);
        assert_eq!(count(Op::Lt, 1, 2), Truth::CutShort);
        assert_eq!(count(Op::Lt, 2, 2), Truth::False);
        // Whether it has an item, and whether it is there.
        for (test, none, one) in [
            (
                Test::HasValue { negated: false },
                Truth::CutShort,
                Truth::True,
            ),
            (Test::NoValue, Truth::CutShort, Truth::False),
            (Test::Present, Truth::True, Truth::True),
            (Test::Absent, Truth::False, Truth::False),
        ] {
            let on = |count| test.evaluate(&of(count, true), tag, Index::One, false);
            assert_eq!((on(0), on(1)), (none, one), "{test:?}");
        }
        // A code among those read is there, and one that is not may be unread.
        let mut set = coded(tags::VIEW_CODE_SEQUENCE, &[("A", "99ACME")]);
        set.set_unread_from(Some(tags::VIEW_CODE_SEQUENCE));
        let code = |code| {
            Test::Codes(vec![(code, "99ACME")]).evaluate(
                &set,
                tags::VIEW_CODE_SEQUENCE,
                Index::One,
                false,
            )
        };
        assert_eq!((code("A"), code("B")), (Truth::True, Truth::CutShort));
    }

    #[test]
    fn the_items_of_a_sequence_read_in_part_may_not_be_all() {
        // Covers: REQ-VAL-0003
        let sequence = tags::CONTROL_POINT_SEQUENCE;
        let angle = |value: &[u8]| dataset(&[(tags::GANTRY_ANGLE, Vr::Ds, value)]);
        let first = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                     Angle changes during Beam.";
        let last = "Required for all but the last Item in this Sequence and for the last Item if \
                    Depth Value Averaging Flag (300A,0093) has a Value of NO.";
        let on = |condition, items: &[Dataset<'static>], partial, index| {
            let items = SequenceItems::new(items, partial);
            in_sequence(condition, &items, index, sequence, None)
        };
        let same = [angle(b"10"), angle(b"10")];
        assert_eq!(on(first, &same, false, 1), Truth::False);
        assert_eq!(on(first, &same, true, 1), Truth::CutShort, "a later change");
        let changed = [angle(b"10"), angle(b"20")];
        assert_eq!(on(first, &changed, true, 1), Truth::True);
        // The last item, cut short before the angle.
        let mut cut = [angle(b"10"), Dataset::new()];
        assert_eq!(on(first, &cut, false, 1), Truth::False);
        cut[1].set_unread_from(Some(tags::GANTRY_ANGLE));
        assert_eq!(on(first, &cut, false, 1), Truth::CutShort);
        // Of the items read, only the last may or may not be the last.
        assert_eq!(on(last, &same, true, 0), Truth::True);
        assert_eq!(on(last, &same, false, 1), Truth::Unknown, "by its flag");
        let no = [dataset(&[(
            tags::DEPTH_VALUE_AVERAGING_FLAG,
            Vr::Cs,
            b"YES ",
        )])];
        assert_eq!(on(last, &no, false, 0), Truth::False);
        assert_eq!(on(last, &no, true, 0), Truth::CutShort);
    }

    #[test]
    fn cut_short_is_not_known_but_says_why() {
        // Covers: REQ-VAL-0003
        let (yes, no) = (Truth::True, Truth::False);
        let (unknown, cut) = (Truth::Unknown, Truth::CutShort);
        assert_eq!(
            (cut.and(no), cut.and(yes), cut.and(unknown)),
            (no, cut, cut)
        );
        assert_eq!((cut.or(no), cut.or(yes), cut.or(unknown)), (cut, yes, cut));
        assert_eq!((unknown.and(cut), unknown.or(cut), !cut), (cut, cut, cut));
    }

    const CODE: &str = "if and only if Value Type (0040,A040) is CODE.";

    #[test]
    fn value_type_conditions_compare_the_value() {
        let code = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"CODE")]);
        let num = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"NUM ")]);
        assert_eq!(evaluate(CODE, &code), Truth::True);
        assert_eq!(evaluate(CODE, &num), Truth::False);
        assert_eq!(
            evaluate(CODE, &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b" CODE ")])),
            Truth::True,
            "padding and leading spaces of a code are insignificant"
        );
        assert_eq!(
            evaluate(
                "if and only if Value Type (0040,A040) is SCOORD3D.",
                &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"SCOORD3D")])
            ),
            Truth::True
        );
        assert_eq!(
            evaluate(
                "if and only if Value Type (0040,A040) is SCOORD.",
                &dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"SCOORD3D")])
            ),
            Truth::False
        );
    }

    #[test]
    fn an_absent_or_unreadable_value_is_unknown() {
        assert_eq!(evaluate(CODE, &Dataset::new()), Truth::Unknown);
        let two = dataset(&[(tags::VALUE_TYPE, Vr::Cs, b"CODE\\NUM")]);
        assert_eq!(evaluate(CODE, &two), Truth::Unknown, "two values");
        let binary = dataset(&[(tags::VALUE_TYPE, Vr::Ob, b"CODE")]);
        assert_eq!(evaluate(CODE, &binary), Truth::Unknown, "no text VR");
        let mut sequence = Dataset::new();
        sequence.insert(DataElement::sequence(tags::VALUE_TYPE, Vec::new()));
        assert_eq!(evaluate(CODE, &sequence), Truth::Unknown, "a sequence");
        // Present without a value: not CODE.
        for empty in [&b""[..], b"  "] {
            let empty = dataset(&[(tags::VALUE_TYPE, Vr::Cs, empty)]);
            assert_eq!(evaluate(CODE, &empty), Truth::False);
        }
        // A value that is no code says nothing either way.
        for value in [&b"CODE\0"[..], b"code", b"CO-DE", b"\x1b(BCODE", b"CODE  X"] {
            let odd = dataset(&[(tags::VALUE_TYPE, Vr::Cs, value)]);
            assert_eq!(evaluate(CODE, &odd), Truth::Unknown, "{value:?}");
        }
    }

    #[test]
    fn equals_conditions_compare_the_value() {
        let fill = "Required if Graphic Filled (0070,0024) equals Y.";
        let filled = |value: &[u8]| dataset(&[(tags::GRAPHIC_FILLED, Vr::Cs, value)]);
        assert_eq!(evaluate(fill, &filled(b"Y ")), Truth::True);
        assert_eq!(evaluate(fill, &filled(b"N ")), Truth::False);
        assert_eq!(evaluate(fill, &Dataset::new()), Truth::Unknown);
        for (condition, value, truth) in [
            (
                "Include if Graphic Filled (0070,0024) is Y.",
                &b"Y"[..],
                Truth::True,
            ),
            ("if Graphic Filled (0070,0024) is Y.", b"N", Truth::False),
            // The module conditions of the IOD tables end without a period.
            (
                "Required if Graphic Filled (0070,0024) equals Y",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) has a Value of Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) has the Value Y.",
                b"N",
                Truth::False,
            ),
            (
                "Required if Graphic Filled (0070,0024) has Value Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) Value is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if the Value of Graphic Filled (0070,0024) is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required only if Graphic Filled (0070,0024) is Y.",
                b"Y",
                Truth::True,
            ),
            (
                "Required if Graphic Filled (0070,0024) is \"Y\".",
                b"Y",
                Truth::True,
            ),
        ] {
            assert_eq!(evaluate(condition, &filled(value)), truth, "{condition}");
        }
    }

    #[test]
    fn a_list_of_values_holds_for_any_of_them() {
        let condition = "Required if Scan Mode (300A,0308) is MODULATED or MODULATED_SPEC.";
        let mode = |value: &[u8]| dataset(&[(tags::SCAN_MODE, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &mode(b"MODULATED ")), Truth::True);
        assert_eq!(evaluate(condition, &mode(b"MODULATED_SPEC")), Truth::True);
        assert_eq!(evaluate(condition, &mode(b"UNIFORM ")), Truth::False);
        assert_eq!(evaluate(condition, &mode(b"MODULATED_")), Truth::False);
        let three = "Required if Image Type (0008,0008) Value 3 is TOMO, GATED TOMO, RECON TOMO or \
                     RECON GATED TOMO";
        let image_type = |value: &[u8]| dataset(&[(tags::IMAGE_TYPE, Vr::Cs, value)]);
        for (value, truth) in [
            (&b"ORIGINAL\\PRIMARY\\GATED TOMO"[..], Truth::True),
            (b"ORIGINAL\\PRIMARY\\RECON TOMO\\X", Truth::True),
            (b"ORIGINAL\\PRIMARY\\GATED", Truth::False),
            (b"ORIGINAL\\PRIMARY", Truth::False),
            (b"ORIGINAL\\PRIMARY\\recon tomo", Truth::Unknown),
        ] {
            assert_eq!(evaluate(three, &image_type(value)), truth, "{value:?}");
        }
        for condition in [
            "Required if Image Type (0008,0008) Value 1 is ORIGINAL, DERIVED, or MIXED.",
            "Required if Value 1 of Image Type (0008,0008) is ORIGINAL or MIXED.",
            "Required if Image Type (0008,0008), Value 1 is ORIGINAL or MIXED.",
            "Required if the Image Type (0008,0008) Value 1 is ORIGINAL or MIXED.",
        ] {
            assert_eq!(
                evaluate(condition, &image_type(b"MIXED\\PRIMARY")),
                Truth::True,
                "{condition}"
            );
            assert_eq!(
                evaluate(condition, &image_type(b"DERIVATIVE\\PRIMARY")),
                Truth::False,
                "{condition}"
            );
        }
    }

    #[test]
    fn negated_conditions_hold_for_any_other_value() {
        let condition = "Required if Photometric Interpretation (0028,0004) is not MONOCHROME2";
        let photometric =
            |value: &[u8]| dataset(&[(tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &photometric(b"RGB ")), Truth::True);
        assert_eq!(
            evaluate(condition, &photometric(b"MONOCHROME2 ")),
            Truth::False
        );
        assert_eq!(
            evaluate(condition, &photometric(b"")),
            Truth::True,
            "no value"
        );
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        let list = "Required if Graphic Type (0070,0023) is not CIRCLE or ELLIPSE.";
        let graphic = |value: &[u8]| dataset(&[(tags::GRAPHIC_TYPE, Vr::Cs, value)]);
        assert_eq!(evaluate(list, &graphic(b"POINT ")), Truth::True);
        assert_eq!(evaluate(list, &graphic(b"ELLIPSE ")), Truth::False);
        let shadow = "Required if Shadow Style (0070,0244) Value is not OFF.";
        let style = |value: &[u8]| dataset(&[(tags::SHADOW_STYLE, Vr::Cs, value)]);
        assert_eq!(evaluate(shadow, &style(b"NORMAL")), Truth::True);
        assert_eq!(evaluate(shadow, &style(b"OFF ")), Truth::False);
    }

    #[test]
    fn presence_conditions_read_the_presence() {
        let present = "Required if Concatenation UID (0020,9161) is present.";
        let absent = "Required if Exposure in mAs (0018,9332) is not present. May be present \
                      otherwise.";
        let uid = dataset(&[(tags::CONCATENATION_UID, Vr::Ui, b"1.2.3\0")]);
        let empty = dataset(&[(tags::CONCATENATION_UID, Vr::Ui, b"")]);
        assert_eq!(evaluate(present, &uid), Truth::True);
        assert_eq!(evaluate(present, &empty), Truth::True, "present, if empty");
        assert_eq!(evaluate(present, &Dataset::new()), Truth::False);
        let exposure = dataset(&[(tags::EXPOSURE_INM_AS, Vr::Fd, &[0; 8])]);
        assert_eq!(evaluate(absent, &exposure), Truth::False);
        assert_eq!(evaluate(absent, &Dataset::new()), Truth::True);
        assert_eq!(
            evaluate(
                "Required if Exposure in mAs (0018,9332) is absent.",
                &Dataset::new()
            ),
            Truth::True
        );
        assert!(read(absent).is_some_and(|c| c.otherwise == Otherwise::MayBePresent));
        assert!(read(present).is_some_and(|c| c.otherwise == Otherwise::NotPresent));
    }

    #[test]
    fn present_with_a_value_is_false_when_absent() {
        let user = "Required if Treatment Record Content Origin (300A,0709) is present and has \
                    Value USER";
        let origin =
            |value: &[u8]| dataset(&[(tags::TREATMENT_RECORD_CONTENT_ORIGIN, Vr::Cs, value)]);
        assert_eq!(evaluate(user, &origin(b"USER")), Truth::True);
        assert_eq!(evaluate(user, &origin(b"DEVICE")), Truth::False);
        assert_eq!(evaluate(user, &Dataset::new()), Truth::False);
        let device = "Required if Treatment Record Content Origin (300A,0709) is absent, or is \
                      present and has Value DEVICE or SIMULATION";
        assert_eq!(evaluate(device, &origin(b"USER")), Truth::False);
        assert_eq!(evaluate(device, &origin(b"SIMULATION")), Truth::True);
        assert_eq!(evaluate(device, &Dataset::new()), Truth::True);
        let flag = "Required if Compensator Surface Representation Flag (300A,02EC) is absent or \
                    has the Value NO.";
        let surface = |value: &[u8]| {
            dataset(&[(tags::COMPENSATOR_SURFACE_REPRESENTATION_FLAG, Vr::Cs, value)])
        };
        assert_eq!(evaluate(flag, &surface(b"NO")), Truth::True);
        assert_eq!(evaluate(flag, &surface(b"YES ")), Truth::False);
        assert_eq!(evaluate(flag, &Dataset::new()), Truth::True);
        let with = "Required if Dimension Organization Type (0020,9311) is present with a Value of \
                    TILED_FULL. May be present otherwise.";
        assert_eq!(evaluate(with, &Dataset::new()), Truth::False);
        assert_eq!(
            evaluate(
                with,
                &dataset(&[(tags::DIMENSION_ORGANIZATION_TYPE, Vr::Cs, b"TILED_FULL")])
            ),
            Truth::True
        );
    }

    #[test]
    fn coded_entry_conditions_read_the_items() {
        // PS3.3 Table C.8.28.2-1.
        let map_type = tags::OPHTHALMIC_THICKNESS_MAP_TYPE_CODE_SEQUENCE;
        let condition = "Required if Ophthalmic Thickness Map Type Code Sequence (0022,1436) \
                         contains an Item of Coded Entry Value PS3.16 DCM_111931. May be present \
                         otherwise.";
        assert_eq!(
            evaluate(condition, &coded(map_type, &[("111931", "DCM")])),
            Truth::True
        );
        assert_eq!(
            evaluate(
                condition,
                &coded(map_type, &[("111930", "DCM"), ("111931", "DCM ")])
            ),
            Truth::True
        );
        assert_eq!(
            evaluate(condition, &coded(map_type, &[("111931", "SCT")])),
            Truth::False
        );
        assert_eq!(evaluate(condition, &coded(map_type, &[])), Truth::False);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        // An item whose code is not known, as one without a Code Value.
        let mut unknown = Dataset::new();
        unknown.insert(DataElement::sequence(
            map_type,
            vec![
                dataset(&[
                    (tags::CODE_VALUE, Vr::Sh, b"111930"),
                    (tags::CODING_SCHEME_DESIGNATOR, Vr::Sh, b"DCM"),
                ]),
                dataset(&[(tags::LONG_CODE_VALUE, Vr::Uc, b"111931")]),
            ],
        ));
        assert_eq!(evaluate(condition, &unknown), Truth::Unknown);

        let two = "Include if Ophthalmic Thickness Map Type Code Sequence (0022,1436) contains an \
                   Item of Coded Entry Value PS3.16 DCM_111930 or PS3.16 DCM_111932. May be \
                   present otherwise.";
        assert_eq!(
            evaluate(two, &coded(map_type, &[("111932", "DCM")])),
            Truth::True
        );
        let device = tags::ACQUISITION_DEVICE_TYPE_CODE_SEQUENCE;
        let sct = "Required if Acquisition Device Type Code Sequence (0022,0015) contains an Item \
                   with the value (392012008, SCT, \"Optical Coherence Tomography Scanner\") . \
                   May be present otherwise.";
        assert_eq!(
            evaluate(sct, &coded(device, &[("392012008", "SCT")])),
            Truth::True
        );
        assert_eq!(
            evaluate(sct, &coded(device, &[("392012008", "DCM")])),
            Truth::False
        );
    }

    #[test]
    fn the_by_value_condition_reads_referenced_content_item_identifier() {
        let by_value = dataset(&[(tags::RELATIONSHIP_TYPE, Vr::Cs, b"CONTAINS")]);
        let by_reference = dataset(&[
            (tags::RELATIONSHIP_TYPE, Vr::Cs, b"INFERRED FROM "),
            (
                tags::REFERENCED_CONTENT_ITEM_IDENTIFIER,
                Vr::Ul,
                &[1, 0, 0, 0],
            ),
        ]);
        assert_eq!(evaluate(BY_VALUE, &by_value), Truth::True);
        assert_eq!(evaluate(BY_VALUE, &by_reference), Truth::False);
    }

    #[test]
    fn the_stow_rs_condition_holds_by_policy() {
        assert_eq!(evaluate(NOT_STOW_RS_METADATA, &Dataset::new()), Truth::True);
        assert_eq!(
            read(NOT_STOW_RS_METADATA).map(|c| c.expression),
            Some(Expression::Always)
        );
    }

    #[test]
    fn kleene_logic_joins_truths() {
        use Truth::{False, True, Unknown};
        for (a, b, and, or) in [
            (True, True, True, True),
            (True, False, False, True),
            (True, Unknown, Unknown, True),
            (False, False, False, False),
            (False, Unknown, False, Unknown),
            (Unknown, Unknown, Unknown, Unknown),
        ] {
            assert_eq!(a.and(b), and, "{a:?} and {b:?}");
            assert_eq!(b.and(a), and, "{b:?} and {a:?}");
            assert_eq!(a.or(b), or, "{a:?} or {b:?}");
            assert_eq!(b.or(a), or, "{b:?} or {a:?}");
        }
        assert_eq!(!True, False);
        assert_eq!(!False, True);
        assert_eq!(!Unknown, Unknown);
    }

    #[test]
    fn clauses_joined_by_and_all_hold() {
        // PS3.3 Table C.8.8.26-1 (an item of Recorded Channel Sequence's module): the value list
        // has its own "or".
        let condition = "Required if Recorded Channel Sequence (3008,0130) is present and Brachy \
                         Treatment Type (300A,0202) is not MANUAL or PDR.";
        let mut hdr = dataset(&[(tags::BRACHY_TREATMENT_TYPE, Vr::Cs, b"HDR ")]);
        hdr.insert(DataElement::sequence(
            tags::RECORDED_CHANNEL_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(condition, &hdr), Truth::True);
        let mut pdr = hdr.clone();
        pdr.insert(DataElement::bytes(
            tags::BRACHY_TREATMENT_TYPE,
            Vr::Cs,
            b"PDR ".to_vec(),
        ));
        assert_eq!(evaluate(condition, &pdr), Truth::False);
        let manual = dataset(&[(tags::BRACHY_TREATMENT_TYPE, Vr::Cs, b"MANUAL")]);
        assert_eq!(evaluate(condition, &manual), Truth::False, "no sequence");
        // False and unknown is false; true and unknown is unknown.
        let no_type = dataset(&[]);
        assert_eq!(evaluate(condition, &no_type), Truth::False);
        let mut unknown = Dataset::new();
        unknown.insert(DataElement::sequence(
            tags::RECORDED_CHANNEL_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(condition, &unknown), Truth::Unknown);
    }

    #[test]
    fn clauses_joined_by_or_hold_if_one_does() {
        let condition = "Required if Photometric Interpretation (0028,0004) is not MONOCHROME2, or \
                         if Palette Color Lookup Table Sequence (0048,0120) is present.";
        let photometric =
            |value: &[u8]| dataset(&[(tags::PHOTOMETRIC_INTERPRETATION, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &photometric(b"RGB ")), Truth::True);
        assert_eq!(
            evaluate(condition, &photometric(b"MONOCHROME2 ")),
            Truth::False
        );
        // True or unknown is true; false or unknown is unknown.
        let mut palette = Dataset::new();
        palette.insert(DataElement::sequence(
            tags::PALETTE_COLOR_LOOKUP_TABLE_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(condition, &palette), Truth::True);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);

        let two = "Required if Sequence Variant (0018,0021) is SK or if Scanning Sequence \
                   (0018,0020) is not EP. May be present otherwise.";
        let mr = dataset(&[
            (tags::SEQUENCE_VARIANT, Vr::Cs, b"NONE"),
            (tags::SCANNING_SEQUENCE, Vr::Cs, b"EP"),
        ]);
        assert_eq!(evaluate(two, &mr), Truth::False);
        assert!(read(two).is_some_and(|c| c.otherwise == Otherwise::MayBePresent));
    }

    #[test]
    fn subjects_share_the_test_after_them() {
        let both = "Required if Bounding Box Top Left Hand Corner (0070,0010) and Bounding Box \
                    Bottom Right Hand Corner (0070,0011) are not present. May be present \
                    otherwise.";
        let either = "Required if Bounding Box Top Left Hand Corner (0070,0010) or Bounding Box \
                      Bottom Right Hand Corner (0070,0011) is present.";
        let corner = dataset(&[(tags::BOUNDING_BOX_TOP_LEFT_HAND_CORNER, Vr::Fl, &[0; 8])]);
        assert_eq!(evaluate(both, &Dataset::new()), Truth::True);
        assert_eq!(evaluate(both, &corner), Truth::False);
        assert_eq!(evaluate(either, &Dataset::new()), Truth::False);
        assert_eq!(evaluate(either, &corner), Truth::True);
        // A list with commas, and "either".
        let three = "Required if Referenced Image Sequence (0008,1140), Referenced Stereometric \
                     Instance Sequence (0008,1134), and Referenced Instance Sequence (0008,114A) \
                     are not present.";
        assert_eq!(evaluate(three, &Dataset::new()), Truth::True);
        let mut one = Dataset::new();
        one.insert(DataElement::sequence(
            tags::REFERENCED_INSTANCE_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(three, &one), Truth::False);
        let either = "Required if either Exposure Time (0018,1150) or X-Ray Tube Current \
                      (0018,1151) are not present. May be present otherwise.";
        let exposure = dataset(&[(tags::EXPOSURE_TIME, Vr::Is, b"10")]);
        assert_eq!(evaluate(either, &exposure), Truth::True);
        let both = dataset(&[
            (tags::EXPOSURE_TIME, Vr::Is, b"10"),
            (tags::X_RAY_TUBE_CURRENT, Vr::Is, b"2 "),
        ]);
        assert_eq!(evaluate(either, &both), Truth::False);
        // Then a clause of its own.
        let temporal = "Required if Temporal Range Type (0040,A130) is present, and if Referenced \
                        Sample Positions (0040,A132) and Referenced DateTime (0040,A13A) are not \
                        present.";
        let range = dataset(&[(tags::TEMPORAL_RANGE_TYPE, Vr::Cs, b"POINT ")]);
        assert_eq!(evaluate(temporal, &range), Truth::True);
        assert_eq!(evaluate(temporal, &Dataset::new()), Truth::False);
    }

    #[test]
    fn subjects_joined_by_or_share_a_negated_test_as_none_of_them() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.7-5a, Laterality (0020,0060): none of the three alternatives is there.
        let laterality = "Required if the body part examined is a paired structure and Image \
                          Laterality (0020,0062) or Frame Laterality (0020,9072) or Measurement \
                          Laterality (0024,0113) are not present.";
        assert_eq!(evaluate(laterality, &Dataset::new()), Truth::Unknown);
        for tag in [
            tags::IMAGE_LATERALITY,
            tags::FRAME_LATERALITY,
            tags::MEASUREMENT_LATERALITY,
        ] {
            let one = dataset(&[(tag, Vr::Cs, b"L ")]);
            assert_eq!(evaluate(laterality, &one), Truth::False, "{tag}");
        }
        // PS3.3 Table 10-3c, DICOM Storage Sequence (0040,4071), with a singular verb.
        let storage = "Required if STOW-RS Storage Sequence (0040,4072) or XDS Storage Sequence \
                       (0040,4074) is not present. May be present otherwise.";
        assert_eq!(evaluate(storage, &Dataset::new()), Truth::True);
        for tag in [tags::STOWRS_STORAGE_SEQUENCE, tags::XDS_STORAGE_SEQUENCE] {
            let mut one = Dataset::new();
            one.insert(DataElement::sequence(tag, Vec::new()));
            assert_eq!(evaluate(storage, &one), Truth::False, "{tag}");
        }
        // A plural verb, and a negated test of values.
        let plain = "Required if Exposure Time (0018,1150) or X-Ray Tube Current (0018,1151) are \
                     not present.";
        let time = dataset(&[(tags::EXPOSURE_TIME, Vr::Is, b"10")]);
        assert_eq!(evaluate(plain, &Dataset::new()), Truth::True);
        assert_eq!(evaluate(plain, &time), Truth::False);
        let not_values = "Required if Graphic Filled (0070,0024) or Shadow Style (0070,0244) is \
                          not Y.";
        let filled = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"Y "),
            (tags::SHADOW_STYLE, Vr::Cs, b"N "),
        ]);
        assert_eq!(evaluate(not_values, &filled), Truth::False);
        let neither = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"N "),
            (tags::SHADOW_STYLE, Vr::Cs, b"N "),
        ]);
        assert_eq!(evaluate(not_values, &neither), Truth::True);
        // "either" distributes each way: one of them is not present (PS3.3, Exposure in mAs
        // (0018,9332), singular and plural; Exposure (0018,1152), Table C.8-27, is in
        // subjects_share_the_test_after_them).
        for either in [
            "Required if either Exposure Time in ms (0018,9328) or X-Ray Tube Current in mA \
             (0018,9330) are not present. May be present otherwise.",
            "Required if either Exposure Time in ms (0018,9328) or X-Ray Tube Current in mA \
             (0018,9330) is not present. May be present otherwise.",
        ] {
            let ms = dataset(&[(tags::EXPOSURE_TIME_INMS, Vr::Fd, &10_f64.to_le_bytes())]);
            assert_eq!(evaluate(either, &ms), Truth::True, "{either}");
            let mut both = ms.clone();
            both.insert(DataElement::bytes(
                tags::X_RAY_TUBE_CURRENT_INM_A,
                Vr::Fd,
                2_f64.to_le_bytes().to_vec(),
            ));
            assert_eq!(evaluate(either, &both), Truth::False, "{either}");
        }
        // A positive test is unchanged, with or without "either".
        for present in [
            "Required if Image Position (Patient) (0020,0032) or Image Orientation (Patient) \
             (0020,0037) are present.",
            "Required if either Image Position (Patient) (0020,0032) or Image Orientation \
             (Patient) (0020,0037) is present.",
        ] {
            let one = dataset(&[(tags::IMAGE_POSITION_PATIENT, Vr::Ds, b"0\\0\\0 ")]);
            assert_eq!(evaluate(present, &one), Truth::True, "{present}");
            assert_eq!(
                evaluate(present, &Dataset::new()),
                Truth::False,
                "{present}"
            );
        }
    }

    #[test]
    fn subjects_joined_by_or_that_share_a_test_of_a_number_or_of_items_are_not_read() {
        // Covers: REQ-VAL-0003
        // "X or Y is non-zero" is any of them, "X or Y is not zero" may be none of them, and the
        // test read does not keep its words: not read.
        let one = dataset(&[
            (tags::FRAME_TIME, Vr::Ds, b"0 "),
            (tags::FRAME_DELAY, Vr::Ds, b"5 "),
        ]);
        let mut empty = Dataset::new();
        empty.insert(DataElement::sequence(
            tags::STOWRS_STORAGE_SEQUENCE,
            Vec::new(),
        ));
        for condition in [
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) is non-zero.",
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) is not zero.",
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) has a non-zero value.",
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) is present and has a \
             non-zero value.",
            "Required if STOW-RS Storage Sequence (0040,4072) or XDS Storage Sequence (0040,4074) \
             is not present or has zero Items.",
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) is not zero length.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(evaluate(condition, &one), Truth::Unknown, "{condition}");
            assert_eq!(evaluate(condition, &empty), Truth::Unknown, "{condition}");
        }
        // "either" distributes each way: any of them.
        let either = "Required if either Frame Time (0018,1063) or Frame Delay (0018,1066) is not \
                      zero.";
        assert!(matches!(
            read(either).map(|condition| condition.expression),
            Some(Expression::Any(_))
        ));
        assert_eq!(evaluate(either, &one), Truth::True);
        let zeros = dataset(&[
            (tags::FRAME_TIME, Vr::Ds, b"0 "),
            (tags::FRAME_DELAY, Vr::Ds, b"0 "),
        ]);
        assert_eq!(evaluate(either, &zeros), Truth::False);
        let items = "Required if either STOW-RS Storage Sequence (0040,4072) or XDS Storage \
                     Sequence (0040,4074) is not present or has zero Items.";
        assert_eq!(evaluate(items, &Dataset::new()), Truth::True);
        // "and" shares them as the clauses are joined: each of them.
        let and = "Required if Frame Time (0018,1063) and Frame Delay (0018,1066) is non-zero.";
        assert!(matches!(
            read(and).map(|condition| condition.expression),
            Some(Expression::All(_))
        ));
        assert_eq!(evaluate(and, &one), Truth::False);
        let both = dataset(&[
            (tags::FRAME_TIME, Vr::Ds, b"3 "),
            (tags::FRAME_DELAY, Vr::Ds, b"5 "),
        ]);
        assert_eq!(evaluate(and, &both), Truth::True);
        let length = "Required if either Frame Time (0018,1063) or Frame Delay (0018,1066) is not \
                      zero length.";
        assert!(matches!(
            read(length).map(|condition| condition.expression),
            Some(Expression::Any(_))
        ));
        assert_eq!(evaluate(length, &one), Truth::True);
        assert_eq!(evaluate(length, &Dataset::new()), Truth::False);
        // `is non-zero length` and `has a Value` are positive: any of them.
        for positive in [
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) is non-zero length.",
            "Required if Frame Time (0018,1063) or Frame Delay (0018,1066) has a Value.",
        ] {
            assert_eq!(evaluate(positive, &one), Truth::True, "{positive}");
            assert_eq!(
                evaluate(positive, &Dataset::new()),
                Truth::False,
                "{positive}"
            );
        }
        // So are `is empty` and `is zero length`: any of them, unknown where none is known to be.
        let first_empty = dataset(&[
            (tags::FRAME_TIME, Vr::Ds, b""),
            (tags::FRAME_DELAY, Vr::Ds, b"5 "),
        ]);
        for test in ["is empty", "is zero length", "is zero-length"] {
            let condition =
                format!("Required if Frame Time (0018,1063) or Frame Delay (0018,1066) {test}.");
            assert_eq!(evaluate(&condition, &first_empty), Truth::True, "{test}");
            assert_eq!(evaluate(&condition, &one), Truth::False, "{test}");
            assert_eq!(
                evaluate(&condition, &Dataset::new()),
                Truth::Unknown,
                "{test}"
            );
        }
    }

    proptest::proptest! {
        /// Subjects joined by "or" that share "is not present" are the negation of the same
        /// subjects sharing "is present", whatever is present and whatever the verb's number;
        /// with "either", the test distributes each way.
        #[test]
        fn or_not_present_is_the_negation_of_or_present(
            present in proptest::collection::vec(proptest::bool::ANY, 3),
            plural in proptest::bool::ANY,
        ) {
            // Covers: REQ-VAL-0003
            let subjects = "Image Laterality (0020,0062) or Frame Laterality (0020,9072) or \
                            Measurement Laterality (0024,0113)";
            let verb = if plural { "are" } else { "is" };
            let positive = format!("Required if {subjects} {verb} present.");
            let negative = format!("Required if {subjects} {verb} not present.");
            let either = format!("Required if either {subjects} {verb} not present.");
            let lateralities = [
                tags::IMAGE_LATERALITY,
                tags::FRAME_LATERALITY,
                tags::MEASUREMENT_LATERALITY,
            ];
            let elements: Vec<(Tag, Vr, &[u8])> = lateralities
                .iter()
                .zip(&present)
                .filter(|&(_, &present)| present)
                .map(|(&tag, _)| (tag, Vr::Cs, &b"R "[..]))
                .collect();
            let data = dataset(&elements);
            proptest::prop_assert_eq!(evaluate(&negative, &data), !evaluate(&positive, &data));
            proptest::prop_assert_eq!(
                evaluate(&either, &data),
                Truth::from(present.iter().any(|&present| !present))
            );
        }
    }

    #[test]
    fn a_clause_may_test_the_value_of_the_one_before() {
        let condition = "Required if Selector Attribute VR (0072,0050) is present and the Value \
                         is AE.";
        let vr = |value: &[u8]| dataset(&[(tags::SELECTOR_ATTRIBUTE_VR, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &vr(b"AE")), Truth::True);
        assert_eq!(evaluate(condition, &vr(b"CS")), Truth::False);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::False);
        let image_type = "Required if Image Type (0008,0008) Value 4 is TRANSMISSION and Value 3 \
                          is not any of TOMO, GATED TOMO, RECON TOMO or RECON GATED TOMO.";
        let image = |value: &[u8]| dataset(&[(tags::IMAGE_TYPE, Vr::Cs, value)]);
        for (value, truth) in [
            (&b"ORIGINAL\\PRIMARY\\STATIC\\TRANSMISSION"[..], Truth::True),
            (b"ORIGINAL\\PRIMARY\\TOMO\\TRANSMISSION", Truth::False),
            (b"ORIGINAL\\PRIMARY\\STATIC\\EMISSION", Truth::False),
        ] {
            assert_eq!(evaluate(image_type, &image(value)), truth, "{value:?}");
        }
    }

    #[test]
    fn and_and_or_mix_only_by_commas() {
        // ", or" joins loosest: A, or (B and C).
        let condition = "Required if Filter-by Category (0072,0402) is present, or if Selector \
                         Attribute (0072,0026) is present and Filter-by Attribute Presence \
                         (0072,0404) is not present.";
        let category = dataset(&[(tags::FILTER_BY_CATEGORY, Vr::Cs, b"IMAGE_PLANE ")]);
        assert_eq!(evaluate(condition, &category), Truth::True);
        let selector = dataset(&[(tags::SELECTOR_ATTRIBUTE, Vr::At, &[0x08, 0, 0x60, 0])]);
        assert_eq!(evaluate(condition, &selector), Truth::True);
        let mut both = selector.clone();
        both.insert(DataElement::bytes(
            tags::FILTER_BY_ATTRIBUTE_PRESENCE,
            Vr::Cs,
            b"PRESENT ".to_vec(),
        ));
        assert_eq!(evaluate(condition, &both), Truth::False);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::False);
        // ", and" joins loosest: (A or B), and C.
        let loose = "Required if Image Type (0008,0008) Value 1 is ORIGINAL or Frame Type \
                     (0008,9007) Value 1 is ORIGINAL, and Filter Type (0018,1160) is not NONE.";
        let original = dataset(&[
            (tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY"),
            (tags::FILTER_TYPE, Vr::Sh, b"WEDGE "),
        ]);
        assert_eq!(evaluate(loose, &original), Truth::True);
        // Without commas, a mix is not known.
        let mixed = "Required if Image Type (0008,0008) Value 1 is ORIGINAL or Frame Type \
                     (0008,9007) Value 1 is ORIGINAL and Filter Type (0018,1160) is not NONE.";
        assert_eq!(read(mixed), None);
    }

    #[test]
    fn a_known_clause_decides_beside_a_clause_not_read() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.7-1: false and unknown is false; true and unknown is unknown.
        let species = "Required if the Patient is a non-human organism and if Patient Species \
                       Code Sequence (0010,2202) is not present. May be present otherwise.";
        let read_species = read(species).expect("read with a clause not read");
        assert_eq!(read_species.otherwise, Otherwise::MayBePresent);
        assert_eq!(
            read_species.expression,
            Expression::All(vec![
                Expression::Unread,
                Expression::Clause(
                    Subject::Attribute {
                        tag: tags::PATIENT_SPECIES_CODE_SEQUENCE,
                        index: Index::One,
                        at: At::Level,
                    },
                    Test::Absent
                ),
            ])
        );
        let mut coded = Dataset::new();
        coded.insert(DataElement::sequence(
            tags::PATIENT_SPECIES_CODE_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(species, &coded), Truth::False);
        assert_eq!(evaluate(species, &Dataset::new()), Truth::Unknown);

        // PS3.3 Table C.8-3 (CT Image Module): true or unknown is true; false or
        // unknown is unknown.
        let rescale = "Required if the Rescale Type is not HU (Hounsfield Units), or Multi-energy \
                       CT Acquisition (0018,9361) is YES. May be present otherwise.";
        let acquisition =
            |value: &[u8]| dataset(&[(tags::MULTIENERGY_CT_ACQUISITION, Vr::Cs, value)]);
        assert_eq!(evaluate(rescale, &acquisition(b"YES ")), Truth::True);
        assert_eq!(evaluate(rescale, &acquisition(b"NO")), Truth::Unknown);
        assert_eq!(evaluate(rescale, &Dataset::new()), Truth::Unknown);

        // PS3.3 Table C.8-125, the joints mixed by commas: (U or A), and B.
        let frame = "Required if Frame Type (0008,9007) Value 1 of this Frame is ORIGINAL or Image \
                     Type (0008,0008) Value 1 is ORIGINAL, and the Value of Filter Type \
                     (0018,1160) is other than NONE. May be present otherwise.";
        let image = |image_type: &[u8], filter: &[u8]| {
            dataset(&[
                (tags::IMAGE_TYPE, Vr::Cs, image_type),
                (tags::FILTER_TYPE, Vr::Sh, filter),
            ])
        };
        assert_eq!(
            evaluate(frame, &image(b"ORIGINAL\\PRIMARY", b"WEDGE ")),
            Truth::True
        );
        assert_eq!(
            evaluate(frame, &image(b"ORIGINAL\\PRIMARY", b"NONE")),
            Truth::False
        );
        assert_eq!(
            evaluate(frame, &image(b"DERIVED\\PRIMARY", b"WEDGE ")),
            Truth::Unknown
        );
        assert_eq!(
            evaluate(frame, &image(b"DERIVED\\PRIMARY", b"NONE")),
            Truth::False
        );
    }

    #[test]
    fn a_clause_not_read_where_a_joint_may_be_missed_leaves_the_whole_unknown() {
        // Covers: REQ-VAL-0003
        let mut data = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"N "),
            (tags::SHADOW_STYLE, Vr::Cs, b"N "),
            (tags::GRAPHIC_TYPE, Vr::Cs, b"N "),
            (
                tags::FRAME_INCREMENT_POINTER,
                Vr::At,
                &[0x18, 0, 0x63, 0x10],
            ),
        ]);
        data.insert(DataElement::sequence(
            tags::ACQUISITION_DEVICE_SEQUENCE,
            Vec::new(),
        ));
        for condition in [
            // No subject after "and": no joint, one clause, not read.
            "Required if Number of Radiation Generation Modes (300A,0685) is present and the \
             conditions in Section C.36.2.2.5.1.1 are satisfied.",
            // A subject with no test of its own, sharing the later one: a name not the tag's.
            "Required if Graphic Fill (0070,0024) and Shadow Style (0070,0244) are not present.",
            // The end of a list of subjects whose shared test is not read.
            "Required if Graphic Filled (0070,0024) and Shadow Style (0070,0244) are missing or \
             faded.",
            "Required if Graphic Filled (0070,0024) and Shadow Style (0070,0244) are missing.",
            // A subject within a clause not read: "where X or Y is …", "one of X or Y is …".
            "Required if the Instance was derived from an Instance where Graphic Filled \
             (0070,0024) or Shadow Style (0070,0244) is N.",
            "Required if one of Graphic Filled (0070,0024) or Shadow Style (0070,0244) is N.",
            // An "or" in it, which may be a joint, among joints "and" (PS3.3 Table C.36.2.4.3-1),
            // or an "and" among joints "or".
            "Required if Acquisition Device Sequence (3002,0117) is present and Value 1 of Image \
             Type (0008,0008) has the Value ORIGINAL or the current Instance was derived from \
             one.",
            "Required if Image Type (0008,0008) Value 1 of the current Frame is ORIGINAL or \
             MIXED and Graphic Filled (0070,0024) is N.",
            "Required if Graphic Filled (0070,0024) is Y or the graphic is drawn and shaded.",
            // A word that may reach past it, a comma, a semicolon, a colon.
            "Required if Graphic Filled (0070,0024) is Y or Shadow Style (0070,0244) is drawn \
             unless the graphic is hidden.",
            "Required if Graphic Filled (0070,0024) is N and Shadow Style (0070,0244) is drawn \
             only.",
            "Required if Graphic Filled (0070,0024) is N and the graphic is drawn, then shaded.",
            "Required if Graphic Filled (0070,0024) is N and the graphic is drawn; or shaded.",
            "Required if Graphic Filled (0070,0024) is N and the graphic is: drawn.",
            // A subject that may be a value of the clause before, or of the one not read.
            "Required if Frame Increment Pointer (0028,0009) is Frame Time (0018,1063) or Frame \
             Time Vector (0018,1065) is the pointer.",
            "Required if the pointer is Frame Time (0018,1063) and Frame Time Vector (0018,1065) \
             and Graphic Filled (0070,0024) are present.",
            // No clause read.
            "Required if the graphic is drawn or Graphic Filled (0070,0024) is filled.",
            // And and or mixed without commas, a clause not read among them.
            "Required if the graphic is drawn and Graphic Filled (0070,0024) is Y or Shadow Style \
             (0070,0244) is Y.",
            // Another sentence.
            "Required if the graphic is drawn and Graphic Filled (0070,0024) is N. Shall be one.",
            // A value of the clause before that is no clause of its own.
            "Required if the graphic is drawn and the Value is N.",
            // "and/or", and words in parentheses or after a slash.
            "Required if Graphic Filled (0070,0024) is Y and Shadow Style (0070,0244) is drawn \
             and/or the graphic is hidden.",
            "Required if the graphic is drawn and/or Graphic Filled (0070,0024) is Y and Shadow \
             Style (0070,0244) is Y.",
            "Required if the graphic is drawn (if shaded) and Graphic Filled (0070,0024) is N.",
            "Required if the graphic is drawn (only) and Graphic Filled (0070,0024) is N.",
            // Words that open a clause within it, which may reach past it.
            "Required if the Instance was derived from an Instance in which Graphic Filled \
             (0070,0024) is present and Shadow Style (0070,0244) is present.",
            "Required if the Manufacturer states that Graphic Filled (0070,0024) is Y and Shadow \
             Style (0070,0244) is Y.",
            "Required if the graphic is drawn so that Graphic Filled (0070,0024) is Y and Shadow \
             Style (0070,0244) is Y.",
            "Required if it is not the case that the graphic is drawn or Graphic Filled \
             (0070,0024) is Y.",
            "Required if the graphic is drawn as long as it is shaded and Graphic Filled \
             (0070,0024) is Y.",
            "Required if the graphic is drawn provided it is shaded and Graphic Filled \
             (0070,0024) is Y.",
            "Required if the graphic is drawn unless-shaded and Graphic Filled (0070,0024) is Y.",
            // Last, naming a tag: its end may be about every clause.
            "Required if Graphic Filled (0070,0024) is N and Shadow Style (0070,0244) is N in the \
             Referenced Image.",
            "Required if Graphic Filled (0070,0024) is N and Shadow Style (0070,0244) is N for all \
             Items.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(evaluate(condition, &data), Truth::Unknown, "{condition}");
        }
    }

    #[test]
    fn a_test_that_subjects_in_a_clause_not_read_may_share_otherwise_is_not_read() {
        // Covers: REQ-VAL-0003
        // "ECG" may be a subject that shares the test after it: "neither ECG nor Graphic Filled
        // is present", which Graphic Filled absent does not make true.
        let shadow = dataset(&[(tags::SHADOW_STYLE, Vr::Cs, b"N ")]);
        for condition in [
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) are not \
             present.",
            // Singular, as PS3.3 Table 10-3c writes a list of such subjects.
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is not \
             present.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is not N.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is absent.",
            // Tests whose sharing after "or" is not read (#396).
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is non-zero.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is not zero.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) has a non-zero \
             value.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is present and \
             has a non-zero value.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is not present \
             or has zero Items.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) is not zero \
             length.",
            // With subjects read between.
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) or Shadow \
             Style (0070,0244) are not present.",
            "Required if the image is derived or ECG or Graphic Filled (0070,0024) or Shadow \
             Style (0070,0244) is not present.",
            // Plural, whatever the joints.
            "Required if the image is derived and ECG and Graphic Filled (0070,0024) are \
             present.",
            "Required if the image is derived and ECG and Graphic Filled (0070,0024) are not \
             present.",
            // Joints of both kinds.
            "Required if Image Type (0008,0008) Value 1 of the current Frame is ORIGINAL or ECG \
             and Graphic Filled (0070,0024) are not present.",
            "Required if the image is derived or ECG and Graphic Filled (0070,0024) are present.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(
                evaluate(condition, &Dataset::new()),
                Truth::Unknown,
                "{condition}"
            );
            assert_eq!(evaluate(condition, &shadow), Truth::Unknown, "{condition}");
        }
    }

    #[test]
    fn a_word_that_may_open_a_clause_reaches_past_a_clause_not_read() {
        // Covers: REQ-VAL-0003
        // A clause opened within the clause not read may end in a subject that shares the later
        // test: "derived after [ECG or Graphic Filled is not present]".
        let filled = dataset(&[(tags::GRAPHIC_FILLED, Vr::Cs, b"Y ")]);
        for condition in [
            "Required if the image is derived after ECG or Graphic Filled (0070,0024) is not \
             present.",
            "Required if the image is derived after ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived before ECG and Graphic Filled (0070,0024) is not \
             present.",
            "Required if the image is derived whenever ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived wherever ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived whilst ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived till ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived lest ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived later than ECG or Graphic Filled (0070,0024) is Y.",
            "Required if it is unclear how ECG or Graphic Filled (0070,0024) is Y.",
            "Required if it is unclear what ECG or Graphic Filled (0070,0024) is Y.",
            "Required if it is unclear who ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived by whoever ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived by whomever ECG or Graphic Filled (0070,0024) is \
             Y.",
            "Required if the image is derived whatever ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived whichever ECG or Graphic Filled (0070,0024) is Y.",
            "Required if it is unclear why ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived providing ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived assuming ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived supposing ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived considering ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived wherein ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived whereupon ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived whereof ECG or Graphic Filled (0070,0024) is Y.",
            "Required if the image is derived whence ECG or Graphic Filled (0070,0024) is Y.",
            // "as" as a conjunction, whatever its case.
            "Required if the image is created as the Patient moves and Graphic Filled (0070,0024) \
             is not present.",
            "Required if the image is created As ECG or Graphic Filled (0070,0024) is Y.",
            // A prefix of the phrase "as a result of" is no preposition.
            "Required if the image is created as a result and Graphic Filled (0070,0024) is not \
             present.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(evaluate(condition, &filled), Truth::Unknown, "{condition}");
            assert_eq!(
                evaluate(condition, &Dataset::new()),
                Truth::Unknown,
                "{condition}"
            );
        }

        // "as" starts the preposition "as a result of", which takes a noun phrase and opens no
        // clause (PS3.3 Tables C.36.3-1 and C.36.4-1).
        for (condition, tag) in [
            (
                "Required if the series has been created as a result of a single procedure step \
                 request and the Instance-Level Referenced Performed Procedure Step Sequence \
                 (3010,0044) is not present.",
                tags::INSTANCE_LEVEL_REFERENCED_PERFORMED_PROCEDURE_STEP_SEQUENCE,
            ),
            (
                "Required if this Instance has been created as a result of a procedure step \
                 request and the Referenced Performed Procedure Step Sequence (0008,1111) is not \
                 present.",
                tags::REFERENCED_PERFORMED_PROCEDURE_STEP_SEQUENCE,
            ),
            (
                "Required if this Instance has been created As A Result Of a procedure step \
                 request and the Referenced Performed Procedure Step Sequence (0008,1111) is not \
                 present.",
                tags::REFERENCED_PERFORMED_PROCEDURE_STEP_SEQUENCE,
            ),
        ] {
            assert_eq!(
                read(condition).map(|condition| condition.expression),
                Some(Expression::All(vec![
                    Expression::Unread,
                    Expression::Clause(
                        Subject::Attribute {
                            tag,
                            index: Index::One,
                            at: At::Level,
                        },
                        Test::Absent
                    ),
                ])),
                "{condition}"
            );
            let mut referenced = Dataset::new();
            referenced.insert(DataElement::sequence(tag, Vec::new()));
            assert_eq!(
                evaluate(condition, &referenced),
                Truth::False,
                "{condition}"
            );
            assert_eq!(
                evaluate(condition, &Dataset::new()),
                Truth::Unknown,
                "{condition}"
            );
        }
    }

    #[test]
    fn a_test_that_subjects_in_a_clause_not_read_share_alike_is_read() {
        // Covers: REQ-VAL-0003
        let filled = |test| {
            Expression::Clause(
                Subject::Attribute {
                    tag: tags::GRAPHIC_FILLED,
                    index: Index::One,
                    at: At::Level,
                },
                test,
            )
        };
        let y = Test::Values {
            values: vec![Literal::Code("Y")],
            negated: false,
            absent: Truth::Unknown,
        };
        let with = |value: &[u8]| dataset(&[(tags::GRAPHIC_FILLED, Vr::Cs, value)]);
        // "ECG or Graphic Filled is Y" is "ECG is Y or Graphic Filled is Y": the clause read
        // decides alike.
        let or = "Required if the image is derived or ECG or Graphic Filled (0070,0024) is Y.";
        assert_eq!(
            read(or).map(|condition| condition.expression),
            Some(Expression::Any(vec![Expression::Unread, filled(y.clone())]))
        );
        assert_eq!(evaluate(or, &with(b"Y ")), Truth::True);
        assert_eq!(evaluate(or, &with(b"N ")), Truth::Unknown);
        // "ECG and Graphic Filled is not present": each is not.
        let and = "Required if the image is derived and ECG and Graphic Filled (0070,0024) is not \
                   present.";
        assert_eq!(
            read(and).map(|condition| condition.expression),
            Some(Expression::All(vec![
                Expression::Unread,
                filled(Test::Absent)
            ]))
        );
        assert_eq!(evaluate(and, &with(b"N ")), Truth::False);
        assert_eq!(evaluate(and, &Dataset::new()), Truth::Unknown);
        // Without "and" or "or" in it, the clause not read ends in no subject.
        for (condition, expression) in [
            (
                "Required if the image is derived or Graphic Filled (0070,0024) is not present.",
                Expression::Any(vec![Expression::Unread, filled(Test::Absent)]),
            ),
            (
                "Required if the image is derived or Graphic Filled (0070,0024) are not present.",
                Expression::Any(vec![Expression::Unread, filled(Test::Absent)]),
            ),
            (
                "Required if the image is derived and Graphic Filled (0070,0024) are present.",
                Expression::All(vec![Expression::Unread, filled(Test::Present)]),
            ),
        ] {
            assert_eq!(
                read(condition).map(|condition| condition.expression),
                Some(expression),
                "{condition}"
            );
        }
        assert_eq!(
            evaluate(
                "Required if the image is derived or Graphic Filled (0070,0024) is not present.",
                &Dataset::new()
            ),
            Truth::True
        );
    }

    #[test]
    fn numbers_compare_as_numbers() {
        // Covers: REQ-VAL-0003
        // IS: "1", " 1", "01" and "+1" are one value (PS3.5 Table 6.2-1).
        let condition = "Required if Number of Frames (0028,0008) is 1.";
        let frames = |value: &[u8]| dataset(&[(tags::NUMBER_OF_FRAMES, Vr::Is, value)]);
        for (value, truth) in [
            (&b"1"[..], Truth::True),
            (b"01", Truth::True),
            (b" +1 ", Truth::True),
            (b"2 ", Truth::False),
            (b"1.0", Truth::Unknown),
            (b"one", Truth::Unknown),
        ] {
            assert_eq!(evaluate(condition, &frames(value)), truth, "{value:?}");
        }
        // DS: "1.0" is 1.
        let thickness = |value: &[u8]| dataset(&[(tags::SLICE_THICKNESS, Vr::Ds, value)]);
        let not_one = "Required if Slice Thickness (0018,0050) is not 1.";
        assert_eq!(evaluate(not_one, &thickness(b"1.0 ")), Truth::False);
        assert_eq!(evaluate(not_one, &thickness(b"1e0")), Truth::False);
        assert_eq!(evaluate(not_one, &thickness(b"2.5 ")), Truth::True);
        assert_eq!(evaluate(not_one, &thickness(b"1,0 ")), Truth::Unknown);

        // US, in the byte order of the data set: dcmkit::object keeps values little-endian.
        let samples = |n: u16| dataset(&[(tags::SAMPLES_PER_PIXEL, Vr::Us, &n.to_le_bytes())]);
        let greater = "Required if Samples per Pixel (0028,0002) has a Value greater than 1. See \
                       Section C.7.6.3.1.3 for further explanation.";
        assert_eq!(evaluate(greater, &samples(3)), Truth::True);
        assert_eq!(evaluate(greater, &samples(1)), Truth::False);
        assert_eq!(
            evaluate(greater, &samples(0x0100)),
            Truth::True,
            "256, not 1 byte-swapped"
        );
        assert_eq!(evaluate(greater, &Dataset::new()), Truth::Unknown);
        let odd = dataset(&[(tags::SAMPLES_PER_PIXEL, Vr::Us, &[3])]);
        assert_eq!(evaluate(greater, &odd), Truth::Unknown, "an odd length");
        let organization = "Required if the Value of Pixel Component Organization (0018,6044) is \
                            3 (Code Sequence look up).";
        let pixel =
            |n: u16| dataset(&[(tags::PIXEL_COMPONENT_ORGANIZATION, Vr::Us, &n.to_le_bytes())]);
        assert_eq!(evaluate(organization, &pixel(3)), Truth::True);
        assert_eq!(evaluate(organization, &pixel(2)), Truth::False);
    }

    proptest::proptest! {
        /// A number compares as a number whatever its VR and however an IS writes it: with
        /// leading zeros, a sign, spaces around (PS3.5 Table 6.2-1).
        #[test]
        fn a_number_compares_the_same_in_each_vr(
            n in 0_u16..=9999,
            limit in 0_u16..=9999,
            zeros in 0_usize..3,
            plus in proptest::bool::ANY,
            spaces in 0_usize..2,
        ) {
            let greater = format!(
                "Required if Samples per Pixel (0028,0002) has a Value greater than {limit}."
            );
            let equal = format!("Required if Samples per Pixel (0028,0002) is {limit}.");
            let expected = (Truth::from(n > limit), Truth::from(n == limit));
            let us = dataset(&[(tags::SAMPLES_PER_PIXEL, Vr::Us, &n.to_le_bytes())]);
            let text = format!(
                "{}{}{}{n}",
                " ".repeat(spaces),
                if plus { "+" } else { "" },
                "0".repeat(zeros)
            );
            let mut text = text.into_bytes();
            if text.len() % 2 == 1 {
                text.push(b' ');
            }
            let is = dataset(&[(tags::SAMPLES_PER_PIXEL, Vr::Is, &text)]);
            let fd = dataset(&[(tags::SAMPLES_PER_PIXEL, Vr::Fd, &f64::from(n).to_le_bytes())]);
            for (vr, numbers) in [("US", &us), ("IS", &is), ("FD", &fd)] {
                proptest::prop_assert_eq!(
                    (evaluate(&greater, numbers), evaluate(&equal, numbers)),
                    expected,
                    "{}", vr
                );
            }
        }

        /// "and" and "or" join the truths of their clauses, whatever each gives.
        #[test]
        fn joined_clauses_give_the_joined_truths(
            a in proptest::option::of(proptest::bool::ANY),
            b in proptest::option::of(proptest::bool::ANY),
        ) {
            // A clause per attribute: true if YES, false if NO, unknown if absent.
            let mut elements = Vec::new();
            for (tag, value) in [(tags::GRAPHIC_FILLED, a), (tags::SHADOW_STYLE, b)] {
                if let Some(value) = value {
                    elements.push((tag, Vr::Cs, if value { &b"Y "[..] } else { b"N " }));
                }
            }
            let data = dataset(&elements);
            let truth = |value: Option<bool>| value.map_or(Truth::Unknown, Truth::from);
            let (a, b) = (truth(a), truth(b));
            for (joint, expected) in [("and", a.and(b)), ("or", a.or(b))] {
                let condition = format!(
                    "Required if Graphic Filled (0070,0024) is Y {joint} Shadow Style (0070,0244) \
                     is Y."
                );
                proptest::prop_assert_eq!(evaluate(&condition, &data), expected, "{}", joint);
            }
        }

        /// A text with a clause not read is known only where it is the same whatever that
        /// clause is: as the text with a clause read in its place, true and false.
        #[test]
        fn a_clause_not_read_could_be_either(
            a in proptest::option::of(proptest::bool::ANY),
            b in proptest::option::of(proptest::bool::ANY),
            at in 0_usize..3,
            prose in 0_usize..10,
            joints in proptest::collection::vec(0_usize..4, 2),
        ) {
            // Covers: REQ-VAL-0003
            // Two clauses of their own, then ones the guards are for: the soundness below holds
            // of each.
            const PROSE: [&str; 10] = [
                "the graphic is drawn",
                "the Patient is a non-human organism",
                "the graphic is drawn and shaded",
                "the graphic is drawn or shaded",
                "the graphic is drawn and/or shaded",
                "the Instance in which the graphic is drawn",
                "it is not the case that the graphic is drawn",
                "the graphic of Frame Time (0018,1063) is drawn",
                "the graphic is drawn so that it is shaded",
                "the graphic is drawn as long as it is shaded",
            ];
            const JOINTS: [&str; 4] = [" and ", " or ", ", and ", ", or "];
            let text = |clause: &str| {
                let mut clauses = vec![
                    "Graphic Filled (0070,0024) is Y",
                    "Shadow Style (0070,0244) is Y",
                ];
                clauses.insert(at, clause);
                format!(
                    "Required if {}{}{}{}{}.",
                    clauses[0], JOINTS[joints[0]], clauses[1], JOINTS[joints[1]], clauses[2]
                )
            };
            let partly = text(PROSE[prose]);
            let whole = text("Graphic Type (0070,0023) is Y");
            let mut elements = Vec::new();
            for (tag, value) in [(tags::GRAPHIC_FILLED, a), (tags::SHADOW_STYLE, b)] {
                if let Some(value) = value {
                    elements.push((tag, Vr::Cs, if value { &b"Y "[..] } else { b"N " }));
                }
            }
            let with = |value: &'static [u8]| {
                let mut elements = elements.clone();
                elements.push((tags::GRAPHIC_TYPE, Vr::Cs, value));
                dataset(&elements)
            };
            let (t, f) = (evaluate(&whole, &with(b"Y ")), evaluate(&whole, &with(b"N ")));
            // A joint is found where a subject follows: before a clause not read, which starts
            // with none, it is not, and that clause and the one before are one not read, or not
            // read at all.
            let split = at == 0 && prose < 2;
            match read(&partly) {
                Some(_) => {
                    proptest::prop_assert!(read(&whole).is_some(), "{}", partly);
                    let truth = evaluate(&partly, &dataset(&elements));
                    if truth != Truth::Unknown {
                        proptest::prop_assert!(truth == t && truth == f, "{}", partly);
                    }
                    // Kleene's logic is exact on a text that has each clause once.
                    if split {
                        let expected = if t == f { t } else { Truth::Unknown };
                        proptest::prop_assert_eq!(truth, expected, "{}", partly);
                    }
                }
                // Not read only where the whole is not, or where a joint may be missed.
                None => proptest::prop_assert!(read(&whole).is_none() || !split, "{}", partly),
            }
        }
    }

    #[test]
    fn non_zero_reads_each_numeric_vr() {
        let wedges = "Required if Number of Wedges (300A,00D0) is non-zero.";
        let present = "Required if Number of Wedges (300A,00D0) is present and has a non-zero \
                       value.";
        let number = |vr: Vr, value: &[u8]| dataset(&[(tags::NUMBER_OF_WEDGES, vr, value)]);
        for (vr, value, truth) in [
            (Vr::Is, &b"0 "[..], Truth::False),
            (Vr::Is, b"2 ", Truth::True),
            (Vr::Us, &[0, 0], Truth::False),
            (Vr::Ss, &(-1_i16).to_le_bytes(), Truth::True),
            (Vr::Ul, &1_u32.to_le_bytes(), Truth::True),
            (Vr::Sl, &0_i32.to_le_bytes(), Truth::False),
            (Vr::Uv, &u64::MAX.to_le_bytes(), Truth::True),
            (Vr::Sv, &0_i64.to_le_bytes(), Truth::False),
            (Vr::Fl, &0.5_f32.to_le_bytes(), Truth::True),
            (Vr::Fd, &0.0_f64.to_le_bytes(), Truth::False),
            (Vr::Fd, &f64::NAN.to_le_bytes(), Truth::Unknown),
            (Vr::Ob, &[1], Truth::Unknown),
            (Vr::Cs, b"2", Truth::Unknown),
        ] {
            assert_eq!(
                evaluate(wedges, &number(vr, value)),
                truth,
                "{vr} {value:?}"
            );
        }
        assert_eq!(
            evaluate(wedges, &number(Vr::Is, b"")),
            Truth::False,
            "empty"
        );
        assert_eq!(evaluate(wedges, &Dataset::new()), Truth::Unknown);
        assert_eq!(evaluate(present, &Dataset::new()), Truth::False);
        assert_eq!(evaluate(present, &number(Vr::Is, b"1")), Truth::True);
        // Several values, without an index: not known which.
        assert_eq!(
            evaluate(wedges, &number(Vr::Is, b"0\\1")),
            Truth::Unknown,
            "two values"
        );
    }

    #[test]
    fn uids_compare_without_padding() {
        let mr = crate::dictionary::uids::LEGACY_CONVERTED_ENHANCED_MR_IMAGE_STORAGE;
        let condition = format!(
            "Required if SOP Class UID (0008,0016) is not \"{mr}\" (Legacy Converted MR Image \
             Storage). May be present otherwise."
        );
        let sop_class = |value: &[u8]| dataset(&[(tags::SOP_CLASS_UID, Vr::Ui, value)]);
        let mut padded = mr.as_bytes().to_vec();
        padded.push(0);
        assert_eq!(evaluate(&condition, &sop_class(&padded)), Truth::False);
        assert_eq!(
            evaluate(&condition, &sop_class(mr.as_bytes())),
            Truth::False
        );
        let ct = crate::dictionary::uids::CT_IMAGE_STORAGE;
        assert_eq!(evaluate(&condition, &sop_class(ct.as_bytes())), Truth::True);
        assert_eq!(
            evaluate(&condition, &sop_class(format!("{mr}.1\0").as_bytes())),
            Truth::True,
            "a UID that starts with it"
        );
        assert!(read(&condition).is_some_and(|c| c.otherwise == Otherwise::MayBePresent));
        // A list of UIDs with their names.
        let either = format!(
            "Required if SOP Class UID (0008,0016) equals \"{mr}\" (Legacy Converted MR Image \
             Storage) or \"{ct}\" (CT Image Storage). May be present otherwise."
        );
        assert_eq!(evaluate(&either, &sop_class(ct.as_bytes())), Truth::True);
        // A UID compared with a code, or a code with a UID: not known.
        let cs = dataset(&[(tags::SOP_CLASS_UID, Vr::Cs, b"CT")]);
        assert_eq!(evaluate(&condition, &cs), Truth::Unknown);
    }

    #[test]
    fn tags_compare_with_the_values_of_at() {
        let frame_time = "Required if Frame Increment Pointer (0028,0009) points to Frame Time \
                          (0018,1063).";
        let module = "Required if Frame Increment Pointer (0028,0009) is Frame Time (0018,1063) \
                      or Frame Time Vector (0018,1065)";
        let pointer = |tags: &[Tag]| {
            let bytes: Vec<u8> = tags
                .iter()
                .flat_map(|tag| [tag.group.to_le_bytes(), tag.element.to_le_bytes()])
                .flatten()
                .collect();
            dataset(&[(tags::FRAME_INCREMENT_POINTER, Vr::At, &bytes)])
        };
        let time = pointer(&[tags::FRAME_TIME]);
        let vector = pointer(&[tags::FRAME_TIME_VECTOR]);
        let both = pointer(&[tags::SLICE_LOCATION_VECTOR, tags::FRAME_TIME]);
        assert_eq!(evaluate(frame_time, &time), Truth::True);
        assert_eq!(evaluate(frame_time, &vector), Truth::False);
        assert_eq!(
            evaluate(frame_time, &both),
            Truth::True,
            "any of its values"
        );
        assert_eq!(evaluate(module, &time), Truth::True);
        assert_eq!(evaluate(module, &vector), Truth::True);
        assert_eq!(evaluate(module, &both), Truth::Unknown, "two values");
        let includes = "Required if the Value of Frame Increment Pointer (0028,0009) includes the \
                        Tag for Rotation Vector (0054,0050). See Section C.8.4.8.1.5 for \
                        specialization.";
        assert_eq!(
            evaluate(
                includes,
                &pointer(&[tags::FRAME_TIME, tags::ROTATION_VECTOR])
            ),
            Truth::True
        );
    }

    #[test]
    fn has_a_value_reads_the_value() {
        let condition = "Required if Delivery Rate (300A,063D) is present and has a Value.";
        let rate = |value: &[u8]| dataset(&[(tags::DELIVERY_RATE, Vr::Fd, value)]);
        assert_eq!(
            evaluate(condition, &rate(&1.0_f64.to_le_bytes())),
            Truth::True
        );
        assert_eq!(evaluate(condition, &rate(b"")), Truth::False);
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::False);
        let material = "Required if Material ID (300A,00E1) is non-zero length.";
        let id = |value: &[u8]| dataset(&[(tags::MATERIAL_ID, Vr::Sh, value)]);
        assert_eq!(evaluate(material, &id(b"LEAD")), Truth::True);
        assert_eq!(
            evaluate(material, &id(b"  ")),
            Truth::False,
            "padding alone"
        );
    }

    #[test]
    fn codes_may_carry_their_meaning() {
        let condition = "Required if Conversion Type (0008,0064) is DF (Digitized Film).";
        let conversion = |value: &[u8]| dataset(&[(tags::CONVERSION_TYPE, Vr::Cs, value)]);
        assert_eq!(evaluate(condition, &conversion(b"DF")), Truth::True);
        assert_eq!(evaluate(condition, &conversion(b"SD")), Truth::False);
    }

    #[test]
    fn more_wordings_of_the_value_tests() {
        let organization =
            |value: &[u8]| dataset(&[(tags::DIMENSION_ORGANIZATION_TYPE, Vr::Cs, value)]);
        let absent_or_not = "Required if Dimension Organization Type (0020,9311) is absent or not \
                             TILED_FULL. May be present otherwise.";
        assert_eq!(evaluate(absent_or_not, &Dataset::new()), Truth::True);
        assert_eq!(evaluate(absent_or_not, &organization(b"3D")), Truth::True);
        assert_eq!(
            evaluate(absent_or_not, &organization(b"TILED_FULL")),
            Truth::False
        );
        let aperture = "Required if Imaging Aperture Specification Type (3002,0115) does not have \
                        a Value of OPEN.";
        let specification =
            |value: &[u8]| dataset(&[(tags::IMAGING_APERTURE_SPECIFICATION_TYPE, Vr::Cs, value)]);
        assert_eq!(evaluate(aperture, &specification(b"OPEN")), Truth::False);
        assert_eq!(evaluate(aperture, &specification(b"BEAM")), Truth::True);
        // "the <Name>".
        let mask = "Required if the Mask Operation (0028,6101) is AVG_SUB.";
        let operation = dataset(&[(tags::MASK_OPERATION, Vr::Cs, b"AVG_SUB ")]);
        assert_eq!(evaluate(mask, &operation), Truth::True);
        // "is empty": present without a value; absent, not known.
        let empty = "Required if Measured Value Sequence (0040,A300) is empty.";
        let mut none = Dataset::new();
        none.insert(DataElement::sequence(
            tags::MEASURED_VALUE_SEQUENCE,
            Vec::new(),
        ));
        assert_eq!(evaluate(empty, &none), Truth::True);
        let mut one = Dataset::new();
        one.insert(DataElement::sequence(
            tags::MEASURED_VALUE_SEQUENCE,
            vec![Dataset::new()],
        ));
        assert_eq!(evaluate(empty, &one), Truth::False);
        assert_eq!(evaluate(empty, &Dataset::new()), Truth::Unknown);
    }

    #[test]
    fn is_zero_length_is_present_without_a_value() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table 10-2, Numeric Value Qualifier Code Sequence (0040,A301).
        let condition = "Required if Numeric Value (0040,A30A) is zero length.";
        assert!(table_conditions().contains(&("attribute", condition)));
        let numeric = |value: &[u8]| dataset(&[(tags::NUMERIC_VALUE, Vr::Ds, value)]);
        // The spelling of Compensator Transmission Data (300A,00EB), PS3.3 Table C.8-50.
        let hyphen = "Required if Numeric Value (0040,A30A) is zero-length.";
        for condition in [condition, hyphen] {
            assert_eq!(evaluate(condition, &numeric(b"")), Truth::True);
            assert_eq!(
                evaluate(condition, &numeric(b"  ")),
                Truth::True,
                "padding alone"
            );
            assert_eq!(evaluate(condition, &numeric(b"0 ")), Truth::False);
            assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        }
        // With a second sentence that says when it may be present besides (Block Transmission
        // (300A,0102), PS3.3 Table C.8-50): required where the first holds, and never forbidden,
        // as Material ID has a value or has none.
        let sentence = "Required if Material ID (300A,00E1) is zero length. May be present if \
                        Material ID (300A,00E1) is non-zero length. See Section C.8.8.14.4 and \
                        Section C.8.8.14.11.";
        assert!(table_conditions().contains(&("attribute", sentence)));
        let material = |value: &[u8]| dataset(&[(tags::MATERIAL_ID, Vr::Sh, value)]);
        for (value, required) in [(&b""[..], Truth::True), (b"Lead", Truth::False)] {
            assert_eq!(evaluate(sentence, &material(value)), required);
            assert_eq!(forbids_here(sentence, &material(value)), Truth::False);
        }
        assert_eq!(evaluate(sentence, &Dataset::new()), Truth::Unknown);
        assert_eq!(forbids_here(sentence, &Dataset::new()), Truth::Unknown);
    }

    #[test]
    fn a_code_sequence_that_is_a_coded_entry_has_an_item_of_it() {
        let assertion = tags::ASSERTION_CODE_SEQUENCE;
        let condition = "Required if Assertion Code Sequence (0044,0101) is PS3.16 DCM_128604 or \
                         PS3.16 DCM_128624.";
        assert_eq!(
            evaluate(condition, &coded(assertion, &[("128624", "DCM")])),
            Truth::True
        );
        assert_eq!(
            evaluate(condition, &coded(assertion, &[("128603", "DCM")])),
            Truth::False
        );
        let device = tags::DEVICE_TYPE_CODE_SEQUENCE;
        for condition in [
            "Required if Device Type Code Sequence (3010,002E) contains Coded Entry Value PS3.16 \
             DCM_130333.",
            "Required if Device Type Code Sequence (3010,002E) contains either PS3.16 DCM_130331 \
             or PS3.16 DCM_130333.",
        ] {
            assert_eq!(
                evaluate(condition, &coded(device, &[("130333", "DCM")])),
                Truth::True,
                "{condition}"
            );
        }
    }

    /// The context of a sequence item, a level that lists `of_level`, in `root`, an IOD whose
    /// modules list `top_level` at their top level, among them the module `module` with `lists`
    /// there, present as `present`.
    struct Item<'x> {
        of_level: &'x [Tag],
        top_level: &'x [Tag],
        module: ModuleRef<'static>,
        lists: &'x [Tag],
        present: Truth,
    }

    impl Modules for Item<'_> {
        fn present(&self, module: ModuleRef<'_>) -> Truth {
            if module == self.module {
                self.present
            } else {
                Truth::Unknown
            }
        }
        fn lists(&self, module: ModuleRef<'_>, tag: Tag) -> bool {
            module == self.module && self.lists.contains(&tag)
        }
    }

    impl Item<'_> {
        fn evaluate(&self, condition: &str, here: &Dataset<'_>, root: &Dataset<'_>) -> Truth {
            let context = Context {
                here,
                is_of_level: &|tag| self.of_level.contains(&tag),
                root,
                is_top_level: &|tag| self.top_level.contains(&tag),
                modules: self,
                named: &|name| {
                    let mut named = self.of_level.iter().copied().filter(|&tag| {
                        crate::dictionary::get(tag).is_some_and(|entry| entry.name == name)
                    });
                    let first = named.next()?;
                    named.next().is_none().then_some(first)
                },
                item: None,
                frame: None,
                row: None,
                forbidding: false,
                stopped_before: None,
            };
            read(condition).map_or(Truth::Unknown, |c| c.evaluate(&context))
        }
    }

    const ITEM: Item<'static> = Item {
        of_level: &[tags::IMAGE_TYPE, tags::FRAME_TYPE],
        top_level: &[
            tags::SOP_CLASS_UID,
            tags::PIXEL_PRESENTATION,
            tags::PERFORMED_PROTOCOL_CODE_SEQUENCE,
        ],
        module: ModuleRef::Name("Photoacoustic Image Module"),
        lists: &[tags::PIXEL_PRESENTATION],
        present: Truth::True,
    };

    #[test]
    fn an_attribute_of_another_level_is_read_where_the_text_says() {
        let mr = crate::dictionary::uids::LEGACY_CONVERTED_ENHANCED_MR_IMAGE_STORAGE;
        let root = dataset(&[
            (tags::SOP_CLASS_UID, Vr::Ui, format!("{mr}\0").as_bytes()),
            (tags::PIXEL_PRESENTATION, Vr::Cs, b"COLOR "),
        ]);
        let item = dataset(&[(tags::FRAME_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY")]);
        // A top-level attribute of the IOD, named in an item, is read at the top level.
        let legacy = format!(
            "Required if Frame Type (0008,9007) Value 1 is ORIGINAL and SOP Class UID (0008,0016) \
             is not \"{mr}\" (Legacy Converted MR Image Storage), may be present otherwise."
        );
        assert_eq!(ITEM.evaluate(&legacy, &item, &root), Truth::False);
        assert_eq!(
            ITEM.evaluate(&legacy, &item, &Dataset::new()),
            Truth::Unknown
        );
        // One neither of the level nor at the top level: unknown, though absent here.
        let other = "Required if Modality (0008,0060) is not present.";
        assert_eq!(ITEM.evaluate(other, &item, &root), Truth::Unknown);
        // "in the <Name> Module": at the top level, when the module lists it there.
        let module = "Required if Pixel Presentation (0008,9205) in the Photoacoustic Image Module \
                      equals COLOR";
        assert_eq!(ITEM.evaluate(module, &item, &root), Truth::True);
        let unlisted = "Required if Pixel Presentation (0008,9205) in the Section C.8.13.1 equals \
                        COLOR or MIXED.";
        assert_eq!(ITEM.evaluate(unlisted, &item, &root), Truth::Unknown);
        // "at the image level": at the top level.
        let image = "Required if Pixel Presentation (0008,9205) at the image level equals COLOR or \
                     MIXED.";
        assert_eq!(ITEM.evaluate(image, &item, &root), Truth::True);
        // "within <Sequence>": any item of the sequence, found as any attribute.
        let within = "Required if Content Item Modifier Sequence (0040,0441) within Performed \
                      Protocol Code Sequence (0040,0260) contains an Item with the value \
                      (261004008, SCT, \"Diagnostic\") . May be present otherwise.";
        let mut protocol = Dataset::new();
        protocol.insert(DataElement::sequence(
            tags::PERFORMED_PROTOCOL_CODE_SEQUENCE,
            vec![
                coded(tags::CONTENT_ITEM_MODIFIER_SEQUENCE, &[("1", "SCT")]),
                coded(
                    tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
                    &[("261004008", "SCT")],
                ),
            ],
        ));
        assert_eq!(ITEM.evaluate(within, &item, &protocol), Truth::True);
        let mut screening = Dataset::new();
        screening.insert(DataElement::sequence(
            tags::PERFORMED_PROTOCOL_CODE_SEQUENCE,
            vec![coded(
                tags::CONTENT_ITEM_MODIFIER_SEQUENCE,
                &[("360156006", "SCT")],
            )],
        ));
        assert_eq!(ITEM.evaluate(within, &item, &screening), Truth::False);
        assert_eq!(ITEM.evaluate(within, &item, &root), Truth::Unknown);
    }

    #[test]
    fn module_conditions_read_the_modules_of_the_iod() {
        let present = "Required if the Photoacoustic Image Module is present";
        let absent = "Required if the Photoacoustic Image Module is not present";
        let empty = Dataset::new();
        for (state, truth) in [
            (Truth::True, Truth::True),
            (Truth::False, Truth::False),
            (Truth::Unknown, Truth::Unknown),
        ] {
            let item = Item {
                present: state,
                ..ITEM
            };
            assert_eq!(item.evaluate(present, &empty, &empty), truth);
            assert_eq!(item.evaluate(absent, &empty, &empty), !truth);
        }
        let section = "Required if Section C.10.5 is present.";
        let item = Item {
            module: ModuleRef::Section("C.10.5"),
            ..ITEM
        };
        assert_eq!(item.evaluate(section, &empty, &empty), Truth::True);
        assert_eq!(
            read("Required if the Section C.7.6.11 or Section C.7.6.15 is present.")
                .map(|c| c.expression),
            Some(Expression::Any(vec![
                Expression::Clause(
                    Subject::Module(ModuleRef::Section("C.7.6.11")),
                    Test::Present
                ),
                Expression::Clause(
                    Subject::Module(ModuleRef::Section("C.7.6.15")),
                    Test::Present
                ),
            ]))
        );
        // A module has no value.
        assert_eq!(read("Required if Section C.10.5 is YES."), None);
    }

    #[test]
    fn within_a_sequence_only_tests_that_hold_on_an_item_are_read() {
        // Covers: REQ-VAL-0003
        let within = |test: &str| {
            format!(
                "Required if Code Value (0008,0100) within Performed Protocol Code Sequence \
                 (0040,0260) {test}."
            )
        };
        for test in [
            "is present",
            "has a Value",
            "is ABC",
            "is non-zero",
            "is greater than 1",
        ] {
            assert!(read(&within(test)).is_some(), "{test}");
        }
        for test in [
            "is not present",
            "is absent",
            "is empty",
            "is zero length",
            "is zero-length",
            "is not ABC",
            "is absent or not ABC",
            "is absent or has the Value ABC",
        ] {
            assert!(read(&within(test)).is_none(), "{test}");
        }
        // An item that does not hold and one that is unknown: unknown.
        let mut protocol = Dataset::new();
        protocol.insert(DataElement::sequence(
            tags::PERFORMED_PROTOCOL_CODE_SEQUENCE,
            vec![
                dataset(&[(tags::CODE_VALUE, Vr::Sh, b"XYZ")]),
                Dataset::new(),
            ],
        ));
        assert_eq!(evaluate(&within("is ABC"), &protocol), Truth::Unknown);
    }

    #[test]
    fn no_value_is_none_of_the_values_and_no_number() {
        // Covers: REQ-VAL-0003
        let empty = dataset(&[(tags::NUMBER_OF_WEDGES, Vr::Is, b"")]);
        for (test, truth) in [
            ("is not 0", Truth::True),
            ("is 0", Truth::False),
            ("is not zero", Truth::False),
            ("is non-zero", Truth::False),
            ("is zero", Truth::False),
        ] {
            let condition = format!("Required if Number of Wedges (300A,00D0) {test}.");
            assert_eq!(evaluate(&condition, &empty), truth, "{test}");
        }
    }

    #[test]
    fn other_texts_are_unknown() {
        let filled = dataset(&[
            (tags::GRAPHIC_FILLED, Vr::Cs, b"Y"),
            (tags::VALUE_TYPE, Vr::Cs, b"CODE"),
            (tags::GRAPHIC_TYPE, Vr::Cs, b"CIRCLE"),
            (tags::SAMPLES_PER_PIXEL, Vr::Us, &[3, 0]),
            (tags::IMAGE_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY"),
        ]);
        for condition in [
            // None of the values of any value: one value, or every value?
            "Required if any Value of Image Type (0008,0008) is not DERIVED.",
            "Required if a Value of Image Type (0008,0008) is absent or not DERIVED.",
            // And and or mixed without commas.
            "Required if Graphic Filled (0070,0024) equals Y and Value Type (0040,A040) is CODE or \
             Graphic Type (0070,0023) is CIRCLE.",
            // A list of subjects without a test, or with a comma alone.
            "Required if Graphic Filled (0070,0024) and Value Type (0040,A040).",
            "Required if Graphic Filled (0070,0024), Value Type (0040,A040) are present.",
            "Required if Graphic Filled (0070,0024) and Value Type (0040,A040) or Graphic Type \
             (0070,0023) are present.",
            // No test of the forms read.
            "Required if Graphic Filled (0070,0024) is not present or has the Value Y.",
            "Required if Graphic Type (0070,0023) is A (Anterior (front)).",
            "Required if Graphic Type (0070,0023): Value 1 is CIRCLE.",
            "Required if Graphic Type (0070,0023) Value 0 is CIRCLE.",
            "Required if Samples per Pixel (0028,0002) is greater than many.",
            // A second sentence, or a period at the end of the clause.
            "Required if Graphic Filled (0070,0024) equals Y. Shall be one.",
            "Required if Graphic Filled (0070,0024) equals Y. See Section C.10.5. Or not.",
            "Required if Graphic Filled (0070,0024) equals Y..",
            // A name that is not the tag's (a name without a tag is read, if of the level).
            "Required if Graphic Fill (0070,0024) equals Y.",
            "Required if Graphic Filled (0070,00G4) equals Y.",
            "Required if Graphic Filled (0070,0024 equals Y.",
            // Another lead, or other text.
            "Shall not be present if Graphic Filled (0070,0024) equals Y.",
            "if a Modality LUT is to be applied to referenced image(s).",
            "",
            // A module that is no name.
            "Required if the lower-case Module is present.",
            "Required if Section 5 is present.",
            // Coded entries the form does not read: in a nested sequence, or of no code.
            "Required if Concept Name Code Sequence (0040,A043) within Value Type (0040,A040) \
             contains an Item with the value (1, SCT, \"x\").",
            "Required if Concept Name Code Sequence (0040,A043) contains an Item with the value \
             or PS3.16 DCM_111931.",
            "Required if Concept Name Code Sequence (0040,A043) contains an Item with the value \
             (1, SCT).",
            "Required if Concept Name Code Sequence (0040,A043) Value 1 contains an Item with the \
             value PS3.16 DCM_111931.",
        ] {
            assert_eq!(evaluate(condition, &filled), Truth::Unknown, "{condition}");
        }
    }

    #[test]
    fn a_name_that_differs_from_the_dictionarys_is_read_by_its_tag() {
        // Covers: REQ-VAL-0003
        // The names the conditions of PS3.3 give attributes, with the tag (PS3.6 names them
        // otherwise): each is one of the forms of `is_name_of`.
        for (written, tag) in [
            // Case, hyphens and spaces inside a word, the plural of the last word.
            ("Number Of Beams", tags::NUMBER_OF_BEAMS),
            (
                "Multi Planar Reconstruction Style",
                tags::MULTI_PLANAR_RECONSTRUCTION_STYLE,
            ),
            (
                "Radiation Generation Mode Sequence",
                tags::RADIATION_GENERATION_MODE_SEQUENCE,
            ),
            (
                "Number of Radiation Generation Modes",
                tags::NUMBER_OF_RADIATION_GENERATION_MODES,
            ),
            ("DeviceType Code Sequence", tags::DEVICE_TYPE_CODE_SEQUENCE),
            ("Scan Option", tags::SCAN_OPTIONS),
            (
                "Referenced Sample Position",
                tags::REFERENCED_SAMPLE_POSITIONS,
            ),
            // The dictionary's name and "Sequence".
            ("Data Path Assignment Sequence", tags::DATA_PATH_ASSIGNMENT),
            // Words of the dictionary's name left out.
            ("Delivery Type", tags::TREATMENT_DELIVERY_TYPE),
            (
                "Dose Mapping Sequence",
                tags::METERSET_TO_DOSE_MAPPING_SEQUENCE,
            ),
            (
                "Sound Speed Correction Mechanism",
                tags::SOUND_SPEED_CORRECTION_MECHANISM_CODE_SEQUENCE,
            ),
            (
                "Annotation Generation Type",
                tags::ANNOTATION_GROUP_GENERATION_TYPE,
            ),
            (
                "3D Implant Template Group Matching Point",
                tags::THREE_D_IMPLANT_TEMPLATE_GROUP_MEMBER_MATCHING_POINT,
            ),
            // The same words in another order.
            (
                "Patient's Alternative Death Date in Calendar",
                tags::PATIENT_DEATH_DATE_IN_ALTERNATIVE_CALENDAR,
            ),
        ] {
            let condition = format!(
                "Required if {written} ({:04X},{:04X}) is present.",
                tag.as_u32() >> 16,
                tag.as_u32() & 0xFFFF
            );
            let name = crate::dictionary::get(tag).map(|entry| entry.name);
            assert_eq!(
                read(&condition).map(|c| c.expression),
                Some(Expression::Clause(
                    Subject::Attribute {
                        tag,
                        index: Index::One,
                        at: At::Level
                    },
                    Test::Present
                )),
                "{condition} ({name:?})"
            );
        }
    }

    #[test]
    fn a_name_of_another_attribute_is_not_read_by_the_tag() {
        // Covers: REQ-VAL-0003
        for (written, tag) in [
            // A word that is not the dictionary's.
            (
                "Cornea Measurement Type Code Sequence",
                tags::CORNEA_MEASUREMENT_METHOD_CODE_SEQUENCE,
            ),
            // A single word of the name, or less than half of it.
            ("Identifier", tags::FIDUCIAL_IDENTIFIER),
            ("Delivery", tags::TREATMENT_DELIVERY_TYPE),
            // Another attribute's name: Frame Time (0018,1063), not Frame Time Vector.
            ("Frame Time", tags::FRAME_TIME_VECTOR),
            // Three words in another order, a word that differs by more than the plural, a
            // plural in a word that is not the last.
            (
                "Date Death Patient's",
                tags::PATIENT_BIRTH_DATE_IN_ALTERNATIVE_CALENDAR,
            ),
            ("Number of Beam Doses", tags::NUMBER_OF_BEAMS),
            ("Scans Option", tags::SCAN_OPTIONS),
            // Words of the name, not at its ends.
            ("Delivery Type", tags::CONTROL_POINT_DELIVERY_SEQUENCE),
            // An unknown tag.
            ("Dosimetric Objective UID", Tag::new(0x3010, 0x0948)),
        ] {
            let condition = format!(
                "Required if {written} ({:04X},{:04X}) is present.",
                tag.as_u32() >> 16,
                tag.as_u32() & 0xFFFF
            );
            assert_eq!(read(&condition), None, "{condition}");
        }
    }

    #[test]
    fn a_dictionary_name_is_no_name_of_another_attribute() {
        // Covers: REQ-VAL-0003
        use std::collections::HashMap;
        type Names<'a> = Vec<(&'a str, Vec<String>)>;

        if cfg!(miri) {
            return;
        }
        // A pair of dictionary names that a form of `is_name_of` may match shares its first or
        // its last word (the plural aside), or all its words: bucket the names by those, and
        // check each bucket exhaustively.
        let singular = |word: &String| word.strip_suffix('s').unwrap_or(word).to_owned();
        let mut buckets: HashMap<(u8, String), Names<'_>> = HashMap::new();
        for entry in crate::dictionary::entries() {
            assert!(names_tag(entry.name, entry.name), "{}", entry.name);
            let words = name_words(entry.name);
            let (Some(first), Some(last)) = (words.first(), words.last()) else {
                continue;
            };
            let mut all = words.clone();
            all.sort();
            for key in [
                (0, singular(first)),
                (1, singular(last)),
                (2, all.join(" ")),
            ] {
                buckets
                    .entry(key)
                    .or_default()
                    .push((entry.name, words.clone()));
            }
        }
        for names in buckets.values() {
            for (written, written_words) in names {
                for (dictionary, dictionary_words) in names {
                    // The words alone may match: the dictionary's name of another attribute
                    // is never taken for this one.
                    if written_words != dictionary_words
                        && words_match(written_words, dictionary_words)
                    {
                        assert!(
                            !names_tag(written, dictionary),
                            "{written} is taken for {dictionary}"
                        );
                    }
                }
            }
        }
    }

    /// The names the tables give an attribute that are not the dictionary's, and are taken for
    /// it, with the dictionary's: (PS3.3 name, PS3.6 name).
    ///
    /// "Defined Device Index" is the end of "whereReferenced Defined Device Index (300A,0602)", a
    /// typo of a text that is no clause of its own, which the longest-suffix search of the test
    /// finds; the clause parser takes a name from the start of a clause, so never this one.
    const OBSERVED_NAMES: &[(&str, &str)] = &[
        (
            "3D Implant Template Group Matching Point",
            "3D Implant Template Group Member Matching Point",
        ),
        ("Data Path Assignment Sequence", "Data Path Assignment"),
        ("Defined Device Index", "Referenced Defined Device Index"),
        ("Delivery Type", "Treatment Delivery Type"),
        ("DeviceType Code Sequence", "Device Type Code Sequence"),
        ("Dose Mapping Sequence", "Meterset to Dose Mapping Sequence"),
        (
            "Multi Planar Reconstruction Style",
            "Multi-Planar Reconstruction Style",
        ),
        ("Number Of Beams", "Number of Beams"),
        (
            "Number of Radiation Generation Modes",
            "Number of Radiation GenerationModes",
        ),
        (
            "Patient's Alternative Death Date in Calendar",
            "Patient's Death Date in Alternative Calendar",
        ),
        (
            "Radiation Generation Mode Sequence",
            "Radiation GenerationMode Sequence",
        ),
        ("Referenced Sample Position", "Referenced Sample Positions"),
        ("Scan Option", "Scan Options"),
        (
            "Sound Speed Correction Mechanism",
            "Sound Speed Correction Mechanism Code Sequence",
        ),
    ];

    #[test]
    // A scan of the static tables in safe code: Miri sees nothing in it that the tests of single
    // conditions do not reach, and takes over half an hour for each of the three.
    #[cfg_attr(miri, ignore)]
    fn the_names_the_tables_give_that_are_not_the_dictionarys_are_the_observed_ones() {
        // Covers: REQ-VAL-0003
        // Of each tag in a condition of the tables, the longest words before it that are a name
        // of its attribute: those that are not the dictionary's name are exactly the observed
        // ones, so that a new edition, or dictionary, that adds one is noticed.
        let mut accepted = std::collections::BTreeSet::new();
        for (_, condition) in table_conditions() {
            for (open, _) in condition.match_indices(" (") {
                let Some(tag) = condition.get(open + 2..open + 11).and_then(parse_tag) else {
                    continue;
                };
                let Some(entry) = crate::dictionary::get(tag) else {
                    continue;
                };
                if condition
                    .get(open + 11..)
                    .is_none_or(|rest| !rest.starts_with(')'))
                {
                    continue;
                }
                let before = condition.get(..open).unwrap_or_default();
                let starts =
                    std::iter::once(0).chain(before.match_indices(' ').map(|(at, _)| at + 1));
                let longest = starts
                    .map(|start| before.get(start..).unwrap_or_default())
                    .find(|written| names_tag(written, entry.name));
                if let Some(written) = longest
                    && written != entry.name
                {
                    accepted.insert((written, entry.name));
                }
            }
        }
        let accepted: Vec<_> = accepted.into_iter().collect();
        assert_eq!(accepted, OBSERVED_NAMES);
    }

    #[test]
    fn a_joint_inside_a_name_is_no_joint() {
        // Covers: REQ-VAL-0003
        // "Physical and Geometric Content Detail Flag" is not a name that ends the other, a
        // subject after an "and".
        let condition = "Required if RT Radiation Physical and Geometric Content Detail Flag \
                         (300A,0638) is FULL.";
        assert_eq!(
            read(condition).map(|c| c.expression),
            Some(Expression::Clause(
                Subject::Attribute {
                    tag: tags::RT_RADIATION_PHYSICAL_AND_GEOMETRIC_CONTENT_DETAIL_FLAG,
                    index: Index::One,
                    at: At::Level
                },
                Test::Values {
                    values: vec![Literal::Code("FULL")],
                    negated: false,
                    absent: Truth::Unknown
                }
            ))
        );
    }

    #[test]
    fn an_attribute_named_without_its_tag_is_the_one_of_that_name_at_the_level() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.7-11b: "Required if Frame Type is present": Frame Type (0008,9007) is of
        // the level, Image Type (0008,0008) is, too; Modality (0008,0060) is of neither.
        let here = dataset(&[(tags::FRAME_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY")]);
        let root = Dataset::new();
        assert_eq!(
            ITEM.evaluate("Required if Frame Type is present.", &here, &root),
            Truth::True
        );
        assert_eq!(
            ITEM.evaluate("Required if Frame Type is not present.", &here, &root),
            Truth::False
        );
        assert_eq!(
            ITEM.evaluate("Required if the Frame Type is present.", &here, &root),
            Truth::True
        );
        assert_eq!(
            ITEM.evaluate("Required if Image Type is present.", &here, &root),
            Truth::False
        );
        // Not of the level: unknown, absent here or not.
        let with_modality = dataset(&[(tags::MODALITY, Vr::Cs, b"CT")]);
        for condition in [
            "Required if Modality is present.",
            "Required if Modality is not present.",
            "Required if Modality = CT.",
            "Required if Modality is CT.",
        ] {
            assert_eq!(
                ITEM.evaluate(condition, &here, &root),
                Truth::Unknown,
                "{condition}"
            );
            assert_eq!(
                ITEM.evaluate(condition, &with_modality, &root),
                Truth::Unknown,
                "{condition}"
            );
        }
        // Read, with a test of its value.
        assert_eq!(
            read("Required if Frame Type = ORIGINAL.").map(|c| c.expression),
            Some(Expression::Clause(
                Subject::Named("Frame Type"),
                Test::Values {
                    values: vec![Literal::Code("ORIGINAL")],
                    negated: false,
                    absent: Truth::Unknown
                }
            ))
        );
        // Not read: no name of the dictionary, no test, another level or value index.
        for condition in [
            "Required if the Frame is present.",
            "Required if the Patient is a non-human organism.",
            "Required if Frame Type.",
            "Required if Frame Type is.",
            "Required if Frame Type may be present.",
            "Required if Value 1 of Frame Type is ORIGINAL.",
            "Required if any Value of Frame Type is ORIGINAL.",
            "Required if Frame Type within the Frame Type is present.",
            "Required if Frame Type contains an Item with the value PS3.16 DCM_111931.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    /// The distinct condition texts of the tables, by kind: of attributes, inclusions and
    /// modules.
    fn table_conditions() -> std::collections::BTreeSet<(&'static str, &'static str)> {
        use crate::iod::{Entry, Usage, iods};
        use std::collections::{BTreeSet, HashSet};

        /// The distinct condition texts of attributes and inclusions under `entries`, by kind.
        fn walk(
            entries: &'static [Entry],
            seen: &mut HashSet<usize>,
            out: &mut BTreeSet<(&'static str, &'static str)>,
        ) {
            for entry in entries {
                match entry {
                    Entry::Include(inclusion) => {
                        if let Some(condition) = inclusion.condition {
                            out.insert(("inclusion", condition));
                        }
                        if seen.insert(std::ptr::from_ref(inclusion.table).addr()) {
                            walk(inclusion.table.entries, seen, out);
                        }
                    }
                    Entry::Attribute(attribute) => {
                        if let Some(condition) = attribute.condition {
                            out.insert(("attribute", condition));
                        }
                        walk(attribute.items, seen, out);
                    }
                    // The rows that name no single attribute have no condition.
                    _ => {}
                }
            }
        }

        let mut seen = HashSet::new();
        let mut conditions = BTreeSet::new();
        for iod in iods() {
            for row in iod.modules {
                if let Usage::Conditional(condition) = row.usage {
                    conditions.insert(("module", condition));
                }
                if seen.insert(std::ptr::from_ref(row.module).addr()) {
                    walk(row.module.entries, &mut seen, &mut conditions);
                }
            }
        }
        conditions
    }

    /// The form of one clause, for the counts.
    fn clause(subject: &Subject<'_>, test: &Test<'_>) -> &'static str {
        match (subject, test) {
            (Subject::Module(_), _) => "module",
            (
                Subject::Attribute {
                    at: At::Within(_) | At::Module(_) | At::Root,
                    ..
                },
                _,
            ) => "elsewhere",
            (
                Subject::Attribute {
                    at: At::Here(_), ..
                },
                _,
            ) => "this item",
            (Subject::Attribute { at: At::Frame, .. }, _) => "this frame",
            (_, Test::Items { .. }) => "item count",
            (_, Test::Present) => "present",
            (_, Test::Absent) => "absent",
            (_, Test::HasValue { .. } | Test::NoValue) => "has a value",
            (_, Test::Compare { .. }) => "number",
            (_, Test::Codes(_)) => "contains an item",
            (_, Test::Values { values, .. })
                if values.iter().any(|v| matches!(v, Literal::Uid(_))) =>
            {
                "uid"
            }
            (_, Test::Values { values, .. })
                if values.iter().any(|v| matches!(v, Literal::Tag(_))) =>
            {
                "tag"
            }
            (
                Subject::Attribute {
                    index: Index::Any, ..
                },
                _,
            ) => "any value is",
            (_, Test::Values { negated: true, .. }) => "is not",
            (
                _,
                Test::Values {
                    absent: Truth::False,
                    ..
                },
            ) => "is present and has",
            (
                _,
                Test::Values {
                    absent: Truth::True,
                    ..
                },
            ) => "is absent or has",
            (_, Test::Values { values, .. }) if values.len() > 1 => "is one of",
            (_, Test::Values { .. }) => "is",
        }
    }

    /// Whether `expression` has a clause not read.
    fn partial(expression: &Expression<'_>) -> bool {
        match expression {
            Expression::Unread | Expression::FirstOrChange { change: None, .. } => true,
            Expression::All(all) | Expression::Any(all) => all.iter().any(partial),
            Expression::Always
            | Expression::Never
            | Expression::OneOrBoth(_)
            | Expression::ExclusiveWith(_)
            | Expression::ReferencesInstance
            | Expression::ReferencesRelatedInstance
            | Expression::DeviceControlPoint(..)
            | Expression::FirstOrChange {
                change: Some(_), ..
            }
            | Expression::Clause(..)
            | Expression::Item(..) => false,
        }
    }

    /// The form `condition` is read as, for [`the_conditions_read_are_counted`].
    fn form(condition: &str) -> &'static str {
        match read(condition).map(|c| c.expression) {
            // A clause not read alone is never read: the text needs a clause read.
            None | Some(Expression::Unread) => "unknown",
            Some(Expression::Always) => "policy",
            Some(Expression::Never) => "never",
            Some(Expression::OneOrBoth(_)) => "one or both",
            Some(Expression::ExclusiveWith(_)) => "mutually exclusive",
            Some(Expression::ReferencesInstance) => "references an instance",
            Some(Expression::ReferencesRelatedInstance) => "references a related instance",
            Some(Expression::DeviceControlPoint(..)) => "device control point",
            Some(Expression::Item(..)) => "item place",
            Some(Expression::FirstOrChange {
                change: Some(_), ..
            }) => "first item or change",
            Some(Expression::FirstOrChange { change: None, .. }) => "partly first item",
            Some(Expression::Clause(subject, test)) => clause(&subject, &test),
            Some(expression @ Expression::All(_)) if partial(&expression) => "partly and",
            Some(expression @ Expression::Any(_)) if partial(&expression) => "partly or",
            Some(Expression::All(_)) => "and",
            Some(Expression::Any(_)) => "or",
        }
    }

    /// The forms the evaluator reads, counted over the distinct condition texts of the tables:
    /// a new edition that rewords a condition changes the counts here rather than going unknown
    /// silently. Each text read by its own is there word for word. A text read with a clause not
    /// read ([Clauses not read](super#clauses-not-read)) counts as "partly" read. The guards on
    /// those are a list of what is known to reach past a clause, not a proof: when a new edition
    /// shifts a "partly" count, a person looks at what each new such text is read as.
    #[test]
    // A scan of the static tables in safe code: Miri sees nothing in it that the tests of single
    // conditions do not reach, and takes over half an hour for each of the three.
    #[cfg_attr(miri, ignore)]
    fn the_conditions_read_are_counted() {
        use std::collections::BTreeMap;

        let conditions = table_conditions();
        assert!(conditions.contains(&("inclusion", BY_VALUE)));
        assert!(conditions.contains(&("inclusion", NOT_STOW_RS_METADATA)));
        for text in [
            REFERENCES_INSTANCE,
            REFERENCES_NO_INSTANCE,
            REFERENCES_RELATED_INSTANCE,
        ] {
            assert!(conditions.contains(&("attribute", text)), "{text}");
        }

        let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
        for &(kind, condition) in &conditions {
            let form = form(condition);
            *counts.entry((kind, form)).or_default() += 1;
        }
        let expected: BTreeMap<(&str, &str), usize> = [
            (("attribute", "present"), 68),
            (("attribute", "absent"), 84),
            (("attribute", "has a value"), 18),
            (("attribute", "is"), 196),
            (("attribute", "is one of"), 44),
            (("attribute", "is not"), 13),
            (("attribute", "is present and has"), 13),
            (("attribute", "is absent or has"), 2),
            (("attribute", "any value is"), 4),
            (("attribute", "number"), 26),
            (("attribute", "uid"), 13),
            (("attribute", "tag"), 19),
            (("attribute", "contains an item"), 23),
            (("attribute", "elsewhere"), 4),
            (("attribute", "item count"), 4),
            (("attribute", "this item"), 2),
            (("attribute", "module"), 1),
            (("attribute", "and"), 147),
            (("attribute", "or"), 26),
            (("attribute", "partly and"), 20),
            (("attribute", "partly or"), 1),
            (("attribute", "first item or change"), 45),
            (("attribute", "partly first item"), 1),
            (("attribute", "one or both"), 1),
            (("attribute", "mutually exclusive"), 2),
            (("attribute", "never"), 2),
            (("attribute", "device control point"), 8),
            (("attribute", "references an instance"), 2),
            (("attribute", "references a related instance"), 1),
            (("attribute", "unknown"), 415),
            (("inclusion", "absent"), 1),
            (("inclusion", "is"), 11),
            (("inclusion", "contains an item"), 1),
            (("inclusion", "policy"), 1),
            (("inclusion", "unknown"), 1),
            (("module", "is"), 20),
            (("module", "is one of"), 4),
            (("module", "is not"), 1),
            (("module", "is present and has"), 4),
            (("module", "is absent or has"), 1),
            (("module", "tag"), 1),
            (("module", "number"), 1),
            (("module", "elsewhere"), 5),
            (("module", "module"), 6),
            (("module", "and"), 1),
            (("module", "or"), 2),
            (("module", "partly and"), 3),
            (("module", "partly or"), 1),
            (("module", "unknown"), 85),
        ]
        .into_iter()
        .collect();
        assert_eq!(counts, expected);

        // Those with a second condition ("May be present if …", "Otherwise may be present if …"),
        // all of attributes, each read whole but one: "May be present otherwise if the referenced
        // image(s) are grayscale" (Softcopy VOI LUT Sequence (0028,3110), PS3.3 §C.11.33).
        let second: Vec<(&str, Expression<'_>)> = conditions
            .iter()
            .filter_map(|&(kind, condition)| match read(condition)?.otherwise {
                Otherwise::MayBePresentIf(expression) => Some((kind, expression)),
                Otherwise::NotPresent | Otherwise::MayBePresent => None,
            })
            .collect();
        assert_eq!(second.len(), 37);
        assert!(second.iter().all(|&(kind, _)| kind == "attribute"));
        let unread: Vec<_> = second.iter().filter(|(_, e)| partial(e)).collect();
        assert_eq!(unread, [&("attribute", Expression::Unread)]);
    }

    /// What `condition` gives in `here`, an item of the sequence `item` says, in `root`, with the
    /// attributes of `here` all of its level, and the groups of the frame `frame`.
    fn in_item(
        condition: &str,
        here: &Dataset<'_>,
        root: &Dataset<'_>,
        item: Option<ItemPosition<'_, '_>>,
        frame: Option<FrameGroups<'_, '_>>,
    ) -> Truth {
        /// No module known.
        struct NoModules;
        impl Modules for NoModules {
            fn present(&self, _: ModuleRef<'_>) -> Truth {
                Truth::Unknown
            }
            fn lists(&self, _: ModuleRef<'_>, _: Tag) -> bool {
                false
            }
        }
        let context = Context {
            here,
            is_of_level: &|tag| tag != tags::IMAGE_TYPE && tag != tags::SOP_CLASS_UID,
            root,
            is_top_level: &|tag| tag == tags::IMAGE_TYPE || tag == tags::SOP_CLASS_UID,
            modules: &NoModules,
            named: &|_| None,
            item,
            frame,
            row: None,
            forbidding: false,
            stopped_before: None,
        };
        read(condition).map_or(Truth::Unknown, |condition| condition.evaluate(&context))
    }

    /// A sequence of `n` items without attributes.
    fn items(tag: Tag, n: usize) -> DataElement<'static> {
        DataElement::sequence(tag, (0..n).map(|_| Dataset::new()).collect())
    }

    #[test]
    fn the_number_of_items_of_a_sequence_is_read() {
        // Covers: REQ-VAL-0003
        // The wordings of PS3.3's conditions on a number of Items (PS3.3 Tables C.8-39, C.27.6-1,
        // C.11.27-1 and C.36.22-1), all on one sequence: "has more than one Item", "is present and
        // contains more than one Item", "the number of Items in … is greater than 1", and "is not
        // present or has zero Items"; and "has multiple Items", a variant the reader also accepts
        // of "contains multiple Items" (PS3.3 Table C.8.17.5-1).
        let more = [
            "Required if Prescription Overview Sequence (300C,0114) has more than one Item. May \
             be present otherwise.",
            "Required when Prescription Overview Sequence (300C,0114) is present and contains \
             more than one Item.",
            "Required if the number of Items in Prescription Overview Sequence (300C,0114) is \
             greater than 1.",
            "Required if Prescription Overview Sequence (300C,0114) has multiple Items.",
        ];
        let sequence = |n: Option<usize>| {
            let mut data = Dataset::new();
            if let Some(n) = n {
                data.insert(items(tags::PRESCRIPTION_OVERVIEW_SEQUENCE, n));
            }
            data
        };
        for condition in more {
            assert_eq!(evaluate(condition, &sequence(Some(2))), Truth::True);
            assert_eq!(evaluate(condition, &sequence(Some(1))), Truth::False);
            assert_eq!(evaluate(condition, &sequence(Some(0))), Truth::False);
            // Absent, it has no Items.
            assert_eq!(evaluate(condition, &sequence(None)), Truth::False);
        }
        let none = "Required if Prescription Overview Sequence (300C,0114) is not present or has \
                    zero Items. May be present otherwise.";
        assert_eq!(evaluate(none, &sequence(None)), Truth::True);
        assert_eq!(evaluate(none, &sequence(Some(0))), Truth::True);
        assert_eq!(evaluate(none, &sequence(Some(1))), Truth::False);
        // Not a sequence: not known.
        let not_sequence = dataset(&[(tags::PRESCRIPTION_OVERVIEW_SEQUENCE, Vr::Lo, b"A ")]);
        assert_eq!(evaluate(more[0], &not_sequence), Truth::Unknown);
        // Where the count is that of an Instance other than this, or prose that the count may
        // not be the whole of is part of the text, nothing is read.
        for condition in [
            "Required if the referenced plan has more than one Fraction Group Sequence (300A,0070) \
             Item.",
            "Required if there is more than one Item in Exposure Sequence (3002,0030), and image is \
             a Multi-frame Image.",
            "Required if Prescription Overview Sequence (300C,0114) has more than one Item in the \
             referenced plan.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    #[test]
    fn an_attribute_in_this_item_is_read_in_the_item_the_condition_is_in() {
        // Covers: REQ-VAL-0003
        let present = "Required if Encapsulated Document (0042,0011) is present in this Sequence \
                       Item.";
        let absent = "Required if Encapsulated Document (0042,0011) is not present in this Item.";
        let of = "Required if Frame of Reference UID (0020,0052) is present in this Item of the \
                  Fiducial Set Sequence (0070,031C). Shall not be present otherwise.";
        let root = Dataset::new();
        let with = dataset(&[(tags::ENCAPSULATED_DOCUMENT, Vr::Ob, b"ab")]);
        let without = Dataset::new();
        let one = [Dataset::new()];
        let one = SequenceItems::new(&one, false);
        let position = |sequence: Tag| {
            Some(ItemPosition {
                sequence,
                index: 0,
                items: &one,
            })
        };
        let any = position(tags::CONTENT_SEQUENCE);
        assert_eq!(in_item(present, &with, &root, any, None), Truth::True);
        assert_eq!(in_item(present, &without, &root, any, None), Truth::False);
        assert_eq!(in_item(absent, &with, &root, any, None), Truth::False);
        assert_eq!(in_item(absent, &without, &root, any, None), Truth::True);
        // At the top level, no item: the clause says nothing.
        assert_eq!(in_item(present, &with, &root, None, None), Truth::Unknown);
        assert_eq!(in_item(absent, &without, &root, None, None), Truth::Unknown);
        // "of the Fiducial Set Sequence": only in an item of that sequence.
        let reference = dataset(&[(tags::FRAME_OF_REFERENCE_UID, Vr::Ui, b"1.2.3\0")]);
        let fiducial = position(tags::FIDUCIAL_SET_SEQUENCE);
        assert_eq!(in_item(of, &reference, &root, fiducial, None), Truth::True);
        assert_eq!(in_item(of, &without, &root, fiducial, None), Truth::False);
        assert_eq!(in_item(of, &reference, &root, any, None), Truth::Unknown);
        // Another item too ("nor in the containing … Item"), or a test but of presence: not read.
        for condition in [
            "Required if Encapsulated Document (0042,0011) is not present in this Sequence Item \
             nor in the containing Track Set Sequence (0066,0101) Item.",
            "Required if Encapsulated Document (0042,0011) is ABC in this Sequence Item.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    #[test]
    fn the_place_of_an_item_among_its_sequence_is_read() {
        // Covers: REQ-VAL-0003
        let first = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                     Angle changes during Beam.";
        let untagged = "Required for first Item in Control Point Sequence, or if Snout Position \
                        changes during Beam.";
        let here = Dataset::new();
        let all = vec![Dataset::new(); 3];
        let lists: Vec<SequenceItems<'_, '_>> = (0..=all.len())
            .map(|count| SequenceItems::new(&all[..count], false))
            .collect();
        let at = |sequence: Tag, index: usize, count: usize| {
            Some(ItemPosition {
                sequence,
                index,
                items: &lists[count],
            })
        };
        // The tagged name is that sequence; "Control Point Sequence" without a tag, in the Ion
        // tables, is the item's own sequence of the Ion control points.
        for (condition, own, others) in [
            (
                first,
                &[tags::CONTROL_POINT_SEQUENCE][..],
                &[
                    tags::ION_CONTROL_POINT_SEQUENCE,
                    tags::CONTROL_POINT_DELIVERY_SEQUENCE,
                ][..],
            ),
            (
                untagged,
                &ION_CONTROL_POINTS[..],
                &[
                    tags::CONTROL_POINT_SEQUENCE,
                    tags::CONTROL_POINT_DELIVERY_SEQUENCE,
                ][..],
            ),
        ] {
            for &sequence in own {
                let in_control_point =
                    |index: usize| in_item(condition, &here, &here, at(sequence, index, 3), None);
                // The first item: required; any other: as the change, here none stated.
                assert_eq!(in_control_point(0), Truth::True, "{condition}");
                assert_eq!(in_control_point(1), Truth::False, "{condition}");
            }
            // The item of another sequence, or no item at all: not known.
            for &sequence in others {
                for index in 0..3 {
                    assert_eq!(
                        in_item(condition, &here, &here, at(sequence, index, 3), None),
                        Truth::Unknown,
                        "{condition} {sequence}"
                    );
                }
            }
            assert_eq!(in_item(condition, &here, &here, None, None), Truth::Unknown);
        }
        // More words around the change, which the evaluator does not read: nothing is read.
        for condition in [
            "Required for first Item of Control Point Sequence (300A,0111), or if Nominal Beam \
             Energy changes during Beam, and KVP (0018,0060) is not present.",
            "Required for first Item of Control Point Sequence (300A,0111) if Number of Wedges \
             (300A,00D0) is non-zero, and in subsequent control points if Wedge Position \
             (300A,0118) changes during Beam.",
            "Required for first Item of Control Point Sequence (300A,0111), or if the Values of \
             the Beam Limiting Device change during Beam and if Enhanced RT Beam Limiting Device \
             Definition Flag (3008,00A3) is present and has the Value YES.",
            // A name that is not one attribute's.
            "Required for first Item of Beam, or if Gantry Angle changes during Beam.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }

        // "all but the last Item in this Sequence and for the last Item if …"
        let last = "Required for all but the last Item in this Sequence and for the last Item if \
                    Depth Value Averaging Flag (300A,0093) has a Value of NO.";
        let flag = |value: &[u8]| dataset(&[(tags::DEPTH_VALUE_AVERAGING_FLAG, Vr::Cs, value)]);
        let sequence = tags::CONTENT_SEQUENCE;
        // Not the last: the flag does not matter.
        assert_eq!(
            in_item(last, &flag(b"YES "), &here, at(sequence, 0, 2), None),
            Truth::True
        );
        // The last: the flag does.
        assert_eq!(
            in_item(last, &flag(b"NO"), &here, at(sequence, 1, 2), None),
            Truth::True
        );
        assert_eq!(
            in_item(last, &flag(b"YES "), &here, at(sequence, 1, 2), None),
            Truth::False
        );
        assert_eq!(
            in_item(last, &here, &here, at(sequence, 1, 2), None),
            Truth::Unknown
        );
        assert_eq!(in_item(last, &here, &here, None, None), Truth::Unknown);
    }

    proptest::proptest! {
        /// Among `count` items, the item at `index` is the first or not, the last or not, and the
        /// conditions that read the place give just that.
        #[test]
        fn the_place_of_an_item_is_one_of_first_and_last(count in 1_usize..8, pick in 0_usize..8) {
            // Covers: REQ-VAL-0003
            let index = pick % count;
            let here = Dataset::new();
            let items = vec![Dataset::new(); count];
            let items = SequenceItems::new(&items, false);
            let item = Some(ItemPosition {
                sequence: tags::CONTROL_POINT_SEQUENCE,
                index,
                items: &items,
            });
            let first = "Required for first Item of Control Point Sequence (300A,0111), or if \
                         Gantry Angle changes during Beam.";
            // No item states a Gantry Angle: no change.
            proptest::prop_assert_eq!(
                in_item(first, &here, &here, item, None),
                Truth::from(index == 0)
            );
            let last = "Required for all but the last Item in this Sequence and for the last \
                        Item if Depth Value Averaging Flag (300A,0093) has a Value of NO.";
            // With the flag as the condition wants it, every item is required.
            let no = dataset(&[(tags::DEPTH_VALUE_AVERAGING_FLAG, Vr::Cs, b"NO")]);
            proptest::prop_assert_eq!(in_item(last, &no, &here, item, None), Truth::True);
            let yes = dataset(&[(tags::DEPTH_VALUE_AVERAGING_FLAG, Vr::Cs, b"YES ")]);
            proptest::prop_assert_eq!(
                in_item(last, &yes, &here, item, None),
                Truth::from(index + 1 != count)
            );
        }
    }

    /// The functional group of a frame that has a Frame Type, if `frame_type` is given: an item
    /// of the CT Image Frame Type Sequence.
    fn group(frame_type: Option<&[u8]>) -> Dataset<'static> {
        let mut groups = Dataset::new();
        if let Some(value) = frame_type {
            let item = dataset(&[(tags::FRAME_TYPE, Vr::Cs, value)]);
            groups.insert(DataElement::sequence(
                tags::CT_IMAGE_FRAME_TYPE_SEQUENCE,
                vec![item],
            ));
        }
        groups
    }

    #[test]
    fn a_value_of_this_frame_is_that_of_the_frames_functional_groups() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-125 (CT X-Ray Details Macro).
        let condition = "Required if Frame Type (0008,9007) Value 1 of this Frame is ORIGINAL or \
                         Image Type (0008,0008) Value 1 is ORIGINAL. May be present otherwise.";
        let image_type = |value: &[u8]| dataset(&[(tags::IMAGE_TYPE, Vr::Cs, value)]);
        let here = Dataset::new();
        let one = [Dataset::new()];
        let one = SequenceItems::new(&one, false);
        let item = Some(ItemPosition {
            sequence: tags::CTX_RAY_DETAILS_SEQUENCE,
            index: 0,
            items: &one,
        });
        let derived = image_type(b"DERIVED\\PRIMARY");
        let eval = |root: &Dataset<'_>, frame: Option<FrameGroups<'_, '_>>| {
            in_item(condition, &here, root, item, frame)
        };
        let (original_frame, derived_frame) = (
            group(Some(b"ORIGINAL\\PRIMARY")),
            group(Some(b"DERIVED\\PRIMARY")),
        );
        let per_frame = |frame: &Dataset<'_>, shared: Option<&Dataset<'_>>| {
            let groups = FrameGroups {
                per_frame: Some(frame),
                shared,
            };
            eval(&derived, Some(groups))
        };
        // The frame's own Frame Type is read; the Image Type is DERIVED here.
        assert_eq!(per_frame(&original_frame, None), Truth::True);
        assert_eq!(per_frame(&derived_frame, None), Truth::False);
        // The Frame Type group is the shared one.
        assert_eq!(
            per_frame(&Dataset::new(), Some(&original_frame)),
            Truth::True
        );
        assert_eq!(
            per_frame(&Dataset::new(), Some(&derived_frame)),
            Truth::False
        );
        // No group has a Frame Type: the frame's is not known.
        assert_eq!(per_frame(&Dataset::new(), None), Truth::Unknown);
        // Two groups that have one: not known which is the frame's.
        let mut two = group(Some(b"DERIVED\\PRIMARY"));
        two.insert(DataElement::sequence(
            tags::MR_IMAGE_FRAME_TYPE_SEQUENCE,
            vec![dataset(&[(tags::FRAME_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY")])],
        ));
        assert_eq!(per_frame(&two, None), Truth::Unknown);
        // A group of two items: not known which holds it.
        let mut long = Dataset::new();
        long.insert(DataElement::sequence(
            tags::CT_IMAGE_FRAME_TYPE_SEQUENCE,
            vec![
                dataset(&[(tags::FRAME_TYPE, Vr::Cs, b"ORIGINAL\\PRIMARY")]),
                Dataset::new(),
            ],
        ));
        assert_eq!(per_frame(&long, None), Truth::Unknown);
        // In the shared groups, which are every frame's, with the Frame Type there; and in none.
        let shared = FrameGroups {
            per_frame: None,
            shared: Some(&original_frame),
        };
        assert_eq!(eval(&derived, Some(shared)), Truth::True);
        let nowhere = FrameGroups {
            per_frame: None,
            shared: None,
        };
        assert_eq!(eval(&derived, Some(nowhere)), Truth::Unknown);
        assert_eq!(eval(&derived, None), Truth::Unknown);
        // The Image Type of this Frame is the instance's, but in a frame only.
        let of_frame = "Required if Image Type (0008,0008) Value 1 of this Frame is ORIGINAL or \
                        MIXED and SOP Class UID (0008,0016) is not \"1.2.3\".";
        let mut classed = image_type(b"MIXED");
        classed.insert(DataElement::bytes(
            tags::SOP_CLASS_UID,
            Vr::Ui,
            b"1.2.3\0".to_vec(),
        ));
        let frame = FrameGroups {
            per_frame: Some(&derived_frame),
            shared: None,
        };
        // The class is the one the clause excludes: false, in a frame or not.
        assert_eq!(
            in_item(of_frame, &here, &classed, item, Some(frame)),
            Truth::False
        );
        assert_eq!(in_item(of_frame, &here, &classed, item, None), Truth::False);
        let other_class = dataset(&[
            (tags::IMAGE_TYPE, Vr::Cs, b"MIXED"),
            (tags::SOP_CLASS_UID, Vr::Ui, b"1.2.4\0"),
        ]);
        assert_eq!(
            in_item(of_frame, &here, &other_class, item, Some(frame)),
            Truth::True
        );
        assert_eq!(
            in_item(of_frame, &here, &other_class, item, None),
            Truth::Unknown
        );
        // Of another attribute, or of no value given: not read.
        for condition in [
            "Required if Volumetric Properties (0008,9206) Value 1 of this Frame is VOLUME.",
            "Required if Frame Type (0008,9007) of this Frame is ORIGINAL.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    /// What `condition` gives on `here`, the condition of the row `row`, the attributes `of_level`
    /// alone of the level of `here`.
    fn on_row(condition: &str, here: &Dataset<'_>, row: Option<Tag>, of_level: &[Tag]) -> Truth {
        /// No module known.
        struct NoModules;
        impl Modules for NoModules {
            fn present(&self, _: ModuleRef<'_>) -> Truth {
                Truth::Unknown
            }
            fn lists(&self, _: ModuleRef<'_>, _: Tag) -> bool {
                false
            }
        }
        let context = Context {
            here,
            is_of_level: &|tag| of_level.contains(&tag),
            root: here,
            is_top_level: &|_| false,
            modules: &NoModules,
            named: &|_| None,
            item: None,
            frame: None,
            row,
            forbidding: false,
            stopped_before: None,
        };
        read(condition).map_or(Truth::Unknown, |condition| condition.evaluate(&context))
    }

    /// A data set of empty sequences, one per tag of `sequences`.
    fn with_sequences(sequences: &[Tag]) -> Dataset<'static> {
        let mut dataset = Dataset::new();
        for &tag in sequences {
            dataset.insert(items(tag, 1));
        }
        dataset
    }

    #[test]
    fn either_one_or_both_requires_the_row_when_the_others_are_absent() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.10-5, the rows of Text Object Sequence and Graphic Object Sequence.
        let condition = "Either one or both of Text Object Sequence (0070,0008) or Graphic Object \
                         Sequence (0070,0009) are required.";
        let (text, graphic) = (tags::TEXT_OBJECT_SEQUENCE, tags::GRAPHIC_OBJECT_SEQUENCE);
        let level = [text, graphic];
        let none = Dataset::new();
        // Neither there: each row is required.
        assert_eq!(on_row(condition, &none, Some(text), &level), Truth::True);
        assert_eq!(on_row(condition, &none, Some(graphic), &level), Truth::True);
        // The other there: not required.
        let graphics = with_sequences(&[graphic]);
        assert_eq!(
            on_row(condition, &graphics, Some(text), &level),
            Truth::False
        );
        let texts = with_sequences(&[text]);
        assert_eq!(
            on_row(condition, &texts, Some(graphic), &level),
            Truth::False
        );
        // The other of no level known, a row not listed, or no row: unknown.
        assert_eq!(
            on_row(condition, &none, Some(text), &[text]),
            Truth::Unknown
        );
        assert_eq!(
            on_row(condition, &none, Some(tags::UNFORMATTED_TEXT_VALUE), &level),
            Truth::Unknown
        );
        assert_eq!(on_row(condition, &none, None, &level), Truth::Unknown);
        assert_eq!(evaluate(condition, &none), Truth::Unknown);

        // Three attributes, each other one absent.
        let three = "Either one or both of Text Object Sequence (0070,0008), Graphic Object \
                     Sequence (0070,0009) or Unformatted Text Value (0070,0006) are required.";
        let level = [text, graphic, tags::UNFORMATTED_TEXT_VALUE];
        assert_eq!(on_row(three, &none, Some(text), &level), Truth::True);
        assert_eq!(on_row(three, &graphics, Some(text), &level), Truth::False);
        assert_eq!(
            on_row(three, &graphics, Some(tags::UNFORMATTED_TEXT_VALUE), &level),
            Truth::False
        );

        // Read strictly: attributes named with their tags, two at least, the sentence alone.
        for condition in [
            "Either one or both of Text Object Sequence (0070,0008) are required.",
            "Either one or both of Text Object Sequence (0070,0008) or Graphic Object Sequence \
             (0070,0008) are required.",
            "Either one or both of Text Object Sequence (0070,0008) or Graphic Objects (0070,0009) \
             are required.",
            "Either one or both of Text Object Sequence (0070,0008) or Graphic Object Sequence \
             (0070,0009) are required if X (0070,0024) is Y.",
            "Either one or both of Text Object Sequence (0070,0008) or Graphic Object Sequence \
             (0070,0009) are required. Required if X (0070,0024) is Y.",
            "Either one or both of the text or the graphic are required.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    #[test]
    fn mutually_exclusive_is_not_required_where_the_other_is_present() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.10-11, the rows of Unformatted Text Value and Concept Name Code Sequence.
        let condition = "Mutually exclusive with Concept Name Code Sequence (0040,A043).";
        let (row, other) = (
            tags::UNFORMATTED_TEXT_VALUE,
            tags::CONCEPT_NAME_CODE_SEQUENCE,
        );
        let level = [row, other];
        let present = with_sequences(&[other]);
        assert_eq!(on_row(condition, &present, Some(row), &level), Truth::False);
        assert_eq!(evaluate(condition, &present), Truth::False);
        // The other absent: the text states no requirement.
        let none = Dataset::new();
        assert_eq!(on_row(condition, &none, Some(row), &level), Truth::Unknown);
        // The other of no level known: unknown.
        assert_eq!(
            on_row(condition, &present, Some(row), &[row]),
            Truth::Unknown
        );

        for condition in [
            "Mutually exclusive with Concept Name Code Sequence (0040,A043) and the text.",
            "Mutually exclusive with Unformatted Text Value (0040,A043).",
            "Mutually exclusive with the code.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    #[test]
    fn may_be_present_if_alone_requires_nothing() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.29.3-1, 3D Implant Template Group Member Matching Point (0078,0050).
        let condition = "May be present if Number of Surfaces (0066,0001) is present in the \
                         Instance referenced in the Implant Template Group Members Sequence \
                         (0078,002A) Item.";
        assert_eq!(evaluate(condition, &Dataset::new()), Truth::False);
        let surfaces = dataset(&[(tags::NUMBER_OF_SURFACES, Vr::Ul, &[1, 0, 0, 0])]);
        assert_eq!(evaluate(condition, &surfaces), Truth::False);
        // With another sentence, or without the words: not read.
        for condition in [
            "May be present if X (0066,0001) is present. Required if Y (0078,002A) is present.",
            "May be present if.",
            "May be present if A (0066,0001) is present, and shall be present if B (0078,002A) \
             is present.",
            "May be present if A (0066,0001) is present; Required if B (0078,002A) is present.",
            "May be present if A (0066,0001) is present and must be if B (0078,002A) is.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
        }
    }

    /// What the condition of the row `row` gives in the item `index` of `items`, the items of
    /// the sequence `sequence`.
    fn at_control_point(
        condition: &str,
        items: &[Dataset<'_>],
        index: usize,
        sequence: Tag,
        row: Option<Tag>,
    ) -> Truth {
        in_sequence(
            condition,
            &SequenceItems::new(items, false),
            index,
            sequence,
            row,
        )
    }

    /// What the condition of the row `row` gives in the item `index` of `items`, the items of
    /// the sequence `sequence`, shared with the evaluations before.
    fn in_sequence(
        condition: &str,
        items: &SequenceItems<'_, '_>,
        index: usize,
        sequence: Tag,
        row: Option<Tag>,
    ) -> Truth {
        /// No module known.
        struct NoModules;
        impl Modules for NoModules {
            fn present(&self, _: ModuleRef<'_>) -> Truth {
                Truth::Unknown
            }
            fn lists(&self, _: ModuleRef<'_>, _: Tag) -> bool {
                false
            }
        }
        let empty = Dataset::new();
        let here = items.items.get(index).unwrap_or(&empty);
        let context = Context {
            here,
            is_of_level: &|_| true,
            root: &empty,
            is_top_level: &|_| false,
            modules: &NoModules,
            named: &|_| None,
            item: Some(ItemPosition {
                sequence,
                index,
                items,
            }),
            frame: None,
            row,
            forbidding: false,
            stopped_before: None,
        };
        read(condition).map_or(Truth::Unknown, |condition| condition.evaluate(&context))
    }

    /// The items of a beam's control point sequence, `count` of them, with the attribute `tag`
    /// in those at `present`.
    fn control_points(count: usize, tag: Tag, present: &[usize]) -> Vec<Dataset<'static>> {
        (0..count)
            .map(|index| {
                if present.contains(&index) {
                    dataset(&[(tag, Vr::Fl, &[0; 4])])
                } else {
                    Dataset::new()
                }
            })
            .collect()
    }

    /// The items of a beam's control point sequence, one per value of `values`, with the angle
    /// `tag` (FL) of that value where it is one.
    fn angles(tag: Tag, values: &[Option<f32>]) -> Vec<Dataset<'static>> {
        values
            .iter()
            .map(|value| {
                value.map_or_else(Dataset::new, |value| {
                    dataset(&[(tag, Vr::Fl, &value.to_le_bytes())])
                })
            })
            .collect()
    }

    #[test]
    fn a_table_top_angle_is_required_at_the_first_control_point_where_another_has_it() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50 in the items of Control Point Sequence (300A,0111), Table C.8-57 in
        // those of Control Point Delivery Sequence (3008,0040), §C.8.8.21.1; PS3.5 §7.4.2.
        for &(row, sequence, condition) in &DEVICE_CONTROL_POINTS {
            let at =
                |items: &[Dataset<'_>]| at_control_point(condition, items, 0, sequence, Some(row));
            // Present in a subsequent item: the device requires it.
            assert_eq!(
                at(&control_points(3, row, &[1])),
                Truth::True,
                "{sequence} {row}"
            );
            assert_eq!(
                at(&control_points(3, row, &[2])),
                Truth::True,
                "{sequence} {row}"
            );
            assert_eq!(
                at(&control_points(3, row, &[1, 2])),
                Truth::True,
                "{sequence} {row}"
            );
            // Present nowhere else: the device is not in the data set.
            assert_eq!(
                at(&control_points(3, row, &[])),
                Truth::Unknown,
                "{sequence} {row}"
            );
            assert_eq!(
                at(&control_points(1, row, &[])),
                Truth::Unknown,
                "{sequence} {row}"
            );
            // In the first item itself alone: no other item states it.
            assert_eq!(
                at(&control_points(3, row, &[0])),
                Truth::Unknown,
                "{sequence} {row}"
            );
            assert_eq!(
                at(&control_points(1, row, &[0])),
                Truth::Unknown,
                "{sequence} {row}"
            );
            // Another attribute present elsewhere says nothing of this one.
            let other = if row == tags::TABLE_TOP_ROLL_ANGLE {
                tags::TABLE_TOP_PITCH_ANGLE
            } else {
                tags::TABLE_TOP_ROLL_ANGLE
            };
            assert_eq!(
                at(&control_points(3, other, &[1, 2])),
                Truth::Unknown,
                "{sequence} {row}"
            );
        }
    }

    #[test]
    fn a_table_top_angle_is_required_at_a_subsequent_control_point_where_the_beam_changes_it() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50, §C.8.8.14.5; Table C.8-57, §C.8.8.21.1; PS3.5 §7.4.2: a change is
        // stated where the values the items state of the angle differ, the first item's included.
        for &(row, sequence, condition) in &DEVICE_CONTROL_POINTS {
            let at = |values: &[Option<f32>], index| {
                at_control_point(condition, &angles(row, values), index, sequence, Some(row))
            };
            // Differing values: the beam changes it, required at every subsequent control point.
            for values in [
                &[Some(0.0), None, Some(5.0)][..],
                &[Some(0.0), None, None, Some(5.0)],
                &[None, None, Some(1.0), Some(2.0)],
            ] {
                assert_eq!(at(values, 1), Truth::True, "{sequence} {row} {values:?}");
            }
            // The same value repeated, in the first item or not: no change, not required.
            for values in [
                &[Some(0.0), None, Some(0.0)][..],
                &[None, None, Some(5.0), Some(5.0)],
                &[Some(5.0), None, Some(5.0), Some(5.0)],
                // As numbers: -0 is 0.
                &[Some(0.0), None, Some(-0.0)],
            ] {
                assert_eq!(at(values, 1), Truth::False, "{sequence} {row} {values:?}");
            }
            // In the first item alone, in the evaluated item alone, or nowhere: no change stated.
            for (values, index) in [
                (&[Some(0.0), None, None][..], 1),
                (&[Some(0.0), None, None], 2),
                (&[None, Some(3.0), None], 1),
                (&[None, None, None], 1),
            ] {
                assert_eq!(
                    at(values, index),
                    Truth::False,
                    "{sequence} {row} {values:?} {index}"
                );
            }
            // A value that is no number (NaN) is not compared: not known.
            assert_eq!(
                at(&[Some(0.0), None, Some(f32::NAN)], 1),
                Truth::Unknown,
                "{sequence} {row}"
            );
        }
    }

    proptest::proptest! {
        /// The truths shared by the items of a sequence give, at each item, what reading the
        /// other items from it gives: at the first, whether another item states the attribute;
        /// at the others, whether the values stated differ.
        #[test]
        fn the_device_conditions_read_the_other_items(
            text in 0..DEVICE_CONTROL_POINTS.len(),
            values in proptest::collection::vec(proptest::option::of(0_u8..3), 1..12),
        ) {
            // Covers: REQ-VAL-0003
            let (row, sequence, condition) = DEVICE_CONTROL_POINTS[text];
            let angles_given: Vec<Option<f32>> =
                values.iter().map(|value| value.map(f32::from)).collect();
            let items = angles(row, &angles_given);
            let shared = SequenceItems::new(&items, false);
            let stated: std::collections::BTreeSet<u8> = values.iter().flatten().copied().collect();
            for index in 0..items.len() {
                let expected = if index == 0 {
                    if values.iter().skip(1).any(Option::is_some) {
                        Truth::True
                    } else {
                        Truth::Unknown
                    }
                } else {
                    Truth::from(stated.len() > 1)
                };
                proptest::prop_assert_eq!(
                    in_sequence(condition, &shared, index, sequence, Some(row)),
                    expected,
                    "{} {:?} {}",
                    sequence,
                    values,
                    index
                );
            }
        }
    }

    #[test]
    fn the_device_conditions_of_a_beam_visit_each_control_point_once_per_attribute() {
        // Covers: REQ-VAL-0003
        // Untrusted input: a beam of many control points is read in linear time, each attribute's
        // holders counted, and its values compared, once for the sequence however many items
        // evaluate the condition.
        let count = if cfg!(miri) { 50 } else { 10_000 };
        let mut values = vec![None; count];
        values[0] = Some(0.0);
        values[count - 1] = Some(10.0);
        let items = angles(tags::TABLE_TOP_PITCH_ANGLE, &values);
        let (beams, records) = DEVICE_CONTROL_POINTS.split_at(4);
        for table in [beams, records] {
            let shared = SequenceItems::new(&items, false);
            for &(row, sequence, condition) in table {
                for index in 0..count {
                    let truth = in_sequence(condition, &shared, index, sequence, Some(row));
                    let expected = if row == tags::TABLE_TOP_PITCH_ANGLE {
                        Truth::True
                    } else if index == 0 {
                        Truth::Unknown
                    } else {
                        Truth::False
                    };
                    assert_eq!(truth, expected, "{sequence} {row} {index}");
                }
            }
            // Each of the four attributes counted once over the items after the first, and
            // compared once over them all.
            assert_eq!(shared.visited.get(), 4 * (count - 1 + count));
        }
    }

    #[test]
    fn the_device_conditions_are_unknown_outside_their_tables_control_points() {
        // Covers: REQ-VAL-0003
        // Each text is read in the items of the sequence its table puts it in alone: Table
        // C.8-50's, which names Control Point Sequence (300A,0111) by its tag, not in the items
        // of Control Point Delivery Sequence (3008,0040); Table C.8-57's, which names it without
        // a tag and is in the items of (3008,0040), not in those of (300A,0111); neither in those
        // of Ion Control Point Sequence (300A,03A8).
        for &(row, own, condition) in &DEVICE_CONTROL_POINTS {
            let items = angles(row, &[Some(0.0), None, Some(5.0)]);
            for sequence in [
                tags::CONTROL_POINT_SEQUENCE,
                tags::CONTROL_POINT_DELIVERY_SEQUENCE,
                tags::ION_CONTROL_POINT_SEQUENCE,
            ] {
                let truths: Vec<Truth> = (0..3)
                    .map(|index| at_control_point(condition, &items, index, sequence, Some(row)))
                    .collect();
                let expected = if sequence == own {
                    // Read: the beam changes it at the last item.
                    [Truth::True; 3]
                } else {
                    [Truth::Unknown; 3]
                };
                assert_eq!(truths, expected, "{own} {row} in {sequence}");
            }
            // Another row, or no row.
            let other = if row == tags::TABLE_TOP_ROLL_ANGLE {
                tags::TABLE_TOP_PITCH_ANGLE
            } else {
                tags::TABLE_TOP_ROLL_ANGLE
            };
            for other in [Some(other), Some(tags::GANTRY_ANGLE), None] {
                for index in 0..3 {
                    assert_eq!(
                        at_control_point(condition, &items, index, own, other),
                        Truth::Unknown,
                        "{own} {row} {other:?} {index}"
                    );
                }
            }
            // No item.
            assert_eq!(evaluate(condition, &items[1]), Truth::Unknown);
        }
    }

    #[test]
    fn the_device_conditions_are_read_word_for_word() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50, Table Top Pitch Angle, with words changed: not read.
        for condition in [
            "If required by treatment delivery device, shall be present for first Item of Control \
             Point Sequence (300A,0111). If required by treatment delivery device and if Table \
             Top Pitch Angle changes during Beam, shall be present in all subsequent Items of \
             Control Point Sequence (300A,0111).",
            "If required by treatment delivery device, shall be present for first Item of Control \
             Point Sequence (300A,0111). If required by treatment delivery device and if Table \
             Top Yaw Angle changes during Beam, shall be present in all subsequent Items of \
             Control Point Sequence (300A,0111). See Section C.8.8.14.12 and Section \
             C.8.8.14.13.",
            "If required by treatment delivery device, shall be present for first Item of Ion \
             Control Point Sequence. If required by treatment delivery device and if Table Top \
             Pitch Angle changes during Beam, shall be present in all subsequent Items of Ion \
             Control Point Sequence. See Section C.8.8.25.6.2.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(evaluate(condition, &Dataset::new()), Truth::Unknown);
        }
    }

    /// The rows of the tables with a condition: the sequence whose items each is in (`None` at
    /// the top level of a module), the attribute's tag, and the condition.
    fn table_rows() -> Vec<(Option<Tag>, Tag, &'static str)> {
        use crate::iod::{Entry, iods};
        use std::collections::HashSet;

        /// The rows with a condition under `entries`, in the items of `sequence`.
        fn walk(
            entries: &'static [Entry],
            sequence: Option<Tag>,
            seen: &mut HashSet<usize>,
            out: &mut Vec<(Option<Tag>, Tag, &'static str)>,
        ) {
            for entry in entries {
                match entry {
                    Entry::Include(inclusion)
                        if seen.insert(std::ptr::from_ref(inclusion.table).addr()) =>
                    {
                        walk(inclusion.table.entries, sequence, seen, out);
                    }
                    Entry::Attribute(attribute) => {
                        if let Some(condition) = attribute.condition {
                            out.push((sequence, attribute.tag, condition));
                        }
                        walk(attribute.items, Some(attribute.tag), seen, out);
                    }
                    // The rows that name no single attribute have no condition.
                    _ => {}
                }
            }
        }

        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        for iod in iods() {
            for row in iod.modules {
                if seen.insert(std::ptr::from_ref(row.module).addr()) {
                    walk(row.module.entries, None, &mut seen, &mut rows);
                }
            }
        }
        rows
    }

    #[test]
    fn the_device_conditions_are_those_of_the_tables() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50 has its four rows in the items of the Control Point Sequence;
        // Table C.8-57 in those of the Control Point Delivery Sequence, though its texts name
        // the Control Point Sequence. No table has either text in the items of another sequence,
        // nor at the top level.
        let rows = table_rows();
        let (beams, records) = DEVICE_CONTROL_POINTS.split_at(4);
        for (texts, sequence) in [
            (beams, tags::CONTROL_POINT_SEQUENCE),
            (records, tags::CONTROL_POINT_DELIVERY_SEQUENCE),
        ] {
            for &(tag, of, text) in texts {
                assert_eq!(of, sequence, "{tag} {text}");
                assert!(
                    rows.contains(&(Some(sequence), tag, text)),
                    "{sequence} {tag} {text}"
                );
                for &(within, row, _) in rows.iter().filter(|&&(_, _, other)| other == text) {
                    assert_eq!((within, row), (Some(sequence), tag), "{text}");
                }
            }
            // The four attributes, once each.
            for tag in [
                tags::TABLE_TOP_PITCH_ANGLE,
                tags::TABLE_TOP_PITCH_ROTATION_DIRECTION,
                tags::TABLE_TOP_ROLL_ANGLE,
                tags::TABLE_TOP_ROLL_ROTATION_DIRECTION,
            ] {
                assert_eq!(
                    texts.iter().filter(|&&(of, _, _)| of == tag).count(),
                    1,
                    "{tag}"
                );
            }
        }
        // Each text is read as its own attribute's, in its own sequence.
        for &(tag, sequence, text) in &DEVICE_CONTROL_POINTS {
            assert_eq!(
                read(text).map(|condition| condition.expression),
                Some(Expression::DeviceControlPoint(tag, sequence)),
                "{text}"
            );
        }
    }

    /// The items of a control point sequence, one per value of `values`, with the attribute
    /// `tag` of the VR `vr` of that value where it is one.
    fn stating(tag: Tag, vr: Vr, values: &[Option<&[u8]>]) -> Vec<Dataset<'static>> {
        values
            .iter()
            .map(|value| value.map_or_else(Dataset::new, |value| dataset(&[(tag, vr, value)])))
            .collect()
    }

    #[test]
    fn a_change_during_the_beam_is_read_from_the_values_the_items_state() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50, §C.8.8.14.5 ("All parameters that change at any control point of
        // a given beam shall be specified explicitly at all control points"): the attribute
        // changes during the beam where the values the items state of it differ, the first
        // item's included; then it is required at every subsequent item.
        let gantry = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                      Angle changes during Beam.";
        let sequence = tags::CONTROL_POINT_SEQUENCE;
        let row = Some(tags::GANTRY_ANGLE);
        let at = |values: &[Option<&[u8]>], index| {
            let items = stating(tags::GANTRY_ANGLE, Vr::Ds, values);
            at_control_point(gantry, &items, index, sequence, row)
        };
        // The first item: required, whatever the others state.
        assert_eq!(at(&[None, None, None], 0), Truth::True);
        assert_eq!(at(&[None, Some(b"10"), Some(b"20")], 0), Truth::True);
        // Values that differ: a change, required at each subsequent item.
        for values in [
            &[Some(&b"180"[..]), None, Some(b"190")][..],
            &[None, Some(b"0"), None, Some(b"1.5")],
            &[Some(b"0"), None, Some(b"0"), Some(b"360")],
        ] {
            for index in 1..values.len() {
                assert_eq!(at(values, index), Truth::True, "{values:?} {index}");
            }
        }
        // Values that are the same, as numbers: no change.
        for values in [
            &[Some(&b"180"[..]), None, Some(b"180")][..],
            &[Some(b"0"), None, Some(b"0.0")],
            &[Some(b"0 "), None, Some(b" 0.00"), Some(b"0e0")],
            &[Some(b"-0"), None, Some(b"+0.0")],
            &[Some(b"1"), Some(b"1"), None, Some(b"1")],
        ] {
            assert_eq!(at(values, 2), Truth::False, "{values:?}");
        }
        // Stated in one item at most: no change.
        assert_eq!(at(&[Some(b"180"), None, None], 1), Truth::False);
        assert_eq!(at(&[None, None, Some(b"180")], 1), Truth::False);
        assert_eq!(at(&[None, None, None], 1), Truth::False);
        // An empty value differs from a number.
        assert_eq!(at(&[Some(b""), None, Some(b"180")], 1), Truth::True);
        assert_eq!(at(&[Some(b""), None, Some(b"")], 1), Truth::False);
        // A value that cannot be read (malformed DS): not known, unless two that can differ.
        assert_eq!(at(&[Some(b"180"), None, Some(b"abc")], 1), Truth::Unknown);
        assert_eq!(at(&[Some(b"abc"), None, Some(b"abc ")], 1), Truth::Unknown);
        assert_eq!(
            at(&[Some(b"180"), None, Some(b"abc"), Some(b"190")], 1),
            Truth::True
        );
        // Values of more than one value compare value by value.
        assert_eq!(
            at(&[Some(b"1\\2"), None, Some(b"1.0\\2.0")], 1),
            Truth::False
        );
        assert_eq!(at(&[Some(b"1\\2"), None, Some(b"1\\3")], 1), Truth::True);
        assert_eq!(at(&[Some(b"1\\2"), None, Some(b"1")], 1), Truth::True);
    }

    #[test]
    fn a_change_compares_values_by_their_vr() {
        // Covers: REQ-VAL-0003
        // PS3.5 Table 6.2-1: leading and trailing spaces of a CS are insignificant; IS and FL
        // compare as numbers; an element of another VR, or one that does not decode, is not
        // compared.
        let direction = "Required for first Item of Control Point Sequence (300A,0111), or if \
                         Gantry Rotation Direction changes during Beam. See Section C.8.8.14.8.";
        let tag = tags::GANTRY_ROTATION_DIRECTION;
        let at = |items: &[Dataset<'_>]| {
            at_control_point(direction, items, 1, tags::CONTROL_POINT_SEQUENCE, Some(tag))
        };
        let cs = |values: &[Option<&[u8]>]| stating(tag, Vr::Cs, values);
        assert_eq!(at(&cs(&[Some(b"CW"), None, Some(b" CW ")])), Truth::False);
        assert_eq!(at(&cs(&[Some(b"CW"), None, Some(b"CC")])), Truth::True);
        assert_eq!(at(&cs(&[Some(b"NONE"), None, Some(b"NONE")])), Truth::False);
        // IS as numbers.
        let is = |values: &[Option<&[u8]>]| stating(tag, Vr::Is, values);
        assert_eq!(at(&is(&[Some(b"1"), None, Some(b"+1")])), Truth::False);
        assert_eq!(at(&is(&[Some(b"1"), None, Some(b"2")])), Truth::True);
        // Binary numbers: FD as numbers, and one that does not decode (3 bytes) not known.
        let fd = |values: &[Option<&[u8]>]| stating(tag, Vr::Fd, values);
        let one = 1.0_f64.to_le_bytes();
        let two = 2.0_f64.to_le_bytes();
        assert_eq!(at(&fd(&[Some(&one), None, Some(&one)])), Truth::False);
        assert_eq!(at(&fd(&[Some(&one), None, Some(&two)])), Truth::True);
        assert_eq!(at(&fd(&[Some(&one), None, Some(&[0; 3])])), Truth::Unknown);
        // Elements of different VRs, or of a VR not compared, that differ: not known; the same
        // bytes are the same value.
        let mut mixed = cs(&[Some(b"CW"), None, None]);
        mixed[2] = dataset(&[(tag, Vr::Un, b"CC")]);
        assert_eq!(at(&mixed), Truth::Unknown);
        mixed[2] = dataset(&[(tag, Vr::Un, b"CW")]);
        assert_eq!(at(&mixed), Truth::False);
        let ob = |values: &[Option<&[u8]>]| stating(tag, Vr::Ob, values);
        assert_eq!(at(&ob(&[Some(b"ab"), None, Some(b"ab")])), Truth::False);
        assert_eq!(at(&ob(&[Some(b"ab"), None, Some(b"cd")])), Truth::Unknown);
        let pn = |values: &[Option<&[u8]>]| stating(tag, Vr::Pn, values);
        assert_eq!(
            at(&pn(&[Some(b"A^B"), None, Some(b"A^B^")])),
            Truth::Unknown
        );
        // A text under a code extension that differs may be one text: not known.
        let lo = |values: &[Option<&[u8]>]| stating(tag, Vr::Lo, values);
        assert_eq!(at(&lo(&[Some(b" A"), None, Some(b"A ")])), Truth::False);
        assert_eq!(at(&lo(&[Some(b"A"), None, Some(b"B")])), Truth::True);
        assert_eq!(
            at(&lo(&[Some(b"A"), None, Some(b"\x1b(BA")])),
            Truth::Unknown
        );
    }

    #[test]
    fn a_change_of_a_sequence_compares_its_items() {
        // Covers: REQ-VAL-0003
        // A sequence-valued attribute changes where the items of it the control points state
        // differ: in their number, their elements, or a value.
        let wedges = "Required for first Item of Control Point Sequence (300A,0111), or if Wedge \
                      Position Sequence changes during Beam.";
        let tag = tags::WEDGE_POSITION_SEQUENCE;
        let wedge = |position: &[u8], number: Option<&[u8]>| {
            let mut item = dataset(&[(tags::WEDGE_POSITION, Vr::Cs, position)]);
            if let Some(number) = number {
                item.insert(DataElement::bytes(
                    tags::REFERENCED_WEDGE_NUMBER,
                    Vr::Is,
                    number.to_vec(),
                ));
            }
            item
        };
        let point = |items: Option<Vec<Dataset<'static>>>| {
            let mut point = Dataset::new();
            if let Some(items) = items {
                point.insert(DataElement::sequence(tag, items));
            }
            point
        };
        let at = |second: Vec<Dataset<'static>>| {
            let items = [
                point(Some(vec![wedge(b"IN", Some(b"1"))])),
                point(None),
                point(Some(second)),
            ];
            at_control_point(wedges, &items, 1, tags::CONTROL_POINT_SEQUENCE, Some(tag))
        };
        // The same items: no change.
        assert_eq!(at(vec![wedge(b"IN ", Some(b"1"))]), Truth::False);
        assert_eq!(at(vec![wedge(b"IN", Some(b"+1"))]), Truth::False);
        // Another value, another number of items, another element: a change.
        assert_eq!(at(vec![wedge(b"OUT", Some(b"1"))]), Truth::True);
        assert_eq!(at(vec![wedge(b"IN", Some(b"2"))]), Truth::True);
        assert_eq!(
            at(vec![wedge(b"IN", Some(b"1")), wedge(b"IN", Some(b"2"))]),
            Truth::True
        );
        assert_eq!(at(vec![]), Truth::True);
        assert_eq!(at(vec![wedge(b"IN", None)]), Truth::True);
        // A value inside that cannot be read: not known.
        assert_eq!(at(vec![wedge(b"IN", Some(b"x"))]), Truth::Unknown);
    }

    #[test]
    fn a_change_is_read_in_the_items_of_the_sequence_the_text_names() {
        // Covers: REQ-VAL-0003
        // "Control Point Sequence (300A,0111)" by its tag; "Control Point 0 of Control Point
        // Delivery Sequence (3008,0040)" (PS3.3 Table C.8-57), the first item of that sequence;
        // "Control Point Sequence" without a tag (Tables C.8.8.25-1 and C.8.8.26-1), the item's
        // own sequence of the Ion control points, (300A,03A8) or (3008,0041).
        let texts: [(&str, Tag, &[Tag]); 4] = [
            (
                "Required for first Item of Control Point Sequence (300A,0111), or if Table Top \
                 Vertical Position changes during Beam. See Section C.8.8.14.6.",
                tags::TABLE_TOP_VERTICAL_POSITION,
                &[tags::CONTROL_POINT_SEQUENCE],
            ),
            (
                "Required for Control Point 0 of Control Point Delivery Sequence (3008,0040) or if \
                 Table Top Vertical Position changes during beam administration.",
                tags::TABLE_TOP_VERTICAL_POSITION,
                &[tags::CONTROL_POINT_DELIVERY_SEQUENCE],
            ),
            (
                "Required for Control Point 0 of Ion Control Point Delivery Sequence (3008,0041), \
                 or if Gantry Rotation Direction changes during beam administration.",
                tags::GANTRY_ROTATION_DIRECTION,
                &[tags::ION_CONTROL_POINT_DELIVERY_SEQUENCE],
            ),
            (
                "Required for first Item of Control Point Sequence, or if Table Top Pitch Angle \
                 changes during Beam. See Section C.8.8.25.6.2.",
                tags::TABLE_TOP_PITCH_ANGLE,
                &ION_CONTROL_POINTS,
            ),
        ];
        let all = [
            tags::CONTROL_POINT_SEQUENCE,
            tags::CONTROL_POINT_DELIVERY_SEQUENCE,
            tags::ION_CONTROL_POINT_SEQUENCE,
            tags::ION_CONTROL_POINT_DELIVERY_SEQUENCE,
        ];
        for (text, tag, own) in texts {
            // Delivered control points 0, 1 and 2 of the plan, in order.
            let indexed = |mut items: Vec<Dataset<'static>>| {
                for (index, item) in items.iter_mut().enumerate() {
                    item.insert(DataElement::bytes(
                        tags::REFERENCED_CONTROL_POINT_INDEX,
                        Vr::Is,
                        index.to_string().into_bytes(),
                    ));
                }
                items
            };
            let changed = indexed(stating(tag, Vr::Ds, &[Some(b"1"), None, Some(b"2")]));
            let same = indexed(stating(tag, Vr::Ds, &[Some(b"1"), None, Some(b"1")]));
            for sequence in all {
                let truths = |items: &[Dataset<'_>]| -> Vec<Truth> {
                    (0..3)
                        .map(|index| at_control_point(text, items, index, sequence, Some(tag)))
                        .collect()
                };
                if own.contains(&sequence) {
                    assert_eq!(truths(&changed), [Truth::True; 3], "{text} {sequence}");
                    assert_eq!(
                        truths(&same),
                        [Truth::True, Truth::False, Truth::False],
                        "{text} {sequence}"
                    );
                } else {
                    assert_eq!(truths(&changed), [Truth::Unknown; 3], "{text} {sequence}");
                }
            }
            // No item: not known.
            assert_eq!(evaluate(text, &changed[1]), Truth::Unknown, "{text}");
        }
        // Words that name no one attribute ("Gantry Pitch Rotation Angle", whose attribute is
        // Gantry Pitch Angle (300A,014A)): the first item is read, the change is not.
        let pitch = "Required for first Item of Control Point Sequence, or if Gantry Pitch \
                     Rotation Angle changes during Beam. See Section C.8.8.25.6.5.";
        let items = stating(tags::GANTRY_PITCH_ANGLE, Vr::Fl, &[None, None, None]);
        let sequence = tags::ION_CONTROL_POINT_SEQUENCE;
        let row = Some(tags::GANTRY_PITCH_ANGLE);
        assert_eq!(
            at_control_point(pitch, &items, 0, sequence, row),
            Truth::True
        );
        assert_eq!(
            at_control_point(pitch, &items, 1, sequence, row),
            Truth::Unknown
        );
        // An attribute of no level known: not read in the item.
        let image_type = "Required for first Item of Control Point Sequence (300A,0111), or if \
                          Image Type changes during Beam.";
        let here = Dataset::new();
        let empty = [Dataset::new(), Dataset::new()];
        let empty = SequenceItems::new(&empty, false);
        let item = Some(ItemPosition {
            sequence: tags::CONTROL_POINT_SEQUENCE,
            index: 1,
            items: &empty,
        });
        assert_eq!(
            in_item(image_type, &here, &here, item, None),
            Truth::Unknown
        );
    }

    #[test]
    fn the_changes_of_a_beam_visit_each_control_point_once_per_attribute() {
        // Covers: REQ-VAL-0003
        // Untrusted input: the values of an attribute are compared once for the sequence,
        // however many items evaluate the condition.
        let count = if cfg!(miri) { 50 } else { 10_000 };
        let gantry = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                      Angle changes during Beam.";
        for (last, expected) in [(&b"0.0"[..], Truth::False), (b"1", Truth::True)] {
            let mut values: Vec<Option<&[u8]>> = vec![None; count];
            values[0] = Some(b"0");
            values[count - 1] = Some(last);
            let items = stating(tags::GANTRY_ANGLE, Vr::Ds, &values);
            let shared = SequenceItems::new(&items, false);
            for index in 1..count {
                assert_eq!(
                    in_sequence(
                        gantry,
                        &shared,
                        index,
                        tags::CONTROL_POINT_SEQUENCE,
                        Some(tags::GANTRY_ANGLE)
                    ),
                    expected,
                    "{index}"
                );
            }
            assert_eq!(shared.visited.get(), count);
        }
    }

    #[test]
    fn a_value_that_cannot_be_read_does_not_hide_a_change_between_others() {
        // Covers: REQ-VAL-0003
        // Each value that can be read is compared with the first such value: two that differ are
        // a change, whatever a value that cannot be read is; none that differ beside one that
        // cannot be read is not known.
        let gantry = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                      Angle changes during Beam.";
        let at = |values: &[Option<&[u8]>]| {
            let items = stating(tags::GANTRY_ANGLE, Vr::Ds, values);
            at_control_point(
                gantry,
                &items,
                1,
                tags::CONTROL_POINT_SEQUENCE,
                Some(tags::GANTRY_ANGLE),
            )
        };
        assert_eq!(
            at(&[Some(b"abc"), None, Some(b"1"), Some(b"2")]),
            Truth::True
        );
        assert_eq!(
            at(&[Some(b"abc"), None, Some(b"1"), Some(b"1")]),
            Truth::Unknown
        );
        assert_eq!(
            at(&[Some(b"1"), None, Some(b"abc"), Some(b"1.0")]),
            Truth::Unknown
        );
        // The same bytes, read or not, are the same value.
        assert_eq!(at(&[Some(b"abc"), None, Some(b"abc")]), Truth::False);
        assert_eq!(at(&[Some(b"abc"), None, Some(b"xyz")]), Truth::Unknown);
    }

    #[test]
    fn a_text_under_a_code_extension_is_not_split_to_compare() {
        // Covers: REQ-VAL-0003
        // PS3.5 §6.1.2.3: under ISO 2022, a multi-byte set in G0 (JIS X 0208 by ESC $ B) may
        // hold 05/12, the delimiter's byte, within a character: one text may split into more
        // values, and the counts say nothing.
        let names = "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                     Rotation Direction changes during Beam.";
        let tag = tags::GANTRY_ROTATION_DIRECTION;
        let at = |values: &[Option<&[u8]>]| {
            let items = stating(tag, Vr::Lo, values);
            at_control_point(names, &items, 1, tags::CONTROL_POINT_SEQUENCE, Some(tag))
        };
        let one_text: &[u8] = b"\x1b$B\x30\x5c\x1b(B";
        assert_eq!(at(&[Some(b"A"), None, Some(one_text)]), Truth::Unknown);
        assert_eq!(at(&[Some(one_text), None, Some(b"A\\B")]), Truth::Unknown);
        // The same bytes are the same value.
        assert_eq!(at(&[Some(one_text), None, Some(one_text)]), Truth::False);
    }

    #[test]
    fn a_sequence_compares_its_items_but_for_group_lengths_and_private_elements() {
        // Covers: REQ-VAL-0003
        // A Group Length (gggg,0000) says how an item is encoded, not what it states; a private
        // element means what its creator says, which is not known here.
        let wedges = "Required for first Item of Control Point Sequence (300A,0111), or if Wedge \
                      Position Sequence changes during Beam.";
        let tag = tags::WEDGE_POSITION_SEQUENCE;
        let group_length = Tag::new(0x300A, 0x0000);
        let private = Tag::new(0x300B, 0x1001);
        let wedge = |position: &[u8], more: &[(Tag, Vr, &[u8])]| {
            let mut item = dataset(&[(tags::WEDGE_POSITION, Vr::Cs, position)]);
            for &(tag, vr, value) in more {
                item.insert(DataElement::bytes(tag, vr, value.to_vec()));
            }
            item
        };
        let at = |first: Dataset<'static>, last: Dataset<'static>| {
            let point = |item: Dataset<'static>| {
                let mut point = Dataset::new();
                point.insert(DataElement::sequence(tag, vec![item]));
                point
            };
            let items = [point(first), Dataset::new(), point(last)];
            at_control_point(wedges, &items, 1, tags::CONTROL_POINT_SEQUENCE, Some(tag))
        };
        // A Group Length here and not there, or another one: the same.
        assert_eq!(
            at(
                wedge(b"IN", &[(group_length, Vr::Ul, &[6, 0, 0, 0])]),
                wedge(b"IN", &[])
            ),
            Truth::False
        );
        assert_eq!(
            at(
                wedge(b"IN", &[(group_length, Vr::Ul, &[6, 0, 0, 0])]),
                wedge(b"IN", &[(group_length, Vr::Ul, &[8, 0, 0, 0])])
            ),
            Truth::False
        );
        // A private element alone that differs, or is in one item alone: not known.
        assert_eq!(
            at(
                wedge(b"IN", &[(private, Vr::Lo, b"A")]),
                wedge(b"IN", &[(private, Vr::Lo, b"B")])
            ),
            Truth::Unknown
        );
        assert_eq!(
            at(wedge(b"IN", &[(private, Vr::Lo, b"A")]), wedge(b"IN", &[])),
            Truth::Unknown
        );
        assert_eq!(
            at(wedge(b"IN", &[]), wedge(b"IN", &[(private, Vr::Lo, b"A")])),
            Truth::Unknown
        );
        // A private element the same: the same.
        assert_eq!(
            at(
                wedge(b"IN", &[(private, Vr::Lo, b"A")]),
                wedge(b"IN", &[(private, Vr::Lo, b"A")])
            ),
            Truth::False
        );
        // A standard element that differs beside a private one: a change.
        assert_eq!(
            at(
                wedge(b"IN", &[(private, Vr::Lo, b"A")]),
                wedge(b"OUT", &[(private, Vr::Lo, b"B")])
            ),
            Truth::True
        );
    }

    #[test]
    fn control_point_0_is_the_delivered_control_point_of_index_0() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-57: "Required for Control Point 0 of Control Point Delivery Sequence
        // (3008,0040) or if Gantry Angle changes during beam administration."; Referenced Control
        // Point Index (300C,00F0) "Uniquely identifies Control Point specified by Control Point
        // Index (300A,0112)", which is "Index of current Control Point, starting at 0 for first
        // Control Point" (Table C.8-50).
        let text = "Required for Control Point 0 of Control Point Delivery Sequence (3008,0040) \
                    or if Gantry Angle changes during beam administration.";
        let sequence = tags::CONTROL_POINT_DELIVERY_SEQUENCE;
        let row = Some(tags::GANTRY_ANGLE);
        let delivered = |indices: &[Option<&[u8]>], angles: &[Option<&[u8]>]| {
            let mut items = stating(tags::GANTRY_ANGLE, Vr::Ds, angles);
            for (item, index) in items.iter_mut().zip(indices) {
                if let Some(index) = index {
                    item.insert(DataElement::bytes(
                        tags::REFERENCED_CONTROL_POINT_INDEX,
                        Vr::Is,
                        index.to_vec(),
                    ));
                }
            }
            items
        };
        let at = |items: &[Dataset<'_>], index| at_control_point(text, items, index, sequence, row);
        // A resumed delivery, from the plan's control point 5: the first delivered item is not
        // Control Point 0, and the angle does not change.
        let resumed = delivered(
            &[Some(b"5"), Some(b"6"), Some(b"7")],
            &[None, Some(b"10"), Some(b"10")],
        );
        assert_eq!(at(&resumed, 0), Truth::False);
        // It changes: required at every delivered control point.
        let turning = delivered(
            &[Some(b"5"), Some(b"6"), Some(b"7")],
            &[None, Some(b"10"), Some(b"20")],
        );
        assert_eq!(at(&turning, 0), Truth::True);
        // The delivered control point of index 0, wherever it is among the items.
        let late = delivered(&[Some(b"3"), Some(b"0 ")], &[None, None]);
        assert_eq!(at(&late, 0), Truth::False);
        assert_eq!(at(&late, 1), Truth::True);
        // No index, an empty one, or one that is no integer: not known, unless it changes.
        for index in [None, Some(&b""[..]), Some(b"x"), Some(b"0\\1")] {
            let items = delivered(&[index, Some(b"1")], &[None, Some(b"10")]);
            assert_eq!(at(&items, 0), Truth::Unknown, "{index:?}");
            let items = delivered(
                &[index, Some(b"1"), Some(b"2")],
                &[None, Some(b"1"), Some(b"2")],
            );
            assert_eq!(at(&items, 0), Truth::True, "{index:?}");
        }
        // "first Item of" stays the first item, whatever its index.
        let first = "Required for first Item of Control Point Sequence, or if Table Top Pitch Angle \
                     changes during Beam. See Section C.8.8.25.6.2.";
        assert_eq!(
            at_control_point(
                first,
                &resumed,
                0,
                tags::ION_CONTROL_POINT_DELIVERY_SEQUENCE,
                Some(tags::TABLE_TOP_PITCH_ANGLE)
            ),
            Truth::True
        );
    }

    #[test]
    // A scan of the static tables in safe code: Miri sees nothing in it that the tests of single
    // conditions do not reach, and takes over half an hour for each of the three.
    #[cfg_attr(miri, ignore)]
    fn the_changes_read_are_those_of_their_tables_rows() {
        // Covers: REQ-VAL-0003
        // Each text read as a first item or a change is, in the tables, in the items of a
        // sequence it names, and its change is of the row's own attribute; those that name
        // "Control Point Sequence" without a tag are in the Ion tables' control points alone.
        let rows = table_rows();
        let mut read_rows = 0;
        for &(within, row, text) in &rows {
            let Some(Expression::FirstOrChange {
                sequences, change, ..
            }) = read(text).map(|condition| condition.expression)
            else {
                continue;
            };
            read_rows += 1;
            assert!(
                within.is_some_and(|within| sequences.contains(&within)),
                "{text} in {within:?}"
            );
            if let Some(change) = change {
                assert_eq!(change, row, "{text}");
            }
        }
        assert_eq!(read_rows, 52);
    }

    /// A Directory Record item with the attributes `present` of [`REFERENCE`], each with a value.
    fn record(present: &[Tag]) -> Dataset<'static> {
        dataset(
            &present
                .iter()
                .map(|&tag| -> (Tag, Vr, &[u8]) {
                    if tag == tags::REFERENCED_FILE_ID {
                        (tag, Vr::Cs, b"DIR\\IM1 ")
                    } else {
                        (tag, Vr::Ui, b"1.2.3\0")
                    }
                })
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn a_reference_attribute_of_a_directory_record_is_required_when_another_is_present() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table F.3-3: Referenced File ID and Referenced SOP Class, SOP Instance and
        // Transfer Syntax UID in File.
        let level = [
            REFERENCE.as_slice(),
            &[tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE],
        ]
        .concat();
        for (condition, rows) in [
            (REFERENCES_NO_INSTANCE, &REFERENCE[..1]),
            (REFERENCES_INSTANCE, &REFERENCE[1..]),
        ] {
            for &row in rows {
                // None present: the record references no instance.
                assert_eq!(
                    on_row(condition, &record(&[]), Some(row), &level),
                    Truth::False,
                    "{row}"
                );
                // The row's own attribute alone is no reference.
                assert_eq!(
                    on_row(condition, &record(&[row]), Some(row), &level),
                    Truth::False,
                    "{row}"
                );
                // Each other one present: it references one.
                for &other in REFERENCE.iter().filter(|&&tag| tag != row) {
                    assert_eq!(
                        on_row(condition, &record(&[other]), Some(row), &level),
                        Truth::True,
                        "{row} {other}"
                    );
                }
                assert_eq!(
                    on_row(condition, &record(&REFERENCE), Some(row), &level),
                    Truth::True,
                    "{row}"
                );
                // Others absent, of no level known: unknown; one present decides.
                assert_eq!(
                    on_row(condition, &record(&[]), Some(row), &[row]),
                    Truth::Unknown,
                    "{row}"
                );
                let other = REFERENCE.iter().copied().find(|&tag| tag != row);
                let known = [row, other.unwrap_or(row)];
                assert_eq!(
                    on_row(condition, &record(&known), Some(row), &known),
                    Truth::True,
                    "{row}"
                );
            }
            // A row not of the four, or no row: unknown.
            for row in [
                Some(tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE),
                Some(tags::DIRECTORY_RECORD_TYPE),
                None,
            ] {
                assert_eq!(
                    on_row(condition, &record(&[]), row, &level),
                    Truth::Unknown,
                    "{row:?}"
                );
            }
            assert_eq!(evaluate(condition, &record(&REFERENCE)), Truth::Unknown);
        }
    }

    #[test]
    fn a_related_general_sop_class_is_not_required_of_a_record_that_references_nothing() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table F.3-3, Referenced Related General SOP Class UID in File.
        let condition = REFERENCES_RELATED_INSTANCE;
        let row = tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE;
        let level = [REFERENCE.as_slice(), &[row]].concat();
        assert_eq!(
            on_row(condition, &record(&[]), Some(row), &level),
            Truth::False
        );
        // A reference: whether the instance encodes (0008,001A) is in its file.
        for other in REFERENCE {
            assert_eq!(
                on_row(condition, &record(&[other]), Some(row), &level),
                Truth::Unknown,
                "{other}"
            );
        }
        // Of no level known, on another row or none: unknown.
        assert_eq!(
            on_row(condition, &record(&[]), Some(row), &[row]),
            Truth::Unknown
        );
        for row in [Some(tags::REFERENCED_FILE_ID), None] {
            assert_eq!(
                on_row(condition, &record(&[]), row, &level),
                Truth::Unknown,
                "{row:?}"
            );
        }
        assert_eq!(evaluate(condition, &record(&[])), Truth::Unknown);
    }

    #[test]
    fn the_directory_record_conditions_are_read_word_for_word() {
        // Covers: REQ-VAL-0003
        for condition in [
            "Required if the Directory Record references a SOP Instance",
            "Required if the Directory Record references an Instance.",
            "When the Directory Record does not reference any SOP Instance this Attribute may \
             be present.",
            "Required if the Directory Record references a SOP Instance that encodes Image Type \
             (0008,0008).",
        ] {
            assert!(
                read(condition).is_none_or(|read| !matches!(
                    read.expression,
                    Expression::ReferencesInstance | Expression::ReferencesRelatedInstance
                )),
                "{condition}"
            );
        }
    }

    /// What [`Condition::forbids_presence`] gives of `condition`, the condition of the row `row`
    /// present in `here`, the attributes `of_level` alone of the level of `here`, in the item
    /// `item` if any: unknown for a text not read.
    fn forbids(
        condition: &str,
        here: &Dataset<'_>,
        row: Tag,
        of_level: &[Tag],
        item: Option<ItemPosition<'_, '_>>,
    ) -> Truth {
        /// No module known.
        struct NoModules;
        impl Modules for NoModules {
            fn present(&self, _: ModuleRef<'_>) -> Truth {
                Truth::Unknown
            }
            fn lists(&self, _: ModuleRef<'_>, _: Tag) -> bool {
                false
            }
        }
        let context = Context {
            here,
            is_of_level: &|tag| of_level.contains(&tag),
            root: here,
            is_top_level: &|_| false,
            modules: &NoModules,
            named: &|_| None,
            item,
            frame: None,
            row: Some(row),
            forbidding: false,
            stopped_before: None,
        };
        read(condition).map_or(Truth::Unknown, |condition| {
            condition.forbids_presence(&context)
        })
    }

    #[test]
    fn a_present_attribute_is_forbidden_where_its_condition_does_not_hold() {
        // Covers: REQ-VAL-0003
        // PS3.5 §7.4.4's own example: Inversion Time (0018,0082), Type 2C, "Required if
        // Scanning Sequence (0018,0020) has Values of IR." (PS3.3 Table C.8-4).
        let condition = "Required if Scanning Sequence (0018,0020) has Values of IR.";
        let row = tags::INVERSION_TIME;
        let level = [tags::SCANNING_SEQUENCE, row];
        let with = |scanning: Option<&[u8]>| {
            let mut here = dataset(&[(row, Vr::Ds, b"0 ")]);
            if let Some(scanning) = scanning {
                here.insert(DataElement::bytes(
                    tags::SCANNING_SEQUENCE,
                    Vr::Cs,
                    scanning.to_vec(),
                ));
            }
            forbids(condition, &here, row, &level, None)
        };
        assert_eq!(with(Some(b"SE")), Truth::True);
        assert_eq!(with(Some(b"GR\\SE ")), Truth::True);
        assert_eq!(with(Some(b"SE\\IR ")), Truth::False);
        // Not known, never a ban.
        assert_eq!(with(None), Truth::Unknown);
        assert_eq!(with(Some(b"se")), Truth::Unknown);
        // Present without a value, its value is unknown (PS3.5 §7.4.3): it may be IR. The
        // condition itself is false, as requiring nothing of it.
        assert_eq!(with(Some(b"")), Truth::Unknown);
        assert_eq!(
            evaluate(
                condition,
                &dataset(&[(tags::SCANNING_SEQUENCE, Vr::Cs, b"")])
            ),
            Truth::False
        );

        // "Shall not be present otherwise." says so in words; "May be present otherwise." allows
        // it (PS3.3 Tables C.11-1 and C.23.1-1).
        let lut = with_sequences(&[tags::MODALITY_LUT_SEQUENCE]);
        let rescale = "Required if Modality LUT Sequence (0028,3000) is not present. Shall not \
                       be present otherwise.";
        let level = [tags::MODALITY_LUT_SEQUENCE, tags::RESCALE_INTERCEPT];
        assert_eq!(
            forbids(rescale, &lut, tags::RESCALE_INTERCEPT, &level, None),
            Truth::True
        );
        let region = with_sequences(&[tags::ANATOMIC_REGION_SEQUENCE]);
        let modality = "Required if Anatomic Region Sequence (0008,2218) is not present. May be \
                        present otherwise.";
        let level = [tags::ANATOMIC_REGION_SEQUENCE, tags::MODALITY];
        assert_eq!(
            forbids(modality, &region, tags::MODALITY, &level, None),
            Truth::False
        );

        // Texts not read: "Maybe be present otherwise", as PS3.3 Table C.36.2.2.19-1 has it of
        // Parallel RT Beam Delimiter Opening Extents, and "May be present otherwise unless …", as
        // §C.10.9 words another: no ban.
        let mode = dataset(&[(
            tags::PARALLEL_RT_BEAM_DELIMITER_OPENING_MODE,
            Vr::Cs,
            b"SYMMETRIC ",
        )]);
        for condition in [
            "Required if Parallel RT Beam Delimiter Opening Mode (300A,064E) has the Value BINARY. \
             Maybe be present otherwise.",
            "Required if Parallel RT Beam Delimiter Opening Mode (300A,064E) has the Value BINARY. \
             May be present otherwise unless Parallel RT Beam Delimiter Opening Mode (300A,064E) \
             has the Value SYMMETRIC.",
        ] {
            assert_eq!(read(condition), None, "{condition}");
            assert_eq!(
                forbids(
                    condition,
                    &mode,
                    tags::PARALLEL_RT_BEAM_DELIMITER_OPENING_EXTENTS,
                    &[tags::PARALLEL_RT_BEAM_DELIMITER_OPENING_MODE],
                    None,
                ),
                Truth::Unknown,
                "{condition}"
            );
        }
    }

    /// What [`forbids`] gives where every attribute is one of the level's.
    fn forbids_here(condition: &str, here: &Dataset<'_>) -> Truth {
        let of_level: Vec<Tag> = crate::dictionary::entries()
            .iter()
            .map(|entry| entry.tag)
            .collect();
        forbids(condition, here, tags::PIXEL_DATA, &of_level, None)
    }

    #[test]
    fn a_second_condition_allows_the_attribute_where_the_first_does_not_hold() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-39 (RT Dose Module), Plan Overview Sequence (300C,0116).
        let overview = "Required if Dose Summation Type (3004,000A) is PLAN_OVERVIEW. May be \
                        present if Dose Summation Type (3004,000A) is PLAN, MULTI_PLAN or RECORD.";
        // Table C.8-50 (RT Beams Module), Source to Compensator Distance (300A,02E2).
        let distance = "Required if Material ID (300A,00E1) is non-zero length, and Compensator \
                        Mounting Position (300A,02E1) is DOUBLE_SIDED. May be present if Material \
                        ID (300A,00E1) is zero length and Compensator Mounting Position \
                        (300A,02E1) is DOUBLE_SIDED. See Section C.8.8.14.9 and Section \
                        C.8.8.14.11.";
        // Table C.8-70 (DX Image Module), Window Center (0028,1050).
        let window = "Required if Presentation Intent Type (0008,0068) is FOR PRESENTATION and \
                      VOI LUT Sequence (0028,3010) is not present. May also be present if VOI LUT \
                      Sequence (0028,3010) is present.";
        for condition in [overview, distance, window] {
            assert!(table_conditions().contains(&("attribute", condition)));
        }
        // Made up, for a first condition not known beside a second that holds.
        let intent = "Required if Presentation Intent Type (0008,0068) is FOR PRESENTATION. May \
                      also be present if VOI LUT Sequence (0028,3010) is present.";

        let (yes, no, unknown) = (Truth::True, Truth::False, Truth::Unknown);
        let dose = |value: &[u8]| dataset(&[(tags::DOSE_SUMMATION_TYPE, Vr::Cs, value)]);
        let compensator = |material: &[u8], position: Option<&[u8]>| {
            let mut item = dataset(&[(tags::MATERIAL_ID, Vr::Sh, material)]);
            if let Some(position) = position {
                item.insert(DataElement::bytes(
                    tags::COMPENSATOR_MOUNTING_POSITION,
                    Vr::Cs,
                    position.to_vec(),
                ));
            }
            item
        };
        let double: Option<&[u8]> = Some(b"DOUBLE_SIDED");
        let patient: Option<&[u8]> = Some(b"PATIENT_SIDE");
        let lut = with_sequences(&[tags::VOILUT_SEQUENCE]);
        // Whether it is required, as the first condition gives, and whether it is forbidden.
        for (condition, here, required, forbidden) in [
            // The first holds.
            (overview, dose(b"PLAN_OVERVIEW "), yes, no),
            (distance, compensator(b"Lead", double), yes, no),
            // The second alone.
            (overview, dose(b"MULTI_PLAN"), no, no),
            (distance, compensator(b"", double), no, no),
            (window, lut.clone(), no, no),
            // Neither.
            (overview, dose(b"BEAM"), no, yes),
            (distance, compensator(b"Lead", patient), no, yes),
            (distance, compensator(b"", patient), no, yes),
            // The first does not hold, the second is not known: the position may be any.
            (distance, compensator(b"", None), no, unknown),
            (distance, compensator(b"", Some(b"")), no, unknown),
            // Neither known: absent, or no code.
            (overview, Dataset::new(), unknown, unknown),
            (overview, dose(b"beam"), unknown, unknown),
            // Empty: required of nothing, but the value may be any, for a ban (PS3.5 §7.4.3).
            (overview, dose(b""), no, unknown),
            // The first not known: the second false, and true.
            (distance, compensator(b"Lead", None), unknown, unknown),
            (intent, Dataset::new(), unknown, unknown),
            (intent, lut, unknown, no),
        ] {
            assert_eq!(evaluate(condition, &here), required, "{condition} {here:?}");
            assert_eq!(
                forbids_here(condition, &here),
                forbidden,
                "{condition} {here:?}"
            );
        }
    }

    /// Whether an attribute of `entries`, or of the items of one, has `condition`.
    fn has_condition(entries: &[crate::iod::Entry], condition: &str) -> bool {
        entries.iter().any(|entry| match entry {
            crate::iod::Entry::Attribute(attribute) => {
                attribute.condition == Some(condition) || has_condition(attribute.items, condition)
            }
            _ => false,
        })
    }

    #[test]
    fn a_second_condition_is_read_in_the_spellings_of_the_tables() {
        // Covers: REQ-VAL-0003
        // No period after the first sentence: Diffusion Gradient Direction Sequence (0018,9076),
        // PS3.3 Table C.8-96.
        let directional = "Required if Diffusion Directionality (0018,9075) equals DIRECTIONAL \
                           May be present if Diffusion Directionality (0018,9075) equals BMATRIX.";
        // Of a functional group macro, whose rows `table_conditions` does not have.
        assert!(
            crate::iod::iods()
                .iter()
                .flat_map(|iod| iod.functional_groups)
                .any(|group| has_condition(group.table.entries, directional))
        );
        for (value, required, forbidden) in [
            (&b"DIRECTIONAL "[..], Truth::True, Truth::False),
            (b"BMATRIX ", Truth::False, Truth::False),
            (b"ISOTROPIC ", Truth::False, Truth::True),
        ] {
            let here = dataset(&[(tags::DIFFUSION_DIRECTIONALITY, Vr::Cs, value)]);
            assert_eq!(evaluate(directional, &here), required);
            assert_eq!(forbids_here(directional, &here), forbidden);
        }
        // "May be present, if": 3D Line Coordinates (0068,65D0), Table C.29.1.5-3.
        let line = "Required if 2D Line Coordinates Sequence (0068,65A0) is not present and \
                    Implant Template 3D Model Surface Number (0068,6350) is present. May be \
                    present, if 2D Line Coordinates Sequence (0068,65A0) is present and Implant \
                    Template 3D Model Surface Number (0068,6350) is present.";
        assert!(table_conditions().contains(&("attribute", line)));
        assert_eq!(evaluate(line, &Dataset::new()), Truth::False);
        assert_eq!(forbids_here(line, &Dataset::new()), Truth::True);
        let mut surface = dataset(&[(
            tags::IMPLANT_TEMPLATE3D_MODEL_SURFACE_NUMBER,
            Vr::Us,
            &[1, 0],
        )]);
        assert_eq!(evaluate(line, &surface), Truth::True);
        surface.insert(items(tags::TWO_D_LINE_COORDINATES_SEQUENCE, 1));
        assert_eq!(evaluate(line, &surface), Truth::False);
        assert_eq!(forbids_here(line, &surface), Truth::False);
    }

    #[test]
    fn a_second_condition_not_read_forbids_nothing() {
        // Covers: REQ-VAL-0003
        let filled = |value: &[u8]| dataset(&[(tags::GRAPHIC_FILLED, Vr::Cs, value)]);
        let first = "Required if Graphic Filled (0070,0024) equals Y.";
        // Prose: the first sentence is evaluated as if it stood alone, and forbids nothing.
        for second in [
            "May be present if the image is grayscale.",
            "May be present if Graphic Filled (0070,0024) is N only.",
            "May be present if Graphic Filled (0070,0024) is N, in which case it is empty.",
            "May be present if the Value is N.",
        ] {
            let condition = format!("{first} {second}");
            assert_eq!(evaluate(&condition, &filled(b"Y")), Truth::True, "{second}");
            for value in [&b"N"[..], b"X"] {
                let here = filled(value);
                assert_eq!(evaluate(&condition, &here), Truth::False, "{second}");
                assert_eq!(forbids_here(&condition, &here), Truth::Unknown, "{second}");
            }
        }
        // Partly read: known not to allow the attribute only where the clause read is false.
        let partly = format!(
            "{first} May be present if the image is grayscale and Graphic Type (0070,0023) is \
             CIRCLE."
        );
        for (kind, forbidden) in [
            (&b"CIRCLE"[..], Truth::Unknown),
            (b"POINT ", Truth::True),
            (b"", Truth::Unknown),
        ] {
            let mut here = filled(b"N");
            here.insert(DataElement::bytes(
                tags::GRAPHIC_TYPE,
                Vr::Cs,
                kind.to_vec(),
            ));
            assert_eq!(forbids_here(&partly, &here), forbidden);
        }

        // Another sentence, a requirement in the second, or a first one not read: not read.
        for condition in [
            format!("{first} May be present if Graphic Filled (0070,0024) is N. Or not."),
            format!("{first} Shall be one. May be present if Graphic Filled (0070,0024) is N."),
            format!("{first} May be present if Graphic Filled (0070,0024) is N and shall be one."),
            format!(
                "{first} May be present if Graphic Filled (0070,0024) is N. May be present \
                 otherwise."
            ),
            format!("{first} May be present if ."),
            "Required if the image is gray. May be present if Graphic Filled (0070,0024) is N."
                .to_owned(),
        ] {
            assert_eq!(read(&condition), None, "{condition}");
        }
        // Presentation Pixel Spacing (0070,0101), PS3.3 Table C.10-4, whose first sentence goes
        // on in prose.
        let spacing = "Required if Presentation Size Mode (0070,0100) is TRUE SIZE, in which case \
                       the values will correspond to the physical distance between the center of \
                       each pixel on the display device. May be present if Presentation Size Mode \
                       (0070,0100) is SCALE TO FIT or MAGNIFY, in which case the values are used \
                       to compute the aspect ratio of the image pixels.";
        assert!(table_conditions().contains(&("attribute", spacing)));
        assert_eq!(read(spacing), None);
    }

    #[test]
    fn otherwise_and_a_condition_at_once_is_a_second_condition() {
        // Covers: REQ-VAL-0003
        // PS3.3 §C.8.14.2 (MR Spectroscopy Pulse Sequence Module), Coverage of k-Space
        // (0018,9094).
        let coverage = "Required if Image Type (0008,0008) Value 1 is ORIGINAL or MIXED and MR \
                        Spectroscopy Acquisition Type (0018,9200) equals VOLUME. Otherwise may be \
                        present if Image Type (0008,0008) Value 1 is DERIVED and MR Spectroscopy \
                        Acquisition Type (0018,9200) equals VOLUME.";
        // §C.8.22.2 (Enhanced PET Acquisition Module), Detector Geometry (0018,9725).
        let detector = "Required if Image Type (0008,0008) Value 1 is ORIGINAL and Type of \
                        Detector Motion (0054,0202) equals STATIONARY. May be present otherwise, \
                        if Image Type (0008,0008) Value 1 is DERIVED and Type of Detector Motion \
                        (0054,0202) equals STATIONARY.";
        // §C.7.5.1 (General Equipment Module), Pixel Padding Value (0028,0120).
        let padding = "Required if Pixel Padding Range Limit (0028,0121) is present and either \
                       Pixel Data (7FE0,0010) or Pixel Data Provider URL (0028,7FE0) is present. \
                       May be present otherwise only if Pixel Data (7FE0,0010) or Pixel Data \
                       Provider URL (0028,7FE0) is present.";
        // §C.11.33 (Advanced Blending Presentation State Module), Softcopy VOI LUT Sequence
        // (0028,3110): the second condition is prose.
        let softcopy = "Required if a VOI LUT is to be applied to referenced image(s) and the \
                        Threshold Sequence (0070,1B11) is not present. May be present otherwise \
                        if the referenced image(s) are grayscale.";
        for condition in [coverage, detector, padding, softcopy] {
            assert!(table_conditions().contains(&("attribute", condition)));
        }

        let (yes, no, unknown) = (Truth::True, Truth::False, Truth::Unknown);
        let image = |kind: &[u8], tag: Tag, value: &[u8]| {
            dataset(&[(tags::IMAGE_TYPE, Vr::Cs, kind), (tag, Vr::Cs, value)])
        };
        let (volume, motion) = (
            tags::MR_SPECTROSCOPY_ACQUISITION_TYPE,
            tags::TYPE_OF_DETECTOR_MOTION,
        );
        let range = with_sequences(&[tags::PIXEL_PADDING_RANGE_LIMIT]);
        let pixels = with_sequences(&[tags::PIXEL_DATA]);
        let both = with_sequences(&[tags::PIXEL_PADDING_RANGE_LIMIT, tags::PIXEL_DATA]);
        // Whether it is required, as the first condition gives, and whether it is forbidden.
        for (condition, here, required, forbidden) in [
            // The first holds.
            (
                coverage,
                image(b"MIXED\\PRIMARY", volume, b"VOLUME"),
                yes,
                no,
            ),
            (detector, image(b"ORIGINAL", motion, b"STATIONARY"), yes, no),
            (padding, both, yes, no),
            // The second alone.
            (coverage, image(b"DERIVED ", volume, b"VOLUME"), no, no),
            (detector, image(b"DERIVED ", motion, b"STATIONARY"), no, no),
            (padding, pixels, no, no),
            // Neither.
            (coverage, image(b"ORIGINAL", volume, b"PLANE "), no, yes),
            (coverage, image(b"DERIVED ", volume, b"PLANE "), no, yes),
            (detector, image(b"DERIVED ", motion, b"NONE"), no, yes),
            (padding, range, no, yes),
            (padding, Dataset::new(), no, yes),
            // The first false, the second not known: empty, it may be any (PS3.5 §7.4.3).
            (coverage, image(b"DERIVED ", volume, b""), no, unknown),
            // Neither known.
            (coverage, Dataset::new(), unknown, unknown),
            // The second not read.
            (
                softcopy,
                with_sequences(&[tags::THRESHOLD_SEQUENCE]),
                no,
                unknown,
            ),
            (softcopy, Dataset::new(), unknown, unknown),
        ] {
            assert_eq!(evaluate(condition, &here), required, "{condition} {here:?}");
            assert_eq!(
                forbids_here(condition, &here),
                forbidden,
                "{condition} {here:?}"
            );
        }
    }

    #[test]
    fn an_otherwise_that_is_no_second_condition_is_not_read() {
        // Covers: REQ-VAL-0003
        let first = "Required if Graphic Filled (0070,0024) equals Y.";
        let second = "Graphic Filled (0070,0024) is N";
        for lead in MAY_BE_PRESENT_IF {
            assert!(read(&format!("{first}{lead}{second}.")).is_some());
            // A requirement or another sentence in the second, two ends, or a first not read.
            for condition in [
                format!("{first}{lead}{second} and shall be one."),
                format!("{first}{lead}{second}. Or not."),
                format!("{first}{lead}{second}. May be present otherwise."),
                format!("{first}{lead}{second}. Shall not be present otherwise."),
                format!("{first} May be present otherwise.{lead}{second}."),
                format!("{first}{lead}."),
                format!("Required if the image is gray.{lead}{second}."),
            ] {
                assert_eq!(read(&condition), None, "{condition}");
            }
        }

        // "Unless" says where it may not be: (003A,0318), PS3.3 §C.10.9 (Waveform Module).
        let unless = "Required if Waveform Amplifier Type (003A,0317) is AC and Filter Low \
                      Frequency (003A,0220) is not present. May be present otherwise unless \
                      Waveform Amplifier Type (003A,0317) is DC.";
        assert!(table_conditions().contains(&("attribute", unless)));
        assert_eq!(read(unless), None);

        // Those of the modules' tables that stay unread, each for its first sentence: prose, "and"
        // beside "or" with a clause of prose, and "Required if Required if".
        let unread: Vec<&str> = table_conditions()
            .into_iter()
            .map(|(_, condition)| condition)
            .filter(|condition| {
                MAY_BE_PRESENT_IF
                    .iter()
                    .any(|lead| lead.contains("therwise") && condition.contains(lead))
            })
            .filter(|condition| read(condition).is_none())
            .collect();
        let starts = [
            "Required if Pseudo-Color Type (0072,0704) is a reference to a standard palette.",
            "Required if RT Radiation Physical and Geometric Content Detail Flag (300A,0638)",
            "Required if Required if Image Type (0008,0008) Value 1 is ORIGINAL or MIXED",
            "Required if Threshold needs to be applied",
        ];
        assert_eq!(unread.len(), starts.len(), "{unread:?}");
        for (condition, start) in unread.iter().zip(starts) {
            assert!(condition.starts_with(start), "{condition}");
        }
    }

    /// The clauses [`a_second_condition_forbids_where_both_do`] joins.
    const CLAUSES: &[&str] = &[
        "Graphic Filled (0070,0024) is Y",
        "Graphic Filled (0070,0024) is not Y",
        "Graphic Filled (0070,0024) is zero length",
        "Graphic Filled (0070,0024) is non-zero length",
        "Graphic Filled (0070,0024) is not present",
        "Graphic Type (0070,0023) is N or Y",
        "the image is grayscale and Graphic Type (0070,0023) is present",
        "Graphic Filled (0070,0024) is N and Graphic Type (0070,0023) is Y",
        "Graphic Filled (0070,0024) is N or Graphic Type (0070,0023) is present",
    ];

    /// The values it gives their attributes: codes, one that is none, and no value.
    const VALUES: &[&str] = &["Y ", "N ", "X ", "y ", ""];

    proptest::proptest! {
        /// "Required if X. May be present if Y.", in any spelling of the second sentence, is
        /// required as "Required if X." is, and forbidden where both "Required if X." and "Required
        /// if Y." forbid: so never where X or Y holds, or is not known.
        #[test]
        fn a_second_condition_forbids_where_both_do(
            x in proptest::sample::select(CLAUSES),
            y in proptest::sample::select(CLAUSES),
            lead in proptest::sample::select(MAY_BE_PRESENT_IF),
            filled in proptest::option::of(proptest::sample::select(VALUES)),
            kind in proptest::option::of(proptest::sample::select(VALUES)),
        ) {
            // Covers: REQ-VAL-0003
            let mut here = Dataset::new();
            for (tag, value) in [(tags::GRAPHIC_FILLED, filled), (tags::GRAPHIC_TYPE, kind)] {
                if let Some(value) = value {
                    here.insert(DataElement::bytes(tag, Vr::Cs, value.as_bytes().to_vec()));
                }
            }
            let first = format!("Required if {x}.");
            let second = format!("Required if {y}.");
            let both = format!("Required if {x}.{lead}{y}.");
            proptest::prop_assert!(read(&both).is_some());
            let required = evaluate(&both, &here);
            proptest::prop_assert_eq!(required, evaluate(&first, &here));
            let forbidden = forbids_here(&both, &here);
            proptest::prop_assert_eq!(
                forbidden == Truth::True,
                forbids_here(&first, &here) == Truth::True
                    && forbids_here(&second, &here) == Truth::True
            );
            if required != Truth::False || evaluate(&second, &here) != Truth::False {
                proptest::prop_assert_ne!(forbidden, Truth::True);
            }
        }
    }

    #[test]
    fn a_condition_of_other_words_forbids_only_what_it_says() {
        // Covers: REQ-VAL-0003
        // "Either one or both" allows both (PS3.3 Table C.10-5).
        let both = with_sequences(&[tags::TEXT_OBJECT_SEQUENCE, tags::GRAPHIC_OBJECT_SEQUENCE]);
        let level = [tags::TEXT_OBJECT_SEQUENCE, tags::GRAPHIC_OBJECT_SEQUENCE];
        let one_or_both = "Either one or both of Text Object Sequence (0070,0008) or Graphic \
                           Object Sequence (0070,0009) are required.";
        for row in level {
            assert_eq!(forbids(one_or_both, &both, row, &level, None), Truth::False);
        }
        // "May be present if …" states no requirement, so no ban (PS3.3 Table C.29.3-1).
        let may = "May be present if Number of Surfaces (0066,0001) is present in the Instance \
                   referenced in the Implant Template Group Members Sequence (0078,002A) Item.";
        let matching =
            with_sequences(&[tags::THREE_D_IMPLANT_TEMPLATE_GROUP_MEMBER_MATCHING_POINT]);
        assert_eq!(
            forbids(
                may,
                &matching,
                tags::THREE_D_IMPLANT_TEMPLATE_GROUP_MEMBER_MATCHING_POINT,
                &[],
                None
            ),
            Truth::False
        );
        // "Mutually exclusive": both there is what it forbids (PS3.3 Table C.10-11).
        let exclusive = "Mutually exclusive with Concept Name Code Sequence (0040,A043).";
        let row = tags::UNFORMATTED_TEXT_VALUE;
        let level = [tags::CONCEPT_NAME_CODE_SEQUENCE, row];
        let mut text = dataset(&[(row, Vr::St, b"text")]);
        assert_eq!(forbids(exclusive, &text, row, &level, None), Truth::Unknown);
        text.insert(items(tags::CONCEPT_NAME_CODE_SEQUENCE, 1));
        assert_eq!(forbids(exclusive, &text, row, &level, None), Truth::True);

        // A Directory Record whose row of the four is present references an instance by it
        // (PS3.3 Table F.3-3); the related General SOP Class UID is forbidden where it references
        // none.
        let file = dataset(&[(tags::REFERENCED_FILE_ID, Vr::Cs, b"A ")]);
        assert_eq!(
            forbids(
                REFERENCES_NO_INSTANCE,
                &file,
                tags::REFERENCED_FILE_ID,
                &REFERENCE,
                None
            ),
            Truth::False
        );
        let row = tags::REFERENCED_RELATED_GENERAL_SOP_CLASS_UID_IN_FILE;
        let related = dataset(&[(row, Vr::Ui, b"1.2.3\0")]);
        let level = [REFERENCE.as_slice(), &[row]].concat();
        assert_eq!(
            forbids(REFERENCES_RELATED_INSTANCE, &related, row, &level, None),
            Truth::True
        );
    }

    #[test]
    fn a_value_repeated_unchanged_at_a_later_control_point_is_forbidden() {
        // Covers: REQ-VAL-0003
        // PS3.3 Table C.8-50: Gantry Angle (300A,011E), "Required for first Item of Control Point
        // Sequence (300A,0111), or if Gantry Angle changes during Beam."; and the device
        // condition of Table Top Pitch Angle (300A,0140). A later control point that repeats
        // the first one's value states no change, which the condition does not allow; where the
        // first does not state it, whether it changes is not known.
        let sequence = tags::CONTROL_POINT_SEQUENCE;
        let cases = [
            (
                tags::GANTRY_ANGLE,
                "Required for first Item of Control Point Sequence (300A,0111), or if Gantry \
                 Angle changes during Beam.",
            ),
            (tags::TABLE_TOP_PITCH_ANGLE, DEVICE_CONTROL_POINTS[0].2),
        ];
        for (row, condition) in cases {
            let points = |values: &[Option<&[u8]>]| -> Vec<Dataset<'static>> {
                values
                    .iter()
                    .map(|value| match value {
                        Some(value) => dataset(&[(row, Vr::Ds, value)]),
                        None => Dataset::new(),
                    })
                    .collect()
            };
            let at = |items: &[Dataset<'_>], index: usize| {
                let shared = SequenceItems::new(items, false);
                let here = items.get(index).cloned().unwrap_or_default();
                let item = ItemPosition {
                    sequence,
                    index,
                    items: &shared,
                };
                forbids(condition, &here, row, &[row], Some(item))
            };
            let repeated = points(&[Some(b"180"), None, Some(b"180.0")]);
            assert_eq!(at(&repeated, 0), Truth::False, "{row}");
            assert_eq!(at(&repeated, 2), Truth::True, "{row}");
            let changed = points(&[Some(b"180"), None, Some(b"190")]);
            assert_eq!(at(&changed, 2), Truth::False, "{row}");
            let late = points(&[None, None, Some(b"180")]);
            assert_eq!(at(&late, 2), Truth::Unknown, "{row}");
        }

        // PS3.3 Table C.8-57: "Control Point 0" is the item whose Referenced Control Point Index
        // (300C,00F0) is 0, not the first item, of the delivered control points: the value it
        // states is what a later one repeats or changes.
        let condition = "Required for Control Point 0 of Control Point Delivery Sequence \
                         (3008,0040) or if Gantry Angle changes during beam administration.";
        let sequence = tags::CONTROL_POINT_DELIVERY_SEQUENCE;
        let row = tags::GANTRY_ANGLE;
        let points = |points: &[(&[u8], Option<&[u8]>)]| -> Vec<Dataset<'static>> {
            points
                .iter()
                .map(|(index, value)| {
                    let mut item =
                        dataset(&[(tags::REFERENCED_CONTROL_POINT_INDEX, Vr::Is, index)]);
                    if let Some(value) = value {
                        item.insert(DataElement::bytes(row, Vr::Ds, value.to_vec()));
                    }
                    item
                })
                .collect()
        };
        let at = |items: &[Dataset<'_>], index: usize| {
            let shared = SequenceItems::new(items, false);
            let here = items.get(index).cloned().unwrap_or_default();
            let item = ItemPosition {
                sequence,
                index,
                items: &shared,
            };
            forbids(condition, &here, row, &[row], Some(item))
        };
        // Control Point 0 second, stating the angle the third repeats: forbidden there.
        let zero_second = points(&[(b"1 ", None), (b"0 ", Some(b"90")), (b"2 ", Some(b"90"))]);
        assert_eq!(at(&zero_second, 1), Truth::False);
        assert_eq!(at(&zero_second, 2), Truth::True);
        // Control Point 0 first, not stating it: not known.
        let unstated = points(&[(b"0 ", None), (b"1 ", Some(b"90")), (b"2 ", Some(b"90"))]);
        assert_eq!(at(&unstated, 2), Truth::Unknown);
        // No Control Point 0 among the items: not known, though the first states it.
        let no_zero = points(&[(b"1 ", Some(b"90")), (b"2 ", Some(b"90"))]);
        assert_eq!(at(&no_zero, 1), Truth::Unknown);
    }
}
