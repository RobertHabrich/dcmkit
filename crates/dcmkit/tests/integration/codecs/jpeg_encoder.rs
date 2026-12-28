//! An encoder of the lossless process 14 for the tests of the decoder, and the seeds of its fuzz
//! target. It is made from ITU-T T.81 apart from the decoder, shares no code with it, and goes for
//! what is easy to check against the text, not for speed: a component is a plane of samples, and a
//! bit is a `bool`.

/// An image and how to compress it. `new` gives the plainest way.
#[derive(Debug, Clone)]
pub(crate) struct Encoder {
    pub(crate) precision: u32,
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// The samples of each component, line by line.
    pub(crate) planes: Vec<Vec<u16>>,
    /// The sampling factors H and V of every component.
    pub(crate) sampling: (usize, usize),
    /// The components of each scan.
    pub(crate) scans: Vec<Vec<usize>>,
    pub(crate) selection_value: usize,
    pub(crate) point_transform: u32,
    /// The rows of MCUs in a restart interval, 0 for none.
    pub(crate) restart_rows: usize,
    /// Whether the number of lines is in a DNL segment after the first scan.
    pub(crate) lines_after_scan: bool,
    /// The code of each component.
    pub(crate) codes: Vec<Codes>,
    /// Whether the Huffman tables are defined before each scan, under the same destination for all,
    /// or before the frame header, for up to 4 components.
    pub(crate) tables_in_scans: bool,
    /// Whether 16 bits follow the category of the difference 32768, as some encoders write.
    pub(crate) extra_bits: bool,
}

/// A Huffman table for the 17 categories of T.81 Table H.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codes {
    /// 5 bits for each.
    Flat,
    /// 2 to 16 bits, those of 2 from this category on, and longer ones in turn.
    From(u8),
}

impl Codes {
    /// The number of codes of each length from 1 to 16, and the categories in order.
    fn table(self) -> ([u8; 16], Vec<u8>) {
        match self {
            Self::Flat => {
                let mut counts = [0; 16];
                counts[4] = 17;
                (counts, (0..=16).collect())
            }
            Self::From(first) => {
                let mut counts = [1; 16];
                counts[0] = 0;
                counts[1] = 3;
                (counts, (0..=16).map(|nth| (first + nth) % 17).collect())
            }
        }
    }

    /// The code of `category`: the procedure of T.81 Figure C.2, in words. Codes of a length count
    /// up, and the next length goes on from there with a 0 at the end.
    fn code(self, category: u8) -> Vec<bool> {
        let (counts, categories) = self.table();
        let mut categories = categories.into_iter();
        let mut code = 0_u32;
        for (length, count) in (1..).zip(counts) {
            for _ in 0..count {
                if categories.next() == Some(category) {
                    return bits(code, length);
                }
                code += 1;
            }
            code *= 2;
        }
        panic!("the table has every category");
    }
}

/// The lowest `count` bits of `value`, the most significant first.
pub(crate) fn bits(value: u32, count: u32) -> Vec<bool> {
    (0..count).rev().map(|bit| value >> bit & 1 == 1).collect()
}

/// The bytes of a marker segment.
pub(crate) fn segment(marker: u8, parameters: &[u8]) -> Vec<u8> {
    let length = u16::try_from(parameters.len() + 2).unwrap().to_be_bytes();
    [&[0xFF, marker], &length[..], parameters].concat()
}

/// The entropy-coded data `bits` as bytes: padded with 1, and a 0 stuffed after each `FF`.
pub(crate) fn entropy_coded(bits: &[bool]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for eight in bits.chunks(8) {
        let byte = (0..8).fold(0, |byte, bit| {
            byte * 2 + u8::from(*eight.get(bit).unwrap_or(&true))
        });
        bytes.push(byte);
        if byte == 0xFF {
            bytes.push(0);
        }
    }
    bytes
}

impl Encoder {
    /// For `planes` of `width` by `height` samples: all in one scan with selection value 1, and
    /// nothing optional.
    pub(crate) fn new(precision: u32, width: usize, height: usize, planes: Vec<Vec<u16>>) -> Self {
        Self {
            precision,
            width,
            height,
            sampling: (1, 1),
            scans: vec![(0..planes.len()).collect()],
            selection_value: 1,
            point_transform: 0,
            restart_rows: 0,
            lines_after_scan: false,
            codes: vec![Codes::Flat; planes.len()],
            tables_in_scans: false,
            extra_bits: false,
            planes,
        }
    }

    /// The codestream.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let byte = |number: usize| u8::try_from(number).unwrap();
        let number = |number: usize| u16::try_from(number).unwrap().to_be_bytes();
        let mut stream = vec![0xFF, 0xD8];
        if !self.tables_in_scans {
            for (destination, codes) in self.codes.iter().enumerate() {
                stream.extend(huffman_table(destination, *codes));
            }
        }

        let mut frame = vec![u8::try_from(self.precision).unwrap()];
        frame.extend(number(if self.lines_after_scan {
            0
        } else {
            self.height
        }));
        frame.extend(number(self.width));
        frame.push(byte(self.planes.len()));
        for component in 0..self.planes.len() {
            let (horizontal, vertical) = self.sampling;
            frame.extend([identifier(component), byte(horizontal * 16 + vertical), 0]);
        }
        stream.extend(segment(0xC3, &frame));

        for (nth, scan) in self.scans.iter().enumerate() {
            if self.restart_rows > 0 {
                let interval = self.restart_rows * self.mcus_per_row(scan);
                stream.extend(segment(0xDD, &number(interval)));
            }
            if self.tables_in_scans {
                for (destination, component) in scan.iter().enumerate() {
                    stream.extend(huffman_table(destination, self.codes[*component]));
                }
            }
            let mut header = vec![byte(scan.len())];
            for (place, component) in scan.iter().enumerate() {
                let table = if self.tables_in_scans {
                    place
                } else {
                    *component
                };
                header.extend([identifier(*component), byte(table * 16)]);
            }
            header.extend([
                byte(self.selection_value),
                0,
                u8::try_from(self.point_transform).unwrap(),
            ]);
            stream.extend(segment(0xDA, &header));
            stream.extend(self.scan(scan));
            if nth == 0 && self.lines_after_scan {
                stream.extend(segment(0xDC, &number(self.height)));
            }
        }
        stream.extend([0xFF, 0xD9]);
        stream
    }

    /// The samples of a component per MCU of a scan, in a line and lines (T.81 §A.2.2, §A.2.3).
    fn unit(&self, scan: &[usize]) -> (usize, usize) {
        if scan.len() == 1 {
            (1, 1)
        } else {
            self.sampling
        }
    }

    fn mcus_per_row(&self, scan: &[usize]) -> usize {
        self.width.div_ceil(self.unit(scan).0)
    }

    /// The restart intervals of a scan, with the markers between them.
    fn scan(&self, scan: &[usize]) -> Vec<u8> {
        let mut data = Vec::new();
        let rows: Vec<usize> = (0..self.height.div_ceil(self.unit(scan).1)).collect();
        let interval = if self.restart_rows == 0 {
            rows.len()
        } else {
            self.restart_rows
        };
        for (nth, rows) in rows.chunks(interval).enumerate() {
            if nth > 0 {
                data.extend([0xFF, 0xD0 + u8::try_from((nth - 1) % 8).unwrap()]);
            }
            let mut bits = Vec::new();
            for row in rows {
                for mcu in 0..self.mcus_per_row(scan) {
                    self.mcu(scan, (*row, mcu), rows[0], &mut bits);
                }
            }
            data.extend(entropy_coded(&bits));
        }
        data
    }

    /// The MCU number `mcu` of the row number `row` of a scan, in the restart interval that starts
    /// with the row `first`.
    fn mcu(&self, scan: &[usize], (row, mcu): (usize, usize), first: usize, bits: &mut Vec<bool>) {
        let (width, height) = self.unit(scan);
        for component in scan {
            for line in row * height..(row + 1) * height {
                for column in mcu * width..(mcu + 1) * width {
                    let difference = self.difference(*component, (line, column), first * height);
                    self.append(self.codes[*component], difference, bits);
                }
            }
        }
    }

    /// The sample after the point transform. Beyond the image, which completes the last MCU, it is
    /// that of the edge (T.81 §A.2.4 leaves that to the encoder).
    fn sample(&self, component: usize, line: usize, column: usize) -> i32 {
        let (line, column) = (line.min(self.height - 1), column.min(self.width - 1));
        i32::from(self.planes[component][line * self.width + column] >> self.point_transform)
    }

    /// The difference from the prediction, from -32767 to 32768 (T.81 §H.1.2.1), where the line
    /// `first` is the first one of the restart interval.
    fn difference(&self, component: usize, (line, column): (usize, usize), first: usize) -> i32 {
        let sample = |up: usize, left: usize| self.sample(component, line - up, column - left);
        let prediction = match (line == first, column == 0) {
            (true, true) => 1 << (self.precision - self.point_transform - 1),
            (true, false) => sample(0, 1),
            (false, true) => sample(1, 0),
            (false, false) => {
                let (a, b, c) = (sample(0, 1), sample(1, 0), sample(1, 1));
                match self.selection_value {
                    1 => a,
                    2 => b,
                    3 => c,
                    4 => a + b - c,
                    5 => a + (b - c).div_euclid(2),
                    6 => b + (a - c).div_euclid(2),
                    7 => (a + b) >> 1,
                    other => panic!("no selection value {other}"),
                }
            }
        };
        let modulo = (sample(0, 0) - prediction).rem_euclid(1 << 16);
        if modulo > 1 << 15 {
            modulo - (1 << 16)
        } else {
            modulo
        }
    }

    /// The category of the difference and its extra bits (T.81 §H.1.2.2, Table H.2).
    fn append(&self, codes: Codes, difference: i32, data: &mut Vec<bool>) {
        let magnitude = difference.unsigned_abs();
        // The numbers of category n have magnitudes of n bits.
        let category = u32::BITS - magnitude.leading_zeros();
        data.extend(codes.code(u8::try_from(category).unwrap()));
        if category == 16 {
            if self.extra_bits {
                data.extend(bits(0x7FFF, 16));
            }
        } else if difference > 0 {
            data.extend(bits(magnitude, category));
        } else {
            // One less than the difference, whose lowest bits are the complement of the magnitude.
            data.extend(bits(!magnitude, category));
        }
    }
}

/// The identifier Ci that the encoder gives a component.
pub(crate) fn identifier(component: usize) -> u8 {
    u8::try_from(component + 1).unwrap()
}

/// The DHT segment of a table.
fn huffman_table(destination: usize, codes: Codes) -> Vec<u8> {
    let (counts, categories) = codes.table();
    let destination = [u8::try_from(destination).unwrap()];
    segment(0xC4, &[&destination[..], &counts, &categories].concat())
}

/// The seeds of the fuzz target of the codecs, by their file names: a small codestream for each
/// thing the decoder tells apart.
pub(crate) fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let ramp = |factor: usize, precision: u32| -> Vec<u16> {
        let samples = (0..24).map(|at| at * at * factor % (1 << precision));
        samples
            .map(|sample| u16::try_from(sample).unwrap())
            .collect()
    };
    let gray = Encoder::new(8, 6, 4, vec![ramp(3, 8)]);
    let deep = Encoder::new(16, 6, 4, vec![ramp(12_345, 16)]);
    let color = Encoder::new(8, 6, 4, vec![ramp(1, 8), ramp(5, 8), ramp(9, 8)]);
    let two = Encoder::new(8, 6, 4, vec![ramp(1, 8), ramp(5, 8)]);
    let extremes = Encoder::new(16, 2, 2, vec![vec![0, 0x8000, 0, 0x7FFF]]);
    let short = {
        let mut stream = deep.encode();
        stream.truncate(stream.len() - 10);
        stream
    };
    vec![
        ("gray-8.jpg", gray.encode()),
        (
            "gray-16-selection-7.jpg",
            Encoder {
                selection_value: 7,
                ..deep.clone()
            }
            .encode(),
        ),
        (
            "gray-12-point-transform-restarts.jpg",
            Encoder {
                selection_value: 5,
                point_transform: 2,
                restart_rows: 1,
                ..Encoder::new(12, 6, 4, vec![ramp(77, 12)])
            }
            .encode(),
        ),
        (
            "gray-8-lines-after-scan.jpg",
            Encoder {
                lines_after_scan: true,
                ..gray
            }
            .encode(),
        ),
        (
            "color-interleaved.jpg",
            Encoder {
                selection_value: 4,
                ..color.clone()
            }
            .encode(),
        ),
        (
            "color-three-scans.jpg",
            Encoder {
                scans: vec![vec![0], vec![1], vec![2]],
                codes: vec![Codes::From(0), Codes::From(5), Codes::Flat],
                tables_in_scans: true,
                selection_value: 6,
                ..color
            }
            .encode(),
        ),
        (
            "two-components-units-of-2-by-2.jpg",
            Encoder {
                sampling: (2, 2),
                ..two
            }
            .encode(),
        ),
        ("difference-32768.jpg", extremes.encode()),
        (
            "difference-32768-extra-bits.jpg",
            Encoder {
                extra_bits: true,
                ..extremes
            }
            .encode(),
        ),
        ("ends-early.jpg", short),
    ]
}
