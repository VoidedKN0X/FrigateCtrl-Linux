// SPDX-License-Identifier: GPL-3.0-only
//! Frigate's HTTP API (FrigateApi.kt, Explore.kt, ExportLogic.kt, PreviewScrub.kt): what the
//! screens ask for, read leniently so the app keeps working across Frigate versions (0.14 and newer).

use std::sync::RwLock;

use anyhow::Result;
use reqwest::Method;
use serde_json::{Value, json};

use super::{J, api, enc};
use crate::i18n::t;

// ---------- models ----------

#[derive(Clone, Debug)]
pub struct Stream {
    pub label: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Camera {
    pub name: String,
    pub enabled: bool,
    pub streams: Vec<Stream>,
    pub has_onvif: bool,
    pub order: i64,
    pub has_audio_detection: bool,
    pub has_notifications: bool,
}

impl Camera {
    pub fn display_name(&self) -> String {
        crate::data::session::pretty(&self.name)
    }
    /// The stream for the live wall: the camera's sub-stream when its streams name one, else its first.
    pub fn wall_stream(&self) -> String {
        let low = self.streams.iter().find(|s| {
            let text = format!("{} {}", s.label, s.name).to_lowercase();
            text.contains("sub") || text.contains("low") || text.contains("sd")
        });
        low.or(self.streams.first()).map(|s| s.name.clone()).unwrap_or_else(|| self.name.clone())
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub cameras: Vec<String>,
    pub order: i64,
}

#[derive(Clone, Debug)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub motion: i64,
    pub duration: f64,
}

#[derive(Clone, Debug)]
pub struct Review {
    pub id: String,
    pub camera: String,
    pub start: f64,
    pub end: Option<f64>,
    pub severity: String,
    pub labels: Vec<String>,
    pub thumb_path: Option<String>,
    pub reviewed: bool,
    pub detections: Vec<String>,
}

impl Review {
    pub fn is_alert(&self) -> bool {
        self.severity == "alert"
    }
}

#[derive(Clone, Debug)]
pub struct Export {
    pub id: String,
    pub camera: String,
    pub name: String,
    pub date: f64,
    pub video_path: String,
    pub thumb_path: Option<String>,
    pub in_progress: bool,
}

#[derive(Clone, Debug)]
pub struct ExportJob {
    pub id: String,
    pub status: String,
    pub percent: Option<f64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ExportProgress {
    Queued,
    Running(Option<f64>),
    Ready,
    Failed(Option<String>),
    Unknown,
}

impl ExportProgress {
    pub fn finished(&self) -> bool {
        matches!(self, ExportProgress::Ready | ExportProgress::Failed(_))
    }
    /// From the server's job for the export (0.18+) and its entry in /api/exports.
    pub fn of(job: Option<&ExportJob>, item: Option<&Export>, since_start: f64) -> ExportProgress {
        if let Some(j) = job {
            match j.status.to_lowercase().as_str() {
                "queued" => return ExportProgress::Queued,
                "running" => return ExportProgress::Running(j.percent.map(|p| (p / 100.0).clamp(0.0, 1.0))),
                "failed" | "cancelled" => return ExportProgress::Failed(j.error.clone()),
                _ => {}
            }
        }
        match item {
            None if since_start > 120.0 => ExportProgress::Failed(None),
            None => ExportProgress::Unknown,
            Some(i) if i.in_progress => ExportProgress::Running(None),
            Some(_) => ExportProgress::Ready,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Ptz {
    pub features: Vec<String>,
    pub presets: Vec<String>,
}

impl Ptz {
    pub fn pan_tilt(&self) -> bool {
        self.features.iter().any(|f| f == "pt")
    }
    pub fn zoom(&self) -> bool {
        self.features.iter().any(|f| f == "zoom")
    }
    pub fn focus(&self) -> bool {
        self.features.iter().any(|f| f == "focus")
    }
}

#[derive(Clone, Debug)]
pub struct Tracked {
    pub id: String,
    pub camera: String,
    pub label: String,
    pub sub_label: Option<String>,
    pub start: f64,
    pub end: Option<f64>,
    pub score: Option<f64>,
    pub zones: Vec<String>,
    pub has_snapshot: bool,
    pub description: Option<String>,
    /// The number plate Frigate read on this object (0.16 and newer).
    pub plate: Option<String>,
}

impl Tracked {
    /// Who or which one it is: the recognised name and the number plate, as far as Frigate knows them.
    pub fn known_as(&self) -> Vec<&str> {
        let plate = self.plate.as_deref().filter(|p| Some(*p) != self.sub_label.as_deref());
        self.sub_label.as_deref().into_iter().chain(plate).collect()
    }
}

#[derive(Clone, Debug, Default)]
pub struct ExploreFilter {
    pub camera: Option<String>,
    pub label: Option<String>,
    /// 0 = any time.
    pub hours: i64,
    pub query: String,
    /// Only objects recognised as this person or thing (Frigate's sub label).
    pub name: Option<String>,
    /// Only objects with this number plate.
    pub plate: Option<String>,
}

pub const EXPLORE_PAGE: usize = 50;

#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub friendly: String,
}

#[derive(Clone, Debug, Default)]
pub struct Profiles {
    pub list: Vec<Profile>,
    pub active: Option<String>,
}

#[derive(Clone, Debug)]
pub struct MotionHit {
    pub time: f64,
    pub change: f64,
}

#[derive(Clone, Debug)]
pub struct MotionStatus {
    pub status: String,
    pub hits: Vec<MotionHit>,
    pub progress: Option<f64>,
    pub message: Option<String>,
}

impl MotionStatus {
    pub fn running(&self) -> bool {
        self.status == "queued" || self.status == "running"
    }
}

#[derive(Clone, Debug)]
pub struct PreviewClip {
    pub src: String,
    pub start: f64,
    pub end: f64,
}

/// "0.18.2-6a1b2c3" → (0, 18, 2).
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let t = text.trim().trim_matches('"').trim_start_matches('v');
    let mut parts = t.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
    let a = parts.next()?.parse().ok()?;
    let b = parts.next()?.parse().ok()?;
    let c = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((a, b, c))
}

/// Ids made by the server (review items, events, jobs): only plain characters go back into a path.
pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}

/// Frigate stores media paths as /media/frigate/...; its web server serves them from its root.
fn web_path(p: &str) -> String {
    p.strip_prefix("/media/frigate").unwrap_or(p).to_string()
}

fn strings(v: &Value) -> Vec<String> {
    super::json::arr(v).iter().filter_map(|x| x.as_str().map(str::to_string)).filter(|s| !s.trim().is_empty()).collect()
}

fn nowf() -> f64 {
    gtk::glib::real_time() as f64 / 1e6
}

fn ts3(t: f64) -> String {
    format!("{t:.3}")
}

// ---------- what the config says ----------

#[derive(Default)]
struct ConfigInfo {
    groups: Vec<Group>,
    ice: Vec<Value>,
    birdseye: bool,
    semantic: bool,
    faces: bool,
}

static INFO: RwLock<Option<ConfigInfo>> = RwLock::new(None);
static VERSION: RwLock<Option<(String, Option<(u32, u32, u32)>)>> = RwLock::new(None);

pub fn groups() -> Vec<Group> {
    INFO.read().unwrap().as_ref().map(|i| i.groups.clone()).unwrap_or_default()
}
pub fn birdseye_live() -> bool {
    INFO.read().unwrap().as_ref().map(|i| i.birdseye).unwrap_or(false)
}
pub fn semantic_search() -> bool {
    INFO.read().unwrap().as_ref().map(|i| i.semantic).unwrap_or(false)
}
/// The server recognises faces, so its face library can be shown.
pub fn face_recognition() -> bool {
    INFO.read().unwrap().as_ref().is_some_and(|i| i.faces)
}
/// go2rtc's WebRTC ICE servers (for talk); none when go2rtc lists none.
pub fn ice_servers() -> Vec<Value> {
    INFO.read().unwrap().as_ref().map(|i| i.ice.clone()).unwrap_or_default()
}

pub fn forget_cached() {
    *INFO.write().unwrap() = None;
    *VERSION.write().unwrap() = None;
}

/// The cameras from /api/config, in their UI order (also reads groups, Birdseye, semantic search).
pub async fn cameras() -> Result<Vec<Camera>> {
    let root = api().get_json("/api/config").await?;
    let mut groups: Vec<Group> = root
        .o("camera_groups")
        .as_object()
        .map(|g| g.iter().filter_map(|(k, o)| Some(Group { name: k.clone(), cameras: strings(o.get("cameras")?), order: o.i("order") })).collect())
        .unwrap_or_default();
    groups.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(&b.name)));
    let ice = root.o("go2rtc").o("webrtc").a("ice_servers").to_vec();
    let birdseye = root.o("birdseye").b("enabled") && root.o("birdseye").b("restream");
    let semantic = root.o("semantic_search").b("enabled");
    let faces = root.o("face_recognition").b("enabled");
    *INFO.write().unwrap() = Some(ConfigInfo { groups, ice, birdseye, semantic, faces });
    let mut list = vec![];
    if let Some(cams) = root.o("cameras").as_object() {
        for (name, c) in cams {
            let live = c.o("live");
            let mut streams: Vec<Stream> = live.o("streams").as_object().map(|s| s.iter().map(|(k, v)| Stream { label: k.clone(), name: v.as_str().unwrap_or(k).to_string() }).collect()).unwrap_or_default();
            if streams.is_empty() {
                let sn = live.s("stream_name").unwrap_or_else(|| name.clone());
                streams.push(Stream { label: t("Main").into(), name: sn });
            }
            let audio = c.o("audio");
            let notif = c.o("notifications");
            list.push(Camera {
                name: name.clone(),
                enabled: c.bo("enabled", true),
                streams,
                has_onvif: c.o("onvif").s("host").map(|h| !h.trim().is_empty()).unwrap_or(false),
                order: c.o("ui").i("order"),
                has_audio_detection: audio.b("enabled_in_config") || audio.b("enabled"),
                has_notifications: notif.b("enabled_in_config") || notif.b("enabled"),
            });
        }
    }
    list.sort_by(|a, b| a.order.cmp(&b.order).then(a.name.cmp(&b.name)));
    Ok(list)
}

pub async fn version() -> Option<String> {
    let base = api().base();
    if let Some((b, _)) = VERSION.read().unwrap().as_ref() {
        if *b == base {
            return VERSION.read().unwrap().as_ref().and_then(|v| v.1.map(|(a, b, c)| format!("{a}.{b}.{c}")));
        }
    }
    let text = api().get_text("/api/version").await.ok()?;
    let v = text.trim().trim_matches('"').to_string();
    Some(v)
}

/// The server's Frigate version, read once per server.
pub async fn frigate_version() -> Option<(u32, u32, u32)> {
    let base = api().base();
    if let Some((b, v)) = VERSION.read().unwrap().as_ref() {
        if *b == base {
            return *v;
        }
    }
    let v = api().get_text("/api/version").await.ok().and_then(|t| parse_version(&t));
    if v.is_some() {
        *VERSION.write().unwrap() = Some((base, v));
    }
    v
}

/// Profiles and motion search exist from Frigate 0.18 on.
pub async fn is_018() -> bool {
    frigate_version().await.map(|v| v >= (0, 18, 0)).unwrap_or(false)
}

// ---------- recordings and review ----------

pub async fn recordings(camera: &str, after: f64, before: f64) -> Result<Vec<Segment>> {
    let v = api().get_json(&format!("/api/{}/recordings?after={}&before={}", enc(camera), after as i64, before as i64 + 1)).await?;
    let mut out: Vec<Segment> = super::json::arr(&v)
        .iter()
        .filter_map(|o| {
            let s = o.d("start_time")?;
            let e = o.d("end_time")?;
            Some(Segment { start: s, end: e, motion: o.i("motion"), duration: o.d("duration").unwrap_or(e - s) })
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

fn parse_review(o: &Value) -> Review {
    let data = o.o("data");
    let mut labels: Vec<String> = strings(data.get("objects").unwrap_or(&Value::Null)).into_iter().map(|l| l.split('-').next().unwrap_or("").to_string()).collect();
    labels.extend(strings(data.get("audio").unwrap_or(&Value::Null)));
    let mut seen = std::collections::HashSet::new();
    labels.retain(|l| !l.is_empty() && seen.insert(l.clone()));
    Review {
        id: o.s("id").unwrap_or_default(),
        camera: o.s("camera").unwrap_or_default(),
        start: o.d("start_time").unwrap_or(0.0),
        end: o.get("end_time").and_then(|v| v.as_f64()),
        severity: o.s("severity").unwrap_or_default(),
        labels,
        thumb_path: o.s("thumb_path").map(|p| web_path(&p)),
        reviewed: o.b("has_been_reviewed"),
        detections: strings(data.get("detections").unwrap_or(&Value::Null)),
    }
}

/// Review items of a camera ("all" for every camera) in a range, oldest first.
pub async fn reviews(camera: &str, after: f64, before: f64) -> Result<Vec<Review>> {
    let v = api().get_json(&format!("/api/review?cameras={}&after={}&before={}&limit=500", enc(camera), after as i64, before as i64 + 1)).await?;
    let mut out: Vec<Review> = super::json::arr(&v).iter().map(parse_review).collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

/// Unreviewed review items of every camera going on after `after`, newest first (the alert check).
pub async fn unreviewed_since(after: f64) -> Result<Vec<Review>> {
    let v = api().get_json(&format!("/api/review?after={}&reviewed=0&limit=50", after as i64)).await?;
    let mut out: Vec<Review> = super::json::arr(&v).iter().map(parse_review).collect();
    out.sort_by(|a, b| b.start.total_cmp(&a.start));
    Ok(out)
}

pub async fn review(id: &str) -> Option<Review> {
    if !id_ok(id) {
        return None;
    }
    let v = api().get_json(&format!("/api/review/{}", enc(id))).await.ok()?;
    v.is_object().then(|| parse_review(&v))
}

/// Mark review items reviewed (or not) for the logged-in user.
pub async fn set_reviewed(ids: Vec<String>, reviewed: bool) -> Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    if reviewed {
        api().call(Method::POST, "/api/reviews/viewed", Some(json!({"ids": ids, "reviewed": true}))).await?;
    } else {
        for id in ids {
            api().call(Method::DELETE, &format!("/api/review/{}/viewed", enc(&id)), None).await?;
        }
    }
    Ok(())
}

/// Every object label Frigate has seen (for the filters).
pub async fn labels() -> Vec<String> {
    let Ok(v) = api().get_json("/api/labels").await else { return vec![] };
    let mut l = strings(&v);
    l.sort();
    l.dedup();
    l
}

/// The names Frigate has recognised objects as (faces, and what other integrations set); empty when
/// none or unknown.
pub async fn sub_labels() -> Vec<String> {
    known("/api/sub_labels").await
}

/// The number plates Frigate has read; empty when none or when the server doesn't read plates.
pub async fn plates() -> Vec<String> {
    known("/api/recognized_license_plates").await
}

/// Without the values that have a comma: the server splits a filter on commas, so they can't be asked for.
async fn known(path: &str) -> Vec<String> {
    let Ok(v) = api().get_json(path).await else { return vec![] };
    let mut l: Vec<String> = strings(&v).into_iter().filter(|s| s.chars().count() <= 64 && !s.contains(',')).collect();
    l.sort_by_key(|s| s.to_lowercase());
    l.dedup();
    l
}

// ---------- URLs ----------

pub fn latest_jpg(camera: &str, height: i32) -> String {
    format!("/api/{}/latest.jpg?h={height}", enc(camera))
}

pub fn snapshot_at(camera: &str, t: f64, height: i32) -> String {
    format!("/api/{}/recordings/{t:.2}/snapshot.jpg?height={height}", enc(camera))
}

pub fn event_snapshot(id: &str, height: i32) -> String {
    format!("/api/events/{}/snapshot.jpg?h={height}&height={height}", enc(id))
}

/// A tracked object's small picture (Frigate converts it to the extension asked for).
pub fn event_thumbnail(id: &str) -> String {
    format!("/api/events/{}/thumbnail.jpg", enc(id))
}

pub fn vod_url(camera: &str, start: i64, end: i64) -> String {
    format!("/vod/{}/start/{start}/end/{end}/index.m3u8", enc(camera))
}

pub fn clip_url(camera: &str, start: f64, end: f64) -> String {
    format!("/api/{}/start/{start:.1}/end/{end:.1}/clip.mp4", enc(camera))
}

pub fn preview_frame_url(name: &str) -> String {
    format!("/api/preview/{}/thumbnail.webp", enc(name))
}

// ---------- exports ----------

pub async fn exports() -> Result<Vec<Export>> {
    let v = api().get_json("/api/exports").await?;
    let mut out: Vec<Export> = super::json::arr(&v)
        .iter()
        .map(|o| Export {
            id: o.s("id").unwrap_or_default(),
            camera: o.s("camera").unwrap_or_default(),
            name: o.s("name").unwrap_or_default(),
            date: o.d("date").filter(|d| d.is_finite()).unwrap_or(0.0),
            video_path: web_path(&o.s("video_path").unwrap_or_default()),
            thumb_path: o.s("thumb_path").map(|p| web_path(&p)),
            in_progress: o.b("in_progress"),
        })
        .collect();
    out.sort_by(|a, b| b.date.total_cmp(&a.date));
    Ok(out)
}

fn parse_job(o: &Value) -> Option<ExportJob> {
    let id = o.s("id")?;
    Some(ExportJob {
        id,
        status: o.s("status").unwrap_or_default(),
        percent: o.d("progress_percent").filter(|p| p.is_finite()),
        error: o.s("error_message").filter(|e| e != "null").map(|e| super::clean_message(&e)),
    })
}

/// The job behind an export (0.18+), or None (older server, or finished).
pub async fn export_job(id: &str) -> Option<ExportJob> {
    let v = api().get_json(&format!("/api/jobs/export/{}", enc(id))).await.ok()?;
    parse_job(&v)
}

pub async fn export_jobs() -> Vec<ExportJob> {
    let Ok(v) = api().get_json("/api/jobs/export").await else { return vec![] };
    super::json::arr(&v).iter().take(200).filter_map(parse_job).collect()
}

/// Asks Frigate to export a range as an MP4 on the server (25× time-lapse optional). Frigate 0.18
/// dropped `playback`: a time-lapse there is a custom export with Frigate's default time-lapse settings.
pub async fn start_export(camera: &str, start: f64, end: f64, name: &str, timelapse: bool) -> Result<Option<String>> {
    let (a, b) = (start.min(end), start.max(end));
    let range = format!("{}/start/{}/end/{}", enc(camera), a.floor() as i64, b.ceil() as i64);
    let new_api = frigate_version().await.map(|v| v >= (0, 18, 0)).unwrap_or(false);
    let mut body = json!({"source": "recordings"});
    let path = if timelapse && new_api {
        format!("/api/export/custom/{range}")
    } else {
        if !new_api {
            body["playback"] = json!(if timelapse { "timelapse_25x" } else { "realtime" });
        }
        format!("/api/export/{range}")
    };
    if !name.trim().is_empty() {
        body["name"] = json!(name.trim().chars().take(256).collect::<String>());
    }
    let text = api().call(Method::POST, &path, Some(body)).await?;
    Ok(serde_json::from_str::<Value>(&text).ok().and_then(|v| v.s("export_id")))
}

/// Frigate 0.16 renames with PATCH /api/export/<id>/rename; 0.14 and 0.15 take the name in the path.
/// The older form goes first: on 0.16 that path doesn't exist, so nothing is renamed to "rename".
pub async fn rename_export(id: &str, name: &str) -> Result<()> {
    let clean: String = name.trim().chars().take(256).collect();
    anyhow::ensure!(!clean.is_empty(), "empty name");
    let legacy = format!("/api/export/{}/{}", enc(id), enc(&clean.replace('/', "-")));
    match api().call(Method::PATCH, &legacy, None).await {
        Ok(_) => return Ok(()),
        Err(e) if [404, 405, 422].contains(&super::code_of(&e)) => {}
        Err(e) => return Err(e),
    }
    api().call(Method::PATCH, &format!("/api/export/{}/rename", enc(id)), Some(json!({"name": clean}))).await?;
    Ok(())
}

/// Frigate 0.18 removed DELETE /api/export/<id> for POST /api/exports/delete; the form for the server's
/// version goes first, the other when the server doesn't know that route.
pub async fn delete_export(id: &str) -> Result<()> {
    let bulk_first = frigate_version().await.map(|v| v >= (0, 18, 0)).unwrap_or(false);
    let single = || async { api().call(Method::DELETE, &format!("/api/export/{}", enc(id)), None).await };
    let bulk = || async { api().call(Method::POST, "/api/exports/delete", Some(json!({"ids": [id]}))).await };
    let first = if bulk_first { bulk().await } else { single().await };
    match first {
        Ok(_) => Ok(()),
        Err(e) if [404, 405].contains(&super::code_of(&e)) => {
            let second = if bulk_first { single().await } else { bulk().await };
            second.map(|_| ()).map_err(|_| e)
        }
        Err(e) => Err(e),
    }
}

// ---------- previews ----------

pub async fn previews(camera: &str, after: f64, before: f64) -> Vec<PreviewClip> {
    let Ok(v) = api().get_json(&format!("/api/preview/{}/start/{}/end/{}", enc(camera), ts3(after), ts3(before))).await else { return vec![] };
    super::json::arr(&v)
        .iter()
        .filter_map(|o| {
            let src = o.s("src").filter(|s| s.starts_with('/') && !s.contains(".."))?;
            Some(PreviewClip { src: web_path(&src), start: o.d("start").unwrap_or(0.0), end: o.d("end").unwrap_or(0.0) })
        })
        .filter(|c| c.end > c.start)
        .collect()
}

pub async fn preview_frames(camera: &str, after: f64, before: f64) -> Vec<String> {
    let Ok(v) = api().get_json(&format!("/api/preview/{}/start/{}/end/{}/frames", enc(camera), ts3(after), ts3(before))).await else { return vec![] };
    strings(&v)
}

/// The cached preview frame taken closest before `t` ("preview_front-1718000000.123456.webp").
pub fn frame_for(names: &[String], camera: &str, t: f64) -> Option<String> {
    let prefix = format!("preview_{camera}-");
    let mut timed: Vec<(f64, &String)> = names.iter().filter_map(|n| n.strip_prefix(&prefix).and_then(|r| r.rsplit_once('.').map(|x| x.0)).and_then(|x| x.parse::<f64>().ok()).map(|x| (x, n))).collect();
    timed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let pick = timed.iter().rev().find(|(x, _)| *x <= t).or(timed.first())?;
    let n = pick.1;
    (n.len() <= 160 && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) && !n.contains("..")).then(|| n.clone())
}

// ---------- health ----------

pub async fn stats() -> Result<Value> {
    api().get_json("/api/stats").await
}

pub async fn recording_storage() -> Option<Value> {
    api().get_json("/api/recordings/storage").await.ok().filter(|v| v.is_object())
}

// ---------- live ----------

/// True when go2rtc reports a microphone backchannel ("audio, sendonly") for the stream.
pub async fn supports_talk(stream: &str) -> bool {
    let Ok(v) = api().get_json(&format!("/api/go2rtc/streams/{}", enc(stream))).await else { return false };
    v.a("producers").iter().any(|p| p.a("medias").iter().any(|m| m.as_str().map(|s| s.contains("audio, sendonly")).unwrap_or(false)))
}

pub async fn ptz_info(camera: &str) -> Option<Ptz> {
    let v = api().get_json(&format!("/api/{}/ptz/info", enc(camera))).await.ok()?;
    Some(Ptz { features: strings(v.get("features").unwrap_or(&Value::Null)), presets: strings(v.get("presets").unwrap_or(&Value::Null)) })
}

// ---------- Explore ----------

fn explore_common(f: &ExploreFilter, before: Option<f64>) -> String {
    let mut s = format!("cameras={}&labels={}", f.camera.as_deref().map(enc).unwrap_or_else(|| "all".into()), f.label.as_deref().map(enc).unwrap_or_else(|| "all".into()));
    if f.hours > 0 {
        s.push_str(&format!("&after={}", (nowf() - f.hours as f64 * 3600.0) as i64));
    }
    if let Some(b) = before {
        s.push_str(&format!("&before={b:.3}"));
    }
    if let Some(n) = &f.name {
        s.push_str(&format!("&sub_labels={}", enc(n)));
    }
    if let Some(p) = &f.plate {
        s.push_str(&format!("&recognized_license_plate={}", enc(p)));
    }
    s.push_str(&format!("&limit={EXPLORE_PAGE}"));
    s
}

fn parse_tracked(o: &Value) -> Option<Tracked> {
    let id = o.s("id").filter(|i| id_ok(i))?;
    let camera = o.s("camera")?;
    let data = o.o("data");
    let score = data.d("top_score").or_else(|| o.d("top_score")).or_else(|| data.d("score")).filter(|s| s.is_finite());
    // A recognised face or plate comes as "name" or as ["name", score].
    let known = |v: Option<&Value>| {
        match v {
            Some(Value::Array(a)) => a.first().and_then(|x| x.as_str()).map(str::to_string),
            Some(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
        .filter(|s| !s.trim().is_empty())
    };
    let sub = known(o.get("sub_label"));
    let plate = known(data.get("recognized_license_plate")).map(|p| p.chars().take(32).collect());
    Some(Tracked {
        id,
        camera,
        label: o.s("label").unwrap_or_else(|| "object".into()),
        sub_label: sub,
        start: o.d("start_time").unwrap_or(0.0),
        end: o.get("end_time").and_then(|v| v.as_f64()),
        score,
        zones: strings(o.get("zones").unwrap_or(&Value::Null)),
        has_snapshot: o.b("has_snapshot"),
        description: data.s("description"),
        plate,
    })
}

/// One page of tracked objects, newest first; a text search when the server has semantic search on.
pub async fn tracked(f: &ExploreFilter, before: Option<f64>) -> Result<Vec<Tracked>> {
    let path = if !f.query.trim().is_empty() && semantic_search() {
        format!("/api/events/search?query={}&search_type=thumbnail,description&{}&include_thumbnails=0", enc(f.query.trim()), explore_common(f, None))
    } else {
        format!("/api/events?{}&sort=date_desc&include_thumbnails=0", explore_common(f, before))
    };
    let v = api().get_json(&path).await?;
    Ok(super::json::arr(&v).iter().filter_map(parse_tracked).collect())
}

// ---------- Frigate 0.18: profiles and motion search ----------

pub fn profile_name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub async fn profiles() -> Result<Profiles> {
    let o = api().get_json("/api/profiles").await?;
    let list = o.a("profiles").iter().filter_map(|p| {
        let name = p.s("name").filter(|n| profile_name_ok(n))?;
        Some(Profile { friendly: p.s("friendly_name").unwrap_or_else(|| name.clone()), name })
    });
    Ok(Profiles { list: list.collect(), active: o.s("active_profile").filter(|a| a != "none") })
}

pub async fn active_profile() -> Result<Option<String>> {
    let o = api().get_json("/api/profile/active").await?;
    Ok(o.s("active_profile").filter(|a| a != "none"))
}

/// Starts a motion search in a rectangle (fractions 0..1) of a camera's picture; the job's id.
pub async fn start_motion_search(camera: &str, start: f64, end: f64, rect: (f64, f64, f64, f64)) -> Result<String> {
    let (l, t0, r, b) = rect;
    let (l, r) = (l.min(r).clamp(0.0, 1.0), l.max(r).clamp(0.0, 1.0));
    let (tp, bt) = (t0.min(b).clamp(0.0, 1.0), t0.max(b).clamp(0.0, 1.0));
    let body = json!({"start_time": start, "end_time": end, "polygon_points": [[l, tp], [r, tp], [r, bt], [l, bt]], "max_results": 50});
    let text = api().call(Method::POST, &format!("/api/{}/search/motion", enc(camera)), Some(body)).await?;
    serde_json::from_str::<Value>(&text).ok().and_then(|v| v.s("job_id")).filter(|j| id_ok(j)).ok_or_else(|| anyhow::anyhow!(t("Frigate didn't start the search")))
}

pub async fn motion_search_status(camera: &str, job: &str) -> Option<MotionStatus> {
    let o = api().get_json(&format!("/api/{}/search/motion/{}", enc(camera), enc(job))).await.ok()?;
    let status = o.s("status")?;
    let mut hits: Vec<MotionHit> = o.a("results").iter().filter_map(|h| Some(MotionHit { time: h.d("timestamp").filter(|t| *t > 0.0)?, change: h.d("change_percentage").unwrap_or(0.0) })).collect();
    hits.sort_by(|a, b| a.time.total_cmp(&b.time));
    Some(MotionStatus { status, hits, progress: o.d("progress").filter(|p| p.is_finite()), message: o.s("error_message").or_else(|| o.s("message")) })
}

pub async fn cancel_motion_search(camera: &str, job: &str) {
    let _ = api().call(Method::POST, &format!("/api/{}/search/motion/{}/cancel", enc(camera), enc(job)), None).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn explore_asks_for_a_person_or_a_plate() {
        let plain = explore_common(&ExploreFilter::default(), None);
        assert!(!plain.contains("sub_labels") && !plain.contains("recognized_license_plate"));
        let f = ExploreFilter { name: Some("mr smith".into()), plate: Some("1-ABC-123".into()), ..Default::default() };
        let q = explore_common(&f, Some(5.0));
        assert!(q.contains("&sub_labels=mr%20smith&recognized_license_plate=1-ABC-123&limit=50"), "{q}");
    }

    #[test]
    fn names_and_plates_of_an_object() {
        let o = |sub: Value, plate: Value| parse_tracked(&json!({ "id": "1.5-abc", "camera": "driveway", "label": "car", "sub_label": sub, "data": { "recognized_license_plate": plate } })).unwrap();
        assert_eq!(o(json!(["Alice", 0.9]), json!(["1ABC234", 0.8])).known_as(), ["Alice", "1ABC234"]);
        assert_eq!(o(json!("1ABC234"), json!("1ABC234")).known_as(), ["1ABC234"]);
        assert!(o(Value::Null, json!(" ")).known_as().is_empty());
    }
}
