//! What a JPEG file is made of: the headers of its image, checked as far as that goes without decoding
//! it, and its application data (T.81 §B.2).

use std::ops::Range;

use crate::codecs::decode::{count, len};
use crate::codecs::jpeg::bits::next_marker;
use crate::codecs::jpeg::headers::{Frame, Process, Scan, Tables, number_of_lines};
use crate::codecs::jpeg::lossless::{NO_EXTRA_BITS, rows_of_interval};
use crate::codecs::jpeg::planes::{all_samples, least_bits_of};
use crate::codecs::jpeg::segments::{Marker, Segments, marker};
use crate::codecs::{JpegError, PhotometricInterpretation};

/// The image and the application data of a JPEG file.
#[derive(Debug)]
pub(in crate::codecs) struct Outline<'c> {
    codestream: &'c [u8],
    frame: Frame,
    tables: Tables,
    /// The number of lines, not 0, also where a DNL segment states it.
    pub(in crate::codecs) rows: u16,
    /// Whether every scan has the selection value 1. Of a lossless image only.
    pub(in crate::codecs) first_order: bool,
    /// The bytes up to the end of the marker EOI.
    pub(in crate::codecs) len: usize,
    pub(in crate::codecs) data: ApplicationData<'c>,
}

/// The comments and the application data (APP0 to APP15) of a JPEG file.
#[derive(Debug, Default)]
pub(in crate::codecs) struct ApplicationData<'c> {
    /// Where the segments are that hold metadata, in order, without a gap between two of them: comments,
    /// and application data but for what [`Kept`] names, of JFIF and of Adobe only the first such segment.
    /// Each with the fill bytes before its marker.
    metadata: Vec<Range<usize>>,
    /// The bytes of a segment that would be metadata, but without which a reader would take the
    /// components for another color space.
    pub(in crate::codecs) deciding: Option<usize>,
    /// The parameters of the JFIF segment that is no metadata, or else of the first one.
    pub(in crate::codecs) jfif: Option<&'c [u8]>,
    /// Whether that segment holds a thumbnail, and is no metadata.
    pub(in crate::codecs) thumbnail: bool,
    /// The TIFF structure in the first Exif segment.
    pub(in crate::codecs) exif: Option<&'c [u8]>,
    /// The parts of an ICC profile, each with its number, as they come.
    pub(in crate::codecs) icc: Vec<(u8, &'c [u8])>,
    /// What [`Kept`] names, as the decoder reads it.
    kept: Tables,
    /// Where the first segments of JFIF and of Adobe are, if they are not as [`Kept`] has them. Whether
    /// they are metadata is known at the end.
    odd_jfif: Option<Range<usize>>,
    odd_adobe: Option<Range<usize>>,
    /// Whether there was a segment of each that is as [`Kept`] has it.
    has_jfif: bool,
    has_adobe: bool,
}

/// The application data that is not metadata: what says how the samples are to be shown, and has no room
/// for more.
enum Kept<'c> {
    /// APP0 of JFIF, without that of its extensions (JFXX), which are thumbnails. It has 14 bytes and
    /// the thumbnail of the size in the last two of them.
    Jfif,
    /// APP2 with a part of an ICC profile, and its number.
    Icc(u8, &'c [u8]),
    /// APP14 of Adobe: the identifier, the version and two flags of two bytes each, and the transform.
    Adobe,
}

impl<'c> Kept<'c> {
    /// What the segment of the marker `code` is, by its parameters.
    fn of(code: u8, parameters: &'c [u8]) -> Option<Self> {
        match code {
            marker::APP0 if is_jfif(code, parameters) => {
                let [.., x, y] = *parameters.first_chunk::<JFIF>()?;
                let len = JFIF + 3 * usize::from(x) * usize::from(y);
                (parameters.len() == len).then_some(Self::Jfif)
            }
            marker::APP2 => match parameters.strip_prefix(b"ICC_PROFILE\0")? {
                // Its number, and how many there are.
                [number, _, part @ ..] => Some(Self::Icc(*number, part)),
                _ => None,
            },
            marker::APP14 if is_adobe(code, parameters) => {
                (parameters.len() == ADOBE).then_some(Self::Adobe)
            }
            _ => None,
        }
    }
}

/// The bytes of the parameters of JFIF's segment without its thumbnail, and of Adobe's.
const JFIF: usize = 14;
const ADOBE: usize = 12;

/// Whether [`Tables`] takes a segment for one of JFIF.
fn is_jfif(code: u8, parameters: &[u8]) -> bool {
    code == marker::APP0 && parameters.starts_with(b"JFIF\0")
}

/// Whether [`Tables`] takes a segment for one of Adobe with a transform.
fn is_adobe(code: u8, parameters: &[u8]) -> bool {
    code == marker::APP14 && parameters.starts_with(b"Adobe") && parameters.len() >= ADOBE
}

impl<'c> Outline<'c> {
    /// Reads the file `codestream` up to its marker EOI, without decoding it.
    ///
    /// Checked is that every marker and segment up to there is one that can be there and is read as
    /// the decoder reads it, that each component is in one scan, which has the tables it needs, and
    /// that the data of each scan is long enough for its samples, whatever they are.
    pub(in crate::codecs) fn read(codestream: &'c [u8]) -> Result<Self, JpegError> {
        let mut segments = Segments::start(codestream)?;
        let mut tables = Tables::default();
        let mut data = ApplicationData::default();
        let mut image: Option<Image> = None;
        loop {
            let start = segments.at();
            let Some(marker) = segments.marker()? else {
                return Err(ended(codestream, image.as_ref()));
            };
            let before = segments.clone();
            match (marker.code, &mut image) {
                (marker::EOI, Some(image)) => {
                    image.check_complete(marker)?;
                    break;
                }
                (marker::SOS, Some(image)) => {
                    if image.scan(marker, &mut segments, &tables)?.is_none() {
                        return Err(ended(codestream, Some(image)));
                    }
                }
                (code, image @ None) if let Some(process) = Process::of(code) => {
                    let header = segments.segment(marker)?;
                    let header = header.ok_or_else(|| ended(codestream, None))?;
                    *image = Some(Image::new(Frame::read(process, header)?));
                }
                (code, image) => {
                    if tables.read(marker, &mut segments)?.is_none() {
                        return Err(ended(codestream, image.as_ref()));
                    }
                    if matches!(code, marker::COM | marker::APP0..=marker::APP15) {
                        data.read(marker, before, start..segments.at())?;
                    }
                }
            }
        }
        let ended = || ended(codestream, None);
        let Image {
            frame,
            rows,
            first_order,
            ..
        } = image.ok_or_else(ended)?;

        data.finish(&frame, &tables);
        Ok(Self {
            codestream,
            frame,
            tables,
            rows: rows.ok_or(JpegError::NoNumberOfLines)?,
            first_order,
            len: segments.at(),
            data,
        })
    }

    pub(in crate::codecs) fn process(&self) -> Process {
        self.frame.process
    }

    /// From 2 to 16; 8, or of the extended process 8 or 12.
    pub(in crate::codecs) fn precision(&self) -> u8 {
        self.frame.precision
    }

    /// Not 0.
    pub(in crate::codecs) fn columns(&self) -> u16 {
        self.frame.columns
    }

    /// The identifiers of the components.
    pub(in crate::codecs) fn components(&self) -> impl ExactSizeIterator<Item = u8> {
        self.frame.components.iter().map(|component| component.id)
    }

    /// The error for components sampled at different rates, if they are.
    pub(in crate::codecs) fn subsampled(&self) -> Option<JpegError> {
        let other = self.frame.other_sampling()?;
        Some(JpegError::Subsampled {
            offset: other.sampling_at,
        })
    }

    /// What the markers say that three components are, as the decoder reads them.
    pub(in crate::codecs) fn marked(&self) -> Option<PhotometricInterpretation> {
        self.tables.marked(self.frame.process)
    }

    /// The bytes of the segments that hold metadata.
    pub(in crate::codecs) fn metadata_len(&self) -> usize {
        self.data.metadata.iter().map(Range::len).sum()
    }

    /// The codestream up to EOI without the metadata.
    pub(in crate::codecs) fn without_metadata(&self) -> Vec<u8> {
        let mut rest = Vec::with_capacity(self.len - self.metadata_len());
        let ends = self.data.metadata.iter().map(|range| range.end);
        let starts = self.data.metadata.iter().map(|range| range.start);
        for (from, to) in std::iter::once(0).chain(ends).zip(starts.chain([self.len])) {
            rest.extend_from_slice(self.codestream.get(from..to).unwrap_or_default());
        }
        rest
    }
}

impl<'c> ApplicationData<'c> {
    /// Takes the segment of `marker`, whose parameters are next in `segments`, and which is at `place`
    /// with the fill bytes before its marker.
    fn read(
        &mut self,
        marker: Marker,
        mut segments: Segments<'c>,
        place: Range<usize>,
    ) -> Result<(), JpegError> {
        let Some(parameters) = segments.clone().segment(marker)? else {
            return Ok(());
        };
        let parameters = parameters.rest();
        let code = marker.code;
        match Kept::of(code, parameters) {
            Some(Kept::Icc(number, part)) => self.icc.push((number, part)),
            Some(Kept::Jfif) if !self.has_jfif => {
                self.has_jfif = true;
                self.jfif = Some(parameters);
                self.thumbnail = parameters.len() > JFIF;
                self.kept.read(marker, &mut segments)?;
            }
            Some(Kept::Adobe) if !self.has_adobe => {
                self.has_adobe = true;
                self.kept.read(marker, &mut segments)?;
            }
            // Those that come after one that is no metadata decide nothing.
            _ if is_jfif(code, parameters) && self.jfif.is_none() => {
                self.jfif = Some(parameters);
                self.odd_jfif = Some(place);
            }
            _ if is_adobe(code, parameters) && !self.has_adobe && self.odd_adobe.is_none() => {
                self.odd_adobe = Some(place);
            }
            _ => {
                // A byte of padding follows.
                if code == marker::APP1
                    && let Some([_, tiff @ ..]) = parameters.strip_prefix(b"Exif\0")
                {
                    self.exif.get_or_insert(tiff);
                }
                match self.metadata.last_mut() {
                    Some(last) if last.end == place.start => last.end = place.end,
                    _ => self.metadata.push(place),
                }
            }
        }
        Ok(())
    }

    /// Decides what is metadata, by the header of the image and all of the markers.
    fn finish(&mut self, frame: &Frame, tables: &Tables) {
        if !reads_the_same(frame, tables, &self.kept) {
            // The first segment of Adobe goes before that of JFIF.
            let deciding = self.odd_adobe.take().or_else(|| self.odd_jfif.take());
            self.deciding = deciding.map(|place| place.len());
        }
        let odd = self
            .odd_jfif
            .take()
            .into_iter()
            .chain(self.odd_adobe.take());
        self.metadata.extend(odd);
        self.metadata.sort_unstable_by_key(|place| place.start);
    }
}

/// Whether a reader takes the components of `frame` for the same color space by `kept`, a part of the
/// markers, as by all of them, `tables`: also one that only has the file, and goes by the identifiers of
/// the components, or takes what is usual, where the markers do not say it.
fn reads_the_same(frame: &Frame, tables: &Tables, kept: &Tables) -> bool {
    use PhotometricInterpretation::{Rgb, YbrFull};
    if frame.components.len() != 3 {
        return true;
    }
    let (all, part) = (tables.marked(frame.process), kept.marked(frame.process));
    let ids = frame.components.iter().map(|component| component.id);
    let unmarked = if frame.process == Process::Lossless || ids.eq(*b"RGB") {
        Rgb
    } else {
        YbrFull
    };
    part == all || part.is_none() && all == Some(unmarked)
}

/// The error for a codestream that ends before EOI.
fn ended(codestream: &[u8], image: Option<&Image>) -> JpegError {
    let codestream_len = len(codestream);
    match image {
        None => JpegError::NoFrameHeader { codestream_len },
        Some(image) if image.missing().is_some() => JpegError::Truncated { codestream_len },
        Some(_) => JpegError::NoEnd { codestream_len },
    }
}

/// The image as far as it is read.
struct Image {
    frame: Frame,
    /// Whether each component is in a scan so far.
    there: Vec<bool>,
    /// The number of lines, once the first scan is read.
    rows: Option<u16>,
    first_order: bool,
}

impl Image {
    fn new(frame: Frame) -> Self {
        Self {
            there: vec![false; frame.components.len()],
            rows: None,
            first_order: true,
            frame,
        }
    }

    /// The identifier of the first component that is in no scan.
    fn missing(&self) -> Option<u8> {
        let mut components = self.frame.components.iter().zip(&self.there);
        let missing = components.find(|(_, there)| !**there)?;
        Some(missing.0.id)
    }

    fn check_complete(&self, end: Marker) -> Result<(), JpegError> {
        self.missing().map_or(Ok(()), |component| {
            Err(JpegError::MissingComponent {
                component,
                offset: count(end.at),
            })
        })
    }

    /// Reads the scan that `marker` starts, and a DNL segment after the first one. `None` if the
    /// codestream ends in it, as far as that shows.
    fn scan(
        &mut self,
        marker: Marker,
        segments: &mut Segments<'_>,
        tables: &Tables,
    ) -> Result<Option<()>, JpegError> {
        let Some(header) = segments.segment(marker)? else {
            return Ok(None);
        };
        let frame = &self.frame;
        let scan = Scan::read(header, frame)?;
        for part in &scan.components {
            let Some(component) = frame.components.get(part.place) else {
                continue;
            };
            if let Some(there) = self.there.get_mut(part.place)
                && std::mem::replace(there, true)
            {
                return Err(JpegError::RepeatedComponent {
                    component: component.id,
                    offset: count(marker.at),
                });
            }
            if frame.process == Process::Lossless {
                tables.categories(part.huffman, NO_EXTRA_BITS, marker.at)?;
            } else {
                tables.huffman(0, part.huffman, marker.at)?;
                tables.huffman(1, part.huffman_ac, marker.at)?;
                tables.quantization(component.quantization, marker.at)?;
            }
        }
        self.first_order &= scan.start == 1;

        let data = entropy_coded(segments);
        let rows = match self.rows {
            Some(rows) => rows,
            None => match lines(segments, frame)? {
                Some(rows) => *self.rows.insert(rows),
                None => return Ok(None),
            },
        };
        let least: u64 = scan
            .components
            .iter()
            .map(|part| least_bits_of(frame, part.place, rows.into()))
            .sum();
        if least.div_ceil(8) > count(data) {
            // One that was cut off here is no more than that.
            if segments.at() == segments.codestream().len() {
                return Ok(None);
            }
            return Err(JpegError::CannotHold {
                samples: all_samples(frame, rows.into()),
                codestream_len: len(segments.codestream()),
            });
        }
        if frame.process == Process::Lossless {
            let interval = (tables.restart_interval, marker.at);
            rows_of_interval(&scan, frame, interval, rows.into())?;
        }
        Ok(Some(()))
    }
}

/// Goes past the entropy-coded data of a scan, to the marker that ends it or the end of the codestream,
/// and returns how many bytes it has without the restart markers in it.
fn entropy_coded(segments: &mut Segments<'_>) -> usize {
    let mut data = 0;
    loop {
        let end = next_marker(segments.codestream(), segments.at());
        data += end - segments.at();
        segments.go_to(end);
        let mut next = segments.clone();
        match next.marker() {
            Ok(Some(marker)) if marker.restart().is_some() => *segments = next,
            _ => return data,
        }
    }
}

/// The number of lines of the image, where `segments` has come to the end of its first scan: that of a
/// DNL segment there, which it goes past, or of the frame header. `None` if the codestream ends there
/// and the frame header does not say it.
fn lines(segments: &mut Segments<'_>, frame: &Frame) -> Result<Option<u16>, JpegError> {
    let mut next = segments.clone();
    let marker = match next.marker() {
        Ok(Some(marker)) if marker.code == marker::DNL => marker,
        Ok(None) => return Ok(frame.lines),
        _ => return frame.lines.ok_or(JpegError::NoNumberOfLines).map(Some),
    };
    let Some(parameters) = next.segment(marker)? else {
        return Ok(None);
    };
    let redefined = number_of_lines(parameters)?;
    if let Some(lines) = frame.lines
        && lines != redefined
    {
        return Err(JpegError::LinesRedefined {
            lines,
            redefined,
            offset: count(marker.at),
        });
    }
    *segments = next;
    Ok(Some(redefined))
}
