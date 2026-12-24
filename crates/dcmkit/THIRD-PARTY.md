# Third-party data in `dcmkit`

The code of `dcmkit` is licensed under MIT or Apache-2.0, at your option. Some of its tables are
generated from data and text of others. A program built with `dcmkit` contains them, so what is
said here applies to it too.

| Files under `src/` | Made from | Terms |
|--------------------|-----------|-------|
| `object/generated/charset_tables.rs`; the JIS X 0208, JIS X 0212 and KS X 1001 tables of `object/generated/multibyte_tables.rs` | The mapping files of the Unicode Consortium, `https://www.unicode.org/Public/MAPPINGS/` | Unicode License v3, [LICENSE-UNICODE](LICENSE-UNICODE) |
| `object/generated/gb18030_tables.rs`; the GB 2312 table of `object/generated/multibyte_tables.rs` | The gb18030 indexes of the WHATWG Encoding Standard, `https://encoding.spec.whatwg.org/` | BSD 3-Clause, [LICENSE-WHATWG](LICENSE-WHATWG), the license that standard gives the portions of it in source code |
| `dictionary/generated/`, `iod/generated/`, `deid/generated/`, `object/generated/record_types.rs` | The DICOM Standard | See [below](#the-dicom-standard) |

The tables differ from the mapping files in form, and in the few places their comments name.

## The notice of `KSX1001.TXT`

This mapping file carries a notice of its own, which asks to stay attached:

> Copyright (c) 1999-2011 Unicode, Inc.  All Rights reserved.
>
> This file is provided as-is by Unicode, Inc. (The Unicode Consortium).
> No claims are made as to fitness for any particular purpose.  No
> warranties of any kind are expressed or implied.  The recipient
> agrees to determine applicability of information provided.  If this
> file has been provided on magnetic media by Unicode, Inc., the sole
> remedy for any claim will be exchange of defective media within 90
> days of receipt.
>
> Unicode, Inc. hereby grants the right to freely use the information
> supplied in this file in the creation of products supporting the
> Unicode Standard, and to make copies of this file in any form for
> internal or external distribution as long as this notice remains
> attached.

## The DICOM Standard

`dcmkit` is implemented from the DICOM Standard, whose copyright is NEMA's (the National Electrical
Manufacturers Association). The generated tables are made from its edition 2026e
(`dcmkit::dictionary::EDITION`), PS3.3, PS3.4, PS3.6, PS3.7, PS3.15 and PS3.16. Much of what they
hold is text of it, word for word, among it:

- the conditions of attributes, modules and macros, with the notes, the descriptions of rows and
  the terms of attribute values (`iod/generated/iod_tables.rs`), from PS3.3;
- the definitions of the Value Types, PS3.3 Table C.17.3-7 (`dictionary/generated/value_types.rs`);
- the names of data elements, UIDs, IODs, modules and macros, from PS3.3, PS3.4, PS3.6 and PS3.7,
  and those of the rows of the de-identification tables, from PS3.15;
- the codes and code meanings of PS3.15 Table E.3.4-1 (`deid/generated/content_rules.rs`) and of
  PS3.16 CID 7050 (`dictionary/generated/context_groups.rs`);
- the private creators and the meanings of the safe private attributes, PS3.15 Table E.3.10-1
  (`deid/generated/safe_private.rs`);
- the rows the generator could not read, in the `UNPARSED.md` beside the tables.

The documentation, the comments of the code, and the messages of the validator quote it too.

**The license of `dcmkit` does not cover this quoted text.** It covers the code, and the form given
to the tables. The standard is published at <https://www.dicomstandard.org/>. `dcmkit` is neither
published nor endorsed by NEMA.

DICOM® is the registered trademark of the National Electrical Manufacturers Association for its
standards publications relating to digital communications of medical information.

### Codes of other terminologies

Some of the codes PS3.15 Table E.3.4-1 lists come from other terminologies: SNOMED CT (`SCT`),
LOINC (`LN`), the NCI Thesaurus (`NCIt`), UMLS (`UMLS`), and the Cath Lab Module of the National
Cardiovascular Data Registry™ of the American College of Cardiology (`NCDR`). The license of
`dcmkit` does not cover them either. PS3.16 says of the first two:

- SNOMED CT: the terms used in the standard "are the subject of a licensing agreement between NEMA
  and SNOMED International that allows the use of this defined subset in DICOM conformant
  applications without further license or payment of fee"; any use beyond them is subject to the
  licensing rules of SNOMED CT. SNOMED CT® is a registered trademark of SNOMED International.
- LOINC, whose notice PS3.16 gives in full (LOINC® is the registered trademark of Regenstrief
  Institute, Inc.):

  > This product includes all or a portion of the LOINC® table, LOINC panels and forms file, LOINC
  > document ontology file, and/or LOINC hierarchies file, or is derived from one or more of the
  > foregoing, subject to a license from Regenstrief Institute, Inc. Your use of the LOINC table,
  > LOINC codes, LOINC panels and forms file, LOINC document ontology file, and LOINC hierarchies
  > file also is subject to this license, a copy of which is available at
  > <http://loinc.org/terms-of-use>. The current complete LOINC table, LOINC Users' Guide, LOINC
  > panels and forms file, LOINC document ontology file, and LOINC hierarchies file are available
  > for download at <http://loinc.org/>. The LOINC table and LOINC codes are copyright © 1995-2014,
  > Regenstrief Institute, Inc. and the Logical Observation Identifiers Names and Codes (LOINC)
  > Committee. The LOINC panels and forms file, LOINC document ontology file, and LOINC hierarchies
  > file are copyright © 1995-2014, Regenstrief Institute, Inc. All rights reserved.
  >
  > The LOINC table (in all formats), LOINC panels and forms file, LOINC document ontology file,
  > and LOINC hierarchies are provided "as is." Any express or implied warranties are disclaimed,
  > including, but not limited to, the implied warranties of merchantability and fitness for a
  > particular purpose.
  >
  > A small portion of the LOINC table may include content (e.g., survey instruments) that is
  > subject to copyrights owned by third parties. Such content has been mapped to LOINC terms under
  > applicable copyright and terms of use. Notice of such third party copyright and license terms
  > would need to be included if such content is included.
