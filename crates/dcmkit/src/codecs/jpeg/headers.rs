//! What the segments of a JPEG codestream say: the frame and scan headers, the Huffman tables and
//! the restart interval (T.81 §B.2.2 to §B.2.5).

use crate::codecs::JpegError;
use crate::codecs::decode::{count, len};
use crate::codecs::jpeg::error::process_name;
use crate::codecs::jpeg::huffman::HuffmanTable;
use crate::codecs::jpeg::segments::{Marker, Parameters, Segments, marker};

/// The frame header (T.81 §B.2.2).
#[derive(Debug)]
pub(super) struct Frame {
    /// The precision of the samples in bits.
    pub(super) precision: u8,
    /// The number of lines, `None` if a DNL segment after the first scan states it.
    pub(super) lines: Option<u16>,
    /// The samples of a line, not 0.
    pub(super) columns: u16,
    /// From 1 to 255.
    pub(super) components: Vec<Component>,
}

/// A component of the frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Component {
    pub(super) id: u8,
    /// The horizontal and the vertical sampling factor, each from 1 to 4.
    pub(super) sampling: (u8, u8),
    /// Where they are in the codestream.
    pub(super) sampling_at: u64,
}

impl Frame {
    /// The header in the segment that starts at a marker SOF3.
    fn lossless(mut header: Parameters<'_>) -> Result<Self, JpegError> {
        let precision = header.byte("the precision P", 2..=16)?;
        let lines = header.number()?;
        let at = header.at();
        let columns = header.number()?;
        if columns == 0 {
            return Err(JpegError::InvalidParameter {
                parameter: "the number of samples per line X",
                value: columns,
                offset: count(at),
            });
        }
        let number = header.byte("the number of components Nf", 1..=u8::MAX)?;
        let mut components: Vec<Component> = Vec::with_capacity(number.into());
        for _ in 0..number {
            let at = header.at();
            let [id] = header.array()?;
            if components.iter().any(|before| before.id == id) {
                return Err(JpegError::RepeatedComponent {
                    component: id,
                    offset: count(at),
                });
            }
            let at = header.at();
            let (horizontal, vertical) = header.nibbles("the sampling factor V", 1..=4)?;
            if !(1..=4).contains(&horizontal) {
                return Err(JpegError::InvalidParameter {
                    parameter: "the sampling factor H",
                    value: horizontal.into(),
                    offset: count(at),
                });
            }
            // The quantization table, which a lossless process has no use for.
            header.bytes(1)?;
            components.push(Component {
                id,
                sampling: (horizontal, vertical),
                sampling_at: count(at),
            });
        }
        header.end()?;
        Ok(Self {
            precision,
            lines: (lines != 0).then_some(lines),
            columns,
            components,
        })
    }
}

/// What the table and miscellaneous segments define for the scans that follow (T.81 §B.2.4).
#[derive(Debug, Default)]
pub(super) struct Tables {
    /// The Huffman tables for lossless coding by their destination.
    pub(super) huffman: [Option<HuffmanTable>; 4],
    /// The MCUs of a restart interval, 0 for none.
    pub(super) restart_interval: u16,
}

impl Tables {
    /// Reads the segment that `marker` starts, if it is one that can be before a frame or a scan
    /// header, and `None` if the codestream ends in it.
    pub(super) fn read(
        &mut self,
        marker: Marker,
        segments: &mut Segments<'_>,
    ) -> Result<Option<()>, JpegError> {
        match marker.code {
            // No segment, and of no meaning outside arithmetic coding.
            marker::TEM => return Ok(Some(())),
            marker::DHT
            | marker::DRI
            | marker::DQT
            | marker::COM
            | marker::APP0..=marker::APP15 => {}
            code if process_name(code).is_some() => {
                return Err(JpegError::Process {
                    marker: code,
                    offset: count(marker.at),
                });
            }
            _ => return Err(marker.unexpected()),
        }
        let Some(mut parameters) = segments.segment(marker)? else {
            return Ok(None);
        };
        match marker.code {
            marker::DHT => {
                while !parameters.is_empty() {
                    self.huffman_table(&mut parameters)?;
                }
            }
            marker::DRI => {
                self.restart_interval = parameters.number()?;
                parameters.end()?;
            }
            _ => {}
        }
        Ok(Some(()))
    }

    /// The next table of a DHT segment (T.81 §B.2.4.2).
    fn huffman_table(&mut self, parameters: &mut Parameters<'_>) -> Result<(), JpegError> {
        let table = parameters.at();
        let (class, destination) = parameters.nibbles("the Huffman table destination Th", 0..=3)?;
        if class > 1 {
            return Err(JpegError::InvalidParameter {
                parameter: "the Huffman table class Tc",
                value: class.into(),
                offset: count(table),
            });
        }
        let counts: [u8; 16] = parameters.array()?;
        let at = parameters.at();
        let values = parameters.bytes(counts.iter().map(|count| usize::from(*count)).sum())?;
        // Of class 1, for AC coefficients, are tables that no lossless scan uses.
        if class == 1 {
            return Ok(());
        }
        if let Some((nth, value)) = values.iter().enumerate().find(|(_, value)| **value > 16) {
            return Err(JpegError::InvalidParameter {
                parameter: "the difference category SSSS",
                value: (*value).into(),
                offset: count(at + nth),
            });
        }
        let table = HuffmanTable::new(counts, values).ok_or(JpegError::HuffmanTable {
            offset: count(table),
        })?;
        if let Some(place) = self.huffman.get_mut(usize::from(destination)) {
            *place = Some(table);
        }
        Ok(())
    }
}

/// Reads `segments`, from after SOI on, up to the end of the frame header, and into `tables` what
/// is before it.
pub(super) fn frame_header(
    segments: &mut Segments<'_>,
    tables: &mut Tables,
) -> Result<Frame, JpegError> {
    let ended = JpegError::NoFrameHeader {
        codestream_len: len(segments.codestream()),
    };
    while let Some(marker) = segments.marker()? {
        if marker.code == marker::SOF3 {
            let header = segments.segment(marker)?.ok_or(ended)?;
            return Frame::lossless(header);
        }
        if tables.read(marker, segments)?.is_none() {
            break;
        }
    }
    Err(ended)
}

/// The scan header (T.81 §B.2.3) of a lossless scan.
#[derive(Debug)]
pub(super) struct Scan {
    /// The components in it, from 1 to 4, by their place in the frame, and the destination of the
    /// Huffman table of each.
    pub(super) components: Vec<(usize, u8)>,
    /// The predictor, by the selection value from 1 to 7.
    pub(super) predictor: u8,
    /// The point transform Pt, below the precision of the frame.
    pub(super) point_transform: u8,
    /// The parameters Se and Ah, which have no meaning in a lossless scan and should be 0.
    pub(super) meaningless: (u8, u8),
}

impl Scan {
    /// The header in the segment that starts at a marker SOS.
    pub(super) fn read(mut header: Parameters<'_>, frame: &Frame) -> Result<Self, JpegError> {
        let number = header.byte("the number of components in a scan Ns", 1..=4)?;
        let mut components: Vec<(usize, u8)> = Vec::with_capacity(number.into());
        for _ in 0..number {
            let at = header.at();
            let [id] = header.array()?;
            let place = frame.components.iter().position(|known| known.id == id);
            let place = place.ok_or(JpegError::UnknownComponent {
                component: id,
                offset: count(at),
            })?;
            if components.iter().any(|(before, _)| *before == place) {
                return Err(JpegError::RepeatedComponent {
                    component: id,
                    offset: count(at),
                });
            }
            let at = header.at();
            let [destinations] = header.array()?;
            let destination = crate::codecs::jpeg::segments::check(
                "the Huffman table destination Td",
                destinations >> 4,
                &(0..=3),
                at,
            )?;
            components.push((place, destination));
        }
        let predictor = header.byte("the selection value Ss", 1..=7)?;
        let [end] = header.array()?;
        let (high, point_transform) =
            header.nibbles("the point transform Al", 0..=frame.precision - 1)?;
        header.end()?;
        Ok(Self {
            components,
            predictor,
            point_transform,
            meaningless: (end, high),
        })
    }
}

/// The number of lines that the DNL segment after the first scan states (T.81 §B.2.5), of which
/// `segments` has read nothing yet.
pub(super) fn lines_after_first_scan(mut segments: Segments<'_>) -> Result<u16, JpegError> {
    let mut in_scan = false;
    while let Some(marker) = segments.marker()? {
        match marker.code {
            marker::DNL if in_scan => {
                let Some(parameters) = segments.segment(marker)? else {
                    break;
                };
                return number_of_lines(parameters);
            }
            _ if marker.restart().is_some() && in_scan => {}
            marker::SOS if !in_scan => {
                in_scan = true;
                if segments.segment(marker)?.is_none() {
                    break;
                }
            }
            marker::TEM if !in_scan => {}
            marker::DHT
            | marker::DRI
            | marker::DQT
            | marker::COM
            | marker::APP0..=marker::APP15
                if !in_scan =>
            {
                if segments.segment(marker)?.is_none() {
                    break;
                }
            }
            _ => break,
        }
        if in_scan {
            let at = super::bits::next_marker(segments.codestream(), segments.at());
            segments.go_to(at);
        }
    }
    Err(JpegError::NoNumberOfLines)
}

/// The number of lines in a DNL segment.
pub(super) fn number_of_lines(mut segment: Parameters<'_>) -> Result<u16, JpegError> {
    let at = segment.at();
    let lines = segment.number()?;
    segment.end()?;
    if lines == 0 {
        return Err(JpegError::InvalidParameter {
            parameter: "the number of lines NL",
            value: lines,
            offset: count(at),
        });
    }
    Ok(lines)
}
