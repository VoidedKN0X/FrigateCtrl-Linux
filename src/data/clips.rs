// SPDX-License-Identifier: GPL-3.0-only
//! Recording clips and server exports downloaded from Frigate (Clips.kt): saved to
//! ~/Videos/FrigateCtrl, or handed to another app ("Share"). Shared copies sit in the cache for at
//! most an hour and are removed on start and on logout, so footage never lingers.

use std::path::PathBuf;

use anyhow::{Result, anyhow, bail};
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::api::{api, frigate};
use crate::i18n::{f, t};

pub const MAX_SECONDS: f64 = 3600.0;

fn clip_dir() -> PathBuf {
    super::prefs::cache_dir().join("clips")
}

/// Where saved clips go: the Videos folder's FrigateCtrl folder.
pub fn videos_dir() -> PathBuf {
    gtk::glib::user_special_dir(gtk::glib::UserDirectory::Videos).unwrap_or_else(|| gtk::glib::home_dir().join("Videos")).join("FrigateCtrl")
}

fn stamp(start: f64) -> String {
    gtk::glib::DateTime::from_unix_local(start as i64).ok().and_then(|d| d.format("%Y-%m-%d_%H-%M-%S").ok()).map(|s| s.to_string()).unwrap_or_else(|| (start as i64).to_string())
}

/// Camera names come from the server, so only safe characters make it into a file name.
fn file_name(camera: &str, start: f64) -> String {
    let cam: String = camera.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).take(64).collect();
    format!("{}_{}.mp4", if cam.is_empty() { "camera".into() } else { cam }, stamp(start))
}

fn export_file_name(e: &frigate::Export) -> String {
    let base: String = e.name.chars().map(|c| if c.is_ascii_alphanumeric() || " _-".contains(c) { c } else { '_' }).collect::<String>().trim().replace(' ', "_").chars().take(80).collect();
    if base.is_empty() { file_name(&e.camera, e.date) } else { format!("{base}.mp4") }
}

/// Removes temporary clips older than an hour (or all of them).
pub fn cleanup(all: bool) {
    let Ok(rd) = std::fs::read_dir(clip_dir()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).map(|d| d.as_secs() > 3600).unwrap_or(true);
        if all || old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Downloads `path` from the server into the cache as `name`. `progress` gets 0..1 when the size is known.
async fn download(path: &str, name: &str, progress: impl Fn(f64) + Send) -> Result<PathBuf> {
    let dir = clip_dir();
    tokio::fs::create_dir_all(&dir).await?;
    cleanup(false);
    let out = dir.join(name);
    if out.parent() != Some(dir.as_path()) {
        bail!(t("Invalid clip name"));
    }
    let r: Result<()> = async {
        let a = api();
        let url = a.url(path);
        a.check_url(&url)?;
        // Frigate stitches the clip together on request, which can take a while for long ranges.
        let resp = a.authed(a.stream_client()?.get(&url)).timeout(std::time::Duration::from_secs(600)).send().await.map_err(|e| anyhow!(a.describe(&e)))?;
        let code = resp.status().as_u16();
        if code == 404 {
            bail!(t("No recordings in that range"));
        }
        if !(200..300).contains(&code) {
            bail!(f("HTTP {a0}", &[("a0", &code as &dyn std::fmt::Display)]));
        }
        let total = resp.content_length().unwrap_or(0);
        let mut file = tokio::fs::File::create(&out).await.map_err(|_| anyhow!(t("Couldn't create the file")))?;
        let mut done = 0u64;
        let mut last = -1i64;
        let mut s = resp.bytes_stream();
        while let Some(chunk) = s.next().await {
            let c = chunk?;
            file.write_all(&c).await.map_err(|_| anyhow!(t("Couldn't write the file")))?;
            done += c.len() as u64;
            if total > 0 {
                let step = (done * 100 / total) as i64;
                if step != last {
                    last = step;
                    progress(step as f64 / 100.0);
                }
            }
        }
        file.flush().await?;
        if done < 1024 {
            bail!(t("No recordings in that range"));
        }
        Ok(())
    }
    .await;
    if let Err(e) = r {
        // Never leave a partial recording behind.
        let _ = tokio::fs::remove_file(&out).await;
        return Err(e);
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o600));
    }
    Ok(out)
}

/// Moves a downloaded clip into ~/Videos/FrigateCtrl. Returns its file name.
async fn keep(file: PathBuf) -> Result<String> {
    let dir = videos_dir();
    tokio::fs::create_dir_all(&dir).await.map_err(|_| anyhow!(t("Couldn't create the file")))?;
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let mut dest = dir.join(&name);
    let mut n = 2;
    while dest.exists() {
        let stem = name.trim_end_matches(".mp4");
        dest = dir.join(format!("{stem}-{n}.mp4"));
        n += 1;
    }
    if tokio::fs::rename(&file, &dest).await.is_err() {
        tokio::fs::copy(&file, &dest).await.map_err(|_| anyhow!(t("Couldn't write the file")))?;
        let _ = tokio::fs::remove_file(&file).await;
    }
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644));
    }
    Ok(dest.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(name))
}

pub async fn save_clip(camera: String, start: f64, end: f64) -> Result<String> {
    let f = download(&frigate::clip_url(&camera, start, end), &file_name(&camera, start), |_| {}).await?;
    keep(f).await
}

pub async fn share_clip(camera: String, start: f64, end: f64) -> Result<PathBuf> {
    download(&frigate::clip_url(&camera, start, end), &file_name(&camera, start), |_| {}).await
}

pub async fn save_export(e: frigate::Export, progress: impl Fn(f64) + Send) -> Result<String> {
    let f = download(&e.video_path, &export_file_name(&e), progress).await?;
    keep(f).await
}

pub async fn share_export(e: frigate::Export, progress: impl Fn(f64) + Send) -> Result<PathBuf> {
    download(&e.video_path, &export_file_name(&e), progress).await
}
