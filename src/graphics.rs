use anyhow::{Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, ImageReader, RgbaImage};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read},
};

pub const MARKER: char = '\u{10eeee}';
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_PIXELS: u32 = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub id: u64,
    pub png: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Placement {
    pub id: u64,
    pub x: u16,
    pub y: u16,
    pub columns: u16,
    pub rows: u16,
    pub source_x: u32,
    pub source_y: u32,
    pub source_width: u32,
    pub source_height: u32,
}

pub enum Event {
    Text(Vec<u8>),
    Command(Vec<u8>),
}
#[derive(Default)]
enum DecodeState {
    #[default]
    Text,
    Escape,
    Apc {
        bytes: Vec<u8>,
        escape: bool,
        discard: bool,
    },
}
#[derive(Default)]
pub struct Decoder {
    state: DecodeState,
}
impl Decoder {
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Event> {
        let mut events = vec![];
        let mut text = vec![];
        for &b in bytes {
            match &mut self.state {
                DecodeState::Text if b == 27 => self.state = DecodeState::Escape,
                DecodeState::Text => text.push(b),
                DecodeState::Escape if b == b'_' => {
                    if !text.is_empty() {
                        events.push(Event::Text(std::mem::take(&mut text)));
                    }
                    self.state = DecodeState::Apc {
                        bytes: vec![],
                        escape: false,
                        discard: false,
                    };
                }
                DecodeState::Escape => {
                    text.push(27);
                    if b == 27 {
                        self.state = DecodeState::Escape;
                    } else {
                        text.push(b);
                        self.state = DecodeState::Text;
                    }
                }
                DecodeState::Apc {
                    bytes,
                    escape,
                    discard,
                } => {
                    if *escape && b == b'\\' {
                        if !*discard && bytes.first() == Some(&b'G') {
                            events.push(Event::Command(bytes[1..].to_vec()));
                        }
                        self.state = DecodeState::Text;
                    } else if b == 24 || b == 26 {
                        self.state = DecodeState::Text;
                    } else {
                        if *escape && !*discard {
                            bytes.push(27);
                        }
                        *escape = b == 27;
                        if !*escape && !*discard {
                            bytes.push(b);
                        }
                        if bytes.len() > 8192 {
                            bytes.clear();
                            *discard = true;
                        }
                    }
                }
            }
        }
        if !text.is_empty() {
            events.push(Event::Text(text));
        }
        events
    }
}

pub struct Bitmap {
    pub pixels: RgbaImage,
    pub png: String,
    pub columns: u16,
    pub rows: u16,
}
#[derive(Default)]
pub struct Images {
    pub assets: BTreeMap<u32, Bitmap>,
    pending: Option<(BTreeMap<char, String>, Vec<u8>)>,
    next: u32,
}
pub struct Outcome {
    pub place: Option<u32>,
    pub reply: Option<Vec<u8>>,
    pub advance: bool,
}
impl Images {
    pub fn command(&mut self, bytes: &[u8]) -> Outcome {
        let (header, payload) = bytes
            .iter()
            .position(|b| *b == b';')
            .map(|i| (&bytes[..i], &bytes[i + 1..]))
            .unwrap_or((bytes, &[]));
        let parsed = std::str::from_utf8(header).ok().and_then(|h| {
            h.split(',')
                .map(|p| {
                    let (k, v) = p.split_once('=')?;
                    if k.len() != 1 {
                        return None;
                    }
                    Some((k.chars().next()?, v.to_owned()))
                })
                .collect::<Option<BTreeMap<_, _>>>()
        });
        let Some(mut controls) = parsed else {
            return Outcome {
                place: None,
                reply: None,
                advance: false,
            };
        };
        if let Some((first, _)) = &self.pending {
            for (k, v) in first {
                controls.entry(*k).or_insert_with(|| v.clone());
            }
        }
        let id = number(&controls, 'i', 0);
        let quiet = number(&controls, 'q', 0);
        let advance = number(&controls, 'C', 0) == 0;
        let result = self.execute(&mut controls, payload);
        match result {
            Ok(place) => Outcome {
                place,
                advance,
                reply: if id > 0 && quiet == 0 && number(&controls, 'm', 0) == 0 {
                    Some(format!("\x1b_Gi={id};OK\x1b\\").into_bytes())
                } else {
                    None
                },
            },
            Err(error) => {
                self.pending = None;
                Outcome {
                    place: None,
                    advance: false,
                    reply: if id > 0 && quiet != 2 {
                        Some(format!("\x1b_Gi={id};EINVAL:{error}\x1b\\").into_bytes())
                    } else {
                        None
                    },
                }
            }
        }
    }
    fn execute(&mut self, c: &mut BTreeMap<char, String>, payload: &[u8]) -> Result<Option<u32>> {
        let action = c.get(&'a').map(String::as_str).unwrap_or("t");
        let requested = number(c, 'i', 0);
        if action == "d" {
            self.pending = None;
            ensure!(
                matches!(
                    c.get(&'d').map(String::as_str).unwrap_or("a"),
                    "a" | "A" | "i" | "I"
                ),
                "unsupported deletion"
            );
            if matches!(c.get(&'d').map(String::as_str), Some("i" | "I")) {
                self.assets.remove(&requested);
            } else {
                self.assets.clear();
            }
            return Ok(None);
        }
        ensure!(
            matches!(action, "q" | "t" | "T" | "p"),
            "unsupported action"
        );
        ensure!(
            !c.contains_key(&'U') && !c.contains_key(&'I') && !c.contains_key(&'e'),
            "unsupported placement or feature query"
        );
        ensure!(
            ['x', 'y', 'w', 'h', 'X', 'Y', 'p']
                .iter()
                .all(|k| number(c, *k, 0) == 0),
            "source cropping and named placements are unsupported"
        );
        if action == "p" {
            let bitmap = self
                .assets
                .get_mut(&requested)
                .ok_or_else(|| anyhow::anyhow!("unknown image"))?;
            bitmap.columns = number(c, 'c', u32::from(bitmap.columns)).clamp(1, 400) as u16;
            bitmap.rows = number(c, 'r', u32::from(bitmap.rows)).clamp(1, 120) as u16;
            return Ok(Some(requested));
        }
        ensure!(
            c.get(&'t').is_none_or(|t| t == "d"),
            "inline transfers only"
        );
        let mut data = self.pending.take().map(|(_, d)| d).unwrap_or_default();
        ensure!(
            data.len() + payload.len() <= MAX_BYTES * 2,
            "transfer limit"
        );
        data.extend(payload);
        if number(c, 'm', 0) == 1 {
            self.pending = Some((c.clone(), data));
            return Ok(None);
        }
        let mut data = STANDARD.decode(data)?;
        ensure!(data.len() <= MAX_BYTES, "transfer limit");
        if let Some(compression) = c.get(&'o') {
            ensure!(compression == "z", "unsupported compression");
            let mut out = vec![];
            flate2::read::ZlibDecoder::new(data.as_slice())
                .take((MAX_BYTES + 1) as u64)
                .read_to_end(&mut out)?;
            ensure!(out.len() <= MAX_BYTES, "decompression limit");
            data = out;
        }
        let format = number(c, 'f', 32);
        let pixels = if format == 100 {
            let mut reader = ImageReader::with_format(Cursor::new(&data), ImageFormat::Png);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(2048);
            limits.max_image_height = Some(2048);
            limits.max_alloc = Some(MAX_BYTES as u64 * 2);
            reader.limits(limits);
            reader.decode()?.to_rgba8()
        } else {
            ensure!(format == 24 || format == 32, "unsupported pixel format");
            let (w, h) = (number(c, 's', 0), number(c, 'v', 0));
            ensure!(
                w > 0
                    && h > 0
                    && w <= 2048
                    && h <= 2048
                    && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS),
                "pixel limit"
            );
            ensure!(
                data.len() == (w * h * (format / 8)) as usize,
                "invalid pixel length"
            );
            if format == 24 {
                image::RgbImage::from_raw(w, h, data)
                    .map(image::DynamicImage::ImageRgb8)
                    .unwrap()
                    .to_rgba8()
            } else {
                RgbaImage::from_raw(w, h, data).unwrap()
            }
        };
        ensure!(
            pixels.width().saturating_mul(pixels.height()) <= MAX_PIXELS,
            "pixel limit"
        );
        if action == "q" {
            return Ok(None);
        }
        ensure!(
            self.assets.len() < 8 || self.assets.contains_key(&requested),
            "image count limit"
        );
        let other: usize = self
            .assets
            .iter()
            .filter(|(id, _)| **id != requested)
            .map(|(_, b)| b.pixels.len())
            .sum();
        ensure!(other + pixels.len() <= MAX_BYTES, "image memory limit");
        self.next = self.next.saturating_add(1).max(1);
        while self.assets.contains_key(&self.next) {
            self.next = self
                .next
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("image ID limit"))?;
        }
        let id = if requested == 0 { self.next } else { requested };
        let columns = number(c, 'c', (pixels.width() / 8).max(1)).clamp(1, 400) as u16;
        let rows = number(c, 'r', (pixels.height() / 16).max(1)).clamp(1, 120) as u16;
        let mut png = Cursor::new(vec![]);
        pixels.write_to(&mut png, ImageFormat::Png)?;
        self.assets.insert(
            id,
            Bitmap {
                pixels,
                png: STANDARD.encode(png.into_inner()),
                columns,
                rows,
            },
        );
        Ok(if action == "T" { Some(id) } else { None })
    }
}
fn number(c: &BTreeMap<char, String>, k: char, default: u32) -> u32 {
    c.get(&k).and_then(|s| s.parse().ok()).unwrap_or(default)
}

pub fn marker(id: u32, x: u16, y: u16) -> String {
    format!("weave-image:{id}:{x}:{y}")
}
pub fn parse_marker(uri: &str) -> Option<(u32, u16, u16)> {
    let mut fields = uri.strip_prefix("weave-image:")?.split(':');
    Some((
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
        fields.next()?.parse().ok()?,
    ))
}

pub fn placements(
    cells: &[(usize, usize, u32, u16, u16)],
    rect: crate::layout::Rect,
    clip: crate::layout::Rect,
    window: u64,
    images: &Images,
) -> (Vec<Asset>, Vec<Placement>) {
    let mut runs: Vec<(u32, u16, u16, u16, u16, u16, u16)> = vec![];
    for &(row, col, id, sx, sy) in cells {
        let x = rect.x + col as i32;
        let y = rect.y + row as i32;
        if !clip.contains(x, y) {
            continue;
        }
        if let Some(last) = runs.last_mut() {
            if last.0 == id
                && last.2 == y as u16
                && last.1 + last.5 == x as u16
                && last.3 + last.5 == sx
                && last.4 == sy
            {
                last.5 += 1;
                continue;
            }
        }
        runs.push((id, x as u16, y as u16, sx, sy, 1, 1));
    }
    let mut merged: Vec<(u32, u16, u16, u16, u16, u16, u16)> = vec![];
    for run in runs {
        if let Some(last) = merged.iter_mut().rev().find(|last| {
            last.0 == run.0
                && last.1 == run.1
                && last.2 + last.6 == run.2
                && last.3 == run.3
                && last.4 + last.6 == run.4
                && last.5 == run.5
        }) {
            last.6 += 1;
        } else {
            merged.push(run);
        }
    }
    let mut assets = BTreeMap::new();
    let mut placed = vec![];
    for (id, x, y, sx, sy, columns, rows) in merged {
        let Some(bitmap) = images.assets.get(&id) else {
            continue;
        };
        let global = (window << 32) | u64::from(id);
        assets.entry(global).or_insert_with(|| Asset {
            id: global,
            png: bitmap.png.clone(),
        });
        let (w, h) = (bitmap.pixels.width(), bitmap.pixels.height());
        let px = (u32::from(sx) * w / u32::from(bitmap.columns)).min(w - 1);
        let py = (u32::from(sy) * h / u32::from(bitmap.rows)).min(h - 1);
        placed.push(Placement {
            id: global,
            x,
            y,
            columns,
            rows,
            source_x: px,
            source_y: py,
            source_width: (u32::from(sx + columns) * w / u32::from(bitmap.columns))
                .saturating_sub(px)
                .max(1)
                .min(w - px),
            source_height: (u32::from(sy + rows) * h / u32::from(bitmap.rows))
                .saturating_sub(py)
                .max(1)
                .min(h - py),
        });
    }
    (assets.into_values().collect(), placed)
}

pub fn show(args: &[String]) -> Result<()> {
    use std::io::Write;
    let mut args = args.to_vec();
    if args == ["--clear"] {
        let mut out = std::io::stdout().lock();
        out.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\")?;
        out.flush()?;
        return Ok(());
    }
    if args == ["--help"] {
        println!(
            "weave image PATH.png [--columns N] [--rows N]\nDisplay a PNG inside Weave or a Kitty-compatible terminal. Use --clear to delete images."
        );
        return Ok(());
    }
    let columns = crate::session::take_option(&mut args, "--columns")?
        .map(|s| s.parse::<u16>())
        .transpose()?;
    let rows = crate::session::take_option(&mut args, "--rows")?
        .map(|s| s.parse::<u16>())
        .transpose()?;
    ensure!(
        args.len() == 1,
        "usage: weave image PATH.png [--columns N] [--rows N]"
    );
    let mut data = vec![];
    std::fs::File::open(&args[0])?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= MAX_BYTES, "PNG file exceeds 4 MiB");
    let (w, h) =
        ImageReader::with_format(Cursor::new(&data), ImageFormat::Png).into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 2048 && h <= 2048 && w.saturating_mul(h) <= MAX_PIXELS,
        "image exceeds one megapixel"
    );
    let (cols, lines) = crossterm::terminal::size().unwrap_or((80, 24));
    let c = columns.unwrap_or(cols.saturating_sub(2).clamp(1, 80));
    let r = rows.unwrap_or(
        ((u32::from(c) * h / (w * 2)).clamp(1, 120) as u16).min(lines.saturating_sub(2).max(1)),
    );
    ensure!(
        (1..=400).contains(&c) && (1..=120).contains(&r),
        "image placement must be 1..400 columns and 1..120 rows"
    );
    let encoded = STANDARD.encode(data);
    let mut out = std::io::stdout().lock();
    let chunks = encoded.as_bytes().chunks(4096);
    let count = chunks.len();
    for (i, chunk) in chunks.enumerate() {
        if i == 0 {
            write!(
                out,
                "\x1b_Ga=T,f=100,t=d,c={c},r={r},q=2,m={};",
                u8::from(i + 1 < count)
            )?;
        } else {
            write!(out, "\x1b_Gm={},q=2;", u8::from(i + 1 < count))?;
        }
        out.write_all(chunk)?;
        out.write_all(b"\x1b\\")?;
    }
    out.write_all(b"\r\n")?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser_retains_split_commands_and_preserves_surrounding_text() {
        let mut parser = Decoder::default();
        let mut text = vec![];
        let mut commands = vec![];
        for b in b"hello\x1b[31m\x1b_Ga=T,f=24,s=1,v=1;AAAA\x1b\\world" {
            for event in parser.push(&[*b]) {
                match event {
                    Event::Text(t) => text.extend(t),
                    Event::Command(c) => commands.push(c),
                }
            }
        }
        assert_eq!(text, b"hello\x1b[31mworld");
        assert_eq!(commands, vec![b"a=T,f=24,s=1,v=1;AAAA".to_vec()]);
    }
    #[test]
    fn chunked_uploads_queries_deletes_and_limits() {
        let mut images = Images::default();
        assert!(
            images
                .command(b"a=q,i=2,f=24,s=1,v=1;AAAA")
                .reply
                .unwrap()
                .ends_with(b";OK\x1b\\")
        );
        assert!(images.assets.is_empty());
        assert!(
            images
                .command(b"a=T,i=7,f=24,s=1,v=1,c=4,r=2,m=1;AA")
                .place
                .is_none()
        );
        assert_eq!(images.command(b"m=0;AA").place, Some(7));
        assert_eq!(images.assets[&7].pixels.dimensions(), (1, 1));
        assert!(
            images
                .command(b"a=T,i=9,t=f,f=100;L2V0Yy9wYXNzd2Q=")
                .reply
                .unwrap()
                .windows(6)
                .any(|s| s == b"EINVAL")
        );
        assert!(
            images
                .command(b"a=T,i=9,s=4294967295,v=4294967295;")
                .place
                .is_none()
        );
        images.command(b"a=d,d=A");
        assert!(images.assets.is_empty());
    }
}
