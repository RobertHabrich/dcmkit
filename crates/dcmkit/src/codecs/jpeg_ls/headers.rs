//! What the segments of a JPEG-LS codestream say: the frame and scan headers, the preset parameters,
//! the restart interval and the number of lines (T.87 §C.2), and the color transform of an encoder.

use crate::codecs::JpegLsError;
use crate::codecs::decode::{count, len};
use crate::codecs::jpeg_ls::bits::next_marker;
use crate::codecs::jpeg_ls::color::ColorTransform;
use crate::codecs::jpeg_ls::parameters::{Coding, Presets, Refused, most_near};
use crate::codecs::markers::{Marker, Parameters, Segments, marker};

/// The frame header (T.87 §C.2.2).
#[derive(Debug)]
pub(super) struct Frame {
    /// The precision of the samples in bits, from 2 to 16.
    pub(super) precision: u8,
    /// The number of lines, 0 if another segment states it.
    lines: u16,
    /// The samples of a line, 0 if a segment LSE states them.
    columns: u16,
    /// The identifiers of the components, from 1 to 255 of them.
    pub(super) components: Vec<u8>,
    /// The vertical sampling factor of the first component, from 1 to 4.
    pub(super) vertical: u8,
    /// Where the sampling factors are of the first component whose are not those of the one before it.
    pub(super) other_sampling: Option<u64>,
}

impl Frame {
    /// The header in the segment that starts at a marker SOF55.
    fn read(mut header: Parameters<'_>) -> Result<Self, JpegLsError> {
        let precision = header.byte("the precision P", 2..=16)?;
        let lines = header.number()?;
        let columns = header.number()?;
        let number = header.byte("the number of components Nf", 1..=u8::MAX)?;
        let mut components = Vec::with_capacity(number.into());
        let mut sampling = None;
        let mut other_sampling = None;
        for _ in 0..number {
            let at = header.at();
            let [id] = header.array()?;
            if components.contains(&id) {
                return Err(JpegLsError::RepeatedComponent {
                    component: id,
                    offset: count(at),
                });
            }
            components.push(id);
            let at = header.at();
            let factors = header.nibbles("the sampling factor V", 1..=4)?;
            if !(1..=4).contains(&factors.0) {
                return Err(JpegLsError::InvalidParameter {
                    parameter: "the sampling factor H",
                    value: factors.0.into(),
                    offset: count(at),
                });
            }
            if *sampling.get_or_insert(factors) != factors {
                other_sampling.get_or_insert(count(at));
            }
            // Tq, which has no meaning.
            let [_] = header.array()?;
        }
        header.end()?;
        Ok(Self {
            precision,
            lines,
            columns,
            components,
            vertical: sampling.map_or(1, |(_, vertical)| vertical),
            other_sampling,
        })
    }
}

/// The size of the image as the headers before the first scan state it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Size {
    /// `None` if a segment after the first scan states it.
    pub(super) lines: Option<u32>,
    /// Not 0.
    pub(super) columns: u32,
}

/// What the segments between the headers state for the scans that follow. Each replaces what one before
/// it stated of the same.
#[derive(Debug, Clone, Default)]
pub(super) struct Settings {
    presets: Presets,
    /// Where the first of them is.
    presets_at: usize,
    oversize: Option<Oversize>,
    /// The MCUs of a restart interval, 0 for none.
    pub(super) restart_interval: u32,
    /// The color transform of the image.
    pub(super) transform: Option<ColorTransform>,
}

/// The size of the image in a segment LSE (T.87 §C.2.4.1.4).
#[derive(Debug, Clone, Copy)]
struct Oversize {
    /// 0 if it is stated later.
    lines: u32,
    /// Not 0.
    columns: u32,
    /// Where the marker is.
    at: usize,
}

impl Settings {
    /// Reads the segment that `marker` starts, if it is one that can be before a frame or a scan
    /// header, and `None` if the codestream ends in it.
    pub(super) fn read(
        &mut self,
        marker: Marker,
        segments: &mut Segments<'_>,
    ) -> Result<Option<()>, JpegLsError> {
        match marker.code {
            // JPEG has it and no segment.
            marker::TEM => return Ok(Some(())),
            marker::LSE
            | marker::DRI
            | marker::COM
            | marker::APP0..=marker::APP15
            // The tables of JPEG, of no use here. That it is JPEG, the frame header shows.
            | marker::DHT
            | marker::DAC
            | marker::DQT => {}
            _ => return Err(marker.unexpected().into()),
        }
        let Some(mut parameters) = segments.segment(marker)? else {
            return Ok(None);
        };
        match marker.code {
            marker::LSE => self.presets(marker, parameters)?,
            marker::DRI => {
                self.restart_interval = long_number(&mut parameters)?;
                parameters.end()?;
            }
            marker::APP8 => {
                if let Some(transform) = ColorTransform::read(marker, parameters.rest()) {
                    self.transform = Some(transform);
                }
            }
            _ => {}
        }
        Ok(Some(()))
    }

    /// Reads a segment LSE (T.87 §C.2.4.1). Mapping tables are skipped, as no scan can use one.
    fn presets(
        &mut self,
        marker: Marker,
        mut parameters: Parameters<'_>,
    ) -> Result<(), JpegLsError> {
        match parameters.byte("the parameter ID of a segment LSE", 1..=4)? {
            1 => {
                self.presets_at = parameters.at();
                self.presets = Presets {
                    max: parameters.number()?,
                    thresholds: [
                        parameters.number()?,
                        parameters.number()?,
                        parameters.number()?,
                    ],
                    reset: parameters.number()?,
                };
            }
            4 => {
                let bytes = parameters.byte("the bytes of a dimension Wxy", 2..=4)?;
                let lines = number_of(parameters.bytes(bytes.into())?);
                let at = parameters.at();
                let columns = number_of(parameters.bytes(bytes.into())?);
                if columns == 0 {
                    return Err(JpegLsError::InvalidParameter {
                        parameter: "the number of samples per line Xe",
                        value: 0,
                        offset: count(at),
                    });
                }
                self.oversize = Some(Oversize {
                    lines,
                    columns,
                    at: marker.at,
                });
            }
            _ => return Ok(()),
        }
        Ok(parameters.end()?)
    }

    /// Checks that no segment states another size of the image than it has.
    pub(super) fn check_size(&self, lines: u32, columns: u32) -> Result<(), JpegLsError> {
        let Some(oversize) = self.oversize else {
            return Ok(());
        };
        let of = [
            (
                "the number of samples per line X",
                columns,
                oversize.columns,
            ),
            ("the number of lines Y", lines, oversize.lines),
        ];
        for (dimension, stated, redefined) in of {
            // The number of lines can be 0, which leaves it open.
            if redefined != 0 && redefined != stated {
                return Err(JpegLsError::SizeRedefined {
                    dimension,
                    stated,
                    redefined,
                    offset: count(oversize.at),
                });
            }
        }
        Ok(())
    }

    /// The parameters of `scan` of the image `frame`.
    pub(super) fn coding(&self, scan: &Scan, frame: &Frame) -> Result<Coding, JpegLsError> {
        let invalid = |refused: Refused| JpegLsError::InvalidParameter {
            parameter: refused.name,
            value: refused.value.into(),
            offset: count(self.presets_at + 2 * refused.place),
        };
        if scan.near > most_near(&self.presets, frame.precision).map_err(invalid)? {
            return Err(JpegLsError::InvalidParameter {
                parameter: "the parameter NEAR",
                value: scan.near.into(),
                offset: count(scan.near_at),
            });
        }
        Coding::new(&self.presets, frame.precision, scan.near).map_err(invalid)
    }
}

/// `bytes`, at most 4, as a number, the most significant first.
fn number_of(bytes: &[u8]) -> u32 {
    bytes
        .iter()
        .fold(0, |number, byte| number << 8 | u32::from(*byte))
}

/// A number that is all of `parameters`, of 2 to 4 bytes (T.87 §C.2.5, §C.2.6).
fn long_number(parameters: &mut Parameters<'_>) -> Result<u32, JpegLsError> {
    // If there are fewer, that says it.
    let bytes = parameters.rest().len().clamp(2, 4);
    Ok(number_of(parameters.bytes(bytes)?))
}

/// Reads `segments`, from after SOI on, up to the end of the frame header, and into `settings` what is
/// before it.
pub(super) fn frame_header(
    segments: &mut Segments<'_>,
    settings: &mut Settings,
) -> Result<Frame, JpegLsError> {
    let ended = JpegLsError::NoFrameHeader {
        codestream_len: len(segments.codestream()),
    };
    while let Some(marker) = segments.marker()? {
        match marker.code {
            marker::SOF55 => {
                let header = segments.segment(marker)?.ok_or(ended)?;
                return Frame::read(header);
            }
            // All other frame headers there are (T.81 Table B.1), and that of a hierarchical image.
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDE => {
                return Err(JpegLsError::NotJpegLs {
                    marker: marker.code,
                    offset: count(marker.at),
                });
            }
            _ => {
                if settings.read(marker, segments)?.is_none() {
                    break;
                }
            }
        }
    }
    Err(ended)
}

/// The size of the image of `frame`, whose header was just read of `segments`, and before it
/// `settings`: as the header states it, and where it leaves that open, a segment before the first scan
/// (T.87 §C.2.2).
pub(super) fn size(
    mut segments: Segments<'_>,
    settings: &Settings,
    frame: &Frame,
) -> Result<Size, JpegLsError> {
    let (mut lines, mut columns) = (u32::from(frame.lines), u32::from(frame.columns));
    if lines == 0 || columns == 0 {
        let mut settings = settings.clone();
        while let Some(marker) = segments.marker()? {
            if matches!(marker.code, marker::SOS | marker::EOI)
                || settings.read(marker, &mut segments)?.is_none()
            {
                break;
            }
        }
        if let Some(oversize) = settings.oversize {
            lines = if lines == 0 { oversize.lines } else { lines };
            columns = if columns == 0 {
                oversize.columns
            } else {
                columns
            };
        }
    }
    if columns == 0 {
        return Err(JpegLsError::NoNumberOfColumns);
    }
    Ok(Size {
        lines: (lines != 0).then_some(lines),
        columns,
    })
}

/// The number of lines that a segment DNL or LSE right after the first scan states (T.87 §C.2.2), of
/// which `segments` has read nothing yet.
pub(super) fn lines_after_first_scan(mut segments: Segments<'_>) -> Result<u32, JpegLsError> {
    let mut settings = Settings::default();
    let mut in_scan = false;
    while let Some(marker) = segments.marker()? {
        match marker.code {
            marker::SOS if !in_scan => {
                in_scan = true;
                if segments.segment(marker)?.is_none() {
                    break;
                }
                segments.go_to(next_marker(segments.codestream(), segments.at()));
                segments.skip_intervals(next_marker);
            }
            marker::DNL if in_scan => {
                let Some(parameters) = segments.segment(marker)? else {
                    break;
                };
                return number_of_lines(parameters);
            }
            marker::SOS | marker::EOI => break,
            _ => {
                if settings.read(marker, &mut segments)?.is_none() {
                    break;
                }
                if let Some(Oversize { lines: 1.., .. }) = settings.oversize
                    && in_scan
                {
                    break;
                }
            }
        }
    }
    match settings.oversize {
        Some(Oversize { lines, .. }) if lines != 0 && in_scan => Ok(lines),
        _ => Err(JpegLsError::NoNumberOfLines),
    }
}

/// The number of lines in a DNL segment (T.87 §C.2.6).
pub(super) fn number_of_lines(mut segment: Parameters<'_>) -> Result<u32, JpegLsError> {
    let at = segment.at();
    let lines = long_number(&mut segment)?;
    segment.end()?;
    if lines == 0 {
        return Err(JpegLsError::InvalidParameter {
            parameter: "the number of lines NL",
            value: lines,
            offset: count(at),
        });
    }
    Ok(lines)
}

/// How the components of a scan are interleaved: the parameter ILV (T.87 Annex B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Interleave {
    /// There is one component.
    None,
    Line,
    Sample,
}

/// The scan header (T.87 §C.2.3).
#[derive(Debug)]
pub(super) struct Scan {
    /// The places in the frame of the components in it, from 1 to 4.
    pub(super) places: Vec<usize>,
    /// The parameter NEAR.
    pub(super) near: u8,
    near_at: usize,
    pub(super) interleave: Interleave,
    /// The parameter Ah, 0 if it is right.
    pub(super) high: u8,
    /// The point transform Pt, below the precision of the frame: the parameter Al.
    pub(super) low: u8,
}

impl Scan {
    /// The header in the segment that starts at a marker SOS.
    pub(super) fn read(mut header: Parameters<'_>, frame: &Frame) -> Result<Self, JpegLsError> {
        let number = header.byte("the number of components in a scan Ns", 1..=4)?;
        let mut places = Vec::with_capacity(number.into());
        for _ in 0..number {
            let at = header.at();
            let [id] = header.array()?;
            let place = frame.components.iter().position(|known| *known == id);
            let place = place.ok_or(JpegLsError::UnknownComponent {
                component: id,
                offset: count(at),
            })?;
            if places.contains(&place) {
                return Err(JpegLsError::RepeatedComponent {
                    component: id,
                    offset: count(at),
                });
            }
            places.push(place);
            let at = header.at();
            let [table] = header.array()?;
            if table != 0 {
                return Err(JpegLsError::MappingTable {
                    component: id,
                    table,
                    offset: count(at),
                });
            }
        }
        let near_at = header.at();
        let [near] = header.array()?;
        let single = places.len() == 1;
        let interleave = header.byte(
            "the interleave mode ILV",
            if single { 0..=0 } else { 1..=2 },
        )?;
        let (high, low) = header.nibbles("the point transform Al", 0..=frame.precision - 1)?;
        header.end()?;
        Ok(Self {
            places,
            near,
            near_at,
            interleave: match interleave {
                0 => Interleave::None,
                1 => Interleave::Line,
                _ => Interleave::Sample,
            },
            high,
            low,
        })
    }
}
