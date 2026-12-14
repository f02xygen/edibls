use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::types::{
    FileId, InlineKeyboardMarkup, InputFile, InputMedia, InputMediaPhoto, MessageId,
    ReplyParameters, UserId,
};
use tokio::sync::watch;

use crate::bot::views::{
    build_audio_action_buttons, build_cancel_download_keyboard, build_video_action_buttons,
    format_progress_bar,
};
use crate::cache::CachedMedia;
use crate::context::AppContext;
use crate::media::{fetch_media, AudioTrack, MediaOutput, PhotoAlbum, VideoFile};
use crate::pipeline::acquire::run_cancellable;
use crate::pipeline::progress::{read_network_tx_bytes, spawn_upload_progress};
use crate::pipeline::MediaPipelineOptions;

async fn send_with_retry<F, Fut>(mut make_req: F) -> ResponseResult<Message>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ResponseResult<Message>>,
{
    let mut attempts = 0u8;
    loop {
        match make_req().await {
            Ok(msg) => return Ok(msg),
            Err(teloxide::RequestError::RetryAfter(dur)) if attempts < 3 => {
                log::warn!("Telegram rate limit hit ({:?}); retrying...", dur);
                tokio::time::sleep(dur.duration() + std::time::Duration::from_millis(500)).await;
                attempts += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

fn clean_media_filename(title: &str, performer: Option<&str>, ext: &str) -> Option<String> {
    let clean_title: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    let clean_title = clean_title.trim();
    if clean_title.is_empty() {
        return None;
    }
    match performer {
        Some(p) if !p.trim().is_empty() => Some(format!("{} - {clean_title}.{ext}", p.trim())),
        _ => Some(format!("{clean_title}.{ext}")),
    }
}

fn build_button_target_url(opts: &MediaPipelineOptions, resulting_subway: bool) -> String {
    if resulting_subway {
        format!("{}#subway", opts.url)
    } else {
        opts.url.clone()
    }
}

pub async fn send_audio_tracks(
    ctx: &AppContext,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    user_id: UserId,
    status_msg_id: MessageId,
    opts: &MediaPipelineOptions,
    tracks: Vec<AudioTrack>,
    is_transformed: bool,
    resulting_subway: bool,
    effective_uncensored: bool,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let total_files_bytes: u64 = tracks
        .iter()
        .filter_map(|t| std::fs::metadata(&t.path).ok().map(|m| m.len()))
        .sum();
    let total_tracks = tracks.len();

    let _ = bot
        .edit_message_text(chat_id, status_msg_id, format_progress_bar("📤 Отправка", 0))
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let ul_shown_pct = Arc::new(AtomicU8::new(0));
    let mut ul_guard = spawn_upload_progress(
        bot.clone(),
        chat_id,
        status_msg_id,
        user_id,
        total_files_bytes,
        read_network_tx_bytes(),
        300,
        Some(Arc::clone(&ul_shown_pct)),
    );

    let url_id = ctx
        .cache
        .register_url(&build_button_target_url(opts, resulting_subway));
    let reply_markup = build_audio_action_buttons(url_id);

    let mut uploaded_ids = Vec::with_capacity(tracks.len());
    let mut total_size: u64 = 0;

    for (idx, track) in tracks.iter().enumerate() {
        if total_tracks > 1 {
            let track_pct = ((idx as f64 / total_tracks as f64) * 100.0)
                .round()
                .clamp(0.0, 99.0) as u8;
            ul_shown_pct.store(track_pct, Ordering::Relaxed);
            let _ = bot
                .edit_message_text(
                    chat_id,
                    status_msg_id,
                    format_progress_bar(
                        &format!("📤 Отправка [{}/{}]", idx + 1, total_tracks),
                        track_pct,
                    ),
                )
                .reply_markup(build_cancel_download_keyboard(user_id))
                .await;
        }

        let ext = track
            .path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("mp3");
        let custom_name = match (&track.performer, &track.title) {
            (Some(p), Some(t)) => Some(format!("{p} - {t}.{ext}")),
            (None, Some(t)) => Some(format!("{t}.{ext}")),
            _ => None,
        };

        let send_fut = send_with_retry(|| {
            let mut input_file = InputFile::file(&track.path);
            if let Some(ref name) = custom_name {
                input_file = input_file.file_name(name.clone());
            }
            let markup = reply_markup.clone();

            async move {
                if opts.send_as_document {
                    let mut req = bot
                        .send_document(chat_id, input_file)
                        .disable_content_type_detection(true)
                        .reply_markup(markup);
                    if let Some(msg_id) = reply_to {
                        req = req.reply_parameters(ReplyParameters::new(msg_id));
                    }
                    if let Some(cover_path) = &track.cover_path {
                        req = req.thumbnail(InputFile::file(cover_path));
                    }
                    req.await
                } else {
                    let mut req = bot
                        .send_audio(chat_id, input_file)
                        .reply_markup(markup);
                    if let Some(msg_id) = reply_to {
                        req = req.reply_parameters(ReplyParameters::new(msg_id));
                    }
                    if let Some(p) = &track.performer {
                        req = req.performer(p);
                    }
                    if let Some(t) = &track.title {
                        req = req.title(t);
                    }
                    if let Some(d) = track.duration_secs {
                        req = req.duration(d);
                    }
                    if let Some(cover_path) = &track.cover_path {
                        req = req.thumbnail(InputFile::file(cover_path));
                    }
                    req.await
                }
            }
        });

        let Some(send_res) =
            run_cancellable(bot, chat_id, status_msg_id, cancel_rx, send_fut).await
        else {
            return Ok(());
        };

        match send_res {
            Ok(sent_msg) => {
                if opts.send_as_document {
                    if let Some(doc) = sent_msg.document() {
                        total_size = total_size.saturating_add(u64::from(doc.file.size));
                        uploaded_ids.push(doc.file.id.clone());
                    }
                } else if let Some(audio) = sent_msg.audio() {
                    total_size = total_size.saturating_add(u64::from(audio.file.size));
                    uploaded_ids.push(audio.file.id.clone());
                }
            }
            Err(e) => {
                log::error!("Failed to send audio {:?}: {:?}", track.path, e);
            }
        }
    }

    ul_guard.stop();

    if ul_shown_pct.load(Ordering::Relaxed) == 0 {
        let _ = bot
            .edit_message_text(chat_id, status_msg_id, format_progress_bar("📤 Отправка", 50))
            .reply_markup(build_cancel_download_keyboard(user_id))
            .await;
    }

    let _ = bot
        .edit_message_text(chat_id, status_msg_id, format_progress_bar("📤 Отправка", 100))
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let should_cache = !is_transformed && opts.source_media.is_none();
    if should_cache && !uploaded_ids.is_empty() {
        ctx.cache.insert_with_uncensored(
            &opts.url,
            true,
            opts.max_height,
            opts.send_as_document,
            effective_uncensored,
            CachedMedia::Audio(uploaded_ids),
            total_size,
        );
    }

    let _ = bot.delete_message(chat_id, status_msg_id).await;
    Ok(())
}

async fn upload_video_once(
    bot: &Bot,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    video: &VideoFile,
    send_as_document: bool,
    reply_markup: &InlineKeyboardMarkup,
) -> ResponseResult<Message> {
    send_with_retry(|| async {
        if send_as_document {
            let mut input_file = InputFile::file(&video.path);
            let ext = video
                .path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("mp4");
            if let Some(t) = &video.title {
                if let Some(name) = clean_media_filename(t, None, ext) {
                    input_file = input_file.file_name(name);
                }
            }

            let mut request = bot
                .send_document(chat_id, input_file)
                .disable_content_type_detection(true)
                .reply_markup(reply_markup.clone());
            if let Some(msg_id) = reply_to {
                request = request.reply_parameters(ReplyParameters::new(msg_id));
            }
            if let Some(thumb) = &video.thumbnail_path {
                request = request.thumbnail(InputFile::file(thumb));
            }
            request.await
        } else {
            let mut request = bot
                .send_video(chat_id, InputFile::file(&video.path))
                .supports_streaming(true)
                .reply_markup(reply_markup.clone());
            if let (Some(w), Some(h)) = (video.width, video.height) {
                request = request.width(w).height(h);
            }
            if let Some(d) = video.duration_secs {
                request = request.duration(d);
            }
            if let Some(thumb) = &video.thumbnail_path {
                request = request.thumbnail(InputFile::file(thumb));
            }
            if let Some(msg_id) = reply_to {
                request = request.reply_parameters(ReplyParameters::new(msg_id));
            }
            request.await
        }
    })
    .await
}

fn cache_uploaded_video(
    ctx: &AppContext,
    opts: &MediaPipelineOptions,
    max_height: Option<u16>,
    sent_msg: &Message,
) {
    let entry: Option<(FileId, u64)> = if opts.send_as_document {
        sent_msg
            .document()
            .map(|d| (d.file.id.clone(), u64::from(d.file.size)))
    } else {
        sent_msg
            .video()
            .map(|v| (v.file.id.clone(), u64::from(v.file.size)))
    };

    if let Some((fid, size)) = entry {
        ctx.cache.insert(
            &opts.url,
            false,
            max_height,
            opts.send_as_document,
            CachedMedia::Video(fid),
            size,
        );
    }
}

pub async fn send_video_file(
    ctx: &AppContext,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    user_id: UserId,
    status_msg_id: MessageId,
    opts: &MediaPipelineOptions,
    video_file: VideoFile,
    temp_dir_path: &Path,
    dl_progress: &Arc<AtomicU8>,
    is_transformed: bool,
    resulting_subway: bool,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let file_size = tokio::fs::metadata(&video_file.path)
        .await
        .map(|m| m.len())
        .unwrap_or(0);

    let _ = bot
        .edit_message_text(chat_id, status_msg_id, format_progress_bar("📤 Отправка", 0))
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let mut ul_guard = spawn_upload_progress(
        bot.clone(),
        chat_id,
        status_msg_id,
        user_id,
        file_size,
        read_network_tx_bytes(),
        1500,
        None,
    );

    let url_id = ctx
        .cache
        .register_url(&build_button_target_url(opts, resulting_subway));
    let is_yt = opts.url.contains("youtube.com") || opts.url.contains("youtu.be");
    let reply_markup = build_video_action_buttons(url_id, is_yt && !resulting_subway, resulting_subway);

    let Some(send_res) = run_cancellable(
        bot,
        chat_id,
        status_msg_id,
        cancel_rx,
        upload_video_once(
            bot,
            chat_id,
            reply_to,
            &video_file,
            opts.send_as_document,
            &reply_markup,
        ),
    )
    .await
    else {
        return Ok(());
    };
    ul_guard.stop();

    let should_cache = !is_transformed && opts.source_media.is_none();

    match send_res {
        Ok(sent_msg) => {
            if should_cache {
                cache_uploaded_video(ctx, opts, opts.max_height, &sent_msg);
            }
            let _ = bot.delete_message(chat_id, status_msg_id).await;
        }
        Err(e) => {
            log::error!("Failed to send video: {:?}", e);
            let err_str = e.to_string();
            let is_entity_too_large =
                err_str.contains("Request Entity Too Large") || err_str.contains("413");

            let mut recovered = false;
            if is_entity_too_large && opts.max_height.map(|h| h > 480).unwrap_or(true) {
                log::warn!(
                    "Video too large for Telegram API ({} bytes). Attempting 480p fallback for {}",
                    file_size,
                    opts.url
                );
                let _ = bot
                    .edit_message_text(
                        chat_id,
                        status_msg_id,
                        "⚠️ Файл больше 2000 МБ. Пробую скачать в 480p...",
                    )
                    .reply_markup(build_cancel_download_keyboard(user_id))
                    .await;

                let mut fallback_cfg = (*ctx.config).clone();
                fallback_cfg.max_filesize_mb = 2000;

                let Some(fallback_res) = run_cancellable(
                    bot,
                    chat_id,
                    status_msg_id,
                    cancel_rx,
                    fetch_media(
                        &opts.url,
                        false,
                        Some(480),
                        opts.time_range.as_ref(),
                        opts.speed,
                        opts.ym_quality,
                        opts.ym_uncensored,
                        temp_dir_path,
                        &fallback_cfg,
                        dl_progress,
                    ),
                )
                .await
                else {
                    return Ok(());
                };

                if let Ok(MediaOutput::Video(smaller_video)) = fallback_res {
                    let _ = bot
                        .edit_message_text(
                            chat_id,
                            status_msg_id,
                            format_progress_bar("📤 Отправка", 50),
                        )
                        .reply_markup(build_cancel_download_keyboard(user_id))
                        .await;

                    let Some(retry_res) = run_cancellable(
                        bot,
                        chat_id,
                        status_msg_id,
                        cancel_rx,
                        upload_video_once(
                            bot,
                            chat_id,
                            reply_to,
                            &smaller_video,
                            opts.send_as_document,
                            &reply_markup,
                        ),
                    )
                    .await
                    else {
                        return Ok(());
                    };

                    if let Ok(sent_msg) = retry_res {
                        if should_cache {
                            cache_uploaded_video(ctx, opts, Some(480), &sent_msg);
                        }
                        let _ = bot.delete_message(chat_id, status_msg_id).await;
                        recovered = true;
                    }
                }
            }

            if !recovered {
                let _ = bot
                    .edit_message_text(
                        chat_id,
                        status_msg_id,
                        format!("Ошибка отправки видео в Telegram: {e}"),
                    )
                    .await;
            }
        }
    }

    Ok(())
}

pub async fn send_photo_album(
    ctx: &AppContext,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    user_id: UserId,
    status_msg_id: MessageId,
    opts: &MediaPipelineOptions,
    album: PhotoAlbum,
    is_transformed: bool,
    cancel_rx: &mut watch::Receiver<bool>,
) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let _ = bot
        .edit_message_text(
            chat_id,
            status_msg_id,
            format_progress_bar("📤 Отправка фото", 50),
        )
        .reply_markup(build_cancel_download_keyboard(user_id))
        .await;

    let mut uploaded_photo_ids = Vec::new();
    let mut total_size = 0u64;

    for chunk in album.photos.chunks(10) {
        let media_items: Vec<InputMedia> = chunk
            .iter()
            .map(|p| InputMedia::Photo(InputMediaPhoto::new(InputFile::file(p))))
            .collect();

        let mut req = bot.send_media_group(chat_id, media_items);
        if let Some(msg_id) = reply_to {
            req = req.reply_parameters(ReplyParameters::new(msg_id));
        }

        let Some(send_res) =
            run_cancellable(bot, chat_id, status_msg_id, cancel_rx, async { req.await }).await
        else {
            return Ok(());
        };

        match send_res {
            Ok(messages) => {
                for m in messages {
                    if let Some(photos) = m.photo() {
                        if let Some(largest) = photos.last() {
                            total_size = total_size.saturating_add(u64::from(largest.file.size));
                            uploaded_photo_ids.push(largest.file.id.clone());
                        }
                    }
                }
            }
            Err(e) => {
                log::error!("Failed to send media group: {:?}", e);
            }
        }
    }

    let mut uploaded_audio_id = None;
    if let Some(audio_track) = &album.audio {
        let mut req = bot.send_audio(chat_id, InputFile::file(&audio_track.path));
        if let Some(msg_id) = reply_to {
            req = req.reply_parameters(ReplyParameters::new(msg_id));
        }
        if let Some(p) = &audio_track.performer {
            req = req.performer(p);
        }
        if let Some(t) = &audio_track.title {
            req = req.title(t);
        }
        if let Some(d) = audio_track.duration_secs {
            req = req.duration(d);
        }
        if let Some(cover) = &audio_track.cover_path {
            req = req.thumbnail(InputFile::file(cover));
        }

        let Some(audio_res) =
            run_cancellable(bot, chat_id, status_msg_id, cancel_rx, async { req.await }).await
        else {
            return Ok(());
        };

        match audio_res {
            Ok(sent_msg) => {
                if let Some(audio) = sent_msg.audio() {
                    total_size = total_size.saturating_add(u64::from(audio.file.size));
                    uploaded_audio_id = Some(audio.file.id.clone());
                }
            }
            Err(e) => {
                log::error!("Failed to send photo album audio: {:?}", e);
            }
        }
    }

    let should_cache = !is_transformed && opts.source_media.is_none();
    if should_cache && !uploaded_photo_ids.is_empty() {
        ctx.cache.insert(
            &opts.url,
            false,
            None,
            false,
            CachedMedia::Photos {
                photo_file_ids: uploaded_photo_ids,
                audio_file_id: uploaded_audio_id,
            },
            total_size,
        );
    }

    let _ = bot.delete_message(chat_id, status_msg_id).await;
    Ok(())
}
