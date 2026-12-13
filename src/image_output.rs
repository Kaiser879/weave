use crate::{
    graphics::{Asset, Placement},
    wire::Grid,
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, io::Write};

pub struct ImageOutput {
    enabled: bool,
    cached: BTreeMap<u64, (u32, String)>,
    next: u32,
}
impl ImageOutput {
    pub fn new() -> Self {
        let enabled = match std::env::var("WEAVE_GRAPHICS").as_deref() {
            Ok("kitty") => true,
            Ok("cells") => false,
            _ => {
                std::env::var_os("KITTY_WINDOW_ID").is_some()
                    || std::env::var("TERM").is_ok_and(|t| t == "xterm-kitty")
            }
        };
        Self {
            enabled: enabled && std::env::var_os("TMUX").is_none(),
            cached: BTreeMap::new(),
            next: 0x70000000 | ((std::process::id() & 0xffff) << 8),
        }
    }
    pub fn native(&self) -> bool {
        self.enabled
    }
    pub fn clear(&self, out: &mut impl Write) -> Result<()> {
        if self.enabled {
            for (id, _) in self.cached.values() {
                write!(out, "\x1b_Ga=d,d=i,i={id},q=2\x1b\\")?;
            }
        }
        Ok(())
    }
    pub fn draw(&mut self, out: &mut impl Write, grid: &Grid, visible: bool) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        ensure!(
            grid.image_assets.len() <= 256
                && grid.image_assets.iter().map(|a| a.png.len()).sum::<usize>() <= 8 * 1024 * 1024,
            "image frame limit"
        );
        let missing: Vec<_> = self
            .cached
            .keys()
            .filter(|id| !grid.image_assets.iter().any(|a| a.id == **id))
            .copied()
            .collect();
        for id in missing {
            let (id, _) = self.cached.remove(&id).unwrap();
            write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\")?;
        }
        if !visible {
            return Ok(());
        }
        for asset in &grid.image_assets {
            if self
                .cached
                .get(&asset.id)
                .is_some_and(|(_, png)| *png == asset.png)
            {
                continue;
            }
            ensure!(
                asset
                    .png
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)),
                "invalid image encoding"
            );
            let id = if let Some((id, _)) = self.cached.get(&asset.id) {
                *id
            } else {
                self.next = self
                    .next
                    .checked_add(1)
                    .ok_or_else(|| anyhow::anyhow!("image ID limit"))?;
                self.next
            };
            transmit(out, id, asset)?;
            self.cached.insert(asset.id, (id, asset.png.clone()));
        }
        for placement in &grid.image_placements {
            ensure!(
                placement.columns > 0
                    && placement.rows > 0
                    && placement.x.saturating_add(placement.columns) <= grid.width
                    && placement.y.saturating_add(placement.rows) <= grid.height,
                "image placement outside frame"
            );
            if let Some((id, _)) = self.cached.get(&placement.id) {
                place(out, *id, placement)?;
            }
        }
        Ok(())
    }
}
fn transmit(out: &mut impl Write, id: u32, asset: &Asset) -> Result<()> {
    let chunks = asset.png.as_bytes().chunks(4096);
    let count = chunks.len();
    for (i, chunk) in chunks.enumerate() {
        if i == 0 {
            write!(
                out,
                "\x1b_Ga=t,f=100,t=d,i={id},q=2,m={};",
                u8::from(i + 1 < count)
            )?;
        } else {
            write!(out, "\x1b_Gm={},q=2;", u8::from(i + 1 < count))?;
        }
        out.write_all(chunk)?;
        out.write_all(b"\x1b\\")?;
    }
    Ok(())
}
fn place(out: &mut impl Write, id: u32, p: &Placement) -> Result<()> {
    write!(
        out,
        "\x1b[{};{}H\x1b_Ga=p,i={id},x={},y={},w={},h={},c={},r={},C=1,z=1,q=2\x1b\\",
        p.y + 1,
        p.x + 1,
        p.source_x,
        p.source_y,
        p.source_width,
        p.source_height,
        p.columns,
        p.rows
    )?;
    Ok(())
}
impl Drop for ImageOutput {
    fn drop(&mut self) {
        if self.enabled {
            let mut out = std::io::stdout().lock();
            for (id, _) in self.cached.values() {
                let _ = write!(out, "\x1b_Ga=d,d=I,i={id},q=2\x1b\\");
            }
            let _ = out.flush();
        }
    }
}
