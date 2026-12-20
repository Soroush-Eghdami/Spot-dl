//! Finding the external sidecars we rely on: `yt-dlp` and `ffmpeg`.
//!
//! Resolution order is: explicit env var, next to our executable (packaged
//! sidecar), a dev `vendor/` folder, then `PATH`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

/// Version probes should be fast; a hung sidecar must not stall startup.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// `YTDLP_PATH`, the packaged sidecar, `backend-rs/vendor/`, or `PATH`.
pub fn locate_ytdlp() -> Option<PathBuf> {
    let name = exe_name("yt-dlp");

    if let Some(path) = env_path("YTDLP_PATH") {
        return Some(path);
    }

    let dir = exe_dir();
    if let Some(dir) = &dir {
        let sidecar = dir.join(&name);
        if sidecar.is_file() {
            return Some(sidecar);
        }

        // In a dev checkout, walk up until we find a vendor folder. This also
        // works for test binaries under target/debug/deps.
        for ancestor in dir.ancestors() {
            for candidate in [
                ancestor.join("vendor").join(&name),
                ancestor.join("backend-rs").join("vendor").join(&name),
            ] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    find_on_path(&name)
}

/// `FFMPEG_PATH`, next to our executable, or `PATH`.
pub fn locate_ffmpeg() -> Option<PathBuf> {
    let name = exe_name("ffmpeg");

    if let Some(path) = env_path("FFMPEG_PATH") {
        return Some(path);
    }

    let sidecar = exe_dir().map(|dir| dir.join(&name));
    if let Some(sidecar) = sidecar
        && sidecar.is_file()
    {
        return Some(sidecar);
    }

    find_on_path(&name)
}

pub async fn ytdlp_version() -> Option<String> {
    let path = locate_ytdlp()?;
    first_line(&path, &["--version"]).await
}

pub async fn ffmpeg_version() -> Option<String> {
    let path = locate_ffmpeg()?;
    first_line(&path, &["-version"]).await
}

fn exe_name(stem: &str) -> String {
    if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

fn exe_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent().map(Path::to_path_buf)
}

fn env_path(key: &str) -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var(key).ok()?);
    path.is_file().then_some(path)
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

/// First line of a tool's version output, if the tool answers in time.
async fn first_line(program: &Path, args: &[&str]) -> Option<String> {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);

    let output = tokio::time::timeout(VERSION_TIMEOUT, command.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
}
