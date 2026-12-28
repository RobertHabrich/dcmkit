//! An encoder of the sequential DCT processes 1, 2 and 4 for the tests of the decoder, and the seeds
//! of its fuzz target. As that of the lossless process (`jpeg_encoder`), it is made from ITU-T T.81
//! apart from the decoder and goes for what is easy to check against the text. It takes quantized
//! coefficients, not samples, so that a test knows exactly what is in a codestream.

use super::jpeg_encoder::{bits, entropy_coded, identifier, segment};

/// An image and how to compress it. `new` gives the plainest way.
#[derive(Debug, Clone)]
#[expect(clippy::struct_excessive_bools, reason = "each is an option by itself")]
pub(crate) struct DctEncoder {
    /// Whether it is process 1, with the marker SOF0, or processes 2 and 4, with SOF1.
    pub(crate) baseline: bool,
    pub(crate) precision: usize,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) components: Vec<Component>,
    /// The components of each scan.
    pub(crate) scans: Vec<Vec<usize>>,
    /// The MCUs of a restart interval, 0 for none.
    pub(crate) restart_interval: usize,
    /// Whether the number of lines is in a DNL segment after the first scan.
    pub(crate) lines_after_scan: bool,
    /// Whether the tables are defined before each scan, under the same destinations for all, or
    /// before the frame header, for up to 4 components.
    pub(crate) tables_in_scans: bool,
    /// Whether the elements of the quantization tables have 16 bits.
    pub(crate) wide_quantization: bool,
    /// Ss, Se, and Ah and Al together.
    pub(crate) parameters: [u8; 3],
}

/// A component of the image.
#[derive(Debug, Clone)]
pub(crate) struct Component {
    /// H and V.
    pub(crate) sampling: (usize, usize),
    /// The quantized coefficients, line `v` after line `v` of the vertical frequencies, of the blocks
    /// of an interleaved scan, which are at least those of any other: line after line of them.
    pub(crate) blocks: Vec<[i32; 64]>,
    /// In the order of the coefficients.
    pub(crate) quantization: [u16; 64],
    /// The value with the shortest code in both Huffman tables, of which the codes have up to 16
    /// bits. `None` for tables with codes of the same length.
    pub(crate) codes_from: Option<usize>,
}

/// The coefficients in the order of the data (T.81 Figure A.6): along the diagonals, up the even and
/// down the odd ones.
pub(crate) fn zigzag() -> Vec<usize> {
    (0..15)
        .flat_map(|diagonal: usize| {
            let lines = diagonal.saturating_sub(7)..=diagonal.min(7);
            let down = lines.map(move |line| line * 8 + diagonal - line);
            let mut places: Vec<usize> = down.collect();
            if diagonal.is_multiple_of(2) {
                places.reverse();
            }
            places
        })
        .collect()
}

/// The number of codes of each length from 1 to 16, and the values in order.
type Table = ([u8; 16], Vec<u8>);

/// A table of `values`, which are up to 226.
fn table(values: Vec<u8>, from: Option<usize>) -> Table {
    let mut counts = [0; 16];
    let Some(from) = from else {
        counts[if values.len() > 16 { 7 } else { 4 }] = u8::try_from(values.len()).unwrap();
        return (counts, values);
    };
    let len = values.len();
    counts[1..12].fill(1);
    counts[15] = u8::try_from(len - 11).unwrap();
    let values = values.iter().cycle().skip(from % len).take(len);
    (counts, values.copied().collect())
}

/// The code of `value` (T.81 Figure C.2).
fn code((counts, values): &Table, value: u8) -> Vec<bool> {
    let place = values.iter().position(|known| *known == value).unwrap();
    let (mut code, mut before) = (0_u32, 0);
    for (length, count) in (1..).zip(counts) {
        let count = usize::from(*count);
        if place < before + count {
            return bits(code + u32::try_from(place - before).unwrap(), length);
        }
        before += count;
        code = (code + u32::try_from(count).unwrap()) * 2;
    }
    panic!("the table has the value");
}

impl DctEncoder {
    /// For `components` of an image of `width` by `height`: Baseline for 8 bits, Extended for 12, all
    /// in one scan, and nothing optional.
    pub(crate) fn new(
        precision: usize,
        width: usize,
        height: usize,
        components: Vec<Component>,
    ) -> Self {
        Self {
            baseline: precision == 8,
            precision,
            width,
            height,
            scans: vec![(0..components.len()).collect()],
            components,
            restart_interval: 0,
            lines_after_scan: false,
            tables_in_scans: false,
            wide_quantization: false,
            parameters: [0, 63, 0],
        }
    }

    /// The largest H and V.
    pub(crate) fn largest(&self) -> (usize, usize) {
        let factors = self.components.iter().map(|component| component.sampling);
        factors.fold((1, 1), |most, own| (most.0.max(own.0), most.1.max(own.1)))
    }

    /// The samples per line and the lines of a component (T.81 §A.1.1).
    pub(crate) fn size(&self, component: usize) -> (usize, usize) {
        let ((h, v), (most_h, most_v)) = (self.components[component].sampling, self.largest());
        (
            (self.width * h).div_ceil(most_h),
            (self.height * v).div_ceil(most_v),
        )
    }

    /// The blocks per line and the lines of them that a component has in [`Component::blocks`].
    pub(crate) fn grid(&self, component: usize) -> (usize, usize) {
        let ((h, v), (most_h, most_v)) = (self.components[component].sampling, self.largest());
        (
            self.width.div_ceil(8 * most_h) * h,
            self.height.div_ceil(8 * most_v) * v,
        )
    }

    /// The destination of the tables of a component.
    fn destination(&self, component: usize) -> usize {
        if !self.tables_in_scans {
            return component;
        }
        let place = |scan: &Vec<usize>| scan.iter().position(|other| *other == component);
        self.scans.iter().find_map(place).unwrap_or(0)
    }

    fn dc_table(&self, component: usize) -> Table {
        let most = if self.precision == 8 { 11 } else { 15 };
        table((0..=most).collect(), self.components[component].codes_from)
    }

    /// For the end of a block, 16 zeros, and each number of zeros with each category.
    fn ac_table(&self, component: usize) -> Table {
        let most = if self.precision == 8 { 10 } else { 14 };
        let mut values = vec![0x00, 0xF0];
        values.extend(
            (0..16).flat_map(|zeros| (1..=most).map(move |category| zeros * 16 + category)),
        );
        table(values, self.components[component].codes_from)
    }

    /// The DQT and DHT segments of a component.
    fn tables(&self, component: usize) -> Vec<u8> {
        let destination = u8::try_from(self.destination(component)).unwrap();
        let elements = zigzag().into_iter();
        let elements = elements.map(|place| self.components[component].quantization[place]);
        let mut quantization = vec![u8::from(self.wide_quantization) << 4 | destination];
        for element in elements {
            if self.wide_quantization {
                quantization.extend(element.to_be_bytes());
            } else {
                quantization.push(element.try_into().unwrap());
            }
        }
        let mut stream = segment(0xDB, &quantization);
        // Both in one segment.
        let mut huffman = Vec::new();
        for (class, (counts, values)) in [self.dc_table(component), self.ac_table(component)]
            .into_iter()
            .enumerate()
        {
            huffman.push(u8::try_from(class).unwrap() << 4 | destination);
            huffman.extend(counts);
            huffman.extend(values);
        }
        stream.extend(segment(0xC4, &huffman));
        stream
    }

    /// The codestream.
    pub(crate) fn encode(&self) -> Vec<u8> {
        let byte = |number: usize| u8::try_from(number).unwrap();
        let number = |number: usize| u16::try_from(number).unwrap().to_be_bytes();
        let mut stream = vec![0xFF, 0xD8];
        if !self.tables_in_scans {
            for component in 0..self.components.len() {
                stream.extend(self.tables(component));
            }
        }

        let mut frame = vec![byte(self.precision)];
        frame.extend(number(if self.lines_after_scan {
            0
        } else {
            self.height
        }));
        frame.extend(number(self.width));
        frame.push(byte(self.components.len()));
        for (nth, component) in self.components.iter().enumerate() {
            let (horizontal, vertical) = component.sampling;
            let quantization = byte(self.destination(nth));
            frame.extend([
                identifier(nth),
                byte(horizontal * 16 + vertical),
                quantization,
            ]);
        }
        stream.extend(segment(if self.baseline { 0xC0 } else { 0xC1 }, &frame));

        if self.restart_interval > 0 {
            stream.extend(segment(0xDD, &number(self.restart_interval)));
        }
        for (nth, scan) in self.scans.iter().enumerate() {
            let mut header = vec![byte(scan.len())];
            for component in scan {
                if self.tables_in_scans {
                    stream.extend(self.tables(*component));
                }
                let destination = self.destination(*component);
                header.extend([identifier(*component), byte(destination * 17)]);
            }
            header.extend(self.parameters);
            stream.extend(segment(0xDA, &header));
            stream.extend(self.scan(scan));
            if nth == 0 && self.lines_after_scan {
                stream.extend(segment(0xDC, &number(self.height)));
            }
        }
        stream.extend([0xFF, 0xD9]);
        stream
    }

    /// The blocks of each MCU of a scan, each by its component and its place in
    /// [`Component::blocks`] (T.81 §A.2.2, §A.2.3).
    pub(crate) fn mcus(&self, scan: &[usize]) -> Vec<Vec<(usize, usize)>> {
        if let [component] = *scan {
            let ((width, height), (blocks, _)) = (self.size(component), self.grid(component));
            let lines = 0..height.div_ceil(8);
            let places = lines.flat_map(|line| {
                (0..width.div_ceil(8)).map(move |column| vec![(component, line * blocks + column)])
            });
            return places.collect();
        }
        let (most_h, most_v) = self.largest();
        let mut mcus = Vec::new();
        for line in 0..self.height.div_ceil(8 * most_v) {
            for column in 0..self.width.div_ceil(8 * most_h) {
                let mut mcu = Vec::new();
                for component in scan {
                    let (h, v) = self.components[*component].sampling;
                    let (blocks, _) = self.grid(*component);
                    for y in line * v..(line + 1) * v {
                        for x in column * h..(column + 1) * h {
                            mcu.push((*component, y * blocks + x));
                        }
                    }
                }
                mcus.push(mcu);
            }
        }
        mcus
    }

    /// The restart intervals of a scan, with the markers between them.
    fn scan(&self, scan: &[usize]) -> Vec<u8> {
        let mut data = Vec::new();
        let mcus = self.mcus(scan);
        let interval = if self.restart_interval == 0 {
            mcus.len()
        } else {
            self.restart_interval
        };
        let tables: Vec<(Table, Table)> = (0..self.components.len())
            .map(|component| (self.dc_table(component), self.ac_table(component)))
            .collect();
        for (nth, mcus) in mcus.chunks(interval).enumerate() {
            if nth > 0 {
                data.extend([0xFF, 0xD0 + u8::try_from((nth - 1) % 8).unwrap()]);
            }
            let mut before = vec![0; self.components.len()];
            let mut bits = Vec::new();
            for (component, block) in mcus.iter().flatten() {
                let block = &self.components[*component].blocks[*block];
                append(block, before[*component], &tables[*component], &mut bits);
                before[*component] = block[0];
            }
            data.extend(entropy_coded(&bits));
        }
        data
    }
}

/// The codes of a block after one with the DC coefficient `before` (T.81 §F.1.2).
fn append(block: &[i32; 64], before: i32, (dc, ac): &(Table, Table), data: &mut Vec<bool>) {
    let mut number = |table: &Table, zeros: u8, number: i32| {
        let magnitude = number.unsigned_abs();
        let category = u32::BITS - magnitude.leading_zeros();
        data.extend(code(table, zeros * 16 + u8::try_from(category).unwrap()));
        // One less than a negative number, whose lowest bits are the complement of the magnitude.
        data.extend(bits(
            if number > 0 { magnitude } else { !magnitude },
            category,
        ));
    };
    number(dc, 0, block[0] - before);
    let mut zeros = 0;
    let coefficients: Vec<i32> = zigzag().into_iter().map(|place| block[place]).collect();
    let last = coefficients.iter().rposition(|value| *value != 0);
    for value in &coefficients[1..=last.unwrap_or(0)] {
        if *value == 0 {
            zeros += 1;
            continue;
        }
        while zeros > 15 {
            number(ac, 15, 0);
            zeros -= 16;
        }
        number(ac, zeros, *value);
        zeros = 0;
    }
    if last.unwrap_or(0) < 63 {
        number(ac, 0, 0);
    }
}

/// A component whose blocks have a few coefficients each, others in every one: of `blocks` blocks,
/// and different by `salt`.
pub(crate) fn waves(sampling: (usize, usize), blocks: usize, salt: usize) -> Component {
    let blocks = (0..blocks).map(|nth| {
        let mut block = [0; 64];
        let number = |nth: usize| i32::try_from(nth).unwrap();
        block[0] = number((nth * 37 + salt * 11) % 60) - 30;
        block[1 + (nth * 5 + salt) % 63] = number(nth % 9) - 4;
        block[1 + (nth * 11 + salt) % 63] = 3;
        block
    });
    Component {
        sampling,
        blocks: blocks.collect(),
        quantization: std::array::from_fn(|place| u16::try_from(8 + place % 7).unwrap()),
        codes_from: None,
    }
}

/// An image of [`waves`] with these sampling factors.
pub(crate) fn image(
    precision: usize,
    (width, height): (usize, usize),
    sampling: &[(usize, usize)],
) -> DctEncoder {
    let components = sampling.iter().map(|factors| waves(*factors, 0, 0));
    let mut encoder = DctEncoder::new(precision, width, height, components.collect());
    for (component, factors) in sampling.iter().enumerate() {
        let (blocks, lines) = encoder.grid(component);
        encoder.components[component] = waves(*factors, blocks * lines, component);
    }
    encoder
}

/// The seeds of the fuzz target of the codecs that are of these processes, by their file names, as
/// [`seeds`](super::jpeg_encoder::seeds).
pub(crate) fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    const FULL: [(usize, usize); 3] = [(1, 1); 3];
    let gray = image(8, (18, 11), &[(1, 1)]);
    let color = image(8, (21, 18), &[(2, 2), (1, 1), (1, 1)]);
    let mut cut = color.encode();
    cut.truncate(cut.len() - 40);
    let adobe = {
        let stream = image(8, (9, 9), &FULL).encode();
        let marker = segment(0xEE, b"Adobe\0\x64\0\0\0\0\x01");
        [&stream[..2], &marker, &stream[2..]].concat()
    };
    let with = |change: fn(&mut DctEncoder), mut encoder: DctEncoder| {
        change(&mut encoder);
        encoder.encode()
    };
    vec![
        ("dct-gray-8.jpg", gray.encode()),
        ("dct-gray-12.jpg", image(12, (18, 11), &[(1, 1)]).encode()),
        (
            "dct-gray-12-wide-quantization-restarts.jpg",
            with(
                |encoder| {
                    encoder.wide_quantization = true;
                    encoder.restart_interval = 2;
                    encoder.components[0].codes_from = Some(3);
                },
                image(12, (18, 11), &[(1, 1)]),
            ),
        ),
        (
            "dct-gray-8-lines-after-scan.jpg",
            with(|encoder| encoder.lines_after_scan = true, gray.clone()),
        ),
        ("dct-color-4-4-4-adobe.jpg", adobe),
        (
            "dct-color-4-2-2.jpg",
            image(8, (21, 11), &[(2, 1), (1, 1), (1, 1)]).encode(),
        ),
        (
            "dct-color-4-2-0-restarts.jpg",
            with(|encoder| encoder.restart_interval = 1, color.clone()),
        ),
        (
            "dct-color-factors-of-3-in-three-scans.jpg",
            with(
                |encoder| {
                    encoder.scans = vec![vec![0], vec![1], vec![2]];
                    encoder.tables_in_scans = true;
                },
                image(8, (21, 18), &[(3, 1), (2, 1), (1, 2)]),
            ),
        ),
        (
            "dct-spectral-selection.jpg",
            with(|encoder| encoder.parameters = [0, 0, 0], gray),
        ),
        ("dct-ends-early.jpg", cut),
    ]
}
