//! Tauri shell for SpotifyDL.
//!
//! The React UI calls these commands with `invoke`. The commands hand work to
//! the in-process `spotdl_backend::Engine`, forward its events over the
//! `backend:event` Tauri event, and return typed results.

mod settings;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use spotdl_backend::{DownloadOptions, DownloadResult, Engine, EngineInfo, Event, ResolveResult};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;
use tokio::sync::{mpsc, oneshot};

use settings::{AppSettings, SettingsPatch};

const EVENT_CHANNEL: &str = "backend:event";
/// Events are small; 256 queued is plenty even while resolving.
const CHANNEL_SIZE: usize = 256;

struct AppState {
    engine: Arc<Engine>,
    next_job: AtomicU64,
}

impl AppState {
    fn next_job_id(&self, kind: &str) -> String {
        format!(
            "{kind}-{}",
            self.next_job.fetch_add(1, Ordering::Relaxed) + 1
        )
    }
}

async fn forward_events(app: AppHandle, mut rx: mpsc::Receiver<Event>) {
    while let Some(event) = rx.recv().await {
        let _ = app.emit(EVENT_CHANNEL, &event);
    }
}

#[tauri::command]
fn ping(state: State<'_, AppState>) -> EngineInfo {
    state.engine.info().clone()
}

#[tauri::command]
async fn resolve(
    app: AppHandle,
    state: State<'_, AppState>,
    urls: Vec<String>,
) -> Result<ResolveResult, String> {
    let (engine, id) = {
        let state = state.inner();
        (Arc::clone(&state.engine), state.next_job_id("resolve"))
    };

    let (tx, rx) = mpsc::channel::<Event>(CHANNEL_SIZE);
    let forward = tauri::async_runtime::spawn(forward_events(app, rx));
    let result = engine.resolve(id, urls, tx).await;
    let _ = forward.await;
    result
}

#[tauri::command]
async fn download(
    app: AppHandle,
    state: State<'_, AppState>,
    urls: Vec<String>,
    options: DownloadOptions,
) -> Result<DownloadResult, String> {
    let (engine, id) = {
        let state = state.inner();
        (Arc::clone(&state.engine), state.next_job_id("download"))
    };

    let (tx, rx) = mpsc::channel::<Event>(CHANNEL_SIZE);
    let forward = tauri::async_runtime::spawn(forward_events(app, rx));
    let result = engine.download(id, urls, options, tx).await;
    let _ = forward.await;
    result
}

#[tauri::command]
fn cancel(state: State<'_, AppState>) {
    state.engine.cancel();
}

#[tauri::command]
fn get_settings(app: AppHandle) -> AppSettings {
    settings::load_settings(&app)
}

#[tauri::command]
fn save_settings(app: AppHandle, patch: SettingsPatch) -> Result<AppSettings, String> {
    settings::save_settings(&app, patch)
}

#[tauri::command]
async fn pick_folder(app: AppHandle) -> Result<Option<String>, String> {
    let start = settings::load_settings(&app).output_dir;
    let (tx, rx) = oneshot::channel();
    let mut builder = app.dialog().file();
    if !start.is_empty() && std::path::Path::new(&start).is_dir() {
        builder = builder.set_directory(&start);
    }
    builder.pick_folder(move |folder| {
        let _ = tx.send(folder);
    });

    let folder = rx
        .await
        .map_err(|_| "The folder dialog closed unexpectedly.".to_owned())?;
    match folder {
        None => Ok(None),
        Some(path) => path
            .into_path()
            .map(|path| Some(path.display().to_string()))
            .map_err(|_| "Please choose a local folder.".to_owned()),
    }
}

#[tauri::command]
fn open_path(app: AppHandle, target: String) -> Result<(), String> {
    if target.trim().is_empty() {
        return Ok(());
    }
    app.opener()
        .open_path(target, None::<&str>)
        .map_err(|error| format!("Could not open that folder: {error}"))
}

#[tauri::command]
fn open_external(app: AppHandle, url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return Err("Only http(s) links can be opened.".to_owned());
    }
    app.opener()
        .open_url(trimmed, None::<&str>)
        .map_err(|error| format!("Could not open that link: {error}"))
}

#[tauri::command]
async fn read_clipboard() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut clipboard = arboard::Clipboard::new()
            .map_err(|error| format!("Could not read the clipboard: {error}"))?;
        clipboard
            .get_text()
            .map_err(|error| format!("Could not read the clipboard: {error}"))
    })
    .await
    .map_err(|error| format!("Could not read the clipboard: {error}"))?
}

#[tauri::command]
fn app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
fn open_logs(app: AppHandle) -> Result<(), String> {
    let dir = app
        .path()
        .app_log_dir()
        .map_err(|error| format!("Could not find the logs folder: {error}"))?;
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("Could not create the logs folder: {error}"))?;
    app.opener()
        .open_path(dir.display().to_string(), None::<&str>)
        .map_err(|error| format!("Could not open the logs folder: {error}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        // Keep single-instance first so it receives focus before plugins load.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let engine = tauri::async_runtime::block_on(Engine::new());
            app.manage(AppState {
                engine: Arc::new(engine),
                next_job: AtomicU64::new(0),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            resolve,
            download,
            cancel,
            get_settings,
            save_settings,
            pick_folder,
            open_path,
            open_external,
            read_clipboard,
            app_version,
            open_logs,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SpotifyDL");

    app.run(|app_handle, event| {
        if let tauri::RunEvent::ExitRequested { .. } = event
            && let Some(state) = app_handle.try_state::<AppState>()
        {
            state.engine.cancel();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_ids_are_unique_and_prefixed() {
        let state = AppState {
            engine: Arc::new(tauri::async_runtime::block_on(Engine::new())),
            next_job: AtomicU64::new(0),
        };
        assert_eq!(state.next_job_id("resolve"), "resolve-1");
        assert_eq!(state.next_job_id("download"), "download-2");
    }
}
