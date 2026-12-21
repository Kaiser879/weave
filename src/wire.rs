use crate::{
    config::Config,
    model::{Action, WindowId},
    runtime,
};
use alacritty_terminal::{
    term::cell::Flags,
    vte::ansi::{Color, NamedColor},
};
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 3;
pub const MAX_PACKET: usize = 16 * 1024 * 1024;
pub const MAX_COLUMNS: u16 = 400;
pub const MAX_ROWS: u16 = 120;
pub const MAX_WAIT_MS: u64 = 300_000;
pub const MAX_SEND_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    pub sequence: u64,
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    Output {
        revision: u64,
    },
    Exit {
        window: WindowId,
        status: Option<String>,
        error: Option<String>,
        pid: Option<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitOutcome {
    Event,
    Timeout,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    BadRequest,
    Protocol,
    UnknownSession,
    UnknownTarget,
    InvalidState,
    Busy,
    Internal,
}

impl ErrorCode {
    pub fn of(error: &anyhow::Error) -> Self {
        let message = format!("{error:#}").to_ascii_lowercase();
        if message.contains("unknown session") {
            Self::UnknownSession
        } else if message.contains("unknown window") || message.contains("unknown popup") {
            Self::UnknownTarget
        } else if message.contains("session busy") || message.contains("already attached") {
            Self::Busy
        } else if message.contains("hello required") || message.contains("protocol version") {
            Self::Protocol
        } else if message.contains("no popup open")
            || message.contains("already pending")
            || message.contains("already subscribed")
            || message.contains("browsing history")
            || message.contains("unsubscribe before attaching")
        {
            Self::InvalidState
        } else if message.starts_with("invalid")
            || message.contains("exceeds")
            || message.contains("requires")
            || message.contains("must ")
            || message.contains("already")
            || message.contains("unknown command")
            || message.contains("popup limit")
            || message.contains("unexpected")
        {
            Self::BadRequest
        } else {
            Self::Internal
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Request {
    Hello {
        version: u16,
    },
    Command {
        session: Option<String>,
        origin: Option<u64>,
        args: Vec<String>,
    },
    Attach {
        session: String,
        width: u16,
        height: u16,
        takeover: bool,
    },
    Input {
        lease: u64,
        bytes: Vec<u8>,
    },
    Paste {
        lease: u64,
        target: WindowId,
        bytes: Vec<u8>,
    },
    Mouse {
        lease: u64,
        target: WindowId,
        x: u16,
        y: u16,
        button: u8,
        release: bool,
    },
    Resize {
        lease: u64,
        width: u16,
        height: u16,
    },
    Act {
        lease: u64,
        action: Action,
    },
    Scroll {
        lease: u64,
        lines: i32,
    },
    History {
        lease: u64,
        target: WindowId,
    },
    Live {
        lease: u64,
    },
    Detach {
        lease: u64,
    },
    Read {
        session: String,
    },
    Send {
        session: String,
        target: WindowId,
        text: String,
        submit: bool,
    },
    Wait {
        session: String,
        after: Option<u64>,
        timeout_ms: u64,
    },
    Subscribe {
        session: String,
        after: Option<u64>,
    },
    Cancel,
    Unsubscribe,
}
#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Hello {
        version: u16,
    },
    Result {
        value: serde_json::Value,
    },
    Error {
        code: ErrorCode,
        message: String,
    },
    Read {
        session: String,
        sequence: u64,
        revision: u64,
        width: u16,
        height: u16,
        text: String,
        grid: Grid,
    },
    Sent {
        target: WindowId,
        bytes: usize,
        submitted: bool,
    },
    Wait {
        event: Option<Event>,
        sequence: u64,
        outcome: WaitOutcome,
    },
    Subscribed {
        session: String,
        sequence: u64,
    },
    Event {
        event: Event,
    },
    Gap {
        after: u64,
        next: u64,
    },
    Cancelled {
        cancelled: bool,
    },
    Unsubscribed {
        unsubscribed: bool,
    },
    Attached {
        lease: u64,
        config: Config,
    },
    Frame {
        sequence: u64,
        revision: u64,
        grid: Grid,
    },
    History {
        target: WindowId,
        snapshot: crate::history::Snapshot,
    },
    Revoked,
    Ended,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Paint {
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Cell {
    pub text: String,
    pub fg: Paint,
    pub bg: Paint,
    pub attrs: u16,
    pub wide: bool,
    pub spacer: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grid {
    pub width: u16,
    pub height: u16,
    #[serde(with = "packed_cells")]
    pub cells: Vec<Cell>,
    pub cursor: Option<(u16, u16)>,
    pub mode: u32,
    pub focused: Option<WindowId>,
    #[serde(default)]
    pub scrollback: Option<WindowId>,
    #[serde(default)]
    pub history_available: bool,
    pub workspaces: Vec<(u64, String, usize)>,
    pub regions: Vec<HitRegion>,
    #[serde(default)]
    pub navigation: Vec<Navigation>,
    #[serde(default)]
    pub image_assets: Vec<crate::graphics::Asset>,
    #[serde(default)]
    pub image_placements: Vec<crate::graphics::Placement>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Navigation {
    #[serde(default)]
    pub label: String,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub args: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HitRegion {
    pub window: WindowId,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub source_x: u16,
    pub source_y: u16,
}
impl Paint {
    pub fn from_color(color: Color) -> Self {
        match color {
            Color::Spec(c) => Self::Rgb(c.r, c.g, c.b),
            Color::Indexed(c) => Self::Indexed(c),
            Color::Named(NamedColor::Foreground | NamedColor::Background | NamedColor::Cursor) => {
                Self::Default
            }
            Color::Named(c) => {
                let n = c as u16;
                if n < 16 {
                    Self::Indexed(n as u8)
                } else {
                    Self::Default
                }
            }
        }
    }
}
impl Cell {
    pub fn blank() -> Self {
        Self {
            text: " ".into(),
            fg: Paint::Default,
            bg: Paint::Default,
            attrs: 0,
            wide: false,
            spacer: false,
        }
    }
    pub fn from_runtime(cell: &runtime::Cell) -> Self {
        let mut text = String::new();
        text.push(if cell.c.is_control() { ' ' } else { cell.c });
        text.extend(cell.zero_width.iter().filter(|c| !c.is_control()).take(64));
        let mut attrs = if cell.image { 128 } else { 0 };
        for (flag, bit) in [
            (Flags::BOLD, 1),
            (Flags::ITALIC, 2),
            (Flags::UNDERLINE, 4),
            (Flags::INVERSE, 8),
            (Flags::DIM, 16),
            (Flags::STRIKEOUT, 32),
            (Flags::HIDDEN, 64),
        ] {
            if cell.flags.contains(flag) {
                attrs |= bit;
            }
        }
        Self {
            text,
            fg: Paint::from_color(cell.fg),
            bg: Paint::from_color(cell.bg),
            attrs,
            wide: cell.flags.contains(Flags::WIDE_CHAR),
            spacer: cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER),
        }
    }
}
pub fn dimensions(width: u16, height: u16) -> anyhow::Result<()> {
    anyhow::ensure!(
        width >= 2 && height >= 2 && width <= MAX_COLUMNS && height <= MAX_ROWS,
        "terminal dimensions must be 2x2..{MAX_COLUMNS}x{MAX_ROWS}"
    );
    Ok(())
}

// Full snapshots share repeated styles/characters, then run-length encode their
// dictionary indices. Decoding validates expansion before reserving memory.
mod packed_cells {
    use super::*;
    use serde::{Deserializer, Serializer, de::Error};
    pub fn serialize<S: Serializer>(cells: &[Cell], serializer: S) -> Result<S::Ok, S::Error> {
        let mut dictionary = Vec::new();
        let mut indices = std::collections::HashMap::new();
        let mut runs: Vec<(u16, u16)> = Vec::new();
        for cell in cells {
            let next = dictionary.len() as u16;
            let index = *indices.entry(cell).or_insert_with(|| {
                dictionary.push(cell);
                next
            });
            if let Some((count, previous)) = runs
                .last_mut()
                .filter(|(count, previous)| *previous == index && *count < u16::MAX)
            {
                *count += 1;
                let _ = previous;
            } else {
                runs.push((1, index));
            }
        }
        (dictionary, runs).serialize(serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Cell>, D::Error> {
        let (dictionary, runs): (Vec<Cell>, Vec<(u16, u16)>) =
            Deserialize::deserialize(deserializer)?;
        let limit = usize::from(MAX_COLUMNS) * usize::from(MAX_ROWS);
        if dictionary.len() > limit
            || runs.len() > limit
            || dictionary
                .iter()
                .any(|c| c.text.len() > 512 || c.text.chars().any(char::is_control))
        {
            return Err(D::Error::custom("invalid cell dictionary"));
        }
        let mut total = 0usize;
        for (count, index) in &runs {
            if *count == 0 || usize::from(*index) >= dictionary.len() {
                return Err(D::Error::custom("invalid cell run"));
            }
            total = total
                .checked_add(usize::from(*count))
                .filter(|n| *n <= limit)
                .ok_or_else(|| D::Error::custom("cell expansion exceeds limit"))?;
        }
        let mut cells = Vec::with_capacity(total);
        for (count, index) in runs {
            cells.extend(std::iter::repeat_n(
                dictionary[usize::from(index)].clone(),
                usize::from(count),
            ));
        }
        Ok(cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_cells_round_trip_and_reject_expansion_bombs() {
        let grid = Grid {
            width: 80,
            height: 24,
            cells: vec![Cell::blank(); 1920],
            cursor: None,
            mode: 0,
            focused: None,
            scrollback: None,
            history_available: false,
            workspaces: vec![],
            regions: vec![],
            navigation: vec![],
            image_assets: vec![],
            image_placements: vec![],
        };
        let bytes = serde_json::to_vec(&grid).unwrap();
        assert!(bytes.len() < 512);
        assert_eq!(serde_json::from_slice::<Grid>(&bytes).unwrap(), grid);
        let mut value = serde_json::to_value(&grid).unwrap();
        value["cells"][1] = serde_json::json!([[65535, 0]]);
        assert!(serde_json::from_value::<Grid>(value).is_err());
    }
}
