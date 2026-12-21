//! What the app remembers between runs: the server address and username in a small JSON file,
//! and the session token in the OS keychain (Keychain, Credential Manager, Secret Service).
//! If the keychain isn't available the session isn't saved, and you sign in each time.

use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const KEYRING_SERVICE: &str = "dendrop-rust";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub server: String,
    pub username: String,
}

fn settings_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "DenDrop-Rust")
        .map(|d| d.config_dir().join("settings.json"))
}

pub fn load_settings() -> Settings {
    settings_path()
        .and_then(|p| fs::read(p).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &Settings) {
    let Some(path) = settings_path() else { return };
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(settings) {
        let _ = fs::write(path, json);
    }
}

/// The keychain entry for a session on one server (a session only works on the server that made it).
fn entry(server: &str) -> Option<keyring::Entry> {
    keyring::Entry::new(KEYRING_SERVICE, server).ok()
}

pub fn load_session(server: &str) -> Option<String> {
    entry(server)?.get_password().ok().filter(|s| !s.is_empty())
}

pub fn save_session(server: &str, session: &str) {
    if let Some(e) = entry(server) {
        let _ = e.set_password(session);
    }
}

pub fn forget_session(server: &str) {
    if let Some(e) = entry(server) {
        let _ = e.delete_credential();
    }
}
