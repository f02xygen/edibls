use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use teloxide::net::Download;
use teloxide::prelude::*;
use teloxide::types::{FileId, MessageId, ReplyParameters, UserId};
use tempfile::TempDir;
use tokio::sync::watch;

use crate::bot::views::{build_cancel_download_keyboard, format_progress_bar};
use crate::context::AppContext;
use crate::error::MediaError;
use crate::ffmpeg::{
    attach_subway_surfers, extract_audio_from_video, find_subway_asset, probe_video_metadata,
    process_media_cut_or_speed,
};
use crate::media::{
    fetch_media, process_audio_metadata, AudioTrack, MediaOutput, SourceMedia, VideoFile,
};
use crate::pipeline::progress::{spawn_download_progress, spawn_subway_ticker};
use crate::pipeline::MediaPipelineOptions;

/// Awaits `fut` unless `cancel_rx` triggers; on cancellation deletes the status message and returns `None`.
pub async fn run_cancellable<F, T>(
    bot: &Bot,
    chat_id: ChatId,
    status_msg_id: MessageId,
    cancel_rx: &mut watch::Receiver<bool>,
    fut: F,
) -> Option<T>
where
    F: Future<Output = T>,
{
    tokio::select! {
        _ = async {
            while cancel_rx.changed().await.is_ok() {
                if *cancel_rx.borrow() {
                    break;
                }
            }
        } => {
            let _ = bot.delete_message(chat_id, status_msg_id).await;
            None
        }
        res = fut => Some(res),
    }
}

pub async fn try_get_cached_video_file(
    bot: &Bot,
    file_id: &FileId,
    temp_dir: &Path,
) -> Option<PathBuf> {
    let file = match bot.get_file(file_id.clone()).await {
        Ok(f) => f,
        Err(e) => {
            log::warn!("bot.get_file failed for file_id {:?}: {e}", file_id);
            return None;
        }
    };

    let p = PathBuf::from(&file.path);
    if p.is_absolute() && tokio::fs::metadata(&p).await.is_ok() {
        log::info!("Reusing cached media directly from local path: {:?}", p);
        return Some(p);
    }

    let ext = Path::new(&file.path)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("mp4");
    let dest = temp_dir.join(format!("cached_source_file.{ext}"));
    match tokio::fs::File::create(&dest).await {
        Ok(mut dest_file) => match bot.download_file(&file.path, &mut dest_file).await {
            Ok(_) => {
                log::info!("Downloaded cached media from bot-api to {:?}", dest);
                Some(dest)
            }
            Err(e) => {
                log::warn!("Failed to download file {}: {e}", file.path);
                None
            }
        },
        Err(e) => {
            log::warn!("Failed to create temp file {:?}: {e}", dest);
            None
        }
    }
}

async fn try_reuse_cached_video(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    status_msg_id: MessageId,
    chat_id: ChatId,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Option<Option<(VideoFile, TempDir)>> {
    let base_fid = ctx
        .cache
        .get_cached_video_file_id(&opts.url, opts.max_height)?;
    log::info!(
        "Attempting to reuse cached base video {:?} for {}",
        base_fid,
        opts.url
    );

    let reuse_fut = async {
        let td = TempDir::new().ok()?;
        let video_path = try_get_cached_video_file(&ctx.bot, &base_fid, td.path()).await?;
        log::info!("Reusing base video file at {:?}", video_path);
        let mut current_path = video_path;
        if opts.time_range.is_some()
            || opts.speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false)
        {
            let processed_p = td.path().join("reused_cut_speed.mp4");
            if process_media_cut_or_speed(
                &current_path,
                opts.time_range.as_ref(),
                opts.speed,
                false,
                &processed_p,
            )
            .await
            .is_ok()
            {
                current_path = processed_p;
            }
        }
        let (w, h, dur, thumb) = probe_video_metadata(&current_path).await;
        Some((
            VideoFile {
                path: current_path,
                title: Some("Video".to_string()),
                width: w,
                height: h,
                duration_secs: dur,
                thumbnail_path: thumb,
            },
            td,
        ))
    };

    Some(run_cancellable(&ctx.bot, chat_id, status_msg_id, cancel_rx, reuse_fut).await?)
}

async fn try_reuse_cached_audio(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    effective_uncensored: bool,
    status_msg_id: MessageId,
    chat_id: ChatId,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Option<Option<(AudioTrack, TempDir)>> {
    let base_fid = ctx
        .cache
        .get_cached_audio_file_id_with_uncensored(&opts.url, effective_uncensored)
        .or_else(|| ctx.cache.get_cached_audio_file_id(&opts.url))?;
    log::info!(
        "Attempting to reuse cached base audio {:?} for {}",
        base_fid,
        opts.url
    );

    let reuse_fut = async {
        let td = TempDir::new().ok()?;
        let audio_path = try_get_cached_video_file(&ctx.bot, &base_fid, td.path()).await?;
        log::info!("Reusing base audio file at {:?}", audio_path);
        let mut current_path = audio_path;
        if opts.time_range.is_some()
            || opts.speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false)
        {
            let ext = current_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("mp3");
            let processed_p = td.path().join(format!("reused_cut_speed.{ext}"));
            if process_media_cut_or_speed(
                &current_path,
                opts.time_range.as_ref(),
                opts.speed,
                true,
                &processed_p,
            )
            .await
            .is_ok()
            {
                current_path = processed_p;
            }
        }
        let track = process_audio_metadata(&current_path);
        Some((track, td))
    };

    Some(run_cancellable(&ctx.bot, chat_id, status_msg_id, cancel_rx, reuse_fut).await?)
}

async fn acquire_from_source_media(
    ctx: &AppContext,
    src: &SourceMedia,
    opts: &MediaPipelineOptions,
    status_msg_id: MessageId,
    chat_id: ChatId,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<Option<(Result<MediaOutput, MediaError>, TempDir)>> {
    let td = match TempDir::new() {
        Ok(d) => d,
        Err(e) => {
            let _ = ctx
                .bot
                .edit_message_text(
                    chat_id,
                    status_msg_id,
                    format!("Ошибка создания временной папки: {e}"),
                )
                .await;
            return Ok(None);
        }
    };

    let file_id = match src {
        SourceMedia::Video(fid) | SourceMedia::Audio(fid) => fid,
    };

    let Some(file_path_opt) = run_cancellable(
        &ctx.bot,
        chat_id,
        status_msg_id,
        cancel_rx,
        try_get_cached_video_file(&ctx.bot, file_id, td.path()),
    )
    .await
    else {
        return Ok(None);
    };

    let Some(file_path) = file_path_opt else {
        let _ = ctx
            .bot
            .edit_message_text(
                chat_id,
                status_msg_id,
                "Не удалось получить исходный файл из сообщения.",
            )
            .await;
        return Ok(None);
    };

    if opts.audio_only {
        let out_audio = td.path().join("extracted_audio.mp3");
        let process_res = match src {
            SourceMedia::Video(_) => {
                extract_audio_from_video(
                    &file_path,
                    opts.time_range.as_ref(),
                    opts.speed,
                    &out_audio,
                )
                .await
            }
            SourceMedia::Audio(_) => {
                process_media_cut_or_speed(
                    &file_path,
                    opts.time_range.as_ref(),
                    opts.speed,
                    true,
                    &out_audio,
                )
                .await
            }
        };

        let audio_track = match process_res {
            Ok(_) => process_audio_metadata(&out_audio),
            Err(e) => {
                let _ = ctx
                    .bot
                    .edit_message_text(
                        chat_id,
                        status_msg_id,
                        format!("Ошибка обработки аудио: {e}"),
                    )
                    .await;
                return Ok(None);
            }
        };
        return Ok(Some((Ok(MediaOutput::Audio(vec![audio_track])), td)));
    }

    let mut current_video_path = file_path;
    if opts.time_range.is_some()
        || opts.speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false)
    {
        let processed_p = td.path().join("processed_cut_speed.mp4");
        match process_media_cut_or_speed(
            &current_video_path,
            opts.time_range.as_ref(),
            opts.speed,
            false,
            &processed_p,
        )
        .await
        {
            Ok(_) => current_video_path = processed_p,
            Err(e) => {
                let _ = ctx
                    .bot
                    .edit_message_text(
                        chat_id,
                        status_msg_id,
                        format!("Ошибка изменения скорости/обрезки: {e}"),
                    )
                    .await;
                return Ok(None);
            }
        }
    }

    let (w, h, dur, thumb) = probe_video_metadata(&current_video_path).await;
    let vfile = VideoFile {
        path: current_video_path,
        title: Some("Video".to_string()),
        width: w,
        height: h,
        duration_secs: dur,
        thumbnail_path: thumb,
    };
    Ok(Some((Ok(MediaOutput::Video(vfile)), td)))
}

async fn acquire_from_remote(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    status_msg_id: MessageId,
    chat_id: ChatId,
    user_id: UserId,
    dl_progress: &Arc<AtomicU8>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<Option<(Result<MediaOutput, MediaError>, TempDir)>> {
    let (service, pos, waiter_guard) = ctx.queue.register(&opts.url);

    if pos > 1 {
        let _ = ctx
            .bot
            .edit_message_text(
                chat_id,
                status_msg_id,
                format!("⏳ Очередь {} (позиция: {})...", service.name(), pos),
            )
            .reply_markup(build_cancel_download_keyboard(user_id))
            .await;
    }

    let Some(service_guard) = run_cancellable(
        &ctx.bot,
        chat_id,
        status_msg_id,
        cancel_rx,
        ctx.queue.acquire(service, waiter_guard),
    )
    .await
    else {
        return Ok(None);
    };

    let _ = ctx
        .bot
        .edit_message_text(
            chat_id,
            status_msg_id,
            format_progress_bar("📥 Скачивание", 0),
        )
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let temp_dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(e) => {
            ctx.bot
                .edit_message_text(
                    chat_id,
                    status_msg_id,
                    format!("Не удалось создать временную директорию: {e}"),
                )
                .reply_markup(build_cancel_download_keyboard(user_id))
                .await?;
            return Ok(None);
        }
    };

    let dl_shown_pct = Arc::new(AtomicU8::new(0));
    let mut dl_guard = spawn_download_progress(
        ctx.bot.clone(),
        chat_id,
        status_msg_id,
        user_id,
        Arc::clone(dl_progress),
        Arc::clone(&dl_shown_pct),
    );

    let Some(media_result) = run_cancellable(
        &ctx.bot,
        chat_id,
        status_msg_id,
        cancel_rx,
        fetch_media(
            &opts.url,
            opts.audio_only,
            opts.max_height,
            opts.time_range.as_ref(),
            opts.speed,
            opts.ym_quality,
            opts.ym_uncensored,
            temp_dir.path(),
            &ctx.config,
            dl_progress,
        ),
    )
    .await
    else {
        drop(service_guard);
        return Ok(None);
    };

    dl_guard.stop();
    drop(service_guard);

    let final_dl_pct = dl_progress.load(Ordering::Relaxed);
    if final_dl_pct > 0 {
        if dl_shown_pct.load(Ordering::Relaxed) == 0 {
            let _ = ctx
                .bot
                .edit_message_text(
                    chat_id,
                    status_msg_id,
                    format_progress_bar("📥 Скачивание", 50),
                )
                .reply_markup(build_cancel_download_keyboard(user_id))
                .await;
        }
        let _ = ctx
            .bot
            .edit_message_text(
                chat_id,
                status_msg_id,
                format_progress_bar("📥 Скачивание", final_dl_pct),
            )
            .reply_markup(build_cancel_download_keyboard(user_id))
            .await;
    }

    Ok(Some((media_result, temp_dir)))
}

async fn apply_subway_surfers_if_needed(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    status_msg_id: MessageId,
    chat_id: ChatId,
    user_id: UserId,
    temp_dir: &Path,
    media_result: Result<MediaOutput, MediaError>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Option<Result<MediaOutput, MediaError>> {
    if !opts.with_subway {
        return Some(media_result);
    }

    let Ok(MediaOutput::Video(ref orig_video)) = media_result else {
        return Some(media_result);
    };

    let Some(subway_asset) = find_subway_asset() else {
        log::error!("Subway surfers asset not found in assets/subway_surfers.mp4");
        let _ = ctx
            .bot
            .send_message(chat_id, "⚠️ Файл assets/subway_surfers.mp4 не найден на сервере.")
            .reply_parameters(ReplyParameters::new(status_msg_id))
            .await;
        let _ = ctx.bot.delete_message(chat_id, status_msg_id).await;
        return None;
    };

    let subway_out = temp_dir.join("subway_surfers_merged.mp4");
    let _ = ctx
        .bot
        .edit_message_text(chat_id, status_msg_id, "🛹 Рендеринг Subway Surfers...")
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let mut subway_guard = spawn_subway_ticker(ctx.bot.clone(), chat_id, status_msg_id, user_id);
    let subway_res = run_cancellable(
        &ctx.bot,
        chat_id,
        status_msg_id,
        cancel_rx,
        attach_subway_surfers(&orig_video.path, &subway_asset, &subway_out),
    )
    .await?;
    subway_guard.stop();

    match subway_res {
        Ok(subway_vid) => Some(Ok(MediaOutput::Video(subway_vid))),
        Err(err) => {
            log::error!("Failed to attach subway surfers: {err}");
            let _ = ctx
                .bot
                .send_message(chat_id, format!("⚠️ Не удалось приклеить Subway Surfers: {err}"))
                .reply_parameters(ReplyParameters::new(status_msg_id))
                .await;
            let _ = ctx.bot.delete_message(chat_id, status_msg_id).await;
            None
        }
    }
}

/// Acquires media (from reply source, cached base media, or remote download) and applies Subway Surfers if requested.
/// Returns `Ok(None)` when cancelled or handled with a terminal error message.
pub async fn acquire_media_for_pipeline(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    effective_uncensored: bool,
    status_msg_id: MessageId,
    chat_id: ChatId,
    user_id: UserId,
    dl_progress: &Arc<AtomicU8>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<Option<(Result<MediaOutput, MediaError>, TempDir)>> {
    let needs_transform = opts.with_subway
        || opts.time_range.is_some()
        || opts.speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false);

    let (media_result, temp_dir) = if let Some(ref src) = opts.source_media {
        let Some(res) =
            acquire_from_source_media(ctx, src, opts, status_msg_id, chat_id, cancel_rx).await?
        else {
            return Ok(None);
        };
        res
    } else if !opts.audio_only && needs_transform {
        match try_reuse_cached_video(ctx, opts, status_msg_id, chat_id, cancel_rx).await {
            Some(Some((v, td))) => (Ok(MediaOutput::Video(v)), td),
            Some(None) => return Ok(None),
            None => {
                let Some(res) = acquire_from_remote(
                    ctx,
                    opts,
                    status_msg_id,
                    chat_id,
                    user_id,
                    dl_progress,
                    cancel_rx,
                )
                .await?
                else {
                    return Ok(None);
                };
                res
            }
        }
    } else if opts.audio_only && needs_transform {
        match try_reuse_cached_audio(
            ctx,
            opts,
            effective_uncensored,
            status_msg_id,
            chat_id,
            cancel_rx,
        )
        .await
        {
            Some(Some((a, td))) => (Ok(MediaOutput::Audio(vec![a])), td),
            Some(None) => return Ok(None),
            None => {
                let Some(res) = acquire_from_remote(
                    ctx,
                    opts,
                    status_msg_id,
                    chat_id,
                    user_id,
                    dl_progress,
                    cancel_rx,
                )
                .await?
                else {
                    return Ok(None);
                };
                res
            }
        }
    } else {
        let Some(res) = acquire_from_remote(
            ctx,
            opts,
            status_msg_id,
            chat_id,
            user_id,
            dl_progress,
            cancel_rx,
        )
        .await?
        else {
            return Ok(None);
        };
        res
    };

    let Some(final_result) = apply_subway_surfers_if_needed(
        ctx,
        opts,
        status_msg_id,
        chat_id,
        user_id,
        temp_dir.path(),
        media_result,
        cancel_rx,
    )
    .await
    else {
        return Ok(None);
    };

    Ok(Some((final_result, temp_dir)))
}
