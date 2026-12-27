// Author: Jaco Smit & Google Gemini
// Date: 2026-12-25
// Purpose: Local-first configuration persistence under %LOCALAPPDATA%\PrintToMarkdown\.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::security::{reject_symlink_or_reparse, write_atomic};

const APP_DIR_NAME: &str = "PrintToMarkdown";
const CONFIG_FILE_NAME: &str = "config.json";

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("Could not determine local application data directory")]
    NoLocalDataDir,
    #[error("I/O error accessing configuration: {0}")]
    Io(#[from] std::io::Error),
    #[error("Invalid JSON configuration: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Security check failed for configuration path: {0}")]
    Security(#[from] crate::security::SecurityError),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    /// Custom output folder remembered by the user via the "Remember custom folder" toggle.
    pub remembered_output_dir: Option<PathBuf>,
    /// When true, prompts still pre-fill the remembered folder instead of auto-detecting Office source folder.
    pub prefer_remembered_folder: bool,
    /// Optional custom spool folder for Level 1 Print to Markdown queue.
    pub spool_dir: Option<PathBuf>,
    /// Whether to include YAML front matter by default.
    pub include_front_matter: bool,
    /// Last saved screen position for the floating dock (x, y in logical points).
    pub dock_position: Option<[f32; 2]>,
    /// Whether the Level 1 spool watcher starts active when the tray app opens.
    pub watcher_enabled: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            remembered_output_dir: None,
            prefer_remembered_folder: false,
            spool_dir: None,
            include_front_matter: true,
            dock_position: None,
            watcher_enabled: true,
        }
    }
}

/// Resolution result for where a converted Markdown file should be proposed to save.
#[derive(Debug, Clone)]
pub struct OutputResolution {
    pub suggested_dir: PathBuf,
    pub reason: String,
}

/// Returns `%LOCALAPPDATA%\PrintToMarkdown` (or `~/.local/share/PrintToMarkdown` on non-Windows).
pub fn app_data_dir() -> Result<PathBuf, ConfigError> {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA").ok_or(ConfigError::NoLocalDataDir)?;
        Ok(PathBuf::from(base).join(APP_DIR_NAME))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or(ConfigError::NoLocalDataDir)?;
        Ok(base.join(APP_DIR_NAME))
    }
}

pub fn default_spool_dir() -> Result<PathBuf, ConfigError> {
    Ok(app_data_dir()?.join("spool"))
}

pub fn default_logs_dir() -> Result<PathBuf, ConfigError> {
    Ok(app_data_dir()?.join("logs"))
}

pub fn default_documents_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let docs = PathBuf::from(profile).join("Documents");
            if docs.is_dir() {
                return docs;
            }
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        let home_path = PathBuf::from(home);
        let docs = home_path.join("Documents");
        if docs.is_dir() {
            return docs;
        }
        return home_path;
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn config_file_path() -> Result<PathBuf, ConfigError> {
    Ok(app_data_dir()?.join(CONFIG_FILE_NAME))
}

impl AppConfig {
    pub fn load() -> Result<Self, ConfigError> {
        let path = config_file_path()?;
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        reject_symlink_or_reparse(path)?;
        let raw = fs::read_to_string(path)?;
        let cfg = serde_json::from_str(&raw)?;
        Ok(cfg)
    }

    pub fn save(&self) -> Result<(), ConfigError> {
        let path = config_file_path()?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self)?;
        write_atomic(path, &json)?;
        Ok(())
    }

    /// Resolves the best default output directory:
    /// 1. Remembered custom folder if `prefer_remembered_folder` is enabled and exists.
    /// 2. Detected source folder (e.g. open Word/Excel/PowerPoint document or dropped file parent).
    /// 3. Remembered custom folder (even if `prefer_remembered_folder` is false) when source is unknown.
    /// 4. User Documents folder fallback.
    pub fn resolve_output_dir(&self, detected_source_dir: Option<&Path>) -> OutputResolution {
        if self.prefer_remembered_folder {
            if let Some(ref custom) = self.remembered_output_dir {
                if custom.is_dir() {
                    return OutputResolution {
                        suggested_dir: custom.clone(),
                        reason: "Remembered custom folder".to_string(),
                    };
                }
            }
        }
        if let Some(src) = detected_source_dir {
            if src.is_dir() {
                return OutputResolution {
                    suggested_dir: src.to_path_buf(),
                    reason: "Original document folder".to_string(),
                };
            }
        }
        if let Some(ref custom) = self.remembered_output_dir {
            if custom.is_dir() {
                return OutputResolution {
                    suggested_dir: custom.clone(),
                    reason: "Remembered custom folder".to_string(),
                };
            }
        }
        OutputResolution {
            suggested_dir: default_documents_dir(),
            reason: "Default Documents folder".to_string(),
        }
    }
}
