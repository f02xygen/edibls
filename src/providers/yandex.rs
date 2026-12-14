use anyhow::{Context, Result, anyhow};
use md5::{Digest, Md5};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

use crate::config::Config;

const YANDEX_API_SEARCH_URL: &str = "https://api.music.yandex.net/search";
const MAX_SEARCH_RESULTS: usize = 30;

/// Metadata for a single Yandex Music track returned from search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YandexTrackInfo {
    pub id: String,
    pub title: String,
    pub version: Option<String>,
    pub artists: Vec<String>,
    pub duration_ms: Option<u64>,
    pub cover_uri: Option<String>,
}

impl YandexTrackInfo {
    /// Returns the canonical Yandex Music track URL compatible with `yandex-music-downloader` and `MediaCache`.
    pub fn canonical_url(&self) -> String {
        format!("https://music.yandex.ru/track/{}", self.id)
    }

    /// Formats an HTTPS URL to a 200x200 album cover thumbnail.
    pub fn cover_url(&self) -> Option<String> {
        let uri = self.cover_uri.as_deref()?;
        let uri = uri.trim_start_matches('/');
        let replaced = uri.replace("%%", "200x200");
        if replaced.starts_with("http://") || replaced.starts_with("https://") {
            Some(replaced)
        } else {
            Some(format!("https://{replaced}"))
        }
    }

    /// Formats a human-readable label for a Telegram inline keyboard button.
    pub fn button_label(&self) -> String {
        let artists_str = if self.artists.is_empty() {
            "Неизвестен".to_string()
        } else {
            self.artists.join(", ")
        };

        let full_title = match &self.version {
            Some(ver) if !ver.trim().is_empty() => format!("{} ({})", self.title, ver.trim()),
            _ => self.title.clone(),
        };

        let duration_suffix = match self.duration_ms {
            Some(ms) if ms > 0 => {
                let total_secs = ms / 1000;
                let mins = total_secs / 60;
                let secs = total_secs % 60;
                format!(" [{mins}:{secs:02}]")
            }
            _ => String::new(),
        };

        let base = format!("🎵 {artists_str} — {full_title}");
        let max_base_chars = 54usize;
        let truncated_base = if base.chars().count() > max_base_chars {
            let s: String = base.chars().take(max_base_chars - 1).collect();
            format!("{s}…")
        } else {
            base
        };

        format!("{truncated_base}{duration_suffix}")
    }
}

#[derive(Deserialize)]
struct SearchApiResponse {
    result: Option<SearchResultBlock>,
}

#[derive(Deserialize)]
struct SearchResultBlock {
    tracks: Option<SearchTracksBlock>,
}

#[derive(Deserialize)]
struct SearchTracksBlock {
    #[serde(default)]
    results: Vec<RawYandexTrack>,
}

#[derive(Deserialize)]
struct RawYandexTrack {
    id: serde_json::Value,
    title: Option<String>,
    version: Option<String>,
    available: Option<bool>,
    #[serde(rename = "durationMs")]
    duration_ms: Option<u64>,
    #[serde(rename = "coverUri")]
    cover_uri: Option<String>,
    #[serde(default)]
    artists: Vec<RawYandexArtist>,
}

#[derive(Deserialize)]
struct RawYandexArtist {
    name: Option<String>,
}

/// Checks if the URL belongs to Yandex Music service
pub fn is_yandex_music_url(url: &str) -> bool {
    url.contains("music.yandex.") || url.contains("yandex.ru/music")
}

/// Extracts numeric Yandex Music track ID from a track or album/track URL.
pub fn extract_yandex_track_id(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    if !host.contains("music.yandex.") && !host.contains("yandex.ru") {
        return None;
    }
    let path = parsed.path();
    let idx = path.find("/track/")?;
    let track_part = &path[idx + "/track/".len()..];
    let tid = track_part.split('/').next().unwrap_or("");
    if !tid.is_empty() && tid.chars().all(|c| c.is_ascii_digit()) {
        Some(tid.to_string())
    } else {
        None
    }
}

fn ym_http_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_default()
    })
}

#[derive(Clone)]
struct SearchCacheEntry {
    results: Vec<YandexTrackInfo>,
    expires_at: Instant,
}

static SEARCH_CACHE: OnceLock<RwLock<HashMap<String, SearchCacheEntry>>> = OnceLock::new();

fn get_search_cache() -> &'static RwLock<HashMap<String, SearchCacheEntry>> {
    SEARCH_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Searches Yandex Music tracks by query, applying artist-aware filtering and compilation deduplication.
pub async fn search_yandex_tracks(
    query: &str,
    token: Option<&str>,
    ym_uncensored: bool,
) -> Result<Vec<YandexTrackInfo>> {
    let normalized = query.trim().to_lowercase();
    let now = Instant::now();

    let cached_hit = if let Ok(guard) = get_search_cache().read() {
        guard
            .get(&normalized)
            .filter(|entry| entry.expires_at > now)
            .map(|entry| entry.results.clone())
    } else {
        None
    };

    if let Some(mut results) = cached_hit {
        if ym_uncensored {
            crate::providers::fcensor::apply_replacement_durations(&mut results).await;
        }
        return Ok(results);
    }

    let client = ym_http_client();

    let mut req = client
        .get(YANDEX_API_SEARCH_URL)
        .query(&[
            ("text", query),
            ("type", "track"),
            ("page", "0"),
            ("pageSize", "30"),
            ("nocorrect", "false"),
        ])
        .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
        .header("Accept-Language", "ru")
        .header("User-Agent", "Yandex-Music-API");

    if let Some(t) = token.filter(|s| !s.trim().is_empty()) {
        req = req.header("Authorization", format!("OAuth {t}"));
    }

    let (ym_res, fc_tracks) = tokio::join!(
        req.send(),
        crate::providers::fcensor::search_tracks(query, 15)
    );

    let mut tracks = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut ym_error: Option<anyhow::Error> = None;

    match ym_res {
        Ok(resp) => match resp.error_for_status() {
            Ok(ok_resp) => match ok_resp.json::<SearchApiResponse>().await {
                Ok(parsed) => {
                    let raw_results = parsed
                        .result
                        .and_then(|r| r.tracks)
                        .map(|t| t.results)
                        .unwrap_or_default();

                    for raw in raw_results {
                        let id = match &raw.id {
                            serde_json::Value::Number(n) => n.to_string(),
                            serde_json::Value::String(s) if !s.is_empty() => s.clone(),
                            _ => continue,
                        };
                        if raw.available == Some(false)
                            && !crate::providers::fcensor::has_replacement(&id).await
                        {
                            continue;
                        }
                        let Some(title) = raw.title.filter(|t| !t.trim().is_empty()) else {
                            continue;
                        };
                        let artists: Vec<String> = raw
                            .artists
                            .into_iter()
                            .filter_map(|a| a.name)
                            .filter(|n| !n.trim().is_empty())
                            .collect();

                        if seen_ids.insert(id.clone()) {
                            tracks.push(YandexTrackInfo {
                                id,
                                title,
                                version: raw.version,
                                artists,
                                duration_ms: raw.duration_ms,
                                cover_uri: raw.cover_uri,
                            });
                        }
                    }
                }
                Err(e) => {
                    ym_error = Some(anyhow!(e).context("Failed to parse Yandex Music search response JSON"));
                }
            },
            Err(e) => {
                ym_error = Some(anyhow!(e).context("Yandex Music search API returned an error status"));
            }
        },
        Err(e) => {
            ym_error = Some(anyhow!(e).context("Failed to send search request to Yandex Music API"));
        }
    }

    for fc in fc_tracks {
        if seen_ids.insert(fc.id.clone()) {
            tracks.push(fc);
        }
    }

    if tracks.is_empty() {
        if let Some(err) = ym_error {
            return Err(err);
        }
    }

    let mut filtered = filter_and_dedup_tracks(query, tracks);

    if let Ok(mut guard) = get_search_cache().write() {
        if guard.len() > 1000 {
            guard.retain(|_, v| v.expires_at > now);
        }
        guard.insert(
            normalized,
            SearchCacheEntry {
                results: filtered.clone(),
                expires_at: now + Duration::from_secs(300),
            },
        );
    }

    if ym_uncensored {
        crate::providers::fcensor::apply_replacement_durations(&mut filtered).await;
    }

    Ok(filtered)
}

fn parse_yandex_track_value(val: &serde_json::Value) -> Option<YandexTrackInfo> {
    let id = match val.get("id")? {
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::String(s) if !s.is_empty() => s.clone(),
        _ => return None,
    };
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|t| !t.trim().is_empty())?;
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty());
    let duration_ms = val.get("durationMs").and_then(|v| v.as_u64());
    let artists: Vec<String> = val
        .get("artists")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .filter(|n| !n.trim().is_empty())
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();

    let cover_uri = val
        .get("coverUri")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|c| !c.trim().is_empty())
        .or_else(|| {
            val.get("albums")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter().find_map(|a| {
                        a.get("coverUri")
                            .and_then(|c| c.as_str())
                            .filter(|c| !c.trim().is_empty())
                            .map(|s| s.to_string())
                    })
                })
        });

    Some(YandexTrackInfo {
        id,
        title,
        version,
        artists,
        duration_ms,
        cover_uri,
    })
}

/// Fetches metadata (title, artists, duration, cover) for a single track from Yandex Music API.
pub async fn fetch_track_metadata(track_id: &str, token: Option<&str>) -> Option<YandexTrackInfo> {
    let client = ym_http_client();
    let url = format!("https://api.music.yandex.net/tracks/{track_id}");
    let mut req = client
        .get(&url)
        .header("X-Yandex-Music-Client", "YandexMusicAndroid/24023621")
        .header("Accept-Language", "ru")
        .header("User-Agent", "Yandex-Music-API");

    if let Some(t) = token.filter(|s| !s.trim().is_empty()) {
        req = req.header("Authorization", format!("OAuth {t}"));
    }

    let resp = req.send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }

    let val: serde_json::Value = resp.json().await.ok()?;
    let first = val.pointer("/result/0")?;
    parse_yandex_track_value(first)
}

pub fn extract_xml_tag<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open_tag = format!("<{tag}>");
    let close_tag = format!("</{tag}>");
    let start = xml.find(&open_tag)? + open_tag.len();
    let end = xml[start..].find(&close_tag)? + start;
    Some(&xml[start..end])
}

#[derive(Clone)]
struct DirectUrlCacheEntry {
    url: String,
    expires_at: Instant,
}

static DIRECT_URL_CACHE: OnceLock<RwLock<HashMap<String, DirectUrlCacheEntry>>> = OnceLock::new();

fn get_direct_url_cache() -> &'static RwLock<HashMap<String, DirectUrlCacheEntry>> {
    DIRECT_URL_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Fetches the direct public MP3 streaming URL for a given track from Yandex Music API.
pub async fn fetch_direct_mp3_url(track_id: &str, token: Option<&str>) -> Result<String> {
    let now = Instant::now();
    if let Ok(guard) = get_direct_url_cache().read() {
        if let Some(entry) = guard.get(track_id) {
            if entry.expires_at > now {
                return Ok(entry.url.clone());
            }
        }
    }

    let client = ym_http_client();
    let url = format!("https://api.music.yandex.net/tracks/{track_id}/download-info");
    let mut req = client.get(&url);
    if let Some(t) = token.filter(|s| !s.trim().is_empty()) {
        req = req.header("Authorization", format!("OAuth {t}"));
    }
    let resp: serde_json::Value = req.send().await?.json().await?;
    let info_url = resp
        .get("result")
        .and_then(|r| r.as_array())
        .and_then(|arr| arr.first())
        .and_then(|obj| obj.get("downloadInfoUrl"))
        .and_then(|u| u.as_str())
        .ok_or_else(|| anyhow!("No downloadInfoUrl found in Yandex API response"))?;

    let xml_text = client.get(info_url).send().await?.text().await?;

    let host = extract_xml_tag(&xml_text, "host")
        .ok_or_else(|| anyhow!("Missing <host> tag in Yandex XML"))?;
    let path = extract_xml_tag(&xml_text, "path")
        .ok_or_else(|| anyhow!("Missing <path> tag in Yandex XML"))?;
    let ts = extract_xml_tag(&xml_text, "ts")
        .ok_or_else(|| anyhow!("Missing <ts> tag in Yandex XML"))?;
    let s = extract_xml_tag(&xml_text, "s")
        .ok_or_else(|| anyhow!("Missing <s> tag in Yandex XML"))?;

    let secret = "XGRlBW9FXlekgbPrRHuSiA";
    let path_stripped = path.strip_prefix('/').unwrap_or(path);
    let sign_src = format!("{secret}{path_stripped}{s}");
    let mut hasher = Md5::new();
    hasher.update(sign_src.as_bytes());
    let hash = hasher.finalize();
    let mut sign = String::with_capacity(32);
    for b in hash {
        use std::fmt::Write;
        let _ = write!(sign, "{:02x}", b);
    }

    let direct_url = format!("https://{host}/get-mp3/{sign}/{ts}{path}");

    if let Ok(mut guard) = get_direct_url_cache().write() {
        if guard.len() > 2000 {
            guard.retain(|_, v| v.expires_at > now);
        }
        guard.insert(
            track_id.to_string(),
            DirectUrlCacheEntry {
                url: direct_url.clone(),
                expires_at: now + Duration::from_secs(3 * 3600),
            },
        );
    }

    Ok(direct_url)
}
fn normalize_text(s: &str) -> String {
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

fn tokenize(s: &str) -> Vec<String> {
    normalize_text(s)
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

/// Checks whether `sub` tokens are all present in `sup` tokens.
fn tokens_subset(sub: &[String], sup: &[String]) -> bool {
    !sub.is_empty() && sub.iter().all(|t| sup.contains(t))
}

/// Checks if a track matches both an artist name and track title from the user's query.
fn track_matches_artist_and_title(query: &str, track: &YandexTrackInfo) -> bool {
    let title_full = match &track.version {
        Some(v) => format!("{} {}", track.title, v),
        None => track.title.clone(),
    };
    let title_tokens = tokenize(&title_full);
    let base_title_tokens = tokenize(&track.title);

    // 1. Check explicit separator (" - ", " — ", " – ")
    for sep in [" - ", " — ", " – "] {
        if let Some((left, right)) = query.split_once(sep) {
            let left_tokens = tokenize(left);
            let right_tokens = tokenize(right);
            if !left_tokens.is_empty() && !right_tokens.is_empty() {
                for artist in &track.artists {
                    let artist_tokens = tokenize(artist);
                    let direct = (tokens_subset(&artist_tokens, &left_tokens)
                        || tokens_subset(&left_tokens, &artist_tokens))
                        && (tokens_subset(&right_tokens, &title_tokens)
                            || tokens_subset(&base_title_tokens, &right_tokens));
                    let reversed = (tokens_subset(&artist_tokens, &right_tokens)
                        || tokens_subset(&right_tokens, &artist_tokens))
                        && (tokens_subset(&left_tokens, &title_tokens)
                            || tokens_subset(&base_title_tokens, &left_tokens));
                    if direct || reversed {
                        return true;
                    }
                }
            }
        }
    }

    // 2. Check space-separated query containing both artist and title tokens
    let q_tokens = tokenize(query);
    if q_tokens.len() < 2 {
        return false;
    }

    // If the entire query is already identical to the track's base title, don't treat part of the title as an artist
    if q_tokens == base_title_tokens {
        return false;
    }

    for artist in &track.artists {
        let artist_tokens = tokenize(artist);
        if artist_tokens.is_empty() || artist_tokens.len() >= q_tokens.len() {
            continue;
        }
        if tokens_subset(&artist_tokens, &q_tokens) {
            let rem_tokens: Vec<String> = q_tokens
                .iter()
                .filter(|t| !artist_tokens.contains(t))
                .cloned()
                .collect();

            if !rem_tokens.is_empty()
                && (tokens_subset(&rem_tokens, &title_tokens)
                    || tokens_subset(&base_title_tokens, &rem_tokens))
            {
                return true;
            }
        }
    }

    false
}

/// Filters out tracks from unrelated artists when an artist is present in the query,
/// and deduplicates identical compilation re-uploads.
pub fn filter_and_dedup_tracks(
    query: &str,
    tracks: Vec<YandexTrackInfo>,
) -> Vec<YandexTrackInfo> {
    let any_artist_title_match = tracks
        .iter()
        .any(|t| track_matches_artist_and_title(query, t));

    let filtered: Vec<YandexTrackInfo> = if any_artist_title_match {
        tracks
            .into_iter()
            .filter(|t| track_matches_artist_and_title(query, t))
            .collect()
    } else {
        tracks
    };

    let mut seen = HashSet::new();
    let mut deduped = Vec::new();

    for track in filtered {
        let mut sorted_artists: Vec<String> =
            track.artists.iter().map(|a| normalize_text(a)).collect();
        sorted_artists.sort();
        let artists_key = sorted_artists.join(",");
        let title_key = normalize_text(&track.title);
        let version_key = track
            .version
            .as_deref()
            .map(normalize_text)
            .unwrap_or_default();

        if seen.insert((artists_key, title_key, version_key)) {
            deduped.push(track);
            if deduped.len() >= MAX_SEARCH_RESULTS {
                break;
            }
        }
    }

    deduped
}

/// Downloads track/album/playlist from Yandex Music into the destination directory
pub async fn download_yandex_track(
    url: &str,
    token: &str,
    ym_quality: crate::settings::YandexQualityPreference,
    output_dir: &Path,
    config: &Config,
    progress: &Arc<AtomicU8>,
) -> Result<Vec<PathBuf>> {
    let quality_arg = match ym_quality {
        crate::settings::YandexQualityPreference::Optimal => "1",
        crate::settings::YandexQualityPreference::Lossless => "2",
    };

    let mut child = Command::new(&config.yandex_downloader_bin)
        .arg("--quality")
        .arg(quality_arg)
        .arg("--token")
        .arg(token)
        .arg("--path-pattern")
        .arg("#title")
        .arg("--embed-cover")
        .arg("--dir")
        .arg(output_dir)
        .arg("--url")
        .arg(url)
        .kill_on_drop(true)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| {
            format!(
                "Failed to execute {}. Make sure it is installed and present in PATH or specified in YANDEX_DOWNLOADER_BIN.",
                config.yandex_downloader_bin.display()
            )
        })?;

    let stdout_pipe = child.stdout.take().expect("stdout piped");
    let stderr_pipe = child.stderr.take().expect("stderr piped");

    let prog_clone = Arc::clone(progress);
    prog_clone.store(10, Ordering::Relaxed);

    let stdout_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stdout_pipe).lines();
        while let Ok(Some(line)) = reader.next_line().await {
            if line.starts_with("[") {
                if let Some(bracket_end) = line.find("]") {
                    let inside = &line[1..bracket_end];
                    if let Some((cur_s, tot_s)) = inside.split_once("/") {
                        if let (Ok(cur), Ok(tot)) = (cur_s.trim().parse::<u32>(), tot_s.trim().parse::<u32>()) {
                            if tot > 0 {
                                let base_pct = ((cur.saturating_sub(1)) as f32 / tot as f32 * 80.0) as u8;
                                let track_pct = (base_pct + 15).min(90);
                                let prev = prog_clone.load(Ordering::Relaxed);
                                if track_pct > prev {
                                    prog_clone.store(track_pct, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                }
            }
        }
    });

    let prog_ticker = Arc::clone(progress);
    let ticker_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(500));
        interval.tick().await;
        loop {
            interval.tick().await;
            let cur = prog_ticker.load(Ordering::Relaxed);
            if cur < 90 {
                prog_ticker.store(cur.saturating_add(8).min(90), Ordering::Relaxed);
            }
        }
    });

    let stderr_task = tokio::spawn(async move {
        let mut reader = BufReader::new(stderr_pipe).lines();
        let mut collected = String::new();
        while let Ok(Some(line)) = reader.next_line().await {
            collected.push_str(&line);
            collected.push('\n');
        }
        collected
    });

    let status = child
        .wait()
        .await
        .context("Failed waiting for yandex-music-downloader process")?;

    ticker_task.abort();
    let _ = stdout_task.await;
    let _ = stderr_task.await;

    if !status.success() {
        return Err(anyhow!(
            "yandex-music-downloader process exited with non-zero status"
        ));
    }

    progress.store(100, Ordering::Relaxed);

    let mut downloaded_files = Vec::new();
    let mut read_dir = tokio::fs::read_dir(output_dir).await?;

    while let Some(entry) = read_dir.next_entry().await? {
        let path = entry.path();
        if path.is_file() {
            if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
                if matches!(ext, "mp3" | "flac" | "m4a") {
                    downloaded_files.push(path);
                }
            }
        }
    }

    if downloaded_files.is_empty() {
        return Err(anyhow!("No audio files were found after downloading"));
    }

    Ok(downloaded_files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tracks() -> Vec<YandexTrackInfo> {
        vec![
            YandexTrackInfo {
                id: "100".to_string(),
                title: "Кукушка".to_string(),
                version: None,
                artists: vec!["Кино".to_string()],
                duration_ms: Some(399_000),
                cover_uri: None,
            },
            // Duplicate of Кино — Кукушка from another compilation album
            YandexTrackInfo {
                id: "101".to_string(),
                title: "Кукушка".to_string(),
                version: None,
                artists: vec!["Кино".to_string()],
                duration_ms: Some(399_000),
                cover_uri: None,
            },
            YandexTrackInfo {
                id: "200".to_string(),
                title: "Кукушка".to_string(),
                version: None,
                artists: vec!["Полина Гагарина".to_string()],
                duration_ms: Some(232_000),
                cover_uri: None,
            },
            YandexTrackInfo {
                id: "300".to_string(),
                title: "Кукушка".to_string(),
                version: None,
                artists: vec!["Земфира".to_string()],
                duration_ms: Some(310_000),
                cover_uri: None,
            },
        ]
    }

    #[test]
    fn test_extract_xml_tag() {
        let xml = "<download-info><host>s253iva.storage.yandex.net</host><path>/get-mp3/test</path><ts>1234</ts><s>abcd</s></download-info>";
        assert_eq!(extract_xml_tag(xml, "host"), Some("s253iva.storage.yandex.net"));
        assert_eq!(extract_xml_tag(xml, "path"), Some("/get-mp3/test"));
        assert_eq!(extract_xml_tag(xml, "ts"), Some("1234"));
        assert_eq!(extract_xml_tag(xml, "s"), Some("abcd"));
        assert_eq!(extract_xml_tag(xml, "nonexistent"), None);
    }

    #[test]
    fn test_search_by_title_only_keeps_different_artists_and_dedups_compilations() {
        let results = filter_and_dedup_tracks("Кукушка", sample_tracks());
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].id, "100");
        assert_eq!(results[1].id, "200");
        assert_eq!(results[2].id, "300");
    }

    #[test]
    fn test_search_with_artist_filters_out_other_artists() {
        let results = filter_and_dedup_tracks("Кино Кукушка", sample_tracks());
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].id, "100");
        assert_eq!(results[0].artists, vec!["Кино".to_string()]);

        let results_sep = filter_and_dedup_tracks("Полина Гагарина - Кукушка", sample_tracks());
        assert_eq!(results_sep.len(), 1);
        assert_eq!(results_sep[0].id, "200");
    }

    #[test]
    fn test_search_with_artist_keeps_distinct_versions_of_same_artist() {
        let mut tracks = sample_tracks();
        tracks.push(YandexTrackInfo {
            id: "102".to_string(),
            title: "Кукушка".to_string(),
            version: Some("Live".to_string()),
            artists: vec!["Кино".to_string()],
            duration_ms: Some(405_000),
            cover_uri: None,
        });

        let results = filter_and_dedup_tracks("Кино Кукушка", tracks);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].id, "100");
        assert_eq!(results[1].id, "102");
    }

    #[test]
    fn test_extract_yandex_track_id() {
        assert_eq!(
            extract_yandex_track_id("https://music.yandex.ru/track/25168291"),
            Some("25168291".to_string())
        );
        assert_eq!(
            extract_yandex_track_id("https://music.yandex.ru/album/12345/track/67890?utm_source=web"),
            Some("67890".to_string())
        );
        assert_eq!(
            extract_yandex_track_id("https://music.yandex.ru/album/12345"),
            None
        );
        assert_eq!(
            extract_yandex_track_id("https://www.youtube.com/watch?v=123"),
            None
        );
    }

    #[test]
    fn test_parse_raw_yandex_track_falls_back_to_album_cover() {
        let json = r#"{
            "result": [{
                "id": "53582341",
                "title": "Doggystyle",
                "durationMs": 221100,
                "artists": [{"name": "YUNG TRAPPA"}, {"name": "ЛСП"}],
                "albums": [],
                "albums": [{"id": 7668845, "coverUri": "avatars.yandex.net/get-music-content/1/2/%%"}]
            }]
        }"#;
        let parsed: serde_json::Value = serde_json::from_str(json).unwrap();
        let info = parse_yandex_track_value(parsed.pointer("/result/0").unwrap()).unwrap();
        assert_eq!(info.id, "53582341");
        assert_eq!(info.title, "Doggystyle");
        assert_eq!(info.artists, vec!["YUNG TRAPPA", "ЛСП"]);
        assert_eq!(
            info.cover_uri.as_deref(),
            Some("avatars.yandex.net/get-music-content/1/2/%%")
        );
    }
}
