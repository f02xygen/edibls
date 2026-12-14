use teloxide::prelude::*;
use teloxide::types::{InputFile, InputMedia, InputMediaPhoto, MessageId, ReplyParameters};

use crate::bot::views::{build_audio_action_buttons, build_video_action_buttons};
use crate::cache::CachedMedia;
use crate::context::AppContext;
use crate::pipeline::MediaPipelineOptions;

/// Attempts to serve unmodified media directly from Telegram `file_id` cache.
/// Returns `Ok(true)` if served from cache, `Ok(false)` on cache miss.
pub async fn try_serve_from_cache(
    ctx: &AppContext,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    opts: &MediaPipelineOptions,
    effective_uncensored: bool,
) -> ResponseResult<bool> {
    let bot = &ctx.bot;
    let cache = &ctx.cache;

    let cache_height = if opts.audio_only { None } else { opts.max_height };
    let Some(cached) = cache.get_with_uncensored(
        &opts.url,
        opts.audio_only,
        cache_height,
        opts.send_as_document,
        effective_uncensored,
    ) else {
        return Ok(false);
    };

    log::info!(
        "Fast path: serving from cache for {} (audio_only: {}, max_height: {:?}, doc: {})",
        opts.url,
        opts.audio_only,
        cache_height,
        opts.send_as_document
    );

    match cached {
        CachedMedia::Video(file_id) => {
            let url_id = cache.register_url(&opts.url);
            let is_yt = opts.url.contains("youtube.com") || opts.url.contains("youtu.be");
            let reply_markup = build_video_action_buttons(url_id, is_yt, false);

            if opts.send_as_document {
                let mut req = bot
                    .send_document(chat_id, InputFile::file_id(file_id))
                    .disable_content_type_detection(true)
                    .reply_markup(reply_markup);
                if let Some(msg_id) = reply_to {
                    req = req.reply_parameters(ReplyParameters::new(msg_id));
                }
                req.await?;
            } else {
                let mut req = bot
                    .send_video(chat_id, InputFile::file_id(file_id))
                    .supports_streaming(true)
                    .reply_markup(reply_markup);
                if let Some(msg_id) = reply_to {
                    req = req.reply_parameters(ReplyParameters::new(msg_id));
                }
                req.await?;
            }
        }
        CachedMedia::Audio(file_ids) => {
            let url_id = cache.register_url(&opts.url);
            let reply_markup = build_audio_action_buttons(url_id);
            for file_id in file_ids {
                if opts.send_as_document {
                    let mut req = bot
                        .send_document(chat_id, InputFile::file_id(file_id))
                        .disable_content_type_detection(true)
                        .reply_markup(reply_markup.clone());
                    if let Some(msg_id) = reply_to {
                        req = req.reply_parameters(ReplyParameters::new(msg_id));
                    }
                    req.await?;
                } else {
                    let mut req = bot
                        .send_audio(chat_id, InputFile::file_id(file_id))
                        .reply_markup(reply_markup.clone());
                    if let Some(msg_id) = reply_to {
                        req = req.reply_parameters(ReplyParameters::new(msg_id));
                    }
                    req.await?;
                }
            }
        }
        CachedMedia::Photos {
            photo_file_ids,
            audio_file_id,
        } => {
            for chunk in photo_file_ids.chunks(10) {
                let media_items: Vec<InputMedia> = chunk
                    .iter()
                    .map(|fid| {
                        InputMedia::Photo(InputMediaPhoto::new(InputFile::file_id(fid.clone())))
                    })
                    .collect();
                let mut req = bot.send_media_group(chat_id, media_items);
                if let Some(msg_id) = reply_to {
                    req = req.reply_parameters(ReplyParameters::new(msg_id));
                }
                let _ = req.await;
            }
            if let Some(afid) = audio_file_id {
                let url_id = cache.register_url(&opts.url);
                let reply_markup = build_audio_action_buttons(url_id);
                let mut req = bot
                    .send_audio(chat_id, InputFile::file_id(afid))
                    .reply_markup(reply_markup);
                if let Some(msg_id) = reply_to {
                    req = req.reply_parameters(ReplyParameters::new(msg_id));
                }
                let _ = req.await;
            }
        }
    }

    Ok(true)
}
