//! Local per-user app data directory and UI state persistence.
//!
//! Mirrors `D:\projects\launcher`'s storage layout (`%LOCALAPPDATA%\<app>\`
//! with `%APPDATA%` fallback and one-time lossless migration from legacy
//! paths). Keeps FastStone's binary `fsc.db` untouched by storing app-local
//! panel geometry in a simple `key=value` file (`state.ini`) next to it.

use std::path::{Path, PathBuf};

pub const APP_DIR_NAME: &str = "fsc-rs";
const STATE_FILE_NAME: &str = "state.ini";
const DB_FILE_NAME: &str = "fsc.db";
const LEGACY_DB_PATH: &str = r"C:\Users\VerNe\Desktop\FSCapture\fsc.db";

/// Persisted screen edge for the floating capture panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedDockEdge {
    Top,
    Left,
    Right,
}

impl SavedDockEdge {
    fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "top" => Some(Self::Top),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }
}

/// Persisted position and edge-dock state of the main floating panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelState {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub dock_edge: Option<SavedDockEdge>,
    pub dock_hidden: bool,
    pub dock_pinned: bool,
}

impl PanelState {
    pub fn parse(text: &str) -> Self {
        let mut st = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "panel_x" => st.x = val.parse::<i32>().ok(),
                "panel_y" => st.y = val.parse::<i32>().ok(),
                "panel_dock_edge" => st.dock_edge = SavedDockEdge::from_str(val),
                "panel_dock_hidden" => {
                    st.dock_hidden = matches!(val.to_ascii_lowercase().as_str(), "true" | "1");
                }
                "panel_dock_pinned" => {
                    st.dock_pinned = matches!(val.to_ascii_lowercase().as_str(), "true" | "1");
                }
                _ => {}
            }
        }
        st
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        if let Some(x) = self.x {
            out.push_str(&format!("panel_x={x}\n"));
        }
        if let Some(y) = self.y {
            out.push_str(&format!("panel_y={y}\n"));
        }
        let edge_str = self.dock_edge.map(SavedDockEdge::as_str).unwrap_or("none");
        out.push_str(&format!("panel_dock_edge={edge_str}\n"));
        out.push_str(&format!("panel_dock_hidden={}\n", self.dock_hidden));
        out.push_str(&format!("panel_dock_pinned={}\n", self.dock_pinned));
        out
    }
}

/// Returns `%LOCALAPPDATA%\fsc-rs`, falling back to `%APPDATA%\fsc-rs` or a
/// relative `fsc-rs` folder when neither environment variable is set.
pub fn default_data_dir() -> PathBuf {
    for var in ["LOCALAPPDATA", "APPDATA"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(APP_DIR_NAME);
            }
        }
    }
    PathBuf::from(APP_DIR_NAME)
}

pub fn default_db_path() -> PathBuf {
    default_data_dir().join(DB_FILE_NAME)
}

pub fn default_state_path() -> PathBuf {
    default_data_dir().join(STATE_FILE_NAME)
}

/// Performs a one-time lossless copy of `fsc.db` from legacy locations
/// (`%APPDATA%\fsc-rs\fsc.db` or the original hard-coded Desktop path) into
/// `%LOCALAPPDATA%\fsc-rs\fsc.db`. Never removes legacy files.
pub fn migrate_legacy_db_if_needed() -> bool {
    let target = default_db_path();
    let mut candidates = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        let trimmed = appdata.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed).join(APP_DIR_NAME).join(DB_FILE_NAME));
        }
    }
    candidates.push(PathBuf::from(LEGACY_DB_PATH));
    migrate_db_from_candidates(&target, &candidates)
}

fn migrate_db_from_candidates(target: &Path, candidates: &[PathBuf]) -> bool {
    if target.exists() {
        return false;
    }
    for src in candidates {
        if src == target || !src.is_file() {
            continue;
        }
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        if std::fs::copy(src, target).is_ok() {
            return true;
        }
    }
    false
}

pub fn load_panel_state() -> PanelState {
    load_panel_state_from(&default_state_path())
}

pub fn load_panel_state_from(path: &Path) -> PanelState {
    match std::fs::read_to_string(path) {
        Ok(text) => PanelState::parse(&text),
        Err(_) => PanelState::default(),
    }
}

pub fn save_panel_state(state: &PanelState) -> std::io::Result<()> {
    save_panel_state_to(&default_state_path(), state)
}

pub fn save_panel_state_to(path: &Path, state: &PanelState) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let tmp = path.with_extension("ini.tmp");
    std::fs::write(&tmp, state.serialize())?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_state_roundtrip() {
        let st = PanelState {
            x: Some(640),
            y: Some(0),
            dock_edge: Some(SavedDockEdge::Top),
            dock_hidden: true,
            dock_pinned: false,
        };
        let text = st.serialize();
        assert_eq!(PanelState::parse(&text), st);

        let free = PanelState {
            x: Some(-100),
            y: Some(120),
            dock_edge: None,
            dock_hidden: false,
            dock_pinned: false,
        };
        assert_eq!(PanelState::parse(&free.serialize()), free);
    }

    #[test]
    fn panel_dock_pinned_roundtrip_and_default() {
        let pinned = PanelState {
            x: Some(0),
            y: Some(200),
            dock_edge: Some(SavedDockEdge::Left),
            dock_hidden: false,
            dock_pinned: true,
        };
        let text = pinned.serialize();
        assert!(text.contains("panel_dock_pinned=true\n"));
        assert_eq!(PanelState::parse(&text), pinned);

        let numeric = PanelState::parse("panel_dock_edge=right\npanel_dock_pinned=1\n");
        assert_eq!(numeric.dock_edge, Some(SavedDockEdge::Right));
        assert!(numeric.dock_pinned);

        // Legacy state.ini without panel_dock_pinned defaults to false.
        let legacy = PanelState::parse(
            "panel_x=10\npanel_y=0\npanel_dock_edge=top\npanel_dock_hidden=true\n",
        );
        assert!(!legacy.dock_pinned);
        assert!(legacy.dock_hidden);
    }

    #[test]
    fn default_paths_end_with_expected_suffix() {
        let db = default_db_path();
        assert_eq!(db.file_name().and_then(|s| s.to_str()), Some("fsc.db"));
        assert_eq!(
            db.parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str()),
            Some(APP_DIR_NAME)
        );
        let st = default_state_path();
        assert_eq!(st.file_name().and_then(|s| s.to_str()), Some("state.ini"));
    }

    #[test]
    fn save_and_load_panel_state_file() {
        let dir = std::env::temp_dir().join(format!("fsc_rs_state_test_{}", std::process::id()));
        let path = dir.join("state.ini");
        let st = PanelState {
            x: Some(1200),
            y: Some(0),
            dock_edge: Some(SavedDockEdge::Right),
            dock_hidden: true,
            dock_pinned: true,
        };
        save_panel_state_to(&path, &st).expect("save state");
        assert_eq!(load_panel_state_from(&path), st);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn migrate_copies_first_existing_legacy_db() {
        let dir = std::env::temp_dir().join(format!("fsc_rs_mig_test_{}", std::process::id()));
        let src = dir.join("legacy").join("fsc.db");
        let target = dir.join("new").join("fsc.db");
        std::fs::create_dir_all(src.parent().unwrap()).unwrap();
        std::fs::write(&src, b"dummy").unwrap();

        assert!(migrate_db_from_candidates(
            &target,
            std::slice::from_ref(&src)
        ));
        assert_eq!(std::fs::read(&target).unwrap(), b"dummy");
        // Idempotent: target already exists.
        assert!(!migrate_db_from_candidates(&target, &[src]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
