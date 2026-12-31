//! JPEG 2000 codestreams for the tests of the decoder, encoded by `openjp2`.

use std::ffi::c_char;

use openjp2::{
    ColorSpace, CoreImage, CoreImageComp, EncodeParameters, EncoderParameters, Image,
    ProgressionOrder,
};

/// An image and how it is encoded.
#[derive(Debug, Clone)]
#[expect(clippy::struct_excessive_bools, reason = "the options of a codestream")]
pub(crate) struct Encoder {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) precision: u32,
    pub(crate) signed: bool,
    /// The samples of each component. Of a signed one of 12 bits, from -2048 to 2047.
    pub(crate) planes: Vec<Vec<i32>>,
    /// Where the image starts on the reference grid.
    pub(crate) start: [u32; 2],
    pub(crate) tile: Option<i32>,
    pub(crate) levels: i32,
    pub(crate) layers: i32,
    /// The side of a code block.
    pub(crate) block: i32,
    /// That of a precinct, in the highest resolution level.
    pub(crate) precinct: Option<i32>,
    /// The code-block style.
    pub(crate) modes: i32,
    pub(crate) reversible: bool,
    /// Whether the first three components are transformed together.
    pub(crate) transformed: bool,
    pub(crate) order: ProgressionOrder,
    /// Whether each resolution level is in a tile-part of its own.
    pub(crate) in_parts: bool,
    /// Whether there are the markers SOP and EPH around each packet header.
    pub(crate) marked: bool,
    /// The component that is a region of interest all over, and by how many bit planes it is shifted.
    pub(crate) region: Option<(i32, i32)>,
}

impl Encoder {
    /// An image encoded as is usual, without a loss.
    pub(crate) fn new(width: u32, height: u32, precision: u32, planes: Vec<Vec<i32>>) -> Self {
        Self {
            width,
            height,
            precision,
            signed: false,
            planes,
            start: [0; 2],
            tile: None,
            levels: 2,
            layers: 1,
            block: 64,
            precinct: None,
            modes: 0,
            reversible: true,
            transformed: false,
            order: ProgressionOrder::Lrcp,
            in_parts: false,
            marked: false,
            region: None,
        }
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        self.try_encode().unwrap()
    }

    /// The codestream, if `openjp2` can make it: it cannot for some small images in many parts.
    pub(crate) fn try_encode(&self) -> Result<Vec<u8>, openjp2::Error> {
        // The encoder is wrong for some negative samples. Those of a signed codestream are coded as
        // unsigned ones would be, half of their range higher (T.800 §G.1.2), so only the bit in the
        // header tells which they are.
        let half = if self.signed {
            1 << (self.precision - 1)
        } else {
            0
        };
        let [x0, y0] = self.start;
        let comps = self.planes.iter().map(|plane| CoreImageComp {
            dx: 1,
            dy: 1,
            w: self.width,
            h: self.height,
            x0,
            y0,
            prec: self.precision,
            bpp: self.precision,
            sgnd: 0,
            resno_decoded: 0,
            factor: 0,
            alpha: 0,
            data: plane.iter().map(|sample| sample + half).collect(),
        });
        let image = CoreImage {
            x0,
            y0,
            x1: x0 + self.width,
            y1: y0 + self.height,
            numcomps: u32::try_from(self.planes.len()).unwrap(),
            color_space: ColorSpace::Unknown,
            comps: comps.collect(),
            icc_profile_buf: vec![],
            icc_profile_is_cielab: false,
        };
        let mut parameters = EncodeParameters::new();
        self.set(parameters.low_level());
        let mut stream = Image::from_core_image(image).encode(parameters)?;
        if self.signed {
            for component in 0..self.planes.len() {
                stream[42 + 3 * component] |= 0x80;
            }
        }
        Ok(stream)
    }

    fn set(&self, to: &mut EncoderParameters) {
        if let Some((component, shift)) = self.region {
            to.roi_compno = component;
            to.roi_shift = shift;
        }
        // Not the default, which has the version of `openjp2`: the seeds are not to change with that.
        to.cp_comment = Some(b"dcmkit".to_vec());
        to.numresolution = self.levels + 1;
        to.irreversible = i32::from(!self.reversible);
        to.mode = self.modes;
        to.cblockw_init = self.block;
        to.cblockh_init = self.block;
        to.cp_disto_alloc = 1;
        to.tcp_numlayers = self.layers;
        // Each layer is better than the one before, by its signal-to-noise ratio, and the last one has all.
        if self.layers > 1 {
            to.cp_disto_alloc = 0;
            to.cp_fixed_quality = 1;
            for (layer, ratio) in (1..self.layers).zip(&mut to.tcp_distoratio) {
                *ratio = f32::from(u8::try_from(10 * (layer + 1)).unwrap());
            }
        }
        to.tcp_mct = c_char::from(self.transformed);
        to.prog_order = self.order;
        if let Some(side) = self.tile {
            to.tile_size_on = true;
            to.cp_tdx = side;
            to.cp_tdy = side;
        }
        if let Some(side) = self.precinct {
            to.csty |= 1;
            to.res_spec = 1;
            to.prcw_init[0] = side;
            to.prch_init[0] = side;
        }
        if self.marked {
            to.csty |= 6;
        }
        if self.in_parts {
            to.tp_on = 1;
            to.tp_flag = c_char::from_ne_bytes([b'R']);
        }
    }
}

/// `components` planes of `width` by `height` samples of `precision` bits, with edges and gradients.
pub(crate) fn planes(components: usize, width: u32, height: u32, precision: u32) -> Vec<Vec<i32>> {
    let range = 1_u32 << precision;
    (1..=components)
        .map(|component| {
            let component = u32::try_from(component).unwrap();
            let samples = (0..width * height).map(|at| {
                let (x, y) = (at % width, at / width);
                let edge = if x > y { range / 2 } else { 0 };
                i32::try_from((x * y * component + x * 5 + edge) % range).unwrap()
            });
            samples.collect()
        })
        .collect()
}

/// `stream` with more segments at the end of its headers: `main` in the main header, and what `of_part`
/// gives for the number of a tile and that of a tile-part of it.
pub(crate) fn with_segments(
    stream: &[u8],
    main: &[u8],
    of_part: impl Fn(u16, u8) -> Vec<u8>,
) -> Vec<u8> {
    let is_sot = |at: usize| stream[at..].starts_with(&[0xFF, 0x90, 0, 10]);
    let first = (0..stream.len()).find(|at| is_sot(*at)).unwrap();
    let mut all = [&stream[..first], main].concat();
    let mut at = first;
    while is_sot(at) {
        let length: [u8; 4] = stream[at + 6..at + 10].try_into().unwrap();
        let end = at + usize::try_from(u32::from_be_bytes(length)).unwrap();
        let data = (at..end).find(|at| stream[*at..].starts_with(&[0xFF, 0x93]));
        let data = data.unwrap();
        let more = of_part(
            u16::from_be_bytes([stream[at + 4], stream[at + 5]]),
            stream[at + 10],
        );
        let length = u32::try_from(end - at + more.len()).unwrap();
        all.extend(&stream[at..at + 6]);
        all.extend(length.to_be_bytes());
        all.extend(&stream[at + 10..data]);
        all.extend(more);
        all.extend(&stream[data..end]);
        at = end;
    }
    all.extend(&stream[at..]);
    all
}

/// Where [`repacked`] puts the packet headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Headers {
    /// In segments PPM of the main header.
    Main,
    /// In segments PPT of each tile-part.
    Tile,
}

/// `stream`, whose packets have the markers SOP and EPH, with the packet headers apart from the packets
/// (T.800 §A.7.4, §A.7.5), in segments of up to `len` bytes of them, the last one first. The markers stay
/// or go.
pub(crate) fn repacked(stream: &[u8], to: Headers, len: usize, markers_stay: bool) -> Vec<u8> {
    let segments = |marker: u8, content: &[u8]| {
        let segments = (0_u8..=255).zip(content.chunks(len)).map(|(index, bytes)| {
            let length = u16::try_from(3 + bytes.len()).unwrap().to_be_bytes();
            [&[0xFF, marker], &length[..], &[index], bytes].concat()
        });
        assert!(content.len() <= 256 * len);
        segments.rev().flatten().collect::<Vec<u8>>()
    };
    let position = |from: usize, marker: &[u8]| {
        let rest = stream[from..].windows(marker.len());
        rest.clone()
            .position(|bytes| bytes == marker)
            .map(|at| from + at)
    };
    let mut at = position(0, &[0xFF, 0x90, 0, 10]).unwrap();
    let mut main = stream[..at].to_vec();
    if !markers_stay {
        let style = position(0, &[0xFF, 0x52]).unwrap() + 4;
        main[style] &= 1;
    }
    let (mut of_main, mut parts) = (vec![], vec![]);
    while stream[at + 1] == 0x90 {
        let length: [u8; 4] = stream[at + 6..at + 10].try_into().unwrap();
        let end = at + usize::try_from(u32::from_be_bytes(length)).unwrap();
        let start = position(at, &[0xFF, 0x93]).unwrap();
        let (mut headers, mut data) = (vec![], Vec::<u8>::new());
        let mut packet = start + 2;
        while packet < end {
            // The marker SOP with its number, the header, the marker EPH, and the data.
            let header_end = position(packet, &[0xFF, 0x92]).unwrap();
            let next = position(header_end, &[0xFF, 0x91, 0, 4]);
            let next = next.filter(|next| *next < end).unwrap_or(end);
            let (sop, eph) = if markers_stay {
                (packet, 2)
            } else {
                (packet + 6, 0)
            };
            data.extend(&stream[sop..packet + 6]);
            headers.extend(&stream[packet + 6..header_end + eph]);
            data.extend(&stream[header_end + 2..next]);
            packet = next;
        }
        of_main.extend(u32::try_from(headers.len()).unwrap().to_be_bytes());
        let of_tile = match to {
            Headers::Main => vec![],
            Headers::Tile => segments(0x61, &headers),
        };
        of_main.extend(headers);
        let len = start - at + of_tile.len() + 2 + data.len();
        parts.extend(&stream[at..at + 6]);
        parts.extend(u32::try_from(len).unwrap().to_be_bytes());
        parts.extend(&stream[at + 10..start]);
        parts.extend(of_tile);
        parts.extend([0xFF, 0x93]);
        parts.extend(data);
        at = end;
    }
    if to == Headers::Main {
        main.extend(segments(0x60, &of_main));
    }
    [main, parts, stream[at..].to_vec()].concat()
}

/// An entry of a segment POC, for an image of fewer than 257 components: the first resolution level and
/// component, the ends of the layers, resolution levels and components, and the order.
pub(crate) type Progression = (u8, u8, u16, u8, u8, u8);

/// The segment POC with these entries.
pub(crate) fn order_changes(progressions: &[Progression]) -> Vec<u8> {
    let length = u16::try_from(2 + 7 * progressions.len()).unwrap();
    let mut segment = vec![0xFF, 0x5F];
    segment.extend(length.to_be_bytes());
    for (first_resolution, first_component, layers, resolutions, components, order) in progressions
    {
        segment.extend([*first_resolution, *first_component]);
        segment.extend(layers.to_be_bytes());
        segment.extend([*resolutions, *components, *order]);
    }
    segment
}

/// A color image whose segments COD and QCD come after those for one component, COC and QCC.
fn late_defaults() -> Vec<u8> {
    let stream = Encoder {
        levels: 1,
        ..Encoder::new(6, 4, 8, planes(3, 6, 4, 8))
    }
    .encode();
    let find = |marker| {
        (stream.windows(2))
            .position(|two| two == [0xFF, marker])
            .unwrap()
    };
    let (style, steps) = (
        &stream[find(0x52) + 9..][..5],
        &stream[find(0x5C) + 4..][..5],
    );
    let own = [
        &[0xFF, 0x53, 0, 9, 1, 0],
        style,
        &[0xFF, 0x5D, 0, 8, 1],
        steps,
    ];
    let (before, after) = stream.split_at(find(0x52));
    [before, &own.concat(), after].concat()
}

/// A color image in tiles, whose packets are in an order that each tile states of itself and that the
/// main header states otherwise. One component has parameters of its own, and one a region of
/// interest that is shifted by nothing, which is none.
fn reordered() -> Vec<u8> {
    let stream = Encoder {
        tile: Some(4),
        levels: 1,
        layers: 2,
        order: ProgressionOrder::Rlcp,
        ..Encoder::new(6, 4, 8, planes(3, 6, 4, 8))
    }
    .encode();
    let cod = stream.windows(2).position(|two| two == [0xFF, 0x52]);
    let style = &stream[cod.unwrap() + 9..][..5];
    let main = [
        &[0xFF, 0x53, 0, 9, 1, 0][..],
        style,
        &[0xFF, 0x5E, 0, 5, 0, 0, 0],
        &order_changes(&[(0, 0, 2, 2, 0, 4)]),
    ]
    .concat();
    let of_tile = order_changes(&[(0, 0, 2, 1, 3, 1), (1, 0, 2, 33, 0, 1)]);
    with_segments(&stream, &main, |_, _| of_tile.clone())
}

/// Those of [`seeds`] whose packet headers are apart from the packets, and those with a region of interest.
fn gray_seeds() -> Vec<(&'static str, bool, Vec<u8>)> {
    let image = Encoder::new(6, 4, 8, planes(1, 6, 4, 8));
    let marked = Encoder {
        in_parts: true,
        marked: true,
        ..image.clone()
    }
    .encode();
    let region = Encoder {
        region: Some((0, 9)),
        block: 4,
        ..image.clone()
    };
    // Its coefficients are all of the region, whose bit planes are far above 31.
    let bypassed = Encoder { modes: 1, ..image }.encode();
    let shift = [0xFF, 0x5E, 0, 5, 0, 0, 200];
    vec![
        (
            "gray-8-headers-in-ppm",
            false,
            repacked(&marked, Headers::Main, 5, true),
        ),
        (
            "gray-8-headers-in-ppt",
            false,
            repacked(&marked, Headers::Tile, 5, true),
        ),
        ("gray-8-region", false, region.encode()),
        (
            "gray-8-region-far-up-bypassed",
            false,
            with_segments(&bypassed, &shift, |_, _| vec![]),
        ),
    ]
}

/// Codestreams of images of 6 by 4 pixels, one for each structure that the decoder handles: the name,
/// and whether there is a loss.
pub(crate) fn seeds() -> Vec<(&'static str, bool, Vec<u8>)> {
    let image =
        |components, precision| Encoder::new(6, 4, precision, planes(components, 6, 4, precision));
    let deep = {
        let mut deep = image(1, 12);
        deep.signed = true;
        for sample in &mut deep.planes[0] {
            *sample -= 2048;
        }
        deep
    };
    let no_end = {
        let mut stream = image(1, 8).encode();
        stream.truncate(stream.len() - 2);
        stream
    };
    let miscounted = {
        let mut stream = Encoder {
            in_parts: true,
            ..image(1, 8)
        }
        .encode();
        // Each of the three tile-parts says that there are two.
        let mut at = 0;
        while let Some(next) = stream[at..]
            .windows(4)
            .position(|w| w == [0xFF, 0x90, 0, 10])
        {
            at += next + 12;
            stream[at - 1] = 2;
        }
        stream
    };
    let in_file = [
        &b"\0\0\0\x0CjP  \r\n\x87\n\0\0\0\x14ftypjp2 \0\0\0\0jp2 \0\0\0\0jp2c"[..],
        &image(1, 8).encode(),
    ]
    .concat();
    let mut seeds = vec![
        ("gray-8", false, image(1, 8).encode()),
        ("gray-12-signed", false, deep.encode()),
        ("bits", false, image(1, 1).encode()),
        ("gray-16-tiles-precincts-layers", false, {
            Encoder {
                tile: Some(4),
                precinct: Some(2),
                layers: 2,
                levels: 1,
                order: ProgressionOrder::Rpcl,
                ..image(1, 16)
            }
            .encode()
        }),
        ("gray-8-every-mode-marked", false, {
            Encoder {
                modes: 0x3F,
                marked: true,
                block: 4,
                start: [3, 5],
                ..image(1, 8)
            }
            .encode()
        }),
        ("color-transformed", false, {
            Encoder {
                transformed: true,
                ..image(3, 8)
            }
            .encode()
        }),
        ("color-late-defaults", false, late_defaults()),
        ("color-irreversible-transformed", true, {
            Encoder {
                transformed: true,
                reversible: false,
                ..image(3, 8)
            }
            .encode()
        }),
        ("gray-8-irreversible", true, {
            Encoder {
                reversible: false,
                ..image(1, 8)
            }
            .encode()
        }),
        ("no-end", false, no_end),
        ("miscounted-tile-parts", false, miscounted),
        ("in-a-jp2-file", false, in_file),
        ("color-reordered-coc-region", false, reordered()),
    ];
    seeds.extend(gray_seeds());
    seeds
}
