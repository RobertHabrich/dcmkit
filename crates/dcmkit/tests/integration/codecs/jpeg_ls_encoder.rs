//! An encoder of JPEG-LS for the tests of the decoder, and the seeds of its fuzz targets. It is made
//! from ITU-T T.87 apart from the decoder, shares no code with it, and goes for what is easy to check
//! against the text, not for speed: a component is a plane of samples, a bit is a `bool`, and the
//! variables have the names of T.87 and are changed in the order of its code segments.

use super::jpeg_encoder::{bits, identifier, segment};

/// An image and how to compress it. `new` gives the plainest way.
#[derive(Debug, Clone)]
pub(crate) struct Encoder {
    pub(crate) precision: u8,
    pub(crate) width: usize,
    pub(crate) height: usize,
    /// The samples of each component, line by line.
    pub(crate) planes: Vec<Vec<u16>>,
    /// The sampling factors H and V of every component.
    pub(crate) sampling: (u8, u8),
    pub(crate) scans: Vec<Scan>,
    /// MAXVAL, T1, T2, T3 and RESET, in a segment before the first scan.
    pub(crate) presets: Option<[u16; 5]>,
    /// The MCUs of a restart interval, 0 for none, and the bytes in which the segment has it.
    pub(crate) restart_interval: usize,
    pub(crate) restart_bytes: usize,
    pub(crate) size: Stated,
    /// Segments before the frame header, by the second byte of the marker.
    pub(crate) segments: Vec<(u8, Vec<u8>)>,
}

/// A scan: its components, and the parameters of its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scan {
    pub(crate) components: Vec<usize>,
    /// ILV.
    pub(crate) interleave: u8,
    /// NEAR.
    pub(crate) near: i32,
    /// Pt.
    pub(crate) point_transform: u8,
}

/// Where the size of the image is stated (T.87 §C.2.2), in numbers of so many bytes if not in the frame
/// header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stated {
    Frame,
    /// In a segment LSE before the frame header.
    BeforeFrame(usize),
    /// In one between the frame header and the first scan.
    BeforeScan(usize),
    /// The number of lines in a segment LSE after the first scan, the samples per line before it.
    LinesAfterScan(usize),
    /// The number of lines in a segment DNL after the first scan.
    LinesInDnl(usize),
}

impl Scan {
    /// Of these components, lossless: one, or several line-interleaved.
    pub(crate) fn of(components: impl IntoIterator<Item = usize>) -> Self {
        let components: Vec<usize> = components.into_iter().collect();
        Self {
            interleave: u8::from(components.len() > 1),
            near: 0,
            point_transform: 0,
            components,
        }
    }
}

/// The least number of bits that tell `number` things apart.
fn log2(number: i32) -> u32 {
    (0..32)
        .find(|bits| 1_i64 << bits >= i64::from(number))
        .unwrap()
}

/// `number` in so many bytes, the most significant first.
fn number(number: usize, bytes: usize) -> Vec<u8> {
    let all = u32::try_from(number).unwrap().to_be_bytes();
    assert!(all[..4 - bytes].iter().all(|byte| *byte == 0));
    all[4 - bytes..].to_vec()
}

/// The coded data `data` as bytes: a 0 stuffed after each byte `FF`, and padded with 0 (T.87 §A.1).
pub(crate) fn coded(data: &[bool]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut data = data.iter().copied();
    loop {
        let stuffed = bytes.last() == Some(&0xFF);
        let byte: Vec<bool> = data.by_ref().take(if stuffed { 7 } else { 8 }).collect();
        if byte.is_empty() && !stuffed {
            return bytes;
        }
        let mut all = vec![false; usize::from(stuffed)];
        all.extend(byte);
        all.resize(8, false);
        bytes.push(all.iter().fold(0, |byte, bit| byte * 2 + u8::from(*bit)));
    }
}

/// What a scan is coded with: the parameters of T.87 §A.2.1 and §C.2.4.1.1.
#[derive(Debug, Clone, Copy)]
#[expect(non_snake_case, reason = "the names of T.87")]
struct Parameters {
    MAXVAL: i32,
    NEAR: i32,
    T: [i32; 3],
    RESET: i32,
    RANGE: i32,
    qbpp: u32,
    LIMIT: u32,
}

impl Parameters {
    #[expect(non_snake_case, reason = "the names of T.87")]
    fn new(precision: u8, presets: Option<[u16; 5]>, near: i32) -> Self {
        let [max, t1, t2, t3, reset] = presets.unwrap_or_default().map(i32::from);
        let MAXVAL = if max == 0 { (1 << precision) - 1 } else { max };
        let clamp = |i: i32, j: i32| if i > MAXVAL || i < j { j } else { i };
        let basic = if MAXVAL >= 128 {
            let FACTOR = (MAXVAL.min(4095) + 128) / 256;
            [
                FACTOR + 2 + 3 * near,
                FACTOR * (7 - 3) + 3 + 5 * near,
                FACTOR * (21 - 4) + 4 + 7 * near,
            ]
        } else {
            let FACTOR = 256 / (MAXVAL + 1);
            [
                (3 / FACTOR + 3 * near).max(2),
                (7 / FACTOR + 5 * near).max(3),
                (21 / FACTOR + 7 * near).max(4),
            ]
        };
        let T1 = if t1 == 0 {
            clamp(basic[0], near + 1)
        } else {
            t1
        };
        let T2 = if t2 == 0 { clamp(basic[1], T1) } else { t2 };
        let T3 = if t3 == 0 { clamp(basic[2], T2) } else { t3 };
        let RANGE = if near == 0 {
            MAXVAL + 1
        } else {
            (MAXVAL + 2 * near) / (2 * near + 1) + 1
        };
        let bpp = log2(MAXVAL + 1).max(2);
        Self {
            MAXVAL,
            NEAR: near,
            T: [T1, T2, T3],
            RESET: if reset == 0 { 64 } else { reset },
            RANGE,
            qbpp: log2(RANGE),
            LIMIT: 2 * (bpp + bpp.max(8)),
        }
    }
}

const J: [u32; 32] = [
    0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 9, 10, 11, 12, 13,
    14, 15,
];

/// The state of the encoder in a restart interval (T.87 §A.2.1), and what it has written.
#[expect(non_snake_case, reason = "the names of T.87")]
struct Coder {
    p: Parameters,
    A: Vec<i32>,
    B: Vec<i32>,
    C: Vec<i32>,
    N: Vec<i32>,
    Nn: [i32; 2],
    /// For each component, or in a sample-interleaved scan only the first.
    RUNindex: Vec<usize>,
    out: Vec<bool>,
}

/// The reconstructed samples of a component so far: a line is complete up to where it is coded.
struct Component<'p> {
    width: usize,
    samples: &'p [u16],
    /// `Rx` of each sample of the interval, line by line.
    reconstructed: Vec<i32>,
    /// `Ra` at the start of the line before this one.
    before: i32,
    /// That of this one.
    start: i32,
}

#[expect(clippy::many_single_char_names, reason = "the names of T.87")]
impl Component<'_> {
    /// Ra, Rb, Rc and Rd of the sample `x` of the line number `y` of the interval.
    fn around(&self, y: usize, x: usize) -> [i32; 4] {
        let at = |y: usize, x: usize| self.reconstructed[y * self.width + x];
        let b = if y == 0 { 0 } else { at(y - 1, x) };
        let a = if x > 0 { at(y, x - 1) } else { b };
        let c = match (y, x) {
            (0, _) => 0,
            (_, 0) => self.before,
            _ => at(y - 1, x - 1),
        };
        let d = if y > 0 && x + 1 < self.width {
            at(y - 1, x + 1)
        } else {
            b
        };
        [a, b, c, d]
    }
}

#[expect(clippy::many_single_char_names, reason = "the names of T.87")]
impl Coder {
    fn new(p: Parameters, components: usize) -> Self {
        Self {
            p,
            A: vec![((p.RANGE + 32) / 64).max(2); 367],
            B: vec![0; 365],
            C: vec![0; 365],
            N: vec![1; 367],
            Nn: [0; 2],
            RUNindex: vec![0; components],
            out: Vec::new(),
        }
    }

    /// Code segment A.10, for the context `Q` and what stands for its `A`.
    fn k(&self, q: usize, sum: i32) -> u32 {
        (0..32)
            .find(|k| i64::from(self.N[q]) << k >= i64::from(sum))
            .unwrap()
    }

    /// The code function LG(k, limit) of T.87 §A.5.3.
    fn golomb(&mut self, k: u32, limit: u32, value: i32) {
        let value = u32::try_from(value).unwrap();
        let most = limit - self.p.qbpp - 1;
        if value >> k < most {
            self.out.extend(vec![false; (value >> k) as usize]);
            self.out.push(true);
            self.out.extend(bits(value, k));
        } else {
            self.out.extend(vec![false; most as usize]);
            self.out.push(true);
            self.out.extend(bits(value - 1, self.p.qbpp));
        }
    }

    /// Code segment A.8: the error quantized, and the reconstructed value.
    fn quantize(&self, error: i32, prediction: i32, sign: i32) -> (i32, i32) {
        let (near, step) = (self.p.NEAR, 2 * self.p.NEAR + 1);
        let error = if error > 0 {
            (error + near) / step
        } else {
            -((near - error) / step)
        };
        let value = prediction + sign * error * step;
        (error, value.clamp(0, self.p.MAXVAL))
    }

    /// Code segment A.9.
    fn modulo(&self, mut error: i32) -> i32 {
        if error < 0 {
            error += self.p.RANGE;
        }
        if error >= (self.p.RANGE + 1) / 2 {
            error -= self.p.RANGE;
        }
        error
    }

    /// Code segment A.4.
    fn region(&self, d: i32) -> i32 {
        let [t1, t2, t3] = self.p.T;
        let size = match d.abs() {
            d if d <= self.p.NEAR => 0,
            d if d < t1 => 1,
            d if d < t2 => 2,
            d if d < t3 => 3,
            _ => 4,
        };
        size * d.signum()
    }

    fn gradients([a, b, c, d]: [i32; 4]) -> [i32; 3] {
        [d - b, b - c, c - a]
    }

    fn is_run(&self, around: [i32; 4]) -> bool {
        let near = self.p.NEAR;
        Self::gradients(around).iter().all(|d| d.abs() <= near)
    }

    /// The sample `x` in regular mode, with its neighbours; gives its reconstructed value.
    fn regular(&mut self, x: i32, around: [i32; 4]) -> i32 {
        let mut regions = Self::gradients(around).map(|d| self.region(d));
        let first = regions.iter().find(|region| **region != 0);
        let sign = first.map_or(1, |first| first.signum());
        regions = regions.map(|region| region * sign);
        // Any number for each vector whose first region other than 0 is above 0.
        let q = usize::try_from(regions[0] * 81 + regions[1] * 9 + regions[2]).unwrap();

        let [a, b, c, _] = around;
        let mut prediction = if c >= a.max(b) {
            a.min(b)
        } else if c <= a.min(b) {
            a.max(b)
        } else {
            a + b - c
        };
        prediction = (prediction + sign * self.C[q]).clamp(0, self.p.MAXVAL);
        let (error, reconstructed) = self.quantize(sign * (x - prediction), prediction, sign);
        let error = self.modulo(error);

        let k = self.k(q, self.A[q]);
        let mapped = if self.p.NEAR == 0 && k == 0 && 2 * self.B[q] <= -self.N[q] {
            if error >= 0 {
                2 * error + 1
            } else {
                -2 * (error + 1)
            }
        } else if error >= 0 {
            2 * error
        } else {
            -2 * error - 1
        };
        self.golomb(k, self.p.LIMIT, mapped);

        self.B[q] += error * (2 * self.p.NEAR + 1);
        self.A[q] += error.abs();
        if self.N[q] == self.p.RESET {
            self.A[q] >>= 1;
            self.B[q] = if self.B[q] >= 0 {
                self.B[q] >> 1
            } else {
                -((1 - self.B[q]) >> 1)
            };
            self.N[q] >>= 1;
        }
        self.N[q] += 1;
        if self.B[q] <= -self.N[q] {
            self.B[q] += self.N[q];
            if self.C[q] > -128 {
                self.C[q] -= 1;
            }
            if self.B[q] <= -self.N[q] {
                self.B[q] = -self.N[q] + 1;
            }
        } else if self.B[q] > 0 {
            self.B[q] -= self.N[q];
            if self.C[q] < 127 {
                self.C[q] += 1;
            }
            if self.B[q] > 0 {
                self.B[q] = 0;
            }
        }
        reconstructed
    }

    /// Code segments A.15 and A.16, for a run of `length` that ends with the line or not.
    fn run(&mut self, mut length: usize, component: usize, to_end: bool) {
        while length >= 1 << J[self.RUNindex[component]] {
            self.out.push(true);
            length -= 1 << J[self.RUNindex[component]];
            if self.RUNindex[component] < 31 {
                self.RUNindex[component] += 1;
            }
        }
        if !to_end {
            self.out.push(false);
            let length = u32::try_from(length).unwrap();
            self.out.extend(bits(length, J[self.RUNindex[component]]));
        } else if length > 0 {
            self.out.push(true);
        }
    }

    /// The sample `x` that ends a run (T.87 §A.7.2), with `Ra` and `Rb`; gives its reconstructed value.
    /// Of interleaved samples, `RItype` is 0 (T.87 §B.3.1).
    fn interruption(
        &mut self,
        x: i32,
        [a, b]: [i32; 2],
        component: usize,
        interleaved: bool,
    ) -> i32 {
        let alike = !interleaved && (a - b).abs() <= self.p.NEAR;
        let kind = i32::from(alike);
        let prediction = if alike { a } else { b };
        let sign = if !alike && a > b { -1 } else { 1 };
        let (error, reconstructed) = self.quantize(sign * (x - prediction), prediction, sign);
        let error = self.modulo(error);

        let q = 365 + usize::from(alike);
        let negative = self.Nn[usize::from(alike)];
        let sum = if alike {
            self.A[q] + (self.N[q] >> 1)
        } else {
            self.A[q]
        };
        let k = self.k(q, sum);
        let map = (k == 0 && error > 0 && 2 * negative < self.N[q])
            || (error < 0 && 2 * negative >= self.N[q])
            || (error < 0 && k != 0);
        let mapped = 2 * error.abs() - kind - i32::from(map);
        let limit = self.p.LIMIT - J[self.RUNindex[component]] - 1;
        self.golomb(k, limit, mapped);

        if error < 0 {
            self.Nn[usize::from(alike)] += 1;
        }
        self.A[q] += (mapped + 1 - kind) >> 1;
        if self.N[q] == self.p.RESET {
            self.A[q] >>= 1;
            self.N[q] >>= 1;
            self.Nn[usize::from(alike)] >>= 1;
        }
        self.N[q] += 1;
        reconstructed
    }

    /// The line number `y` of `components` that are coded together, with the run index `index`.
    fn line(&mut self, components: &mut [Component<'_>], y: usize, index: usize) {
        let width = components[0].width;
        for component in components.iter_mut() {
            component.before = component.start;
            component.start = component.around(y, 0)[0];
        }
        let sample =
            |component: &Component<'_>, x: usize| i32::from(component.samples[y * width + x]);
        let mut x = 0;
        while x < width {
            let run = components
                .iter()
                .all(|component| self.is_run(component.around(y, x)));
            if !run {
                for component in components.iter_mut() {
                    let around = component.around(y, x);
                    let value = self.regular(sample(component, x), around);
                    component.reconstructed.push(value);
                }
                x += 1;
                continue;
            }
            let values: Vec<i32> = components
                .iter()
                .map(|component| component.around(y, x)[0])
                .collect();
            let same = |x: usize| {
                let mut each = components.iter().zip(&values);
                each.all(|(component, value)| (sample(component, x) - value).abs() <= self.p.NEAR)
            };
            let length = (x..width).take_while(|x| same(*x)).count();
            for (component, value) in components.iter_mut().zip(&values) {
                component.reconstructed.extend(vec![*value; length]);
            }
            x += length;
            self.run(length, index, x == width);
            if x == width {
                break;
            }
            let interleaved = components.len() > 1;
            for component in components.iter_mut() {
                let [a, b, ..] = component.around(y, x);
                let value = self.interruption(sample(component, x), [a, b], index, interleaved);
                component.reconstructed.push(value);
            }
            if self.RUNindex[index] > 0 {
                self.RUNindex[index] -= 1;
            }
            x += 1;
        }
    }
}

impl Encoder {
    /// For `planes` of `width` by `height` samples: lossless, all in one scan, line-interleaved if there
    /// are several, and nothing optional.
    pub(crate) fn new(precision: u8, width: usize, height: usize, planes: Vec<Vec<u16>>) -> Self {
        Self {
            precision,
            width,
            height,
            sampling: (1, 1),
            scans: vec![Scan::of(0..planes.len())],
            presets: None,
            restart_interval: 0,
            restart_bytes: 2,
            size: Stated::Frame,
            segments: Vec::new(),
            planes,
        }
    }

    /// The codestream.
    pub(crate) fn encode(&self) -> Vec<u8> {
        self.encode_with_reconstructed().0
    }

    /// The codestream, and what each component is after decoding it.
    pub(crate) fn encode_with_reconstructed(&self) -> (Vec<u8>, Vec<Vec<u16>>) {
        let byte = |number: usize| u8::try_from(number).unwrap();
        let oversize = |lines: usize, bytes: usize| {
            let parameters = [
                vec![4, byte(bytes)],
                number(lines, bytes),
                number(self.width, bytes),
            ];
            segment(0xF8, &parameters.concat())
        };
        let mut stream = vec![0xFF, 0xD8];
        for (marker, parameters) in &self.segments {
            stream.extend(segment(*marker, parameters));
        }
        if let Stated::BeforeFrame(bytes) = self.size {
            stream.extend(oversize(self.height, bytes));
        }
        let (lines, columns) = match self.size {
            Stated::Frame => (self.height, self.width),
            Stated::BeforeFrame(_) | Stated::BeforeScan(_) | Stated::LinesAfterScan(_) => (0, 0),
            Stated::LinesInDnl(_) => (0, self.width),
        };
        let mut frame = vec![self.precision];
        frame.extend([number(lines, 2), number(columns, 2)].concat());
        frame.push(byte(self.planes.len()));
        for component in 0..self.planes.len() {
            let (horizontal, vertical) = self.sampling;
            frame.extend([identifier(component), horizontal * 16 + vertical, 0]);
        }
        stream.extend(segment(0xF7, &frame));
        match self.size {
            Stated::BeforeScan(bytes) => stream.extend(oversize(self.height, bytes)),
            Stated::LinesAfterScan(bytes) => stream.extend(oversize(0, bytes)),
            _ => {}
        }
        if let Some(presets) = self.presets {
            let presets = presets.into_iter().flat_map(u16::to_be_bytes);
            let parameters: Vec<u8> = std::iter::once(1).chain(presets).collect();
            stream.extend(segment(0xF8, &parameters));
        }
        if self.restart_interval > 0 {
            let interval = number(self.restart_interval, self.restart_bytes);
            stream.extend(segment(0xDD, &interval));
        }

        let mut reconstructed = vec![Vec::new(); self.planes.len()];
        for (nth, scan) in self.scans.iter().enumerate() {
            let mut header = vec![byte(scan.components.len())];
            for component in &scan.components {
                header.extend([identifier(*component), 0]);
            }
            let near = u8::try_from(scan.near).unwrap();
            header.extend([near, scan.interleave, scan.point_transform]);
            stream.extend(segment(0xDA, &header));
            let (data, planes) = self.scan(scan);
            stream.extend(data);
            for (component, plane) in scan.components.iter().zip(planes) {
                reconstructed[*component] = plane;
            }
            match self.size {
                Stated::LinesAfterScan(bytes) if nth == 0 => {
                    stream.extend(oversize(self.height, bytes));
                }
                Stated::LinesInDnl(bytes) if nth == 0 => {
                    stream.extend(segment(0xDC, &number(self.height, bytes)));
                }
                _ => {}
            }
        }
        stream.extend([0xFF, 0xD9]);
        (stream, reconstructed)
    }

    /// The restart intervals of a scan, with the markers between them, and the reconstructed components.
    fn scan(&self, scan: &Scan) -> (Vec<u8>, Vec<Vec<u16>>) {
        // The lines of a component in an MCU (T.87 §B.4).
        let unit = if scan.interleave == 1 && scan.components.len() > 1 {
            usize::from(self.sampling.1)
        } else {
            1
        };
        let units: Vec<usize> = (0..self.height.div_ceil(unit)).collect();
        let interval = match self.restart_interval {
            0 => units.len(),
            interval => interval,
        };
        // After the point transform, and as many lines as the last MCU has.
        let lines = |component: usize, units: &[usize]| -> Vec<u16> {
            let first = units[0] * unit;
            let rows = first..first + units.len() * unit;
            let plane = &self.planes[component];
            let row = |row: usize| &plane[row.min(self.height - 1) * self.width..][..self.width];
            let samples = rows.flat_map(row);
            samples
                .map(|sample| sample >> scan.point_transform)
                .collect()
        };
        let parameters = Parameters::new(self.precision, self.presets, scan.near);
        let mut data = Vec::new();
        let mut planes = vec![Vec::new(); scan.components.len()];
        for (nth, units) in units.chunks(interval).enumerate() {
            if nth > 0 {
                data.extend([0xFF, 0xD0 + u8::try_from((nth - 1) % 8).unwrap()]);
            }
            let samples: Vec<Vec<u16>> = scan
                .components
                .iter()
                .map(|component| lines(*component, units))
                .collect();
            let mut components: Vec<Component<'_>> = samples
                .iter()
                .map(|samples| Component {
                    width: self.width,
                    samples,
                    reconstructed: Vec::new(),
                    before: 0,
                    start: 0,
                })
                .collect();
            let mut coder = Coder::new(parameters, components.len());
            for mcu in 0..units.len() {
                if scan.interleave == 2 {
                    coder.line(&mut components, mcu, 0);
                    continue;
                }
                for (index, component) in components.iter_mut().enumerate() {
                    for y in mcu * unit..(mcu + 1) * unit {
                        coder.line(std::slice::from_mut(component), y, index);
                    }
                }
            }
            data.extend(coded(&coder.out));
            for (plane, component) in planes.iter_mut().zip(components) {
                let samples = component.reconstructed.into_iter();
                plane.extend(
                    samples.map(|sample| u16::try_from(sample).unwrap() << scan.point_transform),
                );
            }
        }
        for plane in &mut planes {
            plane.truncate(self.width * self.height);
        }
        (data, planes)
    }
}

/// The seeds of the fuzz targets of the codecs, by their file names: a small codestream for each thing
/// the decoder tells apart, of 6 by 4 pixels.
pub(crate) fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    // With a run in each line.
    let ramp = |factor: usize, precision: u8| -> Vec<u16> {
        let sample = |at: usize| match at % 6 {
            2..5 => at / 6 * factor,
            _ => at * at * factor,
        };
        (0..24)
            .map(|at| u16::try_from(sample(at) % (1 << precision)).unwrap())
            .collect()
    };
    let gray =
        |precision: u8, factor: usize| Encoder::new(precision, 6, 4, vec![ramp(factor, precision)]);
    let color = Encoder::new(8, 6, 4, vec![ramp(1, 8), ramp(5, 8), ramp(9, 8)]);
    let near = |scan: Scan, near: i32| Scan { near, ..scan };
    let samples = Scan {
        interleave: 2,
        ..Scan::of(0..3)
    };
    let of = |encoder: Encoder| encoder.encode();
    let short = {
        let mut stream = gray(16, 12_345).encode();
        stream.truncate(stream.len() - 10);
        stream
    };
    vec![
        ("gray-8", of(gray(8, 3))),
        (
            "gray-2-lines-in-dnl",
            of(Encoder {
                size: Stated::LinesInDnl(2),
                ..gray(2, 1)
            }),
        ),
        (
            "gray-16-restarts-lines-after-scan",
            of(Encoder {
                size: Stated::LinesAfterScan(3),
                restart_interval: 1,
                ..gray(16, 12_345)
            }),
        ),
        (
            "gray-12-near-presets-point-transform",
            of(Encoder {
                scans: vec![Scan {
                    near: 3,
                    point_transform: 1,
                    ..Scan::of([0])
                }],
                presets: Some([2047, 9, 20, 80, 3]),
                size: Stated::BeforeFrame(4),
                ..gray(12, 77)
            }),
        ),
        ("color-line-interleaved", of(color.clone())),
        (
            "color-sample-interleaved-near",
            of(Encoder {
                scans: vec![near(samples.clone(), 2)],
                ..color.clone()
            }),
        ),
        (
            "color-line-and-none",
            of(Encoder {
                scans: vec![near(Scan::of([1]), 1), Scan::of([0, 2])],
                ..color.clone()
            }),
        ),
        (
            "color-transform",
            of(Encoder {
                scans: vec![samples],
                segments: vec![(0xE8, b"mrfx\x02".to_vec())],
                ..color
            }),
        ),
        ("ends-early", short),
    ]
}
