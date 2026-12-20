//! Settings stored in Tauri's app-config folder.
//!
//! Everything except the Spotify client secret is plain JSON. The secret lives
//! in the OS keychain (Windows Credential Manager, macOS Keychain, Secret
//! Service on Linux) and is never written to the config file.

use std::fs;
use std::path::Path;

use keyring::Entry;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

const KEYRING_SERVICE: &str = "com.soroush.spotifydl";
const KEYRING_USER: &str = "spotify-client-secret";

const FORMATS: &[&str] = &["mp3", "m4a", "flac", "wav", "ogg", "opus"];
const PROVIDERS: &[&str] = &[
    "youtube-music",
    "youtube",
    "soundcloud",
    "bandcamp",
    "piped",
];
const BITRATES: &[&str] = &["128k", "192k", "256k", "320k"];
const DEFAULT_OUTPUT: &str = "{artists} - {title}.{output-ext}";
const DEFAULT_BITRATE: &str = "320k";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub output_dir: String,
    pub format: String,
    pub bitrate: String,
    pub audio_provider: String,
    pub overwrite: String,
    pub threads: i64,
    pub generate_lrc: bool,
    pub skip_album_art: bool,
    pub output: String,
    pub spotify_client_id: String,
    pub spotify_client_secret: String,
    pub use_official_api: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            output_dir: String::new(),
            format: "mp3".to_owned(),
            bitrate: DEFAULT_BITRATE.to_owned(),
            audio_provider: "youtube-music".to_owned(),
            overwrite: "skip".to_owned(),
            threads: 4,
            generate_lrc: false,
            skip_album_art: false,
            output: DEFAULT_OUTPUT.to_owned(),
            spotify_client_id: String::new(),
            spotify_client_secret: String::new(),
            use_official_api: false,
        }
    }
}

/// Partial update sent by the UI. Missing fields keep their current values.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsPatch {
    pub output_dir: Option<String>,
    pub format: Option<String>,
    pub bitrate: Option<String>,
    pub audio_provider: Option<String>,
    pub overwrite: Option<String>,
    pub threads: Option<i64>,
    pub generate_lrc: Option<bool>,
    pub skip_album_art: Option<bool>,
    pub output: Option<String>,
    pub spotify_client_id: Option<String>,
    pub spotify_client_secret: Option<String>,
    pub use_official_api: Option<bool>,
}

impl SettingsPatch {
    fn apply(self, target: &mut AppSettings) {
        if let Some(value) = self.output_dir {
            target.output_dir = value;
        }
        if let Some(value) = self.format {
            target.format = value;
        }
        if let Some(value) = self.bitrate {
            target.bitrate = value;
        }
        if let Some(value) = self.audio_provider {
            target.audio_provider = value;
        }
        if let Some(value) = self.overwrite {
            target.overwrite = value;
        }
        if let Some(value) = self.threads {
            target.threads = value;
        }
        if let Some(value) = self.generate_lrc {
            target.generate_lrc = value;
        }
        if let Some(value) = self.skip_album_art {
            target.skip_album_art = value;
        }
        if let Some(value) = self.output {
            target.output = value;
        }
        if let Some(value) = self.spotify_client_id {
            target.spotify_client_id = value;
        }
        if let Some(value) = self.spotify_client_secret {
            target.spotify_client_secret = value;
        }
        if let Some(value) = self.use_official_api {
            target.use_official_api = value;
        }
    }
}

fn defaults(app: &AppHandle) -> AppSettings {
    let downloads = app
        .path()
        .download_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."));
    AppSettings {
        output_dir: downloads.join("SpotifyDL").display().to_string(),
        ..AppSettings::default()
    }
}

fn settings_file(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|dir| dir.join("settings.json"))
        .map_err(|error| format!("Could not find the app config folder: {error}"))
}

/// Keep stored values valid even if the file was edited by hand.
pub fn sanitize(mut settings: AppSettings, base: &AppSettings) -> AppSettings {
    if !FORMATS.contains(&settings.format.as_str()) {
        settings.format = base.format.clone();
    }
    if !PROVIDERS.contains(&settings.audio_provider.as_str()) {
        settings.audio_provider = base.audio_provider.clone();
    }
    if !BITRATES.contains(&settings.bitrate.as_str()) {
        settings.bitrate = base.bitrate.clone();
    }
    if settings.overwrite != "skip" && settings.overwrite != "force" {
        settings.overwrite = "skip".to_owned();
    }
    settings.threads = settings.threads.clamp(1, 16);
    if settings.output_dir.trim().is_empty() {
        settings.output_dir = base.output_dir.clone();
    }
    settings.output = if settings.output.trim().is_empty() {
        DEFAULT_OUTPUT.to_owned()
    } else {
        settings.output.trim().to_owned()
    };
    settings.spotify_client_id = settings.spotify_client_id.trim().to_owned();
    settings.spotify_client_secret = settings.spotify_client_secret.trim().to_owned();
    settings
}

/// JSON for disk never contains the client secret, even if it is non-empty in
/// memory when this is called.
fn serialize_for_disk(settings: &AppSettings) -> Result<String, String> {
    let mut value = serde_json::to_value(settings)
        .map_err(|error| format!("Could not encode settings: {error}"))?;
    if let Some(object) = value.as_object_mut() {
        object.remove("spotifyClientSecret");
    }
    serde_json::to_string_pretty(&value)
        .map_err(|error| format!("Could not encode settings: {error}"))
}

fn read_secret() -> String {
    let Ok(entry) = Entry::new(KEYRING_SERVICE, KEYRING_USER) else {
        return String::new();
    };
    entry.get_password().unwrap_or_default()
}

fn write_secret(secret: &str) -> Result<(), String> {
    let entry = Entry::new(KEYRING_SERVICE, KEYRING_USER)
        .map_err(|error| format!("Could not open the OS keychain: {error}"))?;

    if secret.is_empty() {
        match entry.delete_credential() {
            Ok(()) => Ok(()),
            Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!(
                "Could not clear the Spotify client secret from the OS keychain: {error}"
            )),
        }
    } else {
        entry.set_password(secret).map_err(|error| {
            format!("Could not save the Spotify client secret to the OS keychain: {error}")
        })
    }
}

fn load_from_file(path: &Path, base: &AppSettings) -> AppSettings {
    let Ok(contents) = fs::read_to_string(path) else {
        return base.clone();
    };
    match serde_json::from_str::<AppSettings>(&contents) {
        Ok(raw) => sanitize(raw, base),
        Err(_) => base.clone(),
    }
}

pub fn load_settings(app: &AppHandle) -> AppSettings {
    let base = defaults(app);
    let mut settings = settings_file(app)
        .map(|path| load_from_file(&path, &base))
        .unwrap_or_else(|_| base.clone());
    // The keychain is the source of truth; any secret in old JSON is ignored.
    settings.spotify_client_secret = read_secret();
    settings
}

pub fn save_settings(app: &AppHandle, patch: SettingsPatch) -> Result<AppSettings, String> {
    let base = defaults(app);
    let current = load_settings(app);
    let secret_changed = patch.spotify_client_secret.is_some();

    let mut next = current;
    patch.apply(&mut next);
    let next = sanitize(next, &base);

    if secret_changed {
        write_secret(&next.spotify_client_secret)?;
    }

    let path = settings_file(app)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("Could not create the settings folder: {error}"))?;
    }
    let json = serialize_for_disk(&next)?;
    fs::write(&path, json).map_err(|error| format!("Could not save settings: {error}"))?;

    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> AppSettings {
        AppSettings {
            output_dir: "C:\\Music".to_owned(),
            ..AppSettings::default()
        }
    }

    #[test]
    fn sanitizes_unknown_values() {
        let raw = AppSettings {
            format: "exe".to_owned(),
            bitrate: "999k".to_owned(),
            audio_provider: "napster".to_owned(),
            overwrite: "maybe".to_owned(),
            threads: 500,
            output_dir: "  ".to_owned(),
            output: "   ".to_owned(),
            spotify_client_id: "  id  ".to_owned(),
            ..AppSettings::default()
        };
        let clean = sanitize(raw, &base());
        assert_eq!(clean.format, "mp3");
        assert_eq!(clean.bitrate, "320k");
        assert_eq!(clean.audio_provider, "youtube-music");
        assert_eq!(clean.overwrite, "skip");
        assert_eq!(clean.threads, 16);
        assert_eq!(clean.output_dir, "C:\\Music");
        assert_eq!(clean.output, DEFAULT_OUTPUT);
        assert_eq!(clean.spotify_client_id, "id");
    }

    #[test]
    fn disk_json_never_contains_the_secret() {
        let settings = AppSettings {
            spotify_client_secret: "super-secret-value".to_owned(),
            ..AppSettings::default()
        };
        let json = serialize_for_disk(&settings).unwrap();
        assert!(!json.contains("super-secret-value"));
        assert!(!json.contains("spotifyClientSecret"));
        let parsed: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.format, "mp3");
        assert_eq!(parsed.spotify_client_secret, "");
    }

    /// Uses the real OS keychain through the `keyring` crate. Run with
    /// `cargo test keychain_roundtrip -- --ignored`.
    #[test]
    #[ignore = "uses the OS keychain"]
    fn keychain_roundtrip() {
        let service = format!("com.soroush.spotifydl.test-{}", std::process::id());
        let entry = Entry::new(&service, "secret").expect("keychain entry");
        entry.set_password("s3cret").expect("set password");
        assert_eq!(entry.get_password().unwrap(), "s3cret");
        entry.delete_credential().expect("delete password");
        assert!(matches!(entry.get_password(), Err(keyring::Error::NoEntry)));
    }
}
