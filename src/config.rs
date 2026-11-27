use std::{fs, io::ErrorKind, path::Path, sync::LazyLock};

use crate::{
    format::CompiledFormat,
    utils::{self},
};
use anyhow::{Context, Result};
use mpd_client::responses::PlayState;
use serde::{Deserialize, de};

pub static CONFIG: LazyLock<Config> = LazyLock::new(|| match Config::new() {
    Ok(config) => config,
    Err(e) => {
        eprintln!("{e:?}");
        std::process::exit(1);
    }
});

const CONFIG_FILE: &str = "config.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationText {
    pub summary: CompiledFormat,
    pub body: CompiledFormat,
}

impl NotificationText {
    pub fn new(summary: &str, body: &str) -> Self {
        Self {
            summary: CompiledFormat::new(summary),
            body: CompiledFormat::new(body),
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NotificationUrgency {
    Low,
    Normal,
}

impl From<NotificationUrgency> for notify_rust::Urgency {
    fn from(value: NotificationUrgency) -> Self {
        match value {
            NotificationUrgency::Low => Self::Low,
            NotificationUrgency::Normal => Self::Normal,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationConfig {
    pub enable: bool,
    pub timeout: i32,
    pub urgency: NotificationUrgency,
    pub playing_text: NotificationText,
    pub paused_text: NotificationText,
    pub stopped_text: NotificationText,
}

impl NotificationConfig {
    pub fn text_for(&self, state: PlayState) -> &NotificationText {
        match state {
            PlayState::Stopped => &self.stopped_text,
            PlayState::Playing => &self.playing_text,
            PlayState::Paused => &self.paused_text,
        }
    }
}

impl Default for NotificationConfig {
    fn default() -> Self {
        Self {
            enable: true,
            timeout: 6000,
            urgency: NotificationUrgency::Normal,
            playing_text: NotificationText::new("  %title%", "%albumartist% - %album%"),
            paused_text: NotificationText::new("  %title%", "%albumartist% - %album%"),
            stopped_text: NotificationText::new("Stopped", ""),
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "snake_case")]
pub enum DiscordRpcDisplayType {
    Name = 0,
    State = 1,
    Details = 2,
}

impl From<&DiscordRpcDisplayType> for discord_presence::models::DisplayType {
    fn from(value: &DiscordRpcDisplayType) -> Self {
        match value {
            DiscordRpcDisplayType::Name => Self::Name,
            DiscordRpcDisplayType::State => Self::State,
            DiscordRpcDisplayType::Details => Self::Details,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscordRpcButton {
    pub label: CompiledFormat,
    pub url: CompiledFormat,
}

fn deserialize_discord_rpc_buttons<'de, D>(
    deserializer: D,
) -> Result<Vec<DiscordRpcButton>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let buttons = Vec::deserialize(deserializer)?;

    if buttons.len() > 2 {
        return Err(de::Error::custom(
            "Discord Rich Presence supports at most 2 buttons",
        ));
    }

    Ok(buttons)
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DiscordRpcConfig {
    pub enable: bool,
    pub client_id: u64,
    pub state: CompiledFormat,
    pub details: CompiledFormat,
    pub large_text: CompiledFormat,
    pub small_text: CompiledFormat,
    pub large_image: String,
    pub small_image: String,
    pub display_type: DiscordRpcDisplayType,
    #[serde(deserialize_with = "deserialize_discord_rpc_buttons")]
    pub buttons: Vec<DiscordRpcButton>,
}

impl Default for DiscordRpcConfig {
    fn default() -> Self {
        Self {
            enable: true,
            client_id: 1465967948861669469,
            state: CompiledFormat::new("%albumartist%"),
            details: CompiledFormat::new("%title%"),
            large_text: CompiledFormat::new("%album%"),
            small_text: CompiledFormat::default(),
            large_image: String::default(),
            small_image: String::default(),
            display_type: DiscordRpcDisplayType::State,
            buttons: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LastFmConfig {
    pub enable: bool,
    pub api_key: String,
    pub secret: String,
    #[serde(default)]
    pub prefer_album_artist: bool,
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct ScrobblingConfig {
    pub lastfm: Option<LastFmConfig>,
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub host: String,
    pub port: u32,
    pub notification: NotificationConfig,
    pub discord_rpc: DiscordRpcConfig,
    pub scrobbling: ScrobblingConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: String::from("localhost"),
            port: 6600,
            notification: NotificationConfig::default(),
            discord_rpc: DiscordRpcConfig::default(),
            scrobbling: ScrobblingConfig::default(),
        }
    }
}

impl Config {
    pub fn new() -> Result<Self> {
        let config_path = utils::get_config_dir()?.join(CONFIG_FILE);
        Self::from_path(&config_path)
    }

    fn from_path(path: &Path) -> Result<Self> {
        match fs::read_to_string(path) {
            Ok(config_str) => toml::from_str::<Self>(&config_str)
                .with_context(|| format!("failed to parse {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn missing_config_uses_defaults() {
        let dir = tempdir().unwrap();
        let config = Config::from_path(&dir.path().join("missing.toml")).unwrap();

        assert_eq!(config.host, "localhost");
        assert_eq!(config.port, 6600);
    }

    #[test]
    fn malformed_config_returns_an_error() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, "port = \"invalid\"").unwrap();

        assert!(Config::from_path(&path).is_err());
    }

    #[test]
    fn config_read_errors_are_not_treated_as_missing() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("config.toml");
        fs::write(&path, [0xff]).unwrap();

        assert!(Config::from_path(&path).is_err());
    }
}
