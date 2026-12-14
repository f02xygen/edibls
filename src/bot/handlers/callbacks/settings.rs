use teloxide::prelude::*;
use teloxide::types::ParseMode;

use crate::bot::callback::SettingsToggle;
use crate::bot::views::*;
use crate::context::AppContext;
use crate::settings::{DefaultSearchProvider, QualityPreference};

pub async fn handle_settings_toggle(
    ctx: &AppContext,
    q: CallbackQuery,
    toggle: SettingsToggle,
) -> ResponseResult<()> {
    let user_id = q.from.id;

    let updated = match toggle {
        SettingsToggle::Quality => ctx.settings.toggle_quality(user_id),
        SettingsToggle::Speed => ctx.settings.toggle_speed(user_id),
        SettingsToggle::YmQuality => ctx.settings.toggle_ym_quality(user_id),
        SettingsToggle::YmUncensored => ctx.settings.toggle_ym_uncensored(user_id),
        SettingsToggle::DefaultSearch => ctx.settings.toggle_default_search(user_id),
        SettingsToggle::AudioOnly => ctx.settings.toggle_audio_only(user_id),
        SettingsToggle::SendAsDocument => ctx.settings.toggle_send_as_document(user_id),
    };

    let alert_text = match toggle {
        SettingsToggle::Quality => match updated.quality {
            QualityPreference::AutoBest => "Качество видео: Авто (максимальное)".to_string(),
            QualityPreference::AskEveryTime => "Качество видео: Вручную перед скачиванием".to_string(),
        },
        SettingsToggle::Speed => match updated.default_speed {
            crate::settings::SpeedPreference::Normal => "Скорость по умолчанию: 1.0x (Обычная)".to_string(),
            crate::settings::SpeedPreference::Slower075 => "Скорость по умолчанию: 0.75x".to_string(),
            crate::settings::SpeedPreference::Faster125 => "Скорость по умолчанию: 1.25x".to_string(),
            crate::settings::SpeedPreference::Faster15 => "Скорость по умолчанию: 1.5x".to_string(),
            crate::settings::SpeedPreference::Faster20 => "Скорость по умолчанию: 2.0x".to_string(),
        },
        SettingsToggle::YmQuality => match updated.ym_quality {
            crate::settings::YandexQualityPreference::Optimal => "Яндекс Музыка: AAC 192 kbps ⚡ (быстро)".to_string(),
            crate::settings::YandexQualityPreference::Lossless => "Яндекс Музыка: FLAC 💎 (lossless)".to_string(),
        },
        SettingsToggle::YmUncensored => {
            if updated.ym_uncensored {
                "Я.Музыка без цензуры ВКЛЮЧЕНА 🔞".to_string()
            } else {
                "Я.Музыка без цензуры ВЫКЛЮЧЕНА ❌".to_string()
            }
        }
        SettingsToggle::DefaultSearch => match updated.default_search {
            DefaultSearchProvider::Yandex => "Поиск по умолчанию: 🎶 Яндекс Музыка".to_string(),
            DefaultSearchProvider::SoundCloud => "Поиск по умолчанию: ☁️ SoundCloud".to_string(),
            DefaultSearchProvider::YouTube => "Поиск по умолчанию: 🎬 YouTube".to_string(),
        },
        SettingsToggle::AudioOnly => {
            if updated.audio_only {
                "Режим «Только аудио» ВКЛЮЧЁН".to_string()
            } else {
                "Режим «Только аудио» ВЫКЛЮЧЕН".to_string()
            }
        }
        SettingsToggle::SendAsDocument => {
            if updated.send_as_document {
                "Отправка файлом (без сжатия) ВКЛЮЧЕНА".to_string()
            } else {
                "Отправка файлом ВЫКЛЮЧЕНА".to_string()
            }
        }
    };

    let _ = ctx.bot.answer_callback_query(q.id.clone()).text(alert_text).await;

    if let Some(msg) = q.regular_message() {
        let _ = ctx
            .bot
            .edit_message_text(msg.chat.id, msg.id, build_settings_text(&updated))
            .parse_mode(ParseMode::Html)
            .reply_markup(build_settings_keyboard(&updated))
            .await;
    }

    Ok(())
}
