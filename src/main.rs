use std::sync::Arc;
use teloxide::prelude::*;

mod bot;
mod cache;
mod config;
mod context;
mod error;
pub mod ffmpeg;
mod media;
pub mod parsing;
mod pipeline;
mod providers;
mod queue;
mod settings;
mod telegram_api;

use bot::{handle_callback, handle_message};
use cache::MediaCache;
use config::Config;
use context::AppContext;
use queue::QueueManager;
use settings::UserSettingsStore;
use telegram_api::setup_bot_client;

#[tokio::main]
async fn main() {
    pretty_env_logger::init();

    let mut raw_config = Config::from_env();
    if raw_config.teloxide_token.is_empty() {
        log::error!("TELOXIDE_TOKEN is not set in environment or .env file!");
        std::process::exit(1);
    }

    log::info!("Starting EDIBLS daemon...");
    log::info!(
        "Max concurrent downloads: {}",
        raw_config.max_concurrent_downloads
    );
    if let Some(cookies) = &raw_config.cookies_path {
        log::info!("Cookies enabled: {:?}", cookies);
    }
    if let Some(pot) = &raw_config.youtube_pot_url {
        log::info!("YouTube PO token provider: {}", pot);
    }
    log::info!(
        "Yandex Music downloader binary: {:?}",
        raw_config.yandex_downloader_bin
    );

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(900))
        .build()
        .unwrap_or_default();

    let (bot, _local_api_child) = setup_bot_client(&mut raw_config, &client).await;

    log::info!(
        "Max filesize: {}MB, Max duration: {}s",
        raw_config.max_filesize_mb,
        raw_config.max_duration_secs
    );

    providers::fcensor::init_from_config(
        raw_config.fcensor_enabled,
        raw_config.fcensor_list_url.clone(),
    );

    let config = Arc::new(raw_config);
    let queue = QueueManager::new(config.max_concurrent_downloads);
    let cache = MediaCache::load_or_create(&config.cache_path);
    let settings = UserSettingsStore::load_or_create(&config.settings_path);
    let ctx = AppContext::new(bot.clone(), config, queue, cache, settings);

    tokio::spawn(async {
        providers::fcensor::warmup().await;
    });

    let commands = vec![
        teloxide::types::BotCommand::new("yt", "Поиск видео и музыки на YouTube"),
        teloxide::types::BotCommand::new("sc", "Поиск треков на SoundCloud"),
        teloxide::types::BotCommand::new("ym", "Поиск треков на Яндекс Музыке"),
        teloxide::types::BotCommand::new("ph", "Поиск видео на Pornhub"),
        teloxide::types::BotCommand::new("settings", "Настройки качества и режима аудио"),
        teloxide::types::BotCommand::new("help", "Справка и список команд"),
    ];
    if let Err(err) = bot.set_my_commands(commands).await {
        log::warn!("Failed to register bot commands with Telegram: {:?}", err);
    }

    if let Ok(me) = bot.get_me().await {
        if let Some(username) = me.username.clone() {
            log::info!("Bot username: @{}", username);
        }
    }

    let handler = dptree::entry()
        .branch(Update::filter_message().endpoint(
            move |msg: Message, ctx: AppContext| async move {
                tokio::spawn(async move {
                    if let Err(err) = handle_message(&ctx, msg).await {
                        log::error!("Error handling message: {:?}", err);
                    }
                });
                respond(())
            },
        ))
        .branch(Update::filter_callback_query().endpoint(
            move |q: CallbackQuery, ctx: AppContext| async move {
                tokio::spawn(async move {
                    if let Err(err) = handle_callback(&ctx, q).await {
                        log::error!("Error handling callback query: {:?}", err);
                    }
                });
                respond(())
            },
        ));

    Dispatcher::builder(bot, handler)
        .dependencies(dptree::deps![ctx])
        .enable_ctrlc_handler()
        .build()
        .dispatch()
        .await;
}
