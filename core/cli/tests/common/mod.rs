//! Test-only decoders for what the binary writes: PNG and APNG (8-bit RGB,
//! no interlace) and GIF89a with one global table. They are written apart
//! from the encoders in `src/` (the GIF LZW decoder follows the decoder side
//! of the format, whose code width lags the encoder's by one entry), so a
//! bug shared by an encoder and its decoder is unlikely.
#![allow(dead_code)]

use std::io::Read as _;
use std::path::Path;

use sha2::{Digest, Sha256};

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A decoded image or animation.
#[derive(Debug)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    /// Packed RGB, one entry per frame.
    pub frames: Vec<Vec<u8>>,
    /// The APNG plays forever (`acTL` plays 0), or the GIF has a NETSCAPE2.0
    /// block with loop count 0.
    pub loops: bool,
    /// Each frame's delay as (numerator, denominator) seconds: an APNG
    /// `fcTL` as stored (a zero denominator read as 100), a GIF graphics
    /// control block as (hundredths, 100). Empty for a still PNG.
    pub delays: Vec<(u16, u16)>,
    /// The GIF's global colour table; `None` for PNG.
    pub table: Option<Vec<[u8; 3]>>,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Decodes `path` as GIF if its name ends in `.gif` (any case, including a
/// file named `.gif`), else as PNG: the binary's `name_wants_gif` rule.
pub fn decode(path: &Path) -> Result<Decoded, String> {
    let bytes = std::fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let is_gif = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(".gif"));
    let decoded = if is_gif {
        decode_gif(&bytes)
    } else {
        decode_png(&bytes)
    };
    decoded.map_err(|err| format!("{}: {err}", path.display()))
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes(bytes[..4].try_into().unwrap())
}

fn be16(bytes: &[u8]) -> u16 {
    u16::from_be_bytes(bytes[..2].try_into().unwrap())
}

/// The chunks after the signature, as (tag, body), with every CRC checked
/// and `IEND` required.
/// A chunk's tag and body.
type Chunk<'a> = ([u8; 4], &'a [u8]);

fn chunks(data: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    if !data.starts_with(PNG_SIGNATURE) {
        return Err("not a PNG file".into());
    }
    let mut pos = PNG_SIGNATURE.len();
    let mut out = Vec::new();
    while pos + 12 <= data.len() {
        let length = be32(&data[pos..]) as usize;
        let end = pos + 12 + length;
        if end > data.len() {
            break;
        }
        let tag: [u8; 4] = data[pos + 4..pos + 8].try_into().unwrap();
        let body = &data[pos + 8..pos + 8 + length];
        let mut crc = crc32fast::Hasher::new();
        crc.update(&tag);
        crc.update(body);
        if crc.finalize() != be32(&data[pos + 8 + length..]) {
            return Err(format!("bad CRC in {}", String::from_utf8_lossy(&tag)));
        }
        out.push((tag, body));
        pos = end;
        if &tag == b"IEND" {
            return Ok(out);
        }
    }
    Err("missing IEND".into())
}

/// Collects an image's compressed frames chunk by chunk. Frame 0 is the
/// `IDAT` image, which in an APNG must be the first animation frame.
#[derive(Default)]
struct FrameReader {
    header: Option<(u32, u32, [u8; 5])>,
    frame_count: Option<u32>,
    loops: bool,
    delays: Vec<(u16, u16)>,
    sequence: u32,
    controls: u32,
    frames: Vec<Vec<u8>>,
}

impl FrameReader {
    fn add(&mut self, tag: &[u8; 4], body: &[u8]) -> Result<(), String> {
        // The fixed sizes of the chunks whose fields are read below.
        let minimum = match tag {
            b"IHDR" => 13,
            b"acTL" => 8,
            b"fcTL" => 26,
            b"fdAT" => 4,
            _ => 0,
        };
        if body.len() < minimum {
            return Err(format!("{} is too short", String::from_utf8_lossy(tag)));
        }
        match tag {
            b"IHDR" => {
                if body.len() != 13 {
                    return Err("IHDR has the wrong length".into());
                }
                self.header = Some((
                    be32(body),
                    be32(&body[4..]),
                    body[8..13].try_into().unwrap(),
                ));
            }
            b"acTL" => {
                self.frame_count = Some(be32(body));
                self.loops = be32(&body[4..]) == 0;
            }
            b"IDAT" => {
                if self.frame_count.is_some() && self.controls != 1 {
                    return Err("the APNG's IDAT image is not its first frame".into());
                }
                self.frames[0].extend_from_slice(body);
            }
            b"fcTL" | b"fdAT" => self.animation_chunk(tag, body)?,
            _ => {}
        }
        Ok(())
    }

    fn animation_chunk(&mut self, tag: &[u8; 4], body: &[u8]) -> Result<(), String> {
        let name = String::from_utf8_lossy(tag);
        if self.frame_count.is_none() {
            return Err(format!("{name} without acTL"));
        }
        if be32(body) != self.sequence {
            return Err(format!("{name} out of sequence"));
        }
        self.sequence += 1;
        if tag == b"fdAT" {
            self.frame_data(&body[4..])
        } else {
            self.frame_control(body)
        }
    }

    /// An `fdAT` chunk's data (after its sequence number), appended to the
    /// frame its `fcTL` started.
    fn frame_data(&mut self, data: &[u8]) -> Result<(), String> {
        if self.controls < 2 {
            return Err("fdAT outside a frame after the first".into());
        }
        self.frames.last_mut().unwrap().extend_from_slice(data);
        Ok(())
    }

    /// An `fcTL` chunk: the frame must cover the whole canvas; its delay is
    /// kept, and every frame after the first gets its own data.
    fn frame_control(&mut self, body: &[u8]) -> Result<(), String> {
        let (width, height, _) = self.header.ok_or("fcTL before IHDR")?;
        let placement = (
            be32(&body[4..]),
            be32(&body[8..]),
            be32(&body[12..]),
            be32(&body[16..]),
        );
        if placement != (width, height, 0, 0) {
            return Err("an APNG frame does not cover the canvas".into());
        }
        let denominator = match be16(&body[22..]) {
            0 => 100,
            stored => stored,
        };
        self.delays.push((be16(&body[20..]), denominator));
        self.controls += 1;
        if self.controls > 1 {
            self.frames.push(Vec::new());
        }
        Ok(())
    }
}

/// Decodes a PNG or APNG; see `Decoded`.
pub fn decode_png(data: &[u8]) -> Result<Decoded, String> {
    let mut reader = FrameReader {
        frames: vec![Vec::new()],
        ..FrameReader::default()
    };
    for (tag, body) in chunks(data)? {
        reader.add(&tag, body)?;
    }
    let (width, height, rest) = reader.header.ok_or("missing IHDR")?;
    if rest != [8, 2, 0, 0, 0] {
        return Err(format!(
            "expected 8-bit RGB without interlace, got {rest:?}"
        ));
    }
    if let Some(count) = reader.frame_count {
        if reader.controls == 0 {
            return Err("acTL without fcTL".into());
        }
        if count as usize != reader.frames.len() {
            return Err(format!(
                "acTL announces {count} frames, found {}",
                reader.frames.len()
            ));
        }
    }
    if reader.frames.iter().any(Vec::is_empty) {
        return Err("a frame has no image data".into());
    }
    let stride = width as usize * 3;
    let frames = reader
        .frames
        .iter()
        .map(|compressed| {
            let mut raw = Vec::new();
            flate2::read::ZlibDecoder::new(&compressed[..])
                .read_to_end(&mut raw)
                .map_err(|err| format!("inflate: {err}"))?;
            if raw.len() != height as usize * (stride + 1) {
                return Err("image data has the wrong length".to_string());
            }
            unfilter(&raw, stride)
        })
        .collect::<Result<_, _>>()?;
    Ok(Decoded {
        width,
        height,
        frames,
        loops: reader.loops,
        delays: reader.delays,
        table: None,
    })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Undoes each scanline's filter (PNG specification, section 9).
fn unfilter(raw: &[u8], stride: usize) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::with_capacity(raw.len());
    let mut prior = vec![0u8; stride];
    for line in raw.chunks(stride + 1) {
        let kind = line[0];
        let mut row = line[1..].to_vec();
        for i in 0..stride {
            let left = if i >= 3 { row[i - 3] } else { 0 };
            let corner = if i >= 3 { prior[i - 3] } else { 0 };
            let up = prior[i];
            let predicted = match kind {
                0 => 0,
                1 => left,
                2 => up,
                3 => ((u16::from(left) + u16::from(up)) / 2) as u8,
                4 => paeth(left, up, corner),
                _ => return Err(format!("unknown filter type {kind}")),
            };
            row[i] = row[i].wrapping_add(predicted);
        }
        out.extend_from_slice(&row);
        prior = row;
    }
    Ok(out)
}

const LZW_CLEAR: usize = 256;
const LZW_END: usize = 257;
/// Codes are at most 12 bits wide, so the table holds at most 4096 entries.
const LZW_MAX_ENTRIES: usize = 4096;

/// Reads variable-width codes packed least significant bit first.
struct CodeReader<'a> {
    data: &'a [u8],
    pos: usize,
    buffer: u32,
    bits: u32,
}

impl CodeReader<'_> {
    fn next(&mut self, width: u32) -> Result<usize, String> {
        while self.bits < width {
            let byte = *self
                .data
                .get(self.pos)
                .ok_or("LZW data ends without an end code")?;
            self.buffer |= u32::from(byte) << self.bits;
            self.pos += 1;
            self.bits += 8;
        }
        let code = (self.buffer & ((1 << width) - 1)) as usize;
        self.buffer >>= width;
        self.bits -= width;
        Ok(code)
    }
}

/// The decoder's string table and code width. The width grows when the
/// table fills it, one entry later than the encoder's.
struct LzwTable {
    entries: Vec<Vec<u8>>,
    width: u32,
}

impl LzwTable {
    /// The 256 single bytes, then empty entries for the clear and end codes.
    fn new() -> Self {
        let entries = (0..=255u8)
            .map(|i| vec![i])
            .chain([Vec::new(), Vec::new()])
            .collect();
        LzwTable { entries, width: 9 }
    }

    /// The string `code` stands for: a table entry, or for the entry the
    /// encoder is adding with this very code, `previous` plus its own first
    /// byte.
    fn entry(&self, previous: Option<&Vec<u8>>, code: usize) -> Result<Vec<u8>, String> {
        if let Some(entry) = self.entries.get(code) {
            return Ok(entry.clone());
        }
        match previous {
            Some(prev) if code == self.entries.len() => {
                let mut entry = prev.clone();
                entry.push(prev[0]);
                Ok(entry)
            }
            _ => Err(format!("LZW code {code} is not in the table")),
        }
    }

    /// Adds `previous` plus `first` unless the table is full.
    fn add(&mut self, mut previous: Vec<u8>, first: u8) {
        if self.entries.len() >= LZW_MAX_ENTRIES {
            return;
        }
        previous.push(first);
        self.entries.push(previous);
        if self.entries.len() == 1 << self.width && self.width < 12 {
            self.width += 1;
        }
    }
}

/// Decodes GIF LZW data with minimum code size 8 into colour indices.
fn lzw_decode(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut reader = CodeReader {
        data,
        pos: 0,
        buffer: 0,
        bits: 0,
    };
    let mut table = LzwTable::new();
    let mut previous: Option<Vec<u8>> = None;
    let mut out = Vec::new();
    loop {
        match reader.next(table.width)? {
            LZW_CLEAR => {
                table = LzwTable::new();
                previous = None;
            }
            LZW_END => return Ok(out),
            code => {
                let entry = table.entry(previous.as_ref(), code)?;
                if let Some(prev) = previous.take() {
                    table.add(prev, entry[0]);
                }
                out.extend_from_slice(&entry);
                previous = Some(entry);
            }
        }
    }
}

/// The data sub-blocks starting at `pos`, joined, and the position after them.
fn sub_blocks(data: &[u8], mut pos: usize) -> Result<(Vec<u8>, usize), String> {
    let mut joined = Vec::new();
    loop {
        let size = usize::from(*data.get(pos).ok_or("GIF ends inside a block")?);
        if size == 0 {
            return Ok((joined, pos + 1));
        }
        joined.extend_from_slice(
            data.get(pos + 1..pos + 1 + size)
                .ok_or("GIF ends inside a block")?,
        );
        pos += 1 + size;
    }
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes(bytes[..2].try_into().unwrap())
}

/// The end of the header and global colour table.
const GIF_TABLE_END: usize = 13 + 768;

/// A GIF's logical screen size and global colour table.
struct GifHeader {
    width: u16,
    height: u16,
    table: Vec<[u8; 3]>,
}

fn gif_header(data: &[u8]) -> Result<GifHeader, String> {
    if data.len() < GIF_TABLE_END || &data[..6] != b"GIF89a" {
        return Err("not a GIF89a file".into());
    }
    if data[10] != 0xF7 {
        return Err("expected a global table of 256 colours".into());
    }
    Ok(GifHeader {
        width: le16(&data[6..]),
        height: le16(&data[8..]),
        table: data[13..GIF_TABLE_END]
            .chunks(3)
            .map(|c| [c[0], c[1], c[2]])
            .collect(),
    })
}

/// Reads the extension at `pos` (a frame delay or the NETSCAPE2.0 loop
/// block; others are skipped) and returns the position after it.
fn gif_extension(data: &[u8], pos: usize, decoded: &mut Decoded) -> Result<usize, String> {
    let label = *data.get(pos + 1).ok_or("GIF ends inside an extension")?;
    let (payload, next) = sub_blocks(data, pos + 2)?;
    match label {
        0xF9 if payload.len() >= 3 => decoded.delays.push((le16(&payload[1..]), 100)),
        0xFF if payload.starts_with(b"NETSCAPE2.0") => {
            decoded.loops = payload.get(11..14) == Some(&[1, 0, 0]);
        }
        _ => {}
    }
    Ok(next)
}

/// The image descriptor places the frame at the origin with the canvas
/// size, without a local table or interlacing.
fn full_canvas(descriptor: &[u8], header: &GifHeader) -> bool {
    let geometry = [
        le16(descriptor),
        le16(&descriptor[2..]),
        le16(&descriptor[4..]),
        le16(&descriptor[6..]),
    ];
    geometry == [0, 0, header.width, header.height] && descriptor[8] & 0xC0 == 0
}

/// Decodes the image at `pos` into packed RGB and returns it with the
/// position after it.
fn gif_image(data: &[u8], pos: usize, header: &GifHeader) -> Result<(Vec<u8>, usize), String> {
    let descriptor = data
        .get(pos + 1..pos + 11)
        .ok_or("GIF ends inside an image")?;
    if !full_canvas(descriptor, header) {
        return Err("expected full-canvas GIF frames without a local table or interlace".into());
    }
    if descriptor[9] != 8 {
        return Err("expected LZW minimum code size 8".into());
    }
    let (packed, next) = sub_blocks(data, pos + 11)?;
    let indices = lzw_decode(&packed)?;
    if indices.len() != usize::from(header.width) * usize::from(header.height) {
        return Err("a GIF frame has the wrong number of pixels".into());
    }
    let frame = indices
        .iter()
        .flat_map(|&i| header.table[usize::from(i)])
        .collect();
    Ok((frame, next))
}

/// Decodes a GIF89a with a global table of 256 colours and full-canvas
/// frames without local tables or interlacing, as the binary writes them.
pub fn decode_gif(data: &[u8]) -> Result<Decoded, String> {
    let header = gif_header(data)?;
    let mut decoded = Decoded {
        width: u32::from(header.width),
        height: u32::from(header.height),
        frames: Vec::new(),
        loops: false,
        delays: Vec::new(),
        table: None,
    };
    let mut pos = GIF_TABLE_END;
    loop {
        pos = match data.get(pos) {
            Some(0x3B) => break,
            Some(0x21) => gif_extension(data, pos, &mut decoded)?,
            Some(0x2C) => {
                let (frame, next) = gif_image(data, pos, &header)?;
                decoded.frames.push(frame);
                next
            }
            Some(other) => return Err(format!("unexpected GIF block {other:#x}")),
            None => return Err("GIF ends without a trailer".into()),
        };
    }
    decoded.table = Some(header.table);
    Ok(decoded)
}
