use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub chrome: String,
    pub ascii: bool,
    pub sidebar: bool,
    pub reduced_motion: bool,
    pub fps: u16,
    pub motion_ms: u16,
    pub prefix: u8,
    pub history_lines: usize,
    pub history_bytes: usize,
    pub shell: String,
    pub restart_shells: bool,
    pub always_center: bool,
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub keybindings: std::collections::BTreeMap<String, String>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "charcoal".into(),
            chrome: "framed".into(),
            ascii: false,
            sidebar: true,
            reduced_motion: false,
            fps: 60,
            motion_ms: 220,
            prefix: 2,
            history_lines: 2000,
            history_bytes: 16 * 1024 * 1024,
            restart_shells: false,
            shell: std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into()),
            always_center: false,
            keybindings: std::collections::BTreeMap::new(),
        }
    }
}
impl Config {
    pub fn load() -> Result<Self> {
        let path = std::env::var_os("WEAVE_CONFIG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                let root = std::env::var_os("XDG_CONFIG_HOME")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                            .join(".config")
                    });
                root.join("weave/config.toml")
            });
        let config: Self = match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text)
                .with_context(|| format!("invalid config {}", path.display()))?,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && std::env::var_os("WEAVE_CONFIG").is_none() =>
            {
                Self::default()
            }
            Err(error) => {
                return Err(error).with_context(|| format!("read config {}", path.display()));
            }
        };
        config.validate()?;
        Ok(config)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(
            ["charcoal", "light", "inherit", "ansi16"].contains(&self.theme.as_str()),
            "theme must be charcoal, light, inherit or ansi16"
        );
        ensure!(
            ["minimal", "framed"].contains(&self.chrome.as_str()),
            "chrome must be minimal or framed"
        );
        ensure!((1..=60).contains(&self.fps), "fps must be 1..60");
        ensure!(self.motion_ms <= 2000, "motion_ms must be <= 2000");
        ensure!(
            (1..=26).contains(&self.prefix),
            "prefix must be a control key number 1..26"
        );
        ensure!(
            self.history_lines <= 100_000 && self.history_bytes <= 64 * 1024 * 1024,
            "history exceeds limits"
        );
        ensure!(
            !self.shell.is_empty() && !self.shell.contains('\0'),
            "shell must name an executable"
        );
        crate::actions::Bindings::compile(&self.keybindings, self.prefix)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_keys_and_invalid_release_options() {
        assert!(toml::from_str::<Config>("fpss = 30").is_err());
        for text in [
            "fps=0",
            "fps=61",
            "prefix=0",
            "motion_ms=2001",
            "theme='purple'",
            "chrome='bad'",
            "history_bytes=999999999",
        ] {
            assert!(
                toml::from_str::<Config>(text).unwrap().validate().is_err(),
                "{text}"
            );
        }
        Config::default().validate().unwrap();
    }
    #[test]
    fn bindings_parse_validate_and_round_trip_with_attachment_config() {
        let config: Config =
            toml::from_str("[keybindings]\nspawn='Ctrl+v'\nhelp='F1'\nclose=''\n").unwrap();
        config.validate().unwrap();
        let roundtrip: Config =
            serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
        assert_eq!(roundtrip.keybindings, config.keybindings);
        for text in [
            "[keybindings]\nunknown='v'",
            "[keybindings]\nspawn='x'",
            "[keybindings]\nspawn='F90'",
        ] {
            assert!(toml::from_str::<Config>(text).unwrap().validate().is_err());
        }
    }
}
