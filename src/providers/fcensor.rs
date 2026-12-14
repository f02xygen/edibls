use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use image::imageops::FilterType;
use image::ImageFormat;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, RwLock};

use crate::media::{process_audio_metadata, AudioTrack};
use crate::providers::yandex::YandexTrackInfo;

const DEFAULT_FCENSOR_LIST_URL: &str =
    "https://raw.githubusercontent.com/fcensor-data/FkCensorData/refs/heads/main/list_v2.json";
const COMPAT_VERSION: &str = "2.0.0";
const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const RETRY_TTL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FcensorTrack {
    pub track_id: String,
    pub audio_url: String,
    pub title: Option<String>,
    pub version: Option<String>,
    pub artists: Vec<String>,
    pub duration_ms: Option<u64>,
    pub cover_uri: Option<String>,
}

impl FcensorTrack {
    pub fn cover_url(&self) -> Option<String> {
        let uri = self.cover_uri.as_deref()?.trim();
        if uri.is_empty() {
            return None;
        }
        let with_scheme = httpsify(uri);
        Some(with_scheme.replace("%%", "300x300"))
    }

    pub fn to_yandex_track_info(&self) -> Option<YandexTrackInfo> {
        let title = self.title.as_ref()?.trim();
        if title.is_empty() {
            return None;
        }
        Some(YandexTrackInfo {
            id: self.track_id.clone(),
            title: title.to_string(),
            version: self.version.clone(),
            artists: self.artists.clone(),
            duration_ms: self.duration_ms,
            cover_uri: self.cover_uri.clone(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct FcensorIndex {
    pub tracks: HashMap<String, FcensorTrack>,
    pub searchable: Vec<FcensorTrack>,
}

struct CachedIndexState {
    index: Arc<FcensorIndex>,
    next_refresh: Instant,
}

static INDEX_STATE: OnceLock<RwLock<Option<CachedIndexState>>> = OnceLock::new();
static REFRESH_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn get_index_state() -> &'static RwLock<Option<CachedIndexState>> {
    INDEX_STATE.get_or_init(|| RwLock::new(None))
}

fn get_refresh_lock() -> &'static Mutex<()> {
    REFRESH_LOCK.get_or_init(|| Mutex::new(()))
}

fn fcensor_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(45))
            .user_agent("edibls-bot")
            .build()
            .unwrap_or_default()
    })
}

pub fn is_fcensor_enabled() -> bool {
    match std::env::var("FCENSOR_ENABLED") {
        Ok(v) => {
            let low = v.trim().to_lowercase();
            !matches!(low.as_str(), "0" | "false" | "no" | "off")
        }
        Err(_) => true,
    }
}

fn fcensor_list_url() -> String {
    std::env::var("FCENSOR_LIST_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_FCENSOR_LIST_URL.to_string())
}

fn httpsify(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("https://{trimmed}")
    }
}

fn with_version(url: &str, version: Option<&serde_json::Value>) -> String {
    let Some(v) = version else {
        return url.to_string();
    };
    let ver_str = match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => s.trim().to_string(),
        serde_json::Value::Number(n) => n.to_string(),
        _ => return url.to_string(),
    };
    let sep = if url.contains('?') { '&' } else { '?' };
    format!("{url}{sep}v={ver_str}")
}

fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v');
    let mut parts = clean.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

fn check_version_constraint(current: &str, constraint: &str) -> bool {
    let c = constraint.trim();
    if c.is_empty() {
        return true;
    }
    let Some(cur) = parse_semver(current) else {
        return false;
    };
    if let Some(rest) = c.strip_prefix(">=") {
        parse_semver(rest).map(|v| cur >= v).unwrap_or(false)
    } else if let Some(rest) = c.strip_prefix("<=") {
        parse_semver(rest).map(|v| cur <= v).unwrap_or(false)
    } else if let Some(rest) = c.strip_prefix("==") {
        parse_semver(rest).map(|v| cur == v).unwrap_or(false)
    } else if let Some(rest) = c.strip_prefix('>') {
        parse_semver(rest).map(|v| cur > v).unwrap_or(false)
    } else if let Some(rest) = c.strip_prefix('<') {
        parse_semver(rest).map(|v| cur < v).unwrap_or(false)
    } else if let Some(rest) = c.strip_prefix('=') {
        parse_semver(rest).map(|v| cur == v).unwrap_or(false)
    } else {
        parse_semver(c).map(|v| cur == v).unwrap_or(false)
    }
}

fn source_supported(source: &serde_json::Value) -> bool {
    let Some(sv) = source.get("supportedVersions") else {
        return true;
    };
    if sv.is_null() {
        return true;
    }
    if let Some(arr) = sv.as_array() {
        return arr
            .iter()
            .filter_map(|v| v.as_str())
            .all(|c| check_version_constraint(COMPAT_VERSION, c));
    }
    if let Some(s) = sv.as_str() {
        return s
            .split('&')
            .all(|c| check_version_constraint(COMPAT_VERSION, c));
    }
    true
}

fn value_id_to_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[derive(Default, Clone)]
struct TrackMetaEntry {
    title: Option<String>,
    version: Option<String>,
    artists: Vec<String>,
    duration_ms: Option<u64>,
    cover_uri: Option<String>,
}

fn extract_artists(obj: &serde_json::Value) -> Vec<String> {
    obj.get("artists")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Parses `FkCensorData` `list_v2.json` into an indexed map of `track_id -> FcensorTrack`.
pub fn parse_list_v2(json: &serde_json::Value) -> FcensorIndex {
    let Some(sources) = json.get("sources").and_then(|v| v.as_array()) else {
        return FcensorIndex::default();
    };

    let mut storages: Vec<&serde_json::Value> = Vec::new();
    let mut track_meta: HashMap<String, TrackMetaEntry> = HashMap::new();
    let mut album_entries: Vec<(String, &serde_json::Value)> = Vec::new();
    let mut seen_albums: HashSet<String> = HashSet::new();

    for source in sources {
        if !source_supported(source) {
            continue;
        }

        if let Some(tracks_obj) = source.get("tracks").and_then(|v| v.as_object()) {
            for (tid, tval) in tracks_obj {
                track_meta.entry(tid.clone()).or_insert_with(|| TrackMetaEntry {
                    title: tval
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    version: tval
                        .get("version")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                    artists: extract_artists(tval),
                    duration_ms: tval.get("durationMs").and_then(|v| v.as_u64()),
                    cover_uri: tval
                        .get("coverUri")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                });
            }
        }

        if let Some(albums_obj) = source.get("albums").and_then(|v| v.as_object()) {
            for (aid, aval) in albums_obj {
                if seen_albums.insert(aid.clone()) {
                    album_entries.push((aid.clone(), aval));
                }
            }
        }

        // Later sources take precedence over earlier ones
        if let Some(src_storages) = source.get("tracksStorages").and_then(|v| v.as_array()) {
            let mut combined: Vec<&serde_json::Value> = src_storages.iter().collect();
            combined.extend(storages);
            storages = combined;
        }
    }

    // Inherit coverUri and artists from albums for tracks inside album volumes
    for (_aid, aval) in &album_entries {
        let album_cover = aval
            .get("coverUri")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let album_artists = extract_artists(aval);

        if album_cover.is_none() && album_artists.is_empty() {
            continue;
        }

        if let Some(volumes) = aval.get("volumes").and_then(|v| v.as_array()) {
            for vol in volumes {
                let Some(items) = vol.as_array() else {
                    continue;
                };
                for item in items {
                    let tid = match item {
                        serde_json::Value::Object(map) => map.get("id").and_then(value_id_to_string),
                        other => value_id_to_string(other),
                    };
                    let Some(tid) = tid else {
                        continue;
                    };
                    let entry = track_meta.entry(tid).or_default();
                    if entry.cover_uri.is_none() {
                        entry.cover_uri = album_cover.clone();
                    }
                    if entry.artists.is_empty() && !album_artists.is_empty() {
                        entry.artists = album_artists.clone();
                    }
                }
            }
        }
    }

    let mut replacement_urls: HashMap<String, (String, Option<u64>)> = HashMap::new();

    for storage in storages {
        let template = storage.get("urlTemplate").and_then(|v| v.as_str());

        if let Some(explicit_tracks) = storage.get("tracks").and_then(|v| v.as_object()) {
            for (track_id, value) in explicit_tracks {
                if replacement_urls.contains_key(track_id) {
                    continue;
                }

                let (raw_val, version, dur_ms) = if let Some(obj) = value.as_object() {
                    (
                        obj.get("url"),
                        obj.get("v"),
                        obj.get("durationMs").and_then(|v| v.as_u64()),
                    )
                } else {
                    (Some(value), None, None)
                };

                let resolved_raw = raw_val.and_then(|rv| match rv {
                    serde_json::Value::Number(n) => {
                        template.map(|tpl| tpl.replace("%%", &n.to_string()))
                    }
                    serde_json::Value::String(s) if !s.trim().is_empty() => {
                        if s.contains("://") {
                            Some(s.trim().to_string())
                        } else {
                            template.map(|tpl| tpl.replace("%%", s.trim()))
                        }
                    }
                    _ => None,
                });

                if let Some(raw_url) = resolved_raw {
                    let final_url = httpsify(&with_version(&raw_url, version));
                    replacement_urls.insert(track_id.clone(), (final_url, dur_ms));
                }
            }
        }

        let Some(tpl) = template else {
            continue;
        };

        if let Some(track_ids) = storage.get("trackIds").and_then(|v| v.as_array()) {
            for item in track_ids {
                let (tid_opt, version, dur_ms) = if let Some(obj) = item.as_object() {
                    (
                        obj.get("id").and_then(value_id_to_string),
                        obj.get("v"),
                        obj.get("durationMs").and_then(|v| v.as_u64()),
                    )
                } else {
                    (value_id_to_string(item), None, None)
                };

                let Some(track_id) = tid_opt else {
                    continue;
                };
                if replacement_urls.contains_key(&track_id) {
                    continue;
                }

                let raw_url = tpl.replace("%%", &track_id);
                let final_url = httpsify(&with_version(&raw_url, version));
                replacement_urls.insert(track_id, (final_url, dur_ms));
            }
        }
    }

    let mut tracks = HashMap::with_capacity(replacement_urls.len());
    let mut searchable = Vec::new();

    for (track_id, (audio_url, storage_dur_ms)) in replacement_urls {
        let meta = track_meta.get(&track_id);
        let entry = FcensorTrack {
            track_id: track_id.clone(),
            audio_url,
            title: meta.and_then(|m| m.title.clone()),
            version: meta.and_then(|m| m.version.clone()),
            artists: meta.map(|m| m.artists.clone()).unwrap_or_default(),
            duration_ms: storage_dur_ms.or_else(|| meta.and_then(|m| m.duration_ms)),
            cover_uri: meta.and_then(|m| m.cover_uri.clone()),
        };

        if entry.title.is_some() {
            searchable.push(entry.clone());
        }
        tracks.insert(track_id, entry);
    }

    FcensorIndex { tracks, searchable }
}

async fn get_or_refresh_index() -> Option<Arc<FcensorIndex>> {
    if !is_fcensor_enabled() {
        return None;
    }

    let now = Instant::now();
    {
        let guard = get_index_state().read().await;
        if let Some(ref cached) = *guard {
            if cached.next_refresh > now {
                return Some(Arc::clone(&cached.index));
            }
        }
    }

    let _refresh_guard = get_refresh_lock().lock().await;
    let now = Instant::now();
    let existing_index = {
        let guard = get_index_state().read().await;
        if let Some(ref cached) = *guard {
            if cached.next_refresh > now {
                return Some(Arc::clone(&cached.index));
            }
            Some(Arc::clone(&cached.index))
        } else {
            None
        }
    };

    let url = fcensor_list_url();
    match fetch_and_parse_list(&url).await {
        Ok(parsed) => {
            let count = parsed.tracks.len();
            let searchable_count = parsed.searchable.len();
            let arc = Arc::new(parsed);
            let mut guard = get_index_state().write().await;
            *guard = Some(CachedIndexState {
                index: Arc::clone(&arc),
                next_refresh: Instant::now() + CACHE_TTL,
            });
            log::info!(
                "Loaded FkCensorData index: {} replacement tracks ({} searchable)",
                count,
                searchable_count
            );
            Some(arc)
        }
        Err(e) => {
            log::warn!("Failed to refresh FkCensorData from {}: {}", url, e);
            if let Some(stale) = existing_index {
                let mut guard = get_index_state().write().await;
                *guard = Some(CachedIndexState {
                    index: Arc::clone(&stale),
                    next_refresh: Instant::now() + RETRY_TTL,
                });
                Some(stale)
            } else {
                None
            }
        }
    }
}

async fn fetch_and_parse_list(url: &str) -> Result<FcensorIndex> {
    let resp = fcensor_http_client()
        .get(url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .context("Failed to fetch FkCensorData list_v2.json")?
        .error_for_status()
        .context("FkCensorData list_v2.json returned non-200 status")?;

    let json: serde_json::Value = resp
        .json()
        .await
        .context("Failed to parse FkCensorData list_v2.json")?;

    Ok(parse_list_v2(&json))
}

/// Preloads the `FkCensorData` replacement index in the background.
pub async fn warmup() {
    let _ = get_or_refresh_index().await;
}

/// Looks up an uncensored/restored replacement track by Yandex Music track ID.
pub async fn get_replacement(track_id: &str) -> Option<FcensorTrack> {
    let index = get_or_refresh_index().await?;
    index.tracks.get(track_id).cloned()
}

/// Checks whether a replacement entry exists for the given Yandex Music track ID.
pub async fn has_replacement(track_id: &str) -> bool {
    get_replacement(track_id).await.is_some()
}

/// Replaces `duration_ms` on Yandex search results with the uncensored track duration from `FkCensorData` when available.
pub async fn apply_replacement_durations(tracks: &mut [YandexTrackInfo]) {
    let Some(index) = get_or_refresh_index().await else {
        return;
    };
    for track in tracks {
        if let Some(entry) = index.tracks.get(&track.id) {
            if let Some(ms) = entry.duration_ms.filter(|&d| d > 0) {
                track.duration_ms = Some(ms);
            }
        }
    }
}

fn normalize_search_text(s: &str) -> String {
    let mapped: String = s
        .to_lowercase()
        .chars()
        .map(|c| {
            if c == 'ё' {
                'е'
            } else if c.is_alphanumeric() {
                c
            } else {
                ' '
            }
        })
        .collect();
    mapped.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn search_tokens(s: &str) -> Vec<String> {
    normalize_search_text(s)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Searches restored/deleted tracks stored with metadata in `FkCensorData`.
pub async fn search_tracks(query: &str, limit: usize) -> Vec<YandexTrackInfo> {
    let Some(index) = get_or_refresh_index().await else {
        return Vec::new();
    };
    search_in_index(&index, query, limit)
}

pub fn search_in_index(index: &FcensorIndex, query: &str, limit: usize) -> Vec<YandexTrackInfo> {
    let q_tokens = search_tokens(query);
    if q_tokens.is_empty() || limit == 0 {
        return Vec::new();
    }
    let q_norm = normalize_search_text(query);

    let mut scored: Vec<(i32, YandexTrackInfo)> = Vec::new();

    for entry in &index.searchable {
        let Some(title) = entry.title.as_deref() else {
            continue;
        };
        let artists_joined = entry.artists.join(" ");
        let version_str = entry.version.as_deref().unwrap_or("");
        let combined_norm = normalize_search_text(&format!("{artists_joined} {title} {version_str}"));
        let title_norm = normalize_search_text(title);
        let combined_tokens = search_tokens(&combined_norm);

        let all_match = q_tokens
            .iter()
            .all(|qt| combined_tokens.iter().any(|ct| ct == qt || ct.starts_with(qt)));
        if !all_match {
            continue;
        }

        let mut score = 0i32;
        if title_norm == q_norm || combined_norm == q_norm {
            score += 100;
        } else if title_norm.contains(&q_norm) || combined_norm.contains(&q_norm) {
            score += 50;
        }
        for qt in &q_tokens {
            if combined_tokens.iter().any(|ct| ct == qt) {
                score += 10;
            } else {
                score += 4;
            }
        }
        if !entry.artists.is_empty() {
            score += 5;
        }

        if let Some(info) = entry.to_yandex_track_info() {
            scored.push((score, info));
        }
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored.into_iter().take(limit).map(|(_, info)| info).collect()
}

fn detect_audio_extension(header: &[u8]) -> &'static str {
    if header.starts_with(b"fLaC") {
        "flac"
    } else if header.starts_with(b"OggS") {
        "ogg"
    } else if header.len() >= 12 && &header[4..8] == b"ftyp" {
        "m4a"
    } else {
        "mp3"
    }
}

/// Downloads a replacement audio track from `FkCensorData` and enriches missing tags/cover
/// from `list_v2.json` and public Yandex Music API metadata.
pub async fn download_fcensor_track(
    entry: &FcensorTrack,
    ym_token: Option<&str>,
    output_dir: &Path,
    progress: &Arc<AtomicU8>,
) -> Result<AudioTrack> {
    let client = fcensor_http_client();
    progress.store(15, Ordering::Relaxed);

    let needs_ym_meta = entry.title.is_none() || entry.artists.is_empty() || entry.cover_uri.is_none();
    let ym_meta_fut = async {
        if needs_ym_meta {
            crate::providers::yandex::fetch_track_metadata(&entry.track_id, ym_token).await
        } else {
            None
        }
    };

    let audio_req_fut = client.get(&entry.audio_url).send();
    let (resp_res, ym_meta) = tokio::join!(audio_req_fut, ym_meta_fut);

    let resp = resp_res
        .with_context(|| format!("Failed to request FkCensorData track {}", entry.track_id))?
        .error_for_status()
        .with_context(|| format!("FkCensorData returned error status for track {}", entry.track_id))?;

    let total_bytes = resp.content_length();
    let tmp_path = output_dir.join(format!("fcensor_{}.bin", entry.track_id));
    let mut file = tokio::fs::File::create(&tmp_path).await?;
    let mut stream = resp.bytes_stream();
    let mut downloaded: u64 = 0;
    let mut header_bytes = Vec::with_capacity(16);

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.context("Error reading FkCensorData audio stream")?;
        if header_bytes.len() < 16 {
            let need = 16 - header_bytes.len();
            header_bytes.extend_from_slice(&chunk[..chunk.len().min(need)]);
        }
        file.write_all(&chunk).await?;
        downloaded = downloaded.saturating_add(chunk.len() as u64);

        if let Some(total) = total_bytes {
            if total > 0 {
                let pct = 15 + ((downloaded as f64 / total as f64) * 75.0).round() as u8;
                let clamped = pct.clamp(15, 90);
                let prev = progress.load(Ordering::Relaxed);
                if clamped > prev {
                    progress.store(clamped, Ordering::Relaxed);
                }
            }
        }
    }
    file.flush().await?;
    drop(file);

    if downloaded < 1024 {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(anyhow!(
            "Downloaded FkCensorData file for {} is too small ({} bytes)",
            entry.track_id,
            downloaded
        ));
    }

    let ext = detect_audio_extension(&header_bytes);
    let final_path = output_dir.join(format!("fcensor_{}.{ext}", entry.track_id));
    tokio::fs::rename(&tmp_path, &final_path).await?;

    progress.store(95, Ordering::Relaxed);

    let final_path_clone = final_path.clone();
    let mut audio_track = tokio::task::spawn_blocking(move || process_audio_metadata(&final_path_clone))
        .await
        .context("Failed to join audio metadata task")?;

    let fallback_title = entry
        .title
        .as_deref()
        .zip(entry.version.as_deref())
        .filter(|(_, v)| !v.is_empty())
        .map(|(t, v)| format!("{t} ({v})"))
        .or_else(|| entry.title.clone())
        .or_else(|| {
            ym_meta.as_ref().map(|m| match &m.version {
                Some(v) if !v.trim().is_empty() => format!("{} ({})", m.title, v.trim()),
                _ => m.title.clone(),
            })
        });

    if audio_track.title.is_none() {
        audio_track.title = fallback_title;
    }

    if audio_track.performer.is_none() {
        if !entry.artists.is_empty() {
            audio_track.performer = Some(entry.artists.join(", "));
        } else if let Some(ref m) = ym_meta {
            if !m.artists.is_empty() {
                audio_track.performer = Some(m.artists.join(", "));
            }
        }
    }

    if audio_track.duration_secs.is_none() {
        audio_track.duration_secs = entry
            .duration_ms
            .or_else(|| ym_meta.as_ref().and_then(|m| m.duration_ms))
            .filter(|&ms| ms > 0)
            .map(|ms| (ms / 1000) as u32);
    }

    if audio_track.cover_path.is_none() {
        let cover_url_opt = entry.cover_url().or_else(|| {
            ym_meta
                .as_ref()
                .and_then(|m| m.cover_url())
                .map(|u| u.replace("200x200", "300x300"))
        });

        if let Some(cover_url) = cover_url_opt {
            let cover_dest = final_path.with_extension("jpg");
            if let Ok(cover_resp) = client.get(&cover_url).send().await {
                if cover_resp.status().is_success() {
                    if let Ok(bytes) = cover_resp.bytes().await {
                        let cover_dest_clone = cover_dest.clone();
                        let saved = tokio::task::spawn_blocking(move || {
                            if let Ok(img) = image::load_from_memory(&bytes) {
                                let resized = img.resize(320, 320, FilterType::Triangle);
                                return resized
                                    .save_with_format(&cover_dest_clone, ImageFormat::Jpeg)
                                    .is_ok();
                            }
                            false
                        })
                        .await
                        .unwrap_or(false);

                        if saved {
                            audio_track.cover_path = Some(cover_dest);
                        }
                    }
                }
            }
        }
    }

    progress.store(100, Ordering::Relaxed);
    Ok(audio_track)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_list_v2_storages_and_metadata() {
        let json = serde_json::json!({
            "sources": [
                {
                    "supportedVersions": ">=2.0.0",
                    "tracks": {
                        "111": {
                            "title": "Deleted Song",
                            "artists": [{"id": 1, "name": "Artist One"}],
                            "durationMs": 180000
                        },
                        "222": {
                            "title": "Track In Album"
                        }
                    },
                    "albums": {
                        "900": {
                            "title": "Restored Album",
                            "coverUri": "raw.githubusercontent.com/fcensor-data/FkCensorData/refs/heads/main/covers/900.png",
                            "artists": [{"id": 2, "name": "Album Artist"}],
                            "volumes": [[{"id": "222"}]]
                        }
                    },
                    "tracksStorages": [
                        {
                            "urlTemplate": "raw.githubusercontent.com/fcensor-data/FkCensorData_01/refs/heads/main/tracks/%%",
                            "tracks": {
                                "111": {"url": "111", "v": 42}
                            },
                            "trackIds": [
                                333,
                                {"id": 222, "v": 7, "durationMs": 210000}
                            ]
                        }
                    ]
                },
                {
                    "supportedVersions": ">=99.0.0",
                    "tracksStorages": [
                        {
                            "urlTemplate": "example.com/ignored/%%",
                            "trackIds": [111]
                        }
                    ]
                }
            ]
        });

        let index = parse_list_v2(&json);
        assert_eq!(index.tracks.len(), 3);

        let t111 = index.tracks.get("111").unwrap();
        assert_eq!(
            t111.audio_url,
            "https://raw.githubusercontent.com/fcensor-data/FkCensorData_01/refs/heads/main/tracks/111?v=42"
        );
        assert_eq!(t111.title.as_deref(), Some("Deleted Song"));
        assert_eq!(t111.artists, vec!["Artist One".to_string()]);
        assert_eq!(t111.duration_ms, Some(180000));

        let t222 = index.tracks.get("222").unwrap();
        assert_eq!(
            t222.audio_url,
            "https://raw.githubusercontent.com/fcensor-data/FkCensorData_01/refs/heads/main/tracks/222?v=7"
        );
        assert_eq!(t222.duration_ms, Some(210000));
        assert_eq!(t222.artists, vec!["Album Artist".to_string()]);
        assert_eq!(
            t222.cover_url().as_deref(),
            Some("https://raw.githubusercontent.com/fcensor-data/FkCensorData/refs/heads/main/covers/900.png")
        );

        let t333 = index.tracks.get("333").unwrap();
        assert_eq!(
            t333.audio_url,
            "https://raw.githubusercontent.com/fcensor-data/FkCensorData_01/refs/heads/main/tracks/333"
        );
        assert_eq!(t333.title, None);

        // Searchable tracks only include entries with metadata titles
        let hits = search_in_index(&index, "Artist One Deleted", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "111");
    }

    #[test]
    fn test_apply_replacement_duration_from_index() {
        let json = serde_json::json!({
            "sources": [{
                "tracksStorages": [{
                    "urlTemplate": "raw.githubusercontent.com/fcensor-data/FkCensorData_03/refs/heads/main/tracks/%%",
                    "trackIds": [{"id": 53582341, "durationMs": 255138}]
                }]
            }]
        });
        let index = parse_list_v2(&json);
        let mut tracks = vec![YandexTrackInfo {
            id: "53582341".to_string(),
            title: "Doggystyle".to_string(),
            version: None,
            artists: vec!["YUNG TRAPPA".to_string()],
            duration_ms: Some(221100),
            cover_uri: None,
        }];
        if let Some(entry) = index.tracks.get(&tracks[0].id) {
            if let Some(ms) = entry.duration_ms.filter(|&d| d > 0) {
                tracks[0].duration_ms = Some(ms);
            }
        }
        assert_eq!(tracks[0].duration_ms, Some(255138));
    }

    #[test]
    fn test_detect_audio_extension() {
        assert_eq!(detect_audio_extension(b"ID3\x03\x00\x00"), "mp3");
        assert_eq!(detect_audio_extension(b"fLaC\x00\x00\x00"), "flac");
        assert_eq!(detect_audio_extension(b"OggS\x00\x02"), "ogg");
        assert_eq!(detect_audio_extension(b"\x00\x00\x00 ftypM4A "), "m4a");
    }
}
