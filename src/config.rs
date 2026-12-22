use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    Icons,
    Compact,
    List,
    Devices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    Name,
    Size,
    Date,
    Type,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub bookmarks: Vec<String>,
    #[serde(default)]
    pub show_hidden: bool,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default)]
    pub view_mode: ViewMode,
    #[serde(default)]
    pub sort_key: SortKey,
    #[serde(default = "default_true")]
    pub sort_ascending: bool,
    #[serde(default = "default_width")]
    pub sidebar_width: i32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub last_path: String,
    /// Delete files permanently instead of moving them to the Trash.
    #[serde(default)]
    pub permanent_delete: bool,
    /// Show an image preview pane for the selected file.
    #[serde(default = "default_true")]
    pub preview_images: bool,
    /// List directories before files when sorting.
    #[serde(default = "default_true")]
    pub folders_first: bool,
    /// Open files/dirs with a single click.
    #[serde(default)]
    pub single_click: bool,
    /// Items per row in the icon view (0 = automatic).
    #[serde(default)]
    pub grid_columns: i32,
    /// Color scheme: "system", "light" or "dark".
    #[serde(default = "default_language")]
    pub theme: String,
    /// Icon size in the grid views: "small", "medium" or "large".
    #[serde(default = "default_icon_size")]
    pub icon_size: String,
    /// Explicit icon pixel size from Ctrl+scroll / Ctrl+/- zoom (0 = use
    /// the icon_size preset).
    #[serde(default)]
    pub icon_zoom: i32,
}

fn default_language() -> String {
    "system".into()
}
fn default_icon_size() -> String {
    "medium".into()
}
fn default_true() -> bool {
    true
}
fn default_width() -> i32 {
    220
}
impl Default for ViewMode {
    fn default() -> Self {
        ViewMode::Icons
    }
}
impl Default for SortKey {
    fn default() -> Self {
        SortKey::Name
    }
}
impl Default for Config {
    fn default() -> Self {
        Self {
            bookmarks: Vec::new(),
            show_hidden: false,
            language: default_language(),
            view_mode: ViewMode::default(),
            sort_key: SortKey::default(),
            sort_ascending: true,
            sidebar_width: default_width(),
            maximized: false,
            last_path: String::new(),
            permanent_delete: false,
            preview_images: true,
            folders_first: true,
            single_click: false,
            grid_columns: 0,
            theme: default_language(),
            icon_size: default_icon_size(),
            icon_zoom: 0,
        }
    }
}

fn config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("raja")
}

fn legacy_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("remo")
}

fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

pub fn load() -> Config {
    let path = config_path();
    if !path.exists() {
        // Migrate settings from the previous "remo" config directory.
        let legacy = legacy_config_dir().join("config.json");
        if let Ok(text) = std::fs::read_to_string(&legacy) {
            if let Ok(cfg) = serde_json::from_str::<Config>(&text) {
                let _ = save(&cfg);
                return cfg;
            }
        }
    }
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save(cfg: &Config) -> Result<()> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let tmp = config_path().with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(cfg)?)?;
    std::fs::rename(&tmp, config_path())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let c = Config::default();
        assert_eq!(c.view_mode, ViewMode::Icons);
        assert_eq!(c.sort_key, SortKey::Name);
        assert!(c.sort_ascending);
        assert!(c.folders_first);
        assert!(c.preview_images);
        assert!(!c.permanent_delete);
        assert!(!c.show_hidden);
        assert_eq!(c.sidebar_width, 220);
        assert_eq!(c.language, "system");
    }

    #[test]
    fn serde_roundtrip() {
        let c = Config {
            bookmarks: vec!["/home/user/docs".into(), "/mnt/usb".into()],
            view_mode: ViewMode::List,
            sort_key: SortKey::Size,
            icon_size: "large".into(),
            grid_columns: 6,
            ..Default::default()
        };
        let s = serde_json::to_string(&c).unwrap();
        let d: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(d.bookmarks, c.bookmarks);
        assert_eq!(d.view_mode, ViewMode::List);
        assert_eq!(d.sort_key, SortKey::Size);
        assert_eq!(d.icon_size, "large");
        assert_eq!(d.grid_columns, 6);
    }

    #[test]
    fn serde_uses_lowercase_names() {
        assert!(serde_json::to_string(&ViewMode::Compact).unwrap().contains("compact"));
        assert!(serde_json::to_string(&ViewMode::Devices).unwrap().contains("devices"));
        assert!(serde_json::to_string(&SortKey::Date).unwrap().contains("date"));
    }

    #[test]
    fn missing_fields_fall_back_to_defaults() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.sidebar_width, 220);
        assert!(c.preview_images);
        assert!(c.folders_first);
        assert_eq!(c.view_mode, ViewMode::Icons);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let c: Config = serde_json::from_str(
            r#"{"view_mode":"list","some_future_field":42,"nested":{"a":1}}"#,
        )
        .unwrap();
        assert_eq!(c.view_mode, ViewMode::List);
    }

    #[test]
    fn all_enum_variants_roundtrip() {
        for vm in [ViewMode::Icons, ViewMode::Compact, ViewMode::List, ViewMode::Devices] {
            let s = serde_json::to_string(&vm).unwrap();
            let back: ViewMode = serde_json::from_str(&s).unwrap();
            assert_eq!(vm, back);
        }
        for sk in [SortKey::Name, SortKey::Size, SortKey::Date, SortKey::Type] {
            let s = serde_json::to_string(&sk).unwrap();
            let back: SortKey = serde_json::from_str(&s).unwrap();
            assert_eq!(sk, back);
        }
    }

    #[test]
    fn invalid_json_is_rejected() {
        assert!(serde_json::from_str::<Config>("{not json").is_err());
        assert!(serde_json::from_str::<Config>("[1,2,3]").is_err());
    }

    #[test]
    fn partial_config_keeps_other_defaults() {
        let c: Config = serde_json::from_str(r#"{"icon_zoom":24,"theme":"dark"}"#).unwrap();
        assert_eq!(c.icon_zoom, 24);
        assert_eq!(c.theme, "dark");
        assert_eq!(c.icon_size, "medium");
        assert_eq!(c.sidebar_width, 220);
    }
}
