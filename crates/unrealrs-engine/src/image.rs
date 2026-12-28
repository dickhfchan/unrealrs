//! Texture images: PNG and baseline JPEG, decoded to 8-bit RGBA.
//!
//! Written from the public specifications (RFC 1950 and 1951 for zlib and
//! deflate, the W3C PNG specification, ITU T.81 and JFIF for JPEG). PNG: every
//! colour type and bit depth, palettes, `tRNS` and Adam7 interlacing. JPEG:
//! baseline and extended sequential Huffman frames (`SOF0`, `SOF1`), one or
//! three components (YCbCr), any sampling factors and restart intervals;
//! progressive and arithmetic-coded files are refused.

/// The most pixels one image may have.
pub const MAX_PIXELS: usize = 16 * 1024 * 1024;

/// An image, rows top to bottom; each pixel RGBA, as the file stores it
/// (sRGB for a colour texture).
#[derive(Clone, Debug, PartialEq)]
pub struct Texture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl Texture {
    /// A PNG or JPEG file, by its signature.
    pub fn decode(bytes: &[u8]) -> Result<Texture, String> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            decode_png(bytes).map_err(|e| format!("png: {e}"))
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            decode_jpeg(bytes).map_err(|e| format!("jpeg: {e}"))
        } else {
            Err("an image that is neither PNG nor JPEG".into())
        }
    }

    /// The pixel at texel `(x, y)`, wrapping (Unreal's default address mode).
    pub fn texel(&self, x: i64, y: i64) -> [u8; 4] {
        let (w, h) = (self.width as i64, self.height as i64);
        self.pixels[(y.rem_euclid(h) * w + x.rem_euclid(w)) as usize]
    }

    /// The nearest texel to UV `(u, v)` (0,0 the top-left corner of the image).
    pub fn sample(&self, u: f64, v: f64) -> [u8; 4] {
        let x = (u * self.width as f64).floor();
        let y = (v * self.height as f64).floor();
        let clamp = |f: f64| f.clamp(-1e15, 1e15) as i64;
        self.texel(clamp(x), clamp(y))
    }
}

fn check_size(width: usize, height: usize) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("an empty image".into());
    }
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(format!("more than {MAX_PIXELS} pixels"));
    }
    Ok(())
}

// ---- deflate ---------------------------------------------------------------

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bit: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, String> {
        let byte = *self.data.get(self.at).ok_or("compressed data ends early")?;
        let b = (u32::from(byte) >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        Ok(b)
    }

    fn bits(&mut self, n: u32) -> Result<u32, String> {
        let mut v = 0;
        for i in 0..n {
            v |= self.bit()? << i;
        }
        Ok(v)
    }
}

/// A canonical Huffman code: per length, how many codes; the symbols in order.
struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Result<Huffman, String> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[usize::from(l)] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for i in 1..16 {
            offsets[i] = offsets[i - 1] + counts[i - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[usize::from(offsets[usize::from(l)])] = s as u16;
                offsets[usize::from(l)] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= bits.bit()? as i32;
            let count = i32::from(self.counts[len]);
            if code - count < first {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("a bad Huffman code".into())
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

/// A zlib stream (RFC 1950) inflated, at most `limit` bytes.
pub fn zlib_inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let (&cmf, &flg) = (
        data.first().ok_or("no zlib header")?,
        data.get(1).ok_or("no zlib header")?,
    );
    if cmf & 0x0F != 8 || (u16::from(cmf) << 8 | u16::from(flg)) % 31 != 0 {
        return Err("not a zlib deflate stream".into());
    }
    if flg & 0x20 != 0 {
        return Err("a zlib preset dictionary".into());
    }
    inflate(&data[2..], limit)
}

/// A raw deflate stream (RFC 1951) inflated, at most `limit` bytes.
pub fn inflate(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    let mut bits = Bits {
        data,
        at: 0,
        bit: 0,
    };
    loop {
        let last = bits.bit()?;
        match bits.bits(2)? {
            0 => {
                if bits.bit != 0 {
                    bits.bit = 0;
                    bits.at += 1;
                }
                let head = data
                    .get(bits.at..bits.at + 4)
                    .ok_or("a stored block ends early")?;
                let len = usize::from(u16::from_le_bytes([head[0], head[1]]));
                let nlen = u16::from_le_bytes([head[2], head[3]]);
                if nlen != !(len as u16) {
                    return Err("a bad stored block length".into());
                }
                bits.at += 4;
                let body = data
                    .get(bits.at..bits.at + len)
                    .ok_or("a stored block ends early")?;
                out.extend_from_slice(body);
                bits.at += len;
            }
            kind @ (1 | 2) => {
                let (lit, dist) = if kind == 1 {
                    let mut l = [0u8; 288];
                    l[..144].fill(8);
                    l[144..256].fill(9);
                    l[256..280].fill(7);
                    l[280..].fill(8);
                    (Huffman::new(&l)?, Huffman::new(&[5u8; 30])?)
                } else {
                    dynamic_tables(&mut bits)?
                };
                loop {
                    let sym = lit.decode(&mut bits)?;
                    match sym {
                        0..=255 => out.push(sym as u8),
                        256 => break,
                        _ => {
                            let i = usize::from(sym - 257);
                            if i >= 29 {
                                return Err("a bad length code".into());
                            }
                            let len = usize::from(LENGTH_BASE[i])
                                + bits.bits(u32::from(LENGTH_EXTRA[i]))? as usize;
                            let d = usize::from(dist.decode(&mut bits)?);
                            if d >= 30 {
                                return Err("a bad distance code".into());
                            }
                            let back = usize::from(DIST_BASE[d])
                                + bits.bits(u32::from(DIST_EXTRA[d]))? as usize;
                            if back > out.len() {
                                return Err("a distance before the start".into());
                            }
                            let start = out.len() - back;
                            for k in 0..len {
                                out.push(out[start + k]);
                            }
                        }
                    }
                    if out.len() > limit {
                        return Err("more data than the image needs".into());
                    }
                }
            }
            _ => return Err("a bad block type".into()),
        }
        if out.len() > limit {
            return Err("more data than the image needs".into());
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

fn dynamic_tables(bits: &mut Bits) -> Result<(Huffman, Huffman), String> {
    let hlit = bits.bits(5)? as usize + 257;
    let hdist = bits.bits(5)? as usize + 1;
    let hclen = bits.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut cl = [0u8; 19];
    for &o in &ORDER[..hclen] {
        cl[o] = bits.bits(3)? as u8;
    }
    let code = Huffman::new(&cl)?;
    let mut lengths = Vec::with_capacity(hlit + hdist);
    while lengths.len() < hlit + hdist {
        let sym = code.decode(bits)?;
        match sym {
            0..=15 => lengths.push(sym as u8),
            16 => {
                let prev = *lengths.last().ok_or("a repeat with nothing before it")?;
                for _ in 0..3 + bits.bits(2)? {
                    lengths.push(prev);
                }
            }
            17 => lengths.extend(std::iter::repeat_n(0, 3 + bits.bits(3)? as usize)),
            _ => lengths.extend(std::iter::repeat_n(0, 11 + bits.bits(7)? as usize)),
        }
    }
    if lengths.len() > hlit + hdist {
        return Err("code lengths run past their count".into());
    }
    Ok((
        Huffman::new(&lengths[..hlit])?,
        Huffman::new(&lengths[hlit..])?,
    ))
}

// ---- PNG -------------------------------------------------------------------

fn decode_png(bytes: &[u8]) -> Result<Texture, String> {
    let mut at = 8;
    let (mut width, mut height, mut depth, mut ctype, mut interlace) = (0, 0, 0u8, 0u8, 0u8);
    let mut palette: Vec<[u8; 4]> = Vec::new();
    let mut trns: Vec<u8> = Vec::new();
    let mut idat = Vec::new();
    while at + 8 <= bytes.len() {
        let len = u32::from_be_bytes(bytes[at..at + 4].try_into().map_err(|_| "short")?) as usize;
        let kind = &bytes[at + 4..at + 8];
        let body = bytes
            .get(at + 8..at + 8 + len)
            .ok_or("a chunk runs past the end")?;
        match kind {
            b"IHDR" if len >= 13 => {
                width = u32::from_be_bytes(body[0..4].try_into().map_err(|_| "short")?) as usize;
                height = u32::from_be_bytes(body[4..8].try_into().map_err(|_| "short")?) as usize;
                (depth, ctype, interlace) = (body[8], body[9], body[12]);
            }
            b"PLTE" => {
                palette = body
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|c| [c[0], c[1], c[2], 255])
                    .collect();
            }
            b"tRNS" => trns = body.to_vec(),
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        at += 12 + len;
    }
    check_size(width, height)?;
    let channels = match (ctype, depth) {
        (0, 1 | 2 | 4 | 8 | 16) => 1,
        (2, 8 | 16) => 3,
        (3, 1 | 2 | 4 | 8) => 1,
        (4, 8 | 16) => 2,
        (6, 8 | 16) => 4,
        _ => return Err(format!("colour type {ctype} at bit depth {depth}")),
    };
    if interlace > 1 {
        return Err("an unknown interlace method".into());
    }
    for (i, &a) in trns.iter().enumerate() {
        if ctype == 3 {
            if let Some(p) = palette.get_mut(i) {
                p[3] = a;
            }
        }
    }
    let bits_per_pixel = channels * usize::from(depth);
    let bpp = bits_per_pixel.div_ceil(8);
    let row_bytes = |w: usize| (w * bits_per_pixel).div_ceil(8);
    // The passes: (x0, y0, dx, dy); one whole-image pass if not interlaced.
    let passes: &[(usize, usize, usize, usize)] = if interlace == 1 {
        &[
            (0, 0, 8, 8),
            (4, 0, 8, 8),
            (0, 4, 4, 8),
            (2, 0, 4, 4),
            (0, 2, 2, 4),
            (1, 0, 2, 2),
            (0, 1, 1, 2),
        ]
    } else {
        &[(0, 0, 1, 1)]
    };
    let size = |p: &(usize, usize, usize, usize)| {
        let w = (width + p.2 - 1 - p.0.min(width)) / p.2;
        let h = (height + p.3 - 1 - p.1.min(height)) / p.3;
        (
            if p.0 < width { w } else { 0 },
            if p.1 < height { h } else { 0 },
        )
    };
    let need: usize = passes
        .iter()
        .map(|p| {
            let (w, h) = size(p);
            if w == 0 {
                0
            } else {
                h * (1 + row_bytes(w))
            }
        })
        .sum();
    let raw = zlib_inflate(&idat, need)?;
    if raw.len() < need {
        return Err("the image data ends early".into());
    }
    let transparent: Option<[u16; 3]> = match (ctype, trns.len()) {
        (0, 2..) => Some([u16::from_be_bytes([trns[0], trns[1]]); 3]),
        (2, 6..) => Some([
            u16::from_be_bytes([trns[0], trns[1]]),
            u16::from_be_bytes([trns[2], trns[3]]),
            u16::from_be_bytes([trns[4], trns[5]]),
        ]),
        _ => None,
    };
    let mut pixels = vec![[0u8, 0, 0, 255]; width * height];
    let mut at = 0;
    for p in passes {
        let (w, h) = size(p);
        if w == 0 || h == 0 {
            continue;
        }
        let stride = row_bytes(w);
        let mut prev = vec![0u8; stride];
        for y in 0..h {
            let filter = raw[at];
            let mut row = raw[at + 1..at + 1 + stride].to_vec();
            at += 1 + stride;
            for i in 0..stride {
                let a = if i >= bpp { row[i - bpp] } else { 0 };
                let b = prev[i];
                let c = if i >= bpp { prev[i - bpp] } else { 0 };
                let add = match filter {
                    0 => 0,
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    4 => {
                        let pa = (i16::from(b) - i16::from(c)).abs();
                        let pb = (i16::from(a) - i16::from(c)).abs();
                        let pc = (i16::from(a) + i16::from(b) - 2 * i16::from(c)).abs();
                        if pa <= pb && pa <= pc {
                            a
                        } else if pb <= pc {
                            b
                        } else {
                            c
                        }
                    }
                    _ => return Err(format!("an unknown row filter {filter}")),
                };
                row[i] = row[i].wrapping_add(add);
            }
            for x in 0..w {
                // A sample of channel `c`, as 16 bits.
                let sample = |c: usize| -> u16 {
                    match depth {
                        16 => u16::from_be_bytes([
                            row[(x * channels + c) * 2],
                            row[(x * channels + c) * 2 + 1],
                        ]),
                        8 => u16::from(row[x * channels + c]),
                        d => {
                            let d = usize::from(d);
                            let bit = x * d;
                            let byte = row[bit / 8];
                            u16::from((byte >> (8 - d - bit % 8)) & ((1 << d) - 1) as u8)
                        }
                    }
                };
                let to8 = |v: u16| -> u8 {
                    match depth {
                        16 => (v >> 8) as u8,
                        8 => v as u8,
                        d => (u32::from(v) * 255 / ((1u32 << d) - 1)) as u8,
                    }
                };
                let px = match ctype {
                    3 => *palette
                        .get(usize::from(sample(0)))
                        .ok_or("an index past the palette")?,
                    0 => {
                        let g = sample(0);
                        let a = if transparent.is_some_and(|t| t[0] == g) {
                            0
                        } else {
                            255
                        };
                        let g = to8(g);
                        [g, g, g, a]
                    }
                    2 => {
                        let rgb = [sample(0), sample(1), sample(2)];
                        let a = if transparent == Some(rgb) { 0 } else { 255 };
                        [to8(rgb[0]), to8(rgb[1]), to8(rgb[2]), a]
                    }
                    4 => {
                        let g = to8(sample(0));
                        [g, g, g, to8(sample(1))]
                    }
                    _ => [
                        to8(sample(0)),
                        to8(sample(1)),
                        to8(sample(2)),
                        to8(sample(3)),
                    ],
                };
                pixels[(p.1 + y * p.3) * width + p.0 + x * p.2] = px;
            }
            prev = row;
        }
    }
    Ok(Texture {
        width,
        height,
        pixels,
    })
}

// ---- JPEG ------------------------------------------------------------------

/// Zig-zag order: the position in an 8x8 block of the n-th coefficient.
const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20,
    13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59,
    52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

#[derive(Clone, Default)]
struct JpegHuffman {
    /// (length, code) -> symbol, as a sorted list of (length, code, symbol).
    codes: Vec<(u8, u16, u8)>,
}

impl JpegHuffman {
    fn new(counts: &[u8], symbols: &[u8]) -> JpegHuffman {
        let mut codes = Vec::with_capacity(symbols.len());
        let (mut code, mut k) = (0u16, 0usize);
        for (i, &n) in counts.iter().enumerate() {
            for _ in 0..n {
                if let Some(&s) = symbols.get(k) {
                    codes.push((i as u8 + 1, code, s));
                }
                k += 1;
                code = code.wrapping_add(1);
            }
            code = code.wrapping_shl(1);
        }
        JpegHuffman { codes }
    }
}

struct JpegBits<'a> {
    data: &'a [u8],
    at: usize,
    acc: u32,
    count: u32,
}

impl JpegBits<'_> {
    fn bit(&mut self) -> Result<u16, String> {
        if self.count == 0 {
            let byte = match self.data.get(self.at) {
                Some(&0xFF) if self.data.get(self.at + 1) == Some(&0) => {
                    self.at += 2;
                    0xFF
                }
                // A marker, or the end: the scan's data is over; read zeros.
                Some(&0xFF) | None => 0,
                Some(&b) => {
                    self.at += 1;
                    b
                }
            };
            self.acc = u32::from(byte);
            self.count = 8;
        }
        self.count -= 1;
        Ok(((self.acc >> self.count) & 1) as u16)
    }

    fn bits(&mut self, n: u8) -> Result<u16, String> {
        let mut v = 0u16;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Ok(v)
    }

    fn decode(&mut self, table: &JpegHuffman) -> Result<u8, String> {
        let mut code = 0u16;
        for len in 1..=16u8 {
            code = (code << 1) | self.bit()?;
            if let Some(&(_, _, s)) = table.codes.iter().find(|c| c.0 == len && c.1 == code) {
                return Ok(s);
            }
        }
        Err("a bad Huffman code".into())
    }

    /// A coefficient of `size` bits, sign-extended (T.81 F.2.2.1).
    fn receive(&mut self, size: u8) -> Result<i32, String> {
        if size == 0 {
            return Ok(0);
        }
        if size > 16 {
            return Err("a coefficient too large".into());
        }
        let v = i32::from(self.bits(size)?);
        Ok(if v < 1 << (size - 1) {
            v - (1 << size) + 1
        } else {
            v
        })
    }

    /// Skips to the next byte and past a restart marker.
    fn restart(&mut self) {
        self.count = 0;
        while self.at + 1 < self.data.len() {
            if self.data[self.at] == 0xFF && (0xD0..=0xD7).contains(&self.data[self.at + 1]) {
                self.at += 2;
                return;
            }
            self.at += 1;
        }
    }
}

struct Component {
    id: u8,
    h: usize,
    v: usize,
    quant: usize,
    dc: usize,
    ac: usize,
    pred: i32,
    /// Its samples, (blocks across * 8) by (blocks down * 8).
    samples: Vec<u8>,
    width: usize,
}

fn decode_jpeg(bytes: &[u8]) -> Result<Texture, String> {
    let mut quant = [[0u16; 64]; 4];
    let mut dc_tables: [JpegHuffman; 4] = Default::default();
    let mut ac_tables: [JpegHuffman; 4] = Default::default();
    let mut comps: Vec<Component> = Vec::new();
    let (mut width, mut height) = (0usize, 0usize);
    let mut restart = 0usize;
    let mut adobe_transform: Option<u8> = None;
    let mut at = 2;
    let mut done = false;
    while !done {
        while bytes.get(at) == Some(&0xFF) && bytes.get(at + 1) == Some(&0xFF) {
            at += 1;
        }
        if bytes.get(at) != Some(&0xFF) {
            return Err("a marker was expected".into());
        }
        let marker = *bytes.get(at + 1).ok_or("the file ends early")?;
        at += 2;
        if marker == 0xD9 {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        let len = usize::from(u16::from_be_bytes([
            *bytes.get(at).ok_or("the file ends early")?,
            *bytes.get(at + 1).ok_or("the file ends early")?,
        ]));
        let body = bytes
            .get(at + 2..at + len)
            .ok_or("a segment runs past the end")?;
        match marker {
            0xDB => {
                let mut i = 0;
                while i < body.len() {
                    let (precision, id) = (body[i] >> 4, usize::from(body[i] & 15));
                    i += 1;
                    let table = quant.get_mut(id).ok_or("a bad quantisation table")?;
                    for z in ZIGZAG {
                        let q = if precision == 0 {
                            i += 1;
                            u16::from(*body.get(i - 1).ok_or("a short table")?)
                        } else {
                            i += 2;
                            u16::from_be_bytes([
                                *body.get(i - 2).ok_or("a short table")?,
                                *body.get(i - 1).ok_or("a short table")?,
                            ])
                        };
                        table[z] = q;
                    }
                }
            }
            0xC4 => {
                let mut i = 0;
                while i + 17 <= body.len() {
                    let (class, id) = (body[i] >> 4, usize::from(body[i] & 15));
                    let counts = &body[i + 1..i + 17];
                    let n: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    let symbols = body.get(i + 17..i + 17 + n).ok_or("a short table")?;
                    let table = JpegHuffman::new(counts, symbols);
                    match (class, id) {
                        (0, 0..=3) => dc_tables[id] = table,
                        (1, 0..=3) => ac_tables[id] = table,
                        _ => return Err("a bad Huffman table".into()),
                    }
                    i += 17 + n;
                }
            }
            0xC0 | 0xC1 => {
                if body.first() != Some(&8) {
                    return Err("only 8-bit samples are read".into());
                }
                height = usize::from(u16::from_be_bytes([body[1], body[2]]));
                width = usize::from(u16::from_be_bytes([body[3], body[4]]));
                check_size(width, height)?;
                let n = usize::from(body[5]);
                if n != 1 && n != 3 {
                    return Err(format!("{n} components (only grey and YCbCr are read)"));
                }
                for c in 0..n {
                    let d = body
                        .get(6 + c * 3..9 + c * 3)
                        .ok_or("a short frame header")?;
                    let (h, v) = (usize::from(d[1] >> 4), usize::from(d[1] & 15));
                    if !(1..=4).contains(&h) || !(1..=4).contains(&v) || d[2] > 3 {
                        return Err("a bad component".into());
                    }
                    comps.push(Component {
                        id: d[0],
                        h,
                        v,
                        quant: usize::from(d[2]),
                        dc: 0,
                        ac: 0,
                        pred: 0,
                        samples: Vec::new(),
                        width: 0,
                    });
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                return Err("progressive, lossless and arithmetic-coded JPEGs are not read".into());
            }
            0xDD => restart = usize::from(u16::from_be_bytes([body[0], body[1]])),
            0xEE if body.starts_with(b"Adobe") && body.len() >= 12 => {
                adobe_transform = Some(body[11]);
            }
            0xDA => {
                if comps.is_empty() {
                    return Err("a scan before the frame header".into());
                }
                let n = usize::from(body[0]);
                if n != comps.len() {
                    return Err("only interleaved scans of every component are read".into());
                }
                for k in 0..n {
                    let (id, tables) = (body[1 + k * 2], body[2 + k * 2]);
                    let c = comps
                        .iter_mut()
                        .find(|c| c.id == id)
                        .ok_or("a scan of no component")?;
                    c.dc = usize::from(tables >> 4) & 3;
                    c.ac = usize::from(tables & 15) & 3;
                }
                at += len;
                let used = scan(
                    &bytes[at..],
                    &mut comps,
                    width,
                    height,
                    restart,
                    &quant,
                    &dc_tables,
                    &ac_tables,
                )?;
                at += used;
                done = true;
                continue;
            }
            _ => {}
        }
        at += len;
    }
    if comps.is_empty() || comps[0].samples.is_empty() {
        return Err("no image data".into());
    }
    let hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
    // A component's value at pixel (x, y): a subsampled one interpolated
    // between its sample centres (bilinear, clamped at the image's edges).
    let sample = |c: &Component, x: usize, y: usize| -> f64 {
        if c.h == hmax && c.v == vmax {
            return f64::from(c.samples[y * c.width + x]);
        }
        let (cw, ch) = (
            (width * c.h).div_ceil(hmax).max(1),
            (height * c.v).div_ceil(vmax).max(1),
        );
        let at = |p: usize, n: usize, max: usize, size: usize| {
            let f = ((p as f64 + 0.5) * n as f64 / max as f64 - 0.5).clamp(0.0, (size - 1) as f64);
            let i = (f.floor() as usize).min(size - 1);
            (i, (i + 1).min(size - 1), f - i as f64)
        };
        let (x0, x1, fx) = at(x, c.h, hmax, cw);
        let (y0, y1, fy) = at(y, c.v, vmax, ch);
        let s = |x: usize, y: usize| f64::from(c.samples[y * c.width + x]);
        let top = s(x0, y0) * (1.0 - fx) + s(x1, y0) * fx;
        let bottom = s(x0, y1) * (1.0 - fx) + s(x1, y1) * fx;
        top * (1.0 - fy) + bottom * fy
    };
    let mut pixels = Vec::with_capacity(width * height);
    let rgb = comps.len() == 3 && adobe_transform != Some(0);
    for y in 0..height {
        for x in 0..width {
            let px = if comps.len() == 1 {
                let g = sample(&comps[0], x, y) as u8;
                [g, g, g, 255]
            } else {
                let (a, b, c) = (
                    sample(&comps[0], x, y),
                    sample(&comps[1], x, y),
                    sample(&comps[2], x, y),
                );
                if rgb {
                    let to = |v: f64| v.round().clamp(0.0, 255.0) as u8;
                    let (cb, cr) = (b - 128.0, c - 128.0);
                    [
                        to(a + 1.402 * cr),
                        to(a - 0.344_136 * cb - 0.714_136 * cr),
                        to(a + 1.772 * cb),
                        255,
                    ]
                } else {
                    [a as u8, b as u8, c as u8, 255]
                }
            };
            pixels.push(px);
        }
    }
    Ok(Texture {
        width,
        height,
        pixels,
    })
}

/// Decodes one interleaved scan into each component's samples; returns the
/// bytes it used.
#[allow(clippy::too_many_arguments)]
fn scan(
    data: &[u8],
    comps: &mut [Component],
    width: usize,
    height: usize,
    restart: usize,
    quant: &[[u16; 64]; 4],
    dc: &[JpegHuffman; 4],
    ac: &[JpegHuffman; 4],
) -> Result<usize, String> {
    let hmax = comps.iter().map(|c| c.h).max().unwrap_or(1);
    let vmax = comps.iter().map(|c| c.v).max().unwrap_or(1);
    let single = comps.len() == 1;
    // A single-component scan is not interleaved: its units are blocks.
    let (mcux, mcuy) = if single {
        (width.div_ceil(8), height.div_ceil(8))
    } else {
        (width.div_ceil(8 * hmax), height.div_ceil(8 * vmax))
    };
    for c in comps.iter_mut() {
        let (bw, bh) = if single {
            (mcux, mcuy)
        } else {
            (mcux * c.h, mcuy * c.v)
        };
        c.width = bw * 8;
        c.samples = vec![0; bw * 8 * bh * 8];
        c.pred = 0;
    }
    let mut bits = JpegBits {
        data,
        at: 0,
        acc: 0,
        count: 0,
    };
    let mut block = [0i32; 64];
    let mut out = [0u8; 64];
    let mut units = 0usize;
    for my in 0..mcuy {
        for mx in 0..mcux {
            if restart > 0 && units > 0 && units.is_multiple_of(restart) {
                bits.restart();
                for c in comps.iter_mut() {
                    c.pred = 0;
                }
            }
            units += 1;
            for c in comps.iter_mut() {
                let (bh, bv) = if single { (1, 1) } else { (c.h, c.v) };
                for by in 0..bv {
                    for bx in 0..bh {
                        block.fill(0);
                        let t = bits.decode(&dc[c.dc])?;
                        c.pred += bits.receive(t)?;
                        let q = &quant[c.quant];
                        block[0] = c.pred * i32::from(q[0]);
                        let mut k = 1;
                        while k < 64 {
                            let rs = bits.decode(&ac[c.ac])?;
                            let (run, size) = (usize::from(rs >> 4), rs & 15);
                            if size == 0 {
                                if run == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += run;
                            if k > 63 {
                                return Err("coefficients past the block".into());
                            }
                            block[ZIGZAG[k]] = bits.receive(size)? * i32::from(q[ZIGZAG[k]]);
                            k += 1;
                        }
                        idct(&block, &mut out);
                        let (x0, y0) = ((mx * bh + bx) * 8, (my * bv + by) * 8);
                        for y in 0..8 {
                            let row = (y0 + y) * c.width + x0;
                            c.samples[row..row + 8].copy_from_slice(&out[y * 8..y * 8 + 8]);
                        }
                    }
                }
            }
        }
    }
    Ok(bits.at)
}

/// The inverse DCT of a dequantised block (T.81 A.3.3), level-shifted to 0..255.
fn idct(block: &[i32; 64], out: &mut [u8; 64]) {
    let mut table = [[0.0f64; 8]; 8];
    for (x, row) in table.iter_mut().enumerate() {
        for (u, t) in row.iter_mut().enumerate() {
            let cu = if u == 0 {
                std::f64::consts::FRAC_1_SQRT_2
            } else {
                1.0
            };
            *t = cu * (((2 * x + 1) as f64 * u as f64 * std::f64::consts::PI) / 16.0).cos();
        }
    }
    let mut tmp = [0.0f64; 64];
    for y in 0..8 {
        for x in 0..8 {
            let mut s = 0.0;
            for u in 0..8 {
                s += table[x][u] * f64::from(block[y * 8 + u]);
            }
            tmp[y * 8 + x] = s / 2.0;
        }
    }
    for x in 0..8 {
        for y in 0..8 {
            let mut s = 0.0;
            for v in 0..8 {
                s += table[y][v] * tmp[v * 8 + x];
            }
            out[y * 8 + x] = (s / 2.0 + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inflates_stored_fixed_and_dynamic_blocks() {
        // A stored block: "hi".
        assert_eq!(
            inflate(&[1, 2, 0, 0xFD, 0xFF, b'h', b'i'], 10).unwrap(),
            b"hi"
        );
        // zlib.compress(b"aaaaaaaaaa") (fixed codes and a back reference).
        let z = [
            0x78, 0x9c, 0x4b, 0x4c, 0x84, 0x01, 0x00, 0x14, 0xe1, 0x03, 0xcb,
        ];
        assert_eq!(zlib_inflate(&z, 100).unwrap(), b"aaaaaaaaaa");
        assert!(zlib_inflate(&z, 5).is_err(), "the limit holds");
    }

    #[test]
    fn decodes_the_conformance_textures() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../conformance/unreal/import/assets/"
        );
        let png = Texture::decode(&std::fs::read(format!("{dir}quads.png")).unwrap()).unwrap();
        assert_eq!((png.width, png.height), (4, 4));
        assert_eq!(png.texel(0, 0), [255, 0, 0, 255]);
        assert_eq!(png.texel(3, 0), [0, 255, 0, 255]);
        assert_eq!(png.texel(0, 3), [0, 0, 255, 255]);
        assert_eq!(png.texel(3, 3), [255, 255, 255, 255]);
        assert_eq!(png.sample(0.9, 0.1), [0, 255, 0, 255]);
        assert_eq!(png.sample(1.9, -0.9), [0, 255, 0, 255], "wraps");
        // A 16x16 gradient (x * 16 red, y * 16 green, 128 blue) saved as a
        // 4:2:0 JPEG by macOS `sips`, against `sips`'s own decoding of it.
        let jpg = Texture::decode(&std::fs::read(format!("{dir}grad.jpg")).unwrap()).unwrap();
        let reference = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/testdata/grad_decoded_by_sips.png"
        );
        let want = Texture::decode(&std::fs::read(reference).unwrap()).unwrap();
        assert_eq!((jpg.width, jpg.height), (16, 16));
        for (i, (a, b)) in jpg.pixels.iter().zip(&want.pixels).enumerate() {
            for k in 0..3 {
                let d = (i32::from(a[k]) - i32::from(b[k])).abs();
                assert!(d <= 2, "pixel {i}: {a:?}, sips {b:?}");
            }
        }
    }

    #[test]
    fn rejects_what_it_does_not_read() {
        assert!(Texture::decode(b"GIF89a").is_err());
        assert!(Texture::decode(b"\x89PNG\r\n\x1a\n").is_err());
        assert!(Texture::decode(&[0xFF, 0xD8, 0xFF, 0xC2, 0, 2]).is_err());
    }
}
