//! GIF encoding: one global 256-colour table shared by every frame (240
//! samples along the palette plus 16 greys), pixels mapped to it once per
//! 5-bit colour cell, and a variable-width LZW code stream whose width grows
//! exactly when a decoder's does. The golden hashes pin the files byte for
//! byte.
//!
//! Like [`crate::png::Apng`], the encoder does no I/O: [`Gif`] returns the file
//! piece by piece. Every frame's blocks depend only on its pixels, so
//! [`Gif::frame`] can encode several frames at once on different threads,
//! and the caller writes them in order.

use std::sync::{Mutex, PoisonError};

use simulacra_engine::Palette;

/// The longest side a GIF can have: the format stores each side in 16 bits.
pub const GIF_MAX_SIDE: usize = 65_535;

/// Entries in the colour table, all of which index bytes can address.
const TABLE_SIZE: usize = 256;

/// The global colour table, exactly as many entries as the header declares.
type Table = [[u8; 3]; TABLE_SIZE];

/// Why a frame cannot be encoded.
#[derive(Debug, PartialEq, Eq)]
pub enum GifError {
    /// A side is zero or over [`GIF_MAX_SIDE`].
    BadSize,
    /// The pixel buffer does not hold `width * height * 3` bytes.
    WrongLength,
}

impl std::fmt::Display for GifError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadSize => write!(
                f,
                "GIF width and height must be between 1 and {GIF_MAX_SIDE} pixels"
            ),
            Self::WrongLength => f.write_str("pixel buffer must contain width * height * 3 bytes"),
        }
    }
}

/// The colour table: 240 palette samples, then 16 greys.
fn table(palette: &Palette) -> Table {
    let mut table: Vec<[u8; 3]> = (0..240)
        .map(|i| palette.color(f64::from(i) / 239.0))
        .collect();
    // Grey i is i * 255 / 15, which is the whole number 17 * i.
    table.extend((0..16u8).map(|i| [17 * i; 3]));
    table.try_into().expect("240 samples and 16 greys")
}

/// The entry closest in squared RGB distance, the lowest index on a tie.
fn nearest_entry(table: &[[u8; 3]], color: [u8; 3]) -> u8 {
    let distance = |entry: &[u8; 3]| -> i32 {
        (0..3)
            .map(|c| (i32::from(entry[c]) - i32::from(color[c])).pow(2))
            .sum()
    };
    let (mut best, mut best_distance) = (0, distance(&table[0]));
    for (index, entry) in table.iter().enumerate().skip(1) {
        let entry_distance = distance(entry);
        // Strictly less, so the first of equal distances wins, as in `min`.
        if entry_distance < best_distance {
            (best, best_distance) = (index, entry_distance);
        }
    }
    u8::try_from(best).expect("the table has 256 entries")
}

/// The 5-bit colour cell of an RGB colour, as one number below 2**15.
fn cell(color: [u8; 3]) -> usize {
    (usize::from(color[0] >> 3) << 10)
        | (usize::from(color[1] >> 3) << 5)
        | usize::from(color[2] >> 3)
}

/// Maps colours to table entries: a colour in the table keeps its (lowest)
/// entry; any other colour takes the entry nearest the centre of its 5-bit
/// cell, searched once per cell. The searched cells are cached
/// per thread, in [`Scratch`], so the table itself is shared read-only.
struct Colors {
    table: Box<Table>,
    /// Table colours that fall in each cell, with their lowest index.
    members: Vec<Vec<([u8; 3], u8)>>,
}

impl Colors {
    fn new(table: Table) -> Self {
        let mut members = vec![Vec::new(); 1 << 15];
        for (index, &color) in table.iter().enumerate() {
            let list: &mut Vec<([u8; 3], u8)> = &mut members[cell(color)];
            if !list.iter().any(|&(c, _)| c == color) {
                list.push((color, u8::try_from(index).expect("256 entries")));
            }
        }
        Self {
            table: Box::new(table),
            members,
        }
    }

    /// The entry for `color`; `cells` caches each cell's nearest entry once
    /// searched (see [`Scratch::cells`]).
    fn index(&self, cells: &mut [Option<u8>], color: [u8; 3]) -> u8 {
        let key = cell(color);
        if let Some(&(_, index)) = self.members[key].iter().find(|&&(c, _)| c == color) {
            return index;
        }
        *cells[key].get_or_insert_with(|| {
            let centre = color.map(|c| (c & !7) | 4);
            nearest_entry(&*self.table, centre)
        })
    }
}

/// The code width after the table reaches
/// `next_code` entries, at most 12 bits.
fn lzw_width(next_code: usize, width: u32) -> u32 {
    if next_code == 1 << width && width < 12 {
        width + 1
    } else {
        width
    }
}

/// Packs codes into bytes, least significant bit first.
#[derive(Default)]
struct BitWriter {
    out: Vec<u8>,
    buffer: u32,
    bits: u32,
}

impl BitWriter {
    fn put(&mut self, code: usize, width: u32) {
        self.buffer |= u32::try_from(code).expect("codes fit 12 bits") << self.bits;
        self.bits += width;
        while self.bits >= 8 {
            self.out.push(self.buffer as u8); // the low 8 bits
            self.buffer >>= 8;
            self.bits -= 8;
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push(self.buffer as u8); // the low 8 bits
        }
        self.out
    }
}

/// The LZW dictionary: `prefix << 8 | value` to code, as a dense table (0 is
/// empty, since codes start at 258) that a reset clears key by key.
struct Dictionary {
    codes: Vec<u16>,
    used: Vec<usize>,
}

impl Dictionary {
    fn new() -> Self {
        Self {
            codes: vec![0; 4097 << 8],
            used: Vec::with_capacity(4096),
        }
    }

    fn get(&self, key: usize) -> Option<usize> {
        let code = self.codes[key];
        (code != 0).then_some(usize::from(code))
    }

    fn insert(&mut self, key: usize, code: usize) {
        self.codes[key] = u16::try_from(code).expect("codes fit 13 bits");
        self.used.push(key);
    }

    fn clear(&mut self) {
        for key in self.used.drain(..) {
            self.codes[key] = 0;
        }
    }
}

/// GIF LZW with minimum code size 8: a clear code first and whenever the
/// table fills, an end code last, packed into bytes.
fn lzw(indices: &[u8], dictionary: &mut Dictionary) -> Vec<u8> {
    const CLEAR: usize = 256;
    const END: usize = 257;
    let mut out = BitWriter::default();
    let (mut next_code, mut width) = (258, 9);
    out.put(CLEAR, width);
    let Some((&first, rest)) = indices.split_first() else {
        out.put(END, width);
        return out.finish();
    };
    let mut prefix = usize::from(first);
    for &value in rest {
        let value = usize::from(value);
        let key = (prefix << 8) | value;
        if let Some(found) = dictionary.get(key) {
            prefix = found;
            continue;
        }
        out.put(prefix, width);
        dictionary.insert(key, next_code);
        // The decoder adds its entry one code after the encoder, so the code
        // width grows once next_code passes 2**width.
        width = lzw_width(next_code, width);
        next_code += 1;
        if next_code == 4097 {
            out.put(CLEAR, width);
            dictionary.clear();
            (next_code, width) = (258, 9);
        }
        prefix = value;
    }
    out.put(prefix, width);
    // The decoder adds one more entry here, which can widen the end code.
    width = lzw_width(next_code, width);
    out.put(END, width);
    dictionary.clear();
    out.finish()
}

/// One thread's working memory for encoding frames, kept between frames
/// because it is costly to build: the nearest entry of each 5-bit cell
/// searched so far (`None` until searched) and the LZW dictionary.
struct Scratch {
    cells: Vec<Option<u8>>,
    dictionary: Dictionary,
}

impl Scratch {
    fn new() -> Self {
        Self {
            cells: vec![None; 1 << 15],
            dictionary: Dictionary::new(),
        }
    }
}

/// The frame delay in hundredths of a second, rounded half to even and at
/// least 2 (viewers treat 0 and 1 as 10).
pub fn delay(fps: u16) -> u16 {
    let hundredths = (100.0 / f64::from(fps)).round_ties_even();
    // 100 / fps is at most 100, so the cast is exact.
    (hundredths as u16).max(2)
}

/// A GIF built frame by frame, laid out as `write_gif` writes it: the
/// screen descriptor with the global table, a looping block when there is
/// more than one frame, then per frame a graphics control block (the delay,
/// no disposal), an image descriptor for the whole canvas and LZW data in
/// 255-byte sub-blocks.
pub struct Gif {
    width: u16,
    height: u16,
    delay: u16,
    colors: Colors,
    /// Scratch memory not in use by a thread encoding a frame: at most one
    /// per frame ever encoded at the same time.
    scratch: Mutex<Vec<Scratch>>,
}

/// The bytes that begin the file: signature, screen descriptor, the global
/// table and, if `looping`, the NETSCAPE2.0 block.
fn header((width, height): (u16, u16), table: &Table, looping: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(13 + 3 * TABLE_SIZE + 19);
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&[0xF7, 0, 0]); // global table of 256 entries, 8 bits
    out.extend(table.iter().flatten());
    if looping {
        out.extend_from_slice(b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\x00\x00\x00");
    }
    out
}

impl Gif {
    /// Starts a GIF; returns it with the bytes that begin the file. `looping`
    /// adds the NETSCAPE2.0 block (the caller asks for it with more than one frame).
    pub fn new(
        (width, height): (usize, usize),
        palette: &Palette,
        fps: u16,
        looping: bool,
    ) -> Result<(Self, Vec<u8>), GifError> {
        let side = |v: usize| u16::try_from(v).ok().filter(|&v| v > 0);
        let (Some(w), Some(h)) = (side(width), side(height)) else {
            return Err(GifError::BadSize);
        };
        let table = table(palette);
        let out = header((w, h), &table, looping);
        let gif = Self {
            width: w,
            height: h,
            delay: delay(fps),
            colors: Colors::new(table),
            scratch: Mutex::new(Vec::new()),
        };
        Ok((gif, out))
    }

    /// Encodes a frame from packed RGB and returns its blocks. Frames can be
    /// encoded in any order and on several threads at once; the caller writes
    /// them to the file in order.
    pub fn frame(&self, rgb: &[u8]) -> Result<Vec<u8>, GifError> {
        let pixels = usize::from(self.width) * usize::from(self.height);
        if Some(rgb.len()) != pixels.checked_mul(3) {
            return Err(GifError::WrongLength);
        }
        // Nothing panics while the lock is held, so a poisoned lock still
        // holds whole scratch buffers.
        let pool = || self.scratch.lock().unwrap_or_else(PoisonError::into_inner);
        let mut scratch = pool().pop().unwrap_or_else(Scratch::new);
        let indices: Vec<u8> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|&pixel| self.colors.index(&mut scratch.cells, pixel))
            .collect();
        let data = lzw(&indices, &mut scratch.dictionary);
        pool().push(scratch);
        drop(indices);
        let mut out = Vec::with_capacity(data.len() + data.len() / 255 + 32);
        out.extend_from_slice(b"\x21\xF9\x04\x04"); // disposal 1: do not dispose
        out.extend_from_slice(&self.delay.to_le_bytes());
        out.extend_from_slice(&[0, 0]); // no transparent colour, block end
        out.push(0x2C);
        out.extend_from_slice(&[0; 4]); // left and top
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.height.to_le_bytes());
        out.extend_from_slice(&[0, 8]); // no local table; minimum code size 8
        for block in data.chunks(255) {
            out.push(u8::try_from(block.len()).expect("blocks hold at most 255 bytes"));
            out.extend_from_slice(block);
        }
        out.push(0);
        Ok(out)
    }

    /// The trailer that ends the file.
    pub fn finish(&self) -> Vec<u8> {
        vec![0x3B]
    }
}

#[cfg(test)]
mod tests {
    use super::{Colors, Dictionary, Gif, GifError, delay, lzw, nearest_entry, table};
    use simulacra_engine::Palette;

    fn deep() -> Palette {
        let stops = simulacra_engine::palette_stops("deep").unwrap().to_vec();
        Palette::new(stops).unwrap()
    }

    /// Reads codes packed least significant bit first.
    struct CodeReader<'a> {
        data: &'a [u8],
        position: usize,
        buffer: u32,
        bits: u32,
    }

    impl CodeReader<'_> {
        fn read(&mut self, width: u32) -> usize {
            while self.bits < width {
                self.buffer |= u32::from(self.data[self.position]) << self.bits;
                self.position += 1;
                self.bits += 8;
            }
            let code = (self.buffer & ((1 << width) - 1)) as usize;
            self.buffer >>= width;
            self.bits -= width;
            code
        }
    }

    /// The single bytes; codes 256 and 257 (clear, end) hold empty placeholders.
    fn fresh_table() -> Vec<Vec<u8>> {
        let mut table: Vec<Vec<u8>> = (0..=255u8).map(|i| vec![i]).collect();
        table.extend([vec![], vec![]]);
        table
    }

    /// The string `code` stands for. A code not yet in the table is the
    /// entry being added with it: `previous` plus its own first byte.
    fn decoded_entry(table: &[Vec<u8>], previous: Option<&Vec<u8>>, code: usize) -> Vec<u8> {
        table.get(code).cloned().unwrap_or_else(|| {
            let p = previous.unwrap();
            let mut entry = p.clone();
            entry.push(p[0]);
            entry
        })
    }

    /// The code width once the table has `len` entries: one bit more when
    /// the table fills the current width, up to 12.
    fn grown(width: u32, len: usize) -> u32 {
        if len == 1 << width && width < 12 {
            width + 1
        } else {
            width
        }
    }

    /// A straightforward LZW decoder, independent of the encoder.
    fn lzw_decode(data: &[u8]) -> Vec<u8> {
        let mut reader = CodeReader {
            data,
            position: 0,
            buffer: 0,
            bits: 0,
        };
        let (mut table, mut width, mut out) = (fresh_table(), 9, Vec::new());
        let mut previous: Option<Vec<u8>> = None;
        loop {
            match reader.read(width) {
                256 => (table, width, previous) = (fresh_table(), 9, None),
                257 => return out,
                code => {
                    let entry = decoded_entry(&table, previous.as_ref(), code);
                    if let Some(mut p) = previous.take() {
                        p.push(entry[0]);
                        table.push(p);
                        width = grown(width, table.len());
                    }
                    out.extend_from_slice(&entry);
                    previous = Some(entry);
                }
            }
        }
    }

    #[test]
    fn lzw_round_trips_across_table_resets() {
        let mut dictionary = Dictionary::new();
        // A pseudo-random stream long enough to fill the table several times,
        // then runs that grow long dictionary strings.
        let mut state = 12_345u32;
        let mut indices: Vec<u8> = (0..60_000)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (state >> 16) as u8
            })
            .collect();
        indices.extend(std::iter::repeat_n(7, 50_000));
        for data in [&indices[..], &indices[..1], &[], &[1, 1, 1, 1]] {
            assert_eq!(lzw_decode(&lzw(data, &mut dictionary)), data);
        }
    }

    #[test]
    fn lzw_emits_the_expected_codes() {
        // Clear (256), 1, 2, then 258 ("1 2") twice, and end (257), in 9 bits each.
        let mut dictionary = Dictionary::new();
        assert_eq!(
            lzw(&[1, 2, 1, 2, 1, 2], &mut dictionary),
            b"\x00\x03\x08\x10(0 "
        );
    }

    #[test]
    fn the_table_samples_the_palette_then_greys() {
        let table = table(&deep());
        assert_eq!(table.len(), 256);
        assert_eq!(table[0], [13, 19, 49]);
        assert_eq!(table[1], [13, 19, 49]);
        assert_eq!(table[120], [61, 90, 153]);
        assert_eq!(table[239], [168, 208, 230]);
        assert_eq!(&table[240..243], [[0; 3], [17; 3], [34; 3]]);
        assert_eq!(table[255], [255; 3]);
    }

    #[test]
    fn colours_map_to_table_entries() {
        let table = table(&deep());
        let colors = Colors::new(table);
        let mut cells = vec![None; 1 << 15];
        // A table colour keeps its own, lowest entry (entries 0 and 1 are
        // equal; black is only a grey); others take the entry nearest their
        // 5-bit cell's centre, here (204, 12, 92).
        let got = [
            [0, 0, 0],
            [13, 19, 49],
            [61, 90, 153],
            [200, 10, 90],
            [201, 12, 93],
        ]
        .map(|c| colors.index(&mut cells, c));
        assert_eq!(got, [240, 0, 120, 246, 246]);
        assert_eq!(nearest_entry(&table, [204, 12, 92]), 246);
        // Ties go to the lowest index.
        assert_eq!(
            nearest_entry(&[[0, 0, 0], [2, 0, 0], [2, 0, 0]], [1, 0, 0]),
            0
        );
        assert_eq!(
            nearest_entry(&[[9, 9, 9], [2, 0, 0], [0, 0, 0]], [1, 0, 0]),
            1
        );
    }

    #[test]
    fn delays_round_half_to_even_with_a_minimum() {
        let got: Vec<u16> = [1, 3, 8, 12, 24, 40, 50, 51, 65535].map(delay).to_vec();
        assert_eq!(got, [100, 33, 12, 8, 4, 2, 2, 2, 2]);
    }

    #[test]
    fn files_have_the_gif89a_block_layout() {
        let (gif, start) = Gif::new((2, 1), &deep(), 12, true).unwrap();
        assert_eq!(&start[..13], b"GIF89a\x02\x00\x01\x00\xF7\x00\x00");
        assert_eq!(start.len(), 13 + 768 + 19);
        assert!(start.ends_with(b"NETSCAPE2.0\x03\x01\x00\x00\x00"));
        let frame = gif.frame(&[0, 0, 0, 255, 255, 255]).unwrap();
        assert_eq!(&frame[..8], b"\x21\xF9\x04\x04\x08\x00\x00\x00");
        assert_eq!(
            &frame[8..19],
            b"\x2C\x00\x00\x00\x00\x02\x00\x01\x00\x00\x08"
        );
        let size = usize::from(frame[19]);
        assert_eq!(frame.len(), 19 + 1 + size + 1);
        assert_eq!(lzw_decode(&frame[20..20 + size]), [240, 255]);
        assert_eq!(gif.frame(&[0; 3]), Err(GifError::WrongLength));
        assert_eq!(gif.finish(), [0x3B]);
        let (_, still) = Gif::new((2, 1), &deep(), 12, false).unwrap();
        assert_eq!(still.len(), 13 + 768);
        assert!(matches!(
            Gif::new((65_536, 1), &deep(), 12, false),
            Err(GifError::BadSize)
        ));
        assert!(Gif::new((65_535, 1), &deep(), 12, false).is_ok());
    }

    #[test]
    fn frames_encoded_at_once_match_frames_encoded_in_turn() {
        // Frames of varied colours, so cells are searched and the dictionary
        // fills, encoded on four threads that share one encoder.
        let frames: Vec<Vec<u8>> = (0..8u32)
            .map(|f| {
                (0..64 * 48 * 3)
                    .map(|i: u32| (i.wrapping_mul(2_654_435_761) >> (f % 7 + 3)) as u8)
                    .collect()
            })
            .collect();
        let alone: Vec<Vec<u8>> = {
            let (gif, _) = Gif::new((64, 48), &deep(), 12, true).unwrap();
            frames.iter().map(|rgb| gif.frame(rgb).unwrap()).collect()
        };
        let (gif, _) = Gif::new((64, 48), &deep(), 12, true).unwrap();
        let together: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let handles: Vec<_> = frames
                .chunks(2)
                .map(|pair| {
                    scope.spawn(|| {
                        pair.iter()
                            .rev()
                            .map(|rgb| gif.frame(rgb).unwrap())
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().unwrap().into_iter().rev())
                .collect()
        });
        assert_eq!(together, alone);
        assert!(gif.scratch.lock().unwrap().len() <= 4);
    }
}
