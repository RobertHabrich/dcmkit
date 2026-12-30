//! What the segments of a JPEG codestream say: the frame and scan headers, the tables and the restart
//! interval (T.81 §B.2.2 to §B.2.5), and of the application data what tells the color space.

use crate::codecs::decode::{count, len};
use crate::codecs::jpeg::error::process_name;
use crate::codecs::jpeg::huffman::HuffmanTable;
use crate::codecs::jpeg::segments::{Marker, Parameters, Segments, check, marker};
use crate::codecs::{JpegError, PhotometricInterpretation};

/// The process of a frame, of those that are decoded, all with Huffman coding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::codecs) enum Process {
    /// Baseline DCT, process 1: SOF0.
    Baseline,
    /// Extended sequential DCT, processes 2 and 4: SOF1.
    Extended,
    /// Lossless, process 14: SOF3.
    Lossless,
}

impl Process {
    /// The process of the frame header that a marker with the second byte `marker` starts.
    pub(super) fn of(marker: u8) -> Option<Self> {
        match marker {
            marker::SOF0 => Some(Self::Baseline),
            marker::SOF1 => Some(Self::Extended),
            marker::SOF3 => Some(Self::Lossless),
            _ => None,
        }
    }

    /// Its name in a message.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Baseline => "JPEG Baseline",
            Self::Extended => "extended sequential JPEG",
            Self::Lossless => "lossless JPEG",
        }
    }
}

/// The frame header (T.81 §B.2.2).
#[derive(Debug)]
pub(super) struct Frame {
    pub(super) process: Process,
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
    /// The destination of the quantization table, from 0 to 3; of no meaning in a lossless process.
    pub(super) quantization: u8,
}

impl Frame {
    /// The header of `process` in the segment that starts at its marker.
    pub(super) fn read(process: Process, mut header: Parameters<'_>) -> Result<Self, JpegError> {
        let at = header.at();
        let precision = header.byte("the precision P", 2..=16)?;
        let allowed = match process {
            Process::Baseline => precision == 8,
            Process::Extended => matches!(precision, 8 | 12),
            Process::Lossless => true,
        };
        if !allowed {
            return Err(JpegError::InvalidParameter {
                parameter: "the precision P",
                value: precision.into(),
                offset: count(at),
            });
        }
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
            let quantization_at = header.at();
            let [quantization] = header.array()?;
            if process != Process::Lossless {
                let name = "the quantization table destination Tq";
                check(name, quantization, &(0..=3), quantization_at)?;
            }
            components.push(Component {
                id,
                sampling: (horizontal, vertical),
                sampling_at: count(at),
                quantization,
            });
        }
        header.end()?;
        Ok(Self {
            process,
            precision,
            lines: (lines != 0).then_some(lines),
            columns,
            components,
        })
    }
}

impl Frame {
    /// The largest horizontal and vertical sampling factor of a component.
    pub(super) fn largest_sampling(&self) -> (u8, u8) {
        self.components.iter().fold((1, 1), |largest, component| {
            let (horizontal, vertical) = component.sampling;
            (largest.0.max(horizontal), largest.1.max(vertical))
        })
    }

    /// The first component whose sampling factors are not those of the one before it.
    pub(super) fn other_sampling(&self) -> Option<&Component> {
        let mut components = self.components.iter();
        let first = components.next()?.sampling;
        components.find(|component| component.sampling != first)
    }
}

/// What the table and miscellaneous segments define for the scans that follow (T.81 §B.2.4).
///
/// They can be before the frame header, which tells what is right in them. So a fault in a table
/// that the lossless process has no use for is kept in its place, for the scan that uses it.
#[derive(Debug, Default)]
pub(super) struct Tables {
    /// The Huffman tables by their destination: those of class 0, for DC coefficients and lossless
    /// coding, and those of class 1, for AC coefficients.
    huffman: [[Option<Result<Defined, JpegError>>; 4]; 2],
    /// The quantization tables by their destination, their elements in zigzag order.
    quantization: [Option<Result<Box<[u16; 64]>, JpegError>>; 4],
    /// What is wrong with a DQT segment as a whole.
    quantization_fault: Option<JpegError>,
    /// The MCUs of a restart interval, 0 for none.
    pub(super) restart_interval: u16,
    /// The transform flag of the first Adobe marker segment (APP14).
    adobe_transform: Option<u8>,
    /// Whether there is a JFIF marker segment (APP0).
    jfif: bool,
}

/// A Huffman table and where its values are in the codestream.
#[derive(Debug)]
struct Defined {
    table: HuffmanTable,
    values_at: usize,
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
            marker::DQT => {
                while !parameters.is_empty() {
                    if let Err(fault) = self.quantization_table(&mut parameters) {
                        self.quantization_fault.get_or_insert(fault);
                        break;
                    }
                }
            }
            marker::APP0 => self.jfif |= parameters.rest().starts_with(b"JFIF\0"),
            // The identifier, the version and two flags of two bytes each, and the transform.
            marker::APP14 if parameters.rest().starts_with(b"Adobe") => {
                if let (None, Some(transform)) = (self.adobe_transform, parameters.rest().get(11)) {
                    self.adobe_transform = Some(*transform);
                }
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
        let table = HuffmanTable::new(counts, values)
            .map(|table| Defined {
                table,
                values_at: at,
            })
            .ok_or(JpegError::HuffmanTable {
                offset: count(table),
            });
        // Of class 1, for AC coefficients, are tables that no lossless scan uses.
        let table = if class == 0 { Ok(table?) } else { table };
        let places = self.huffman.get_mut(usize::from(class));
        if let Some(place) = places.and_then(|places| places.get_mut(usize::from(destination))) {
            *place = Some(table);
        }
        Ok(())
    }

    /// The next table of a DQT segment (T.81 §B.2.4.1).
    fn quantization_table(&mut self, parameters: &mut Parameters<'_>) -> Result<(), JpegError> {
        let at = parameters.at();
        let name = "the quantization table destination Tq";
        let (precision, destination) = parameters.nibbles(name, 0..=3)?;
        let name = "the precision Pq of a quantization table";
        check(name, precision, &(0..=1), at)?;
        let at = parameters.at();
        let mut elements = Box::new([0; 64]);
        for element in elements.iter_mut() {
            *element = if precision == 0 {
                let [element] = parameters.array()?;
                element.into()
            } else {
                parameters.number()?
            };
        }
        let table = match elements.iter().position(|element| *element == 0) {
            Some(nth) => Err(JpegError::InvalidParameter {
                parameter: "the quantization table element Q",
                value: 0,
                offset: count(at + nth * (1 + usize::from(precision))),
            }),
            None => Ok(elements),
        };
        if let Some(place) = self.quantization.get_mut(usize::from(destination)) {
            *place = Some(table);
        }
        Ok(())
    }

    fn defined(&self, class: u8, destination: u8, scan: usize) -> Result<&Defined, JpegError> {
        let places = self.huffman.get(usize::from(class));
        let place = places.and_then(|places| places.get(usize::from(destination))?.as_ref());
        match place {
            Some(Ok(table)) => Ok(table),
            Some(Err(fault)) => Err(fault.clone()),
            None => Err(JpegError::NoHuffmanTable {
                class,
                destination,
                offset: count(scan),
            }),
        }
    }

    /// The Huffman table of `class`, 0 or 1, at `destination`, for the scan whose marker is at byte
    /// `scan`.
    pub(super) fn huffman(
        &self,
        class: u8,
        destination: u8,
        scan: usize,
    ) -> Result<&HuffmanTable, JpegError> {
        self.defined(class, destination, scan)
            .map(|defined| &defined.table)
    }

    /// The Huffman table of class 0 at `destination`, whose values are difference categories up to
    /// `most`, for the scan whose marker is at byte `scan`.
    pub(super) fn categories(
        &self,
        destination: u8,
        most: u8,
        scan: usize,
    ) -> Result<&HuffmanTable, JpegError> {
        let Defined { table, values_at } = self.defined(0, destination, scan)?;
        let mut values = table.values().iter().enumerate();
        if let Some((nth, value)) = values.find(|(_, value)| **value > most) {
            return Err(JpegError::InvalidParameter {
                parameter: "the difference category SSSS",
                value: (*value).into(),
                offset: count(values_at + nth),
            });
        }
        Ok(table)
    }

    /// The elements of the quantization table at `destination`, none of them 0, in zigzag order, for
    /// the scan whose marker is at byte `scan`.
    pub(super) fn quantization(
        &self,
        destination: u8,
        scan: usize,
    ) -> Result<&[u16; 64], JpegError> {
        if let Some(fault) = &self.quantization_fault {
            return Err(fault.clone());
        }
        let place = self.quantization.get(usize::from(destination));
        match place.and_then(Option::as_ref) {
            Some(Ok(table)) => Ok(table),
            Some(Err(fault)) => Err(fault.clone()),
            None => Err(JpegError::NoQuantizationTable {
                destination,
                offset: count(scan),
            }),
        }
    }

    /// What the markers say that the three components of an image are, if they do: by the transform
    /// flag of Adobe if there is one, 0 for none and 1 for YCbCr, or else by the presence of JFIF,
    /// which has YCbCr only. That says nothing of an image of the lossless `process`: encoders write
    /// the segment there without converting the samples.
    pub(super) fn marked(&self, process: Process) -> Option<PhotometricInterpretation> {
        match self.adobe_transform {
            Some(0) => Some(PhotometricInterpretation::Rgb),
            Some(1) => Some(PhotometricInterpretation::YbrFull),
            Some(_) => None,
            None => (self.jfif && process != Process::Lossless)
                .then_some(PhotometricInterpretation::YbrFull),
        }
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
        if let Some(process) = Process::of(marker.code) {
            let header = segments.segment(marker)?.ok_or(ended)?;
            return Frame::read(process, header);
        }
        if tables.read(marker, segments)?.is_none() {
            break;
        }
    }
    Err(ended)
}

/// The scan header (T.81 §B.2.3).
#[derive(Debug)]
pub(super) struct Scan {
    /// The components in it, from 1 to 4.
    pub(super) components: Vec<InScan>,
    /// The parameter Ss: in a lossless scan the predictor, by the selection value from 1 to 7; in a
    /// sequential DCT scan 0, if it is right.
    pub(super) start: u8,
    /// The parameter Se: in a lossless scan 0, in a sequential DCT scan 63, if it is right.
    pub(super) end: u8,
    /// The parameter Ah: 0, if it is right.
    pub(super) high: u8,
    /// The parameter Al: in a lossless scan the point transform Pt, below the precision of the
    /// frame; in a sequential DCT scan 0, if it is right.
    pub(super) low: u8,
}

/// A component in a scan.
#[derive(Debug, Clone, Copy)]
pub(super) struct InScan {
    /// Its place in the frame.
    pub(super) place: usize,
    /// The destination, from 0 to 3, of its Huffman table of class 0.
    pub(super) huffman: u8,
    /// That of its Huffman table of class 1, which a lossless scan has not.
    pub(super) huffman_ac: u8,
}

impl Scan {
    /// The header in the segment that starts at a marker SOS.
    pub(super) fn read(mut header: Parameters<'_>, frame: &Frame) -> Result<Self, JpegError> {
        let lossless = frame.process == Process::Lossless;
        let number = header.byte("the number of components in a scan Ns", 1..=4)?;
        let mut components: Vec<InScan> = Vec::with_capacity(number.into());
        for _ in 0..number {
            let at = header.at();
            let [id] = header.array()?;
            let place = frame.components.iter().position(|known| known.id == id);
            let place = place.ok_or(JpegError::UnknownComponent {
                component: id,
                offset: count(at),
            })?;
            if components.iter().any(|before| before.place == place) {
                return Err(JpegError::RepeatedComponent {
                    component: id,
                    offset: count(at),
                });
            }
            let at = header.at();
            let [destinations] = header.array()?;
            let (huffman, huffman_ac) = (destinations >> 4, destinations & 0xF);
            check("the Huffman table destination Td", huffman, &(0..=3), at)?;
            if !lossless {
                check("the Huffman table destination Ta", huffman_ac, &(0..=3), at)?;
            }
            components.push(InScan {
                place,
                huffman,
                huffman_ac,
            });
        }
        // Of a sequential DCT scan, what these are is not needed.
        let all = 0..=u8::MAX;
        let start = header.byte(
            "the selection value Ss",
            if lossless { 1..=7 } else { all.clone() },
        )?;
        let [end] = header.array()?;
        let (high, low) = header.nibbles(
            "the point transform Al",
            if lossless {
                0..=frame.precision - 1
            } else {
                all
            },
        )?;
        header.end()?;
        Ok(Self {
            components,
            start,
            end,
            high,
            low,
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
