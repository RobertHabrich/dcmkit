# DICOM standard 2026a → 2026b

What changed in the tables `cargo xtask codegen` generates the library's tables from (ADR 0004). The generated-code diff of the bump is the proof behind it.

## Likely behavior changes

Each needs code or a decision, and its own issue, before or with the bump (ADR 0004, point 4).

- **PS3.6 data elements (Tables 6-1, 7-1, 8-1, 9-1)**: `(0010,0020) PatientID`: VR `LO` → `ZZ`
- **PS3.6 VRs of the data elements**: added `ZZ` (a new VR)
- **PS3.7 command elements (Tables E.1-1, E.2-1)**: `(0000,0901) OffendingElement`: VM `1-n` → `1`
- **PS3.6 UIDs (Table A-1)**: added `1.2.840.10008.1.2.4.999 Made-up Lossless Transfer Syntax` (a new transfer syntax)
- **PS3.6 UIDs (Table A-1)**: `1.2.840.10008.5.1.4.1.1.2 CT Image Storage`: type `SOP Class` → `Image Storage SOP Class`
- **PS3.3 IODs, their modules and functional group macros**: `CT Image IOD › Clinical Trial Subject Module`: usage `U` → `C - Required if the Patient is a subject of a clinical trial.`
- **PS3.3 module and macro attributes**: `Table C.7-1 › (0010,0020) Patient ID`: Type `2` → `1`
- **PS3.3 module and macro attributes**: `Table C.7-1 › (0010,0040) Patient's Sex`: values `Enumerated Values: M, F, O` → `Enumerated Values: M, F`
- **PS3.4 SOP Classes (Tables B.5-1, GG.3-1, I.4-1, B.6-1)**: `1.2.840.10008.5.1.4.1.1.2.1 Enhanced CT Image Storage`: IOD `CT Image IOD` → `Enhanced CT Image IOD`
- **PS3.3 Directory Record Types (Table F.4-1)**: added `MADE UP` (a new Directory Record Type)
- **PS3.3 Directory Record Types (Table F.4-1)**: `SERIES`: lower level `IMAGE, PRIVATE` → `IMAGE, MADE UP, PRIVATE`
- **PS3.4 Query/Retrieve keys (Tables C.6-1 to C.6-5)**: `StudyRoot Study › (0008,0050)`: type `Required` → `Optional`
- **PS3.5 transfer syntaxes of the pixel data tables (8.2.1-1, 8.2.1-2, 8.2.2-1, 8.2.3-1, 8.2.4-1, 8.2.14-1, 8.2.15-1)**: `1.2.840.10008.1.2.4.90 JPEG 2000 Image Compression (Lossless Only)`: Photometric Interpretation `YBR_RCT, RGB` → `YBR_RCT, RGB, YBR_FULL`
- **PS3.15 Table E.1-1, the attributes of the de-identification profile**: `(0010,0010) Patient's Name`: Basic Prof. `Z` → `D`
- **PS3.15 Table E.3.10-1, the safe private attributes**: removed `(0009,xx02) ACME 1.0 Scan Mode`

## PS3.6 data elements (Tables 6-1, 7-1, 8-1, 9-1)

### Changed (1)

- `(0010,0020) PatientID`: VR `LO` → `ZZ`

## PS3.6 VRs of the data elements

### Added (1)

- `ZZ`

## PS3.7 command elements (Tables E.1-1, E.2-1)

### Retired (1)

- `(0000,0700) Priority`: table `E.1-1` → `E.2-1`

### Changed (1)

- `(0000,0901) OffendingElement`: VM `1-n` → `1`

## PS3.6 UIDs (Table A-1)

### Added (1)

- `1.2.840.10008.1.2.4.999 Made-up Lossless Transfer Syntax`: name `Made-up Lossless Transfer Syntax`, keyword `MadeUpLossless`, type `Transfer Syntax`

### Changed (1)

- `1.2.840.10008.5.1.4.1.1.2 CT Image Storage`: type `SOP Class` → `Image Storage SOP Class`

## PS3.3 IODs, their modules and functional group macros

### Changed (1)

- `CT Image IOD › Clinical Trial Subject Module`: usage `U` → `C - Required if the Patient is a subject of a clinical trial.`

## PS3.3 module and macro attributes

### Changed (2)

- `Table C.7-1 › (0010,0020) Patient ID`: Type `2` → `1`
- `Table C.7-1 › (0010,0040) Patient's Sex`: values `Enumerated Values: M, F, O` → `Enumerated Values: M, F`

## PS3.4 SOP Classes (Tables B.5-1, GG.3-1, I.4-1, B.6-1)

### Changed (1)

- `1.2.840.10008.5.1.4.1.1.2.1 Enhanced CT Image Storage`: IOD `CT Image IOD` → `Enhanced CT Image IOD`

## PS3.3 Value Types (Table C.17.3-7)

### Changed (1)

- `TEXT`: description `Free text.` → `Free text, unformatted.`

## PS3.3 Directory Record Types (Table F.4-1)

### Added (1)

- `MADE UP`: lower level `PRIVATE`

### Changed (1)

- `SERIES`: lower level `IMAGE, PRIVATE` → `IMAGE, MADE UP, PRIVATE`

## PS3.4 Query/Retrieve keys (Tables C.6-1 to C.6-5)

### Changed (1)

- `StudyRoot Study › (0008,0050)`: type `Required` → `Optional`

## PS3.5 transfer syntaxes of the pixel data tables (8.2.1-1, 8.2.1-2, 8.2.2-1, 8.2.3-1, 8.2.4-1, 8.2.14-1, 8.2.15-1)

### Changed (1)

- `1.2.840.10008.1.2.4.90 JPEG 2000 Image Compression (Lossless Only)`: Photometric Interpretation `YBR_RCT, RGB` → `YBR_RCT, RGB, YBR_FULL`

## PS3.16 context groups (CID 7050)

### Added (1)

- `CID 7050 › (DCM, 113101) Clean Pixel Data Option`: meaning `Clean Pixel Data Option`

## PS3.15 Table E.1-1, the attributes of the de-identification profile

### Changed (1)

- `(0010,0010) Patient's Name`: Basic Prof. `Z` → `D`

## PS3.15 Table E.3.4-1, the concept names of the Clean Structured Content Option

### Retired (1)

- `(DCM, 121008) PNAME Person Observer Name`

## PS3.15 Table E.3.10-1, the safe private attributes

### Removed (1)

- `(0009,xx02) ACME 1.0 Scan Mode`: VR `CS`, VM `1`, meaning `Scan Mode`
