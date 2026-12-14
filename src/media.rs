use std::path::{Path, PathBuf};
use image::ImageFormat;
use image::imageops::FilterType;
use lofty::prelude::*;
use lofty::probe::Probe;

use crate::config::Config;
use crate::error::MediaError;
use crate::providers::yandex::{download_yandex_track, is_yandex_music_url};
use crate::providers::ytdlp::download_media;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioTrack {
    pub path: PathBuf,
    pub title: Option<String>,
    pub performer: Option<String>,
    pub duration_secs: Option<u32>,
    pub cover_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoFile {
    pub path: PathBuf,
    pub title: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<u32>,
    pub thumbnail_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhotoAlbum {
    pub photos: Vec<PathBuf>,
    pub audio: Option<AudioTrack>,
    pub title: Option<String>,
}

use teloxide::types::FileId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceMedia {
    Video(FileId),
    Audio(FileId),
}

pub enum MediaOutput {
    Audio(Vec<AudioTrack>),
    Video(VideoFile),
    Photos(PhotoAlbum),
}

use crate::ffmpeg::{probe_video_metadata, process_media_cut_or_speed};
use crate::parsing::TimeRange;

/// Reads audio tags and resizes the cover image to fit Telegram API restrictions (max 320x320).
pub fn process_audio_metadata(file_path: &Path) -> AudioTrack {
    let cover_path = file_path.with_extension("jpg");
    let mut performer = None;
    let mut title = None;
    let mut duration_secs = None;
    let mut has_cover = false;

    if let Ok(tagged_file) = Probe::open(file_path).and_then(|p| p.read()) {
        let dur = tagged_file.properties().duration().as_secs();
        if dur > 0 {
            duration_secs = Some(dur as u32);
        }

        if let Some(tag) = tagged_file
            .primary_tag()
            .or_else(|| tagged_file.first_tag())
        {
            performer = tag.artist().map(|s| s.to_string());
            title = tag.title().map(|s| s.to_string());

            if let Some(picture) = tag.pictures().first() {
                if let Ok(img) = image::load_from_memory(picture.data()) {
                    let resized = img.resize(320, 320, FilterType::Triangle);
                    if resized
                        .save_with_format(&cover_path, ImageFormat::Jpeg)
                        .is_ok()
                    {
                        has_cover = true;
                    }
                }
            }
        }
    }

    if title.is_none() {
        if let Some(parent) = file_path.parent() {
            let title_file = parent.join("title.txt");
            if let Ok(t) = std::fs::read_to_string(title_file) {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    title = Some(trimmed.to_string());
                }
            }
        }
    }

    AudioTrack {
        path: file_path.to_path_buf(),
        title,
        performer,
        duration_secs,
        cover_path: if has_cover { Some(cover_path) } else { None },
    }
}

/// Offloads blocking tag & cover image processing to the blocking threadpool.
async fn process_tracks_blocking(files: Vec<PathBuf>) -> Vec<AudioTrack> {
    tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|f| process_audio_metadata(&f))
            .collect()
        })
    .await
    .unwrap_or_default()
}

/// Applies time_range / speed transforms to a single downloaded `AudioTrack`, preserving fallback metadata.
async fn transform_audio_track(
    track: AudioTrack,
    time_range: Option<&TimeRange>,
    speed: Option<f32>,
    temp_dir: &Path,
) -> Result<Vec<AudioTrack>, MediaError> {
    if time_range.is_some() || speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false) {
        let ext = track
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("mp3");
        let out_p = temp_dir.join(format!("ym_cut_speed_0.{ext}"));
        process_media_cut_or_speed(&track.path, time_range, speed, true, &out_p).await?;
        let mut updated = process_tracks_blocking(vec![out_p]).await;
        if let Some(first) = updated.first_mut() {
            if first.title.is_none() {
                first.title = track.title.clone();
            }
            if first.performer.is_none() {
                first.performer = track.performer.clone();
            }
            if first.cover_path.is_none() {
                first.cover_path = track.cover_path.clone();
            }
        }
        Ok(updated)
    } else {
        Ok(vec![track])
    }
}

/// High-level function to handle download and metadata parsing for any supported platform.
pub async fn fetch_media(
    url: &str,
    audio_only: bool,
    max_height: Option<u16>,
    time_range: Option<&TimeRange>,
    speed: Option<f32>,
    ym_quality: crate::settings::YandexQualityPreference,
    ym_uncensored: bool,
    temp_dir: &Path,
    config: &Config,
    progress: &std::sync::Arc<std::sync::atomic::AtomicU8>,
) -> Result<MediaOutput, MediaError> {
    if is_yandex_music_url(url) {
        let track_id_opt = crate::providers::yandex::extract_yandex_track_id(url);
        let fcensor_entry = if let Some(ref tid) = track_id_opt {
            crate::providers::fcensor::get_replacement(tid).await
        } else {
            None
        };

        let ym_token = config.yandex_music_token.as_deref();

        if ym_uncensored {
            if let Some(ref entry) = fcensor_entry {
                match crate::providers::fcensor::download_fcensor_track(
                    entry,
                    ym_token,
                    temp_dir,
                    progress,
                )
                .await
                {
                    Ok(track) => {
                        let tracks = transform_audio_track(track, time_range, speed, temp_dir).await?;
                        return Ok(MediaOutput::Audio(tracks));
                    }
                    Err(e) => {
                        log::warn!(
                            "FkCensorData download failed for track {}, falling back to Yandex Music: {}",
                            entry.track_id,
                            e
                        );
                    }
                }
            }
        }

        let files = match ym_token {
            Some(token) => match download_yandex_track(url, token, ym_quality, temp_dir, config, progress).await {
                Ok(f) => f,
                Err(ym_err) => {
                    if let Some(ref entry) = fcensor_entry {
                        log::warn!(
                            "Yandex Music download failed ({}), using FkCensorData fallback for track {}",
                            ym_err,
                            entry.track_id
                        );
                        if let Ok(track) = crate::providers::fcensor::download_fcensor_track(
                            entry,
                            ym_token,
                            temp_dir,
                            progress,
                        )
                        .await
                        {
                            let tracks = transform_audio_track(track, time_range, speed, temp_dir).await?;
                            return Ok(MediaOutput::Audio(tracks));
                        }
                    }
                    return Err(MediaError::YandexMusic(ym_err.to_string()));
                }
            },
            None => {
                if let Some(ref entry) = fcensor_entry {
                    match crate::providers::fcensor::download_fcensor_track(
                        entry,
                        None,
                        temp_dir,
                        progress,
                    )
                    .await
                    {
                        Ok(track) => {
                            let tracks = transform_audio_track(track, time_range, speed, temp_dir).await?;
                            return Ok(MediaOutput::Audio(tracks));
                        }
                        Err(e) => return Err(MediaError::FkCensor(e.to_string())),
                    }
                }
                return Err(MediaError::MissingYandexToken);
            }
        };

        progress.store(95, std::sync::atomic::Ordering::Relaxed);

        let mut processed_files = Vec::new();
        if time_range.is_some() || (speed.is_some() && (speed.unwrap() - 1.0).abs() > 0.01) {
            for (idx, f) in files.into_iter().enumerate() {
                let ext = f.extension().and_then(|s| s.to_str()).unwrap_or("mp3");
                let out_p = temp_dir.join(format!("ym_cut_speed_{idx}.{ext}"));
                process_media_cut_or_speed(&f, time_range, speed, true, &out_p).await?;
                processed_files.push(out_p);
            }
        } else {
            processed_files = files;
        }

        progress.store(100, std::sync::atomic::Ordering::Relaxed);
        let tracks = process_tracks_blocking(processed_files).await;
        return Ok(MediaOutput::Audio(tracks));
    }

    let downloaded = download_media(url, audio_only, max_height, time_range, temp_dir, config, progress).await?;
    let mut file_path = downloaded.path;

    let needs_cut = time_range.is_some() && !downloaded.was_clipped_by_ytdlp;
    let needs_speed = speed.is_some() && (speed.unwrap() - 1.0).abs() > 0.01;

    if needs_cut || needs_speed {
        let ext = file_path.extension().and_then(|s| s.to_str()).unwrap_or(if audio_only { "mp3" } else { "mp4" });
        let out_p = temp_dir.join(format!("processed_final.{ext}"));
        let tr_to_apply = if needs_cut { time_range } else { None };
        process_media_cut_or_speed(&file_path, tr_to_apply, speed, audio_only, &out_p).await?;
        file_path = out_p;
    }

    if audio_only {
        let tracks = process_tracks_blocking(vec![file_path]).await;
        Ok(MediaOutput::Audio(tracks))
    } else {
        let ext = file_path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        let is_image = matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp");

        let mut image_files = Vec::new();
        let mut audio_file = None;
        if let Ok(mut entries) = tokio::fs::read_dir(temp_dir).await {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let p = entry.path();
                if p.is_file() {
                    let e = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                    if matches!(e.as_str(), "jpg" | "jpeg" | "png" | "webp") {
                        if !p.file_name().and_then(|n| n.to_str()).unwrap_or("").ends_with("thumb.jpg") {
                            image_files.push(p);
                        }
                    } else if matches!(e.as_str(), "mp3" | "m4a" | "ogg" | "wav" | "flac") {
                        audio_file = Some(p);
                    }
                }
            }
        }
        image_files.sort();

        let title = tokio::fs::read_to_string(temp_dir.join("title.txt"))
            .await
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if is_image || (!image_files.is_empty() && !matches!(ext.as_str(), "mp4" | "mkv" | "webm" | "mov" | "avi")) {
            let audio_track = if let Some(ap) = audio_file {
                let tracks = process_tracks_blocking(vec![ap]).await;
                tracks.into_iter().next()
            } else {
                None
            };
            return Ok(MediaOutput::Photos(PhotoAlbum {
                photos: if image_files.is_empty() { vec![file_path] } else { image_files },
                audio: audio_track,
                title,
            }));
        }

        let (width, height, duration_secs, thumbnail_path) = probe_video_metadata(&file_path).await;

        Ok(MediaOutput::Video(VideoFile {
            path: file_path,
            title,
            width,
            height,
            duration_secs,
            thumbnail_path,
        }))
    }
}

