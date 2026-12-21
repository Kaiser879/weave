use crate::model::{Action, Width};
use anyhow::{Result, bail, ensure};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Picker,
    Navigator,
    Palette,
    Command,
    Help,
}
#[derive(Clone, Copy, Debug)]
pub enum Operation {
    Layout(Action),
    Open(Panel),
    Appearance(&'static str),
    Scrollback,
    PasteBuffer,
    Detach,
}
pub struct ActionSpec {
    pub name: &'static str,
    pub label: &'static str,
    pub default_key: &'static str,
    pub operation: Operation,
}
macro_rules! actions {
    ($(($name:literal, $label:literal, $key:literal, $op:expr)),* $(,)?) => {
        pub static ACTIONS: &[ActionSpec] = &[
            $(ActionSpec { name: $name, label: $label, default_key: $key, operation: $op }),*
        ];
    };
}
use Operation::{Appearance as A, Layout as L, Open as O};
actions![
    ("spawn", "New terminal", "n", L(Action::Spawn)),
    ("popup", "Open popup", "e", L(Action::Popup)),
    ("dismiss-popup", "Close popup", "E", L(Action::DismissPopup)),
    ("close", "Close window", "x", L(Action::Close)),
    ("left", "Previous column", "h", L(Action::Column(-1))),
    ("right", "Next column", "l", L(Action::Column(1))),
    ("down", "Next window in stack", "j", L(Action::Window(1))),
    ("up", "Previous window in stack", "k", L(Action::Window(-1))),
    (
        "previous",
        "Previous workspace",
        "H",
        L(Action::Workspace(-1))
    ),
    ("next", "Next workspace", "L", L(Action::Workspace(1))),
    ("consume", "Consume window", ",", L(Action::Consume)),
    ("expel", "Expel window", ".", L(Action::Expel)),
    (
        "move-left",
        "Move column left",
        "[",
        L(Action::MoveColumn(-1))
    ),
    (
        "move-right",
        "Move column right",
        "]",
        L(Action::MoveColumn(1))
    ),
    ("move-up", "Move window up", "{", L(Action::MoveWindow(-1))),
    (
        "move-down",
        "Move window down",
        "}",
        L(Action::MoveWindow(1))
    ),
    ("width", "Cycle width", "s", L(Action::CycleWidth)),
    ("maximize", "Maximize column", "m", L(Action::Maximize)),
    ("center", "Center column", "c", L(Action::Center)),
    (
        "taller",
        "Increase window height",
        "+",
        L(Action::Height(1))
    ),
    (
        "shorter",
        "Decrease window height",
        "-",
        L(Action::Height(-1))
    ),
    ("present", "Toggle presentation", "P", L(Action::Present)),
    ("zoom", "Zoom window", "z", L(Action::ZoomWindow)),
    (
        "workspace-zoom",
        "Zoom workspace",
        "Z",
        L(Action::ZoomWorkspace)
    ),
    ("restore", "Restore", "r", L(Action::Restore)),
    ("show-all", "Show all workspaces", "a", L(Action::ShowAll)),
    ("hide", "Hide workspace", "b", L(Action::HideWorkspace)),
    (
        "full",
        "Full column width",
        "1",
        L(Action::SetWidth(Width::Fraction(1, 1)))
    ),
    (
        "half",
        "Half column width",
        "",
        L(Action::SetWidth(Width::Fraction(1, 2)))
    ),
    (
        "third",
        "Third column width",
        "",
        L(Action::SetWidth(Width::Fraction(1, 3)))
    ),
    (
        "fixed-80",
        "80-cell column width",
        "",
        L(Action::SetWidth(Width::Cells(80)))
    ),
    (
        "auto",
        "Automatic column width",
        "",
        L(Action::SetWidth(Width::Auto))
    ),
    (
        "workspace-full",
        "Full workspace width",
        "",
        L(Action::WorkspaceWidth(Width::Fraction(1, 1)))
    ),
    (
        "workspace-half",
        "Half workspace width",
        "",
        L(Action::WorkspaceWidth(Width::Fraction(1, 2)))
    ),
    ("picker", "Find workspace", "w", O(Panel::Picker)),
    (
        "navigator",
        "Navigate terminals",
        "Tab",
        O(Panel::Navigator)
    ),
    ("palette", "Actions", "p", O(Panel::Palette)),
    ("command", "Command entry", ":", O(Panel::Command)),
    ("help", "Keyboard shortcuts", "?", O(Panel::Help)),
    (
        "scrollback",
        "Browse scrollback",
        "u",
        Operation::Scrollback
    ),
    (
        "paste-buffer",
        "Paste copied text",
        "y",
        Operation::PasteBuffer
    ),
    (
        "next-attention",
        "Next attention",
        "!",
        L(Action::Attention(1))
    ),
    (
        "previous-attention",
        "Previous attention",
        "@",
        L(Action::Attention(-1))
    ),
    (
        "acknowledge",
        "Acknowledge attention",
        "A",
        L(Action::Acknowledge)
    ),
    ("detach", "Detach", "d", Operation::Detach),
    ("toggle-motion", "Toggle reduced motion", "R", A("motion")),
    ("toggle-theme", "Cycle theme", "T", A("theme")),
    ("toggle-chrome", "Toggle frames", "f", A("chrome")),
    ("toggle-sidebar", "Toggle sidebar", "B", A("sidebar")),
];
pub fn find(name: &str) -> Option<&'static ActionSpec> {
    ACTIONS.iter().find(|a| a.name == name)
}
pub fn layout(name: &str) -> Option<Action> {
    match find(name)?.operation {
        Operation::Layout(a) => Some(a),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stroke {
    code: KeyCode,
    modifiers: KeyModifiers,
}
fn normalized(key: KeyEvent) -> Stroke {
    let mut code = key.code;
    let mut modifiers = key.modifiers;
    if let KeyCode::Char(c) = code {
        if modifiers.contains(KeyModifiers::CONTROL) {
            let c = c.to_ascii_lowercase();
            code = match c {
                'i' => KeyCode::Tab,
                'm' => KeyCode::Enter,
                '[' => KeyCode::Esc,
                _ => KeyCode::Char(c),
            };
            if matches!(c, 'i' | 'm' | '[') {
                modifiers.remove(KeyModifiers::CONTROL);
            }
        }
        modifiers.remove(KeyModifiers::SHIFT);
    }
    if code == KeyCode::BackTab {
        modifiers.remove(KeyModifiers::SHIFT);
    }
    Stroke { code, modifiers }
}

fn parse(value: &str) -> Result<Stroke> {
    let mut value = value;
    let mut modifiers = KeyModifiers::NONE;
    loop {
        if let Some(rest) = value.strip_prefix("Ctrl+") {
            ensure!(
                !modifiers.contains(KeyModifiers::CONTROL),
                "duplicate modifier"
            );
            modifiers.insert(KeyModifiers::CONTROL);
            value = rest;
        } else if let Some(rest) = value.strip_prefix("Alt+") {
            ensure!(!modifiers.contains(KeyModifiers::ALT), "duplicate modifier");
            modifiers.insert(KeyModifiers::ALT);
            value = rest;
        } else if let Some(rest) = value.strip_prefix("Shift+") {
            ensure!(
                !modifiers.contains(KeyModifiers::SHIFT),
                "duplicate modifier"
            );
            modifiers.insert(KeyModifiers::SHIFT);
            value = rest;
        } else {
            break;
        }
    }
    let code = match value {
        "Tab" => KeyCode::Tab,
        "Enter" => KeyCode::Enter,
        "Esc" => KeyCode::Esc,
        "Space" => KeyCode::Char(' '),
        "Backspace" => KeyCode::Backspace,
        "BackTab" => KeyCode::BackTab,
        "Left" => KeyCode::Left,
        "Right" => KeyCode::Right,
        "Up" => KeyCode::Up,
        "Down" => KeyCode::Down,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        s if s.chars().count() == 1 => {
            let c = s.chars().next().unwrap();
            ensure!(
                !c.is_control()
                    && !c.is_whitespace()
                    && unicode_width::UnicodeWidthChar::width(c).unwrap_or(0) > 0,
                "use a visible character or named key such as Space"
            );
            KeyCode::Char(if modifiers.contains(KeyModifiers::SHIFT) {
                c.to_ascii_uppercase()
            } else {
                c
            })
        }
        s if s.starts_with('F') => {
            let n = s[1..].parse::<u8>()?;
            ensure!(s == format!("F{n}"), "invalid function key");
            ensure!((1..=12).contains(&n), "function key must be F1..F12");
            KeyCode::F(n)
        }
        _ => bail!(
            "unknown key {value:?}; use one character or a named key such as Tab, Enter, F1, or Ctrl+n"
        ),
    };
    let code = if code == KeyCode::Tab && modifiers.contains(KeyModifiers::SHIFT) {
        modifiers.remove(KeyModifiers::SHIFT);
        KeyCode::BackTab
    } else {
        code
    };
    Ok(normalized(KeyEvent::new(code, modifiers)))
}
pub struct Bindings {
    entries: Vec<(Stroke, &'static ActionSpec, String)>,
}
impl Bindings {
    pub fn compile(overrides: &BTreeMap<String, String>, prefix: u8) -> Result<Self> {
        ensure!(
            (1..=26).contains(&prefix),
            "prefix must be Ctrl+a through Ctrl+z"
        );
        for name in overrides.keys() {
            ensure!(
                find(name).is_some(),
                "unknown action {name:?}; run weave actions"
            );
        }
        let literal = normalized(KeyEvent::new(
            KeyCode::Char(char::from(b'a' + prefix - 1)),
            KeyModifiers::CONTROL,
        ));
        let mut entries: Vec<(Stroke, &ActionSpec, String)> = vec![];
        for action in ACTIONS {
            let key = overrides
                .get(action.name)
                .map(String::as_str)
                .unwrap_or(action.default_key);
            if key.is_empty() {
                continue;
            }
            let stroke = parse(key)
                .map_err(|e| anyhow::anyhow!("binding {} = {key:?}: {e}", action.name))?;
            ensure!(
                stroke != literal,
                "binding {} conflicts with the doubled-prefix escape",
                action.name
            );
            if let Some((_, other, _)) = entries.iter().find(|(s, _, _)| *s == stroke) {
                bail!(
                    "key {key:?} conflicts between {} and {}; rebind or unbind one action",
                    other.name,
                    action.name
                );
            }
            entries.push((stroke, action, key.into()));
        }
        Ok(Self { entries })
    }
    pub fn resolve(&self, key: KeyEvent) -> Option<&'static ActionSpec> {
        let stroke = normalized(key);
        self.entries
            .iter()
            .find(|(s, _, _)| *s == stroke)
            .map(|(_, a, _)| *a)
    }
    pub fn key(&self, name: &str) -> &str {
        self.entries
            .iter()
            .find(|(_, a, _)| a.name == name)
            .map(|(_, _, s)| s.as_str())
            .unwrap_or("unbound")
    }
    pub fn help(&self) -> Vec<String> {
        ACTIONS
            .iter()
            .map(|a| format!("{:<12} {}", self.key(a.name), a.label))
            .collect()
    }
}

pub fn configured_key<'a>(overrides: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    let key = overrides
        .get(name)
        .map(String::as_str)
        .unwrap_or_else(|| find(name).map_or("", |a| a.default_key));
    (!key.is_empty()).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }
    #[test]
    fn defaults_preserve_prefix_actions_and_shifted_symbols() {
        let b = Bindings::compile(&BTreeMap::new(), 2).unwrap();
        for (code, modifiers, name) in [
            (KeyCode::Char('n'), KeyModifiers::NONE, "spawn"),
            (KeyCode::Char('H'), KeyModifiers::SHIFT, "previous"),
            (KeyCode::Char('?'), KeyModifiers::SHIFT, "help"),
            (KeyCode::Tab, KeyModifiers::NONE, "navigator"),
        ] {
            assert_eq!(b.resolve(key(code, modifiers)).unwrap().name, name);
        }
        assert!(
            b.resolve(key(KeyCode::Char('n'), KeyModifiers::CONTROL))
                .is_none()
        );
    }
    #[test]
    fn remapping_unbinding_and_help_share_effective_keys() {
        let overrides = BTreeMap::from([
            ("spawn".into(), "Ctrl+v".into()),
            ("help".into(), "F1".into()),
            ("close".into(), "".into()),
            ("navigator".into(), "Shift+Tab".into()),
        ]);
        let b = Bindings::compile(&overrides, 2).unwrap();
        assert!(
            b.resolve(key(KeyCode::Char('n'), KeyModifiers::NONE))
                .is_none()
        );
        assert!(
            b.resolve(key(KeyCode::Char('x'), KeyModifiers::NONE))
                .is_none()
        );
        assert_eq!(
            b.resolve(key(KeyCode::Char('v'), KeyModifiers::CONTROL))
                .unwrap()
                .name,
            "spawn"
        );
        assert_eq!(
            b.resolve(key(KeyCode::F(1), KeyModifiers::NONE))
                .unwrap()
                .name,
            "help"
        );
        assert_eq!(
            b.resolve(key(KeyCode::BackTab, KeyModifiers::SHIFT))
                .unwrap()
                .name,
            "navigator"
        );
        assert_eq!(b.key("close"), "unbound");
        assert!(
            b.help()
                .iter()
                .any(|l| l.starts_with("F1") && l.contains("Keyboard shortcuts"))
        );
    }
    #[test]
    fn rejects_unknown_invalid_conflicting_and_literal_prefix_keys() {
        for (name, value) in [
            ("missing", "v"),
            ("spawn", "garbage"),
            ("spawn", "F13"),
            ("spawn", "x"),
            ("spawn", "Shift+h"),
            ("spawn", "Ctrl+b"),
            ("spawn", "Ctrl+B"),
            ("spawn", "Ctrl+Ctrl+v"),
            ("spawn", "F01"),
            ("spawn", " "),
            ("spawn", "Ctrl+i"),
            ("spawn", "\u{1b}"),
        ] {
            assert!(
                Bindings::compile(&BTreeMap::from([(name.into(), value.into())]), 2).is_err(),
                "{name}={value}"
            );
        }
        assert!(Bindings::compile(&BTreeMap::new(), 0).is_err());
    }
}
