use teloxide::types::{InlineKeyboardButton, InlineKeyboardMarkup, UserId};
use crate::providers::pornhub::PornhubVideoInfo;
use crate::providers::soundcloud::SoundcloudTrackInfo;
use crate::providers::yandex::YandexTrackInfo;
use crate::providers::youtube::{YouTubeChapter, YouTubeVideoInfo};
use crate::settings::{QualityPreference, UserSettings};

pub const CHAPTERS_PAGE_SIZE: usize = 5;
pub const SEARCH_PAGE_SIZE: usize = 5;

fn build_paginated_keyboard<T>(
    items: &[T],
    page: usize,
    page_size: usize,
    page_callback_prefix: &str,
    noop_callback: impl Fn(usize) -> String,
    item_button: impl Fn(usize, &T) -> InlineKeyboardButton,
    extra_rows: Vec<Vec<InlineKeyboardButton>>,
) -> InlineKeyboardMarkup {
    let total = items.len();
    let total_pages = ((total + page_size - 1) / page_size).max(1);
    let page = page.min(total_pages.saturating_sub(1));

    let start = page * page_size;
    let end = (start + page_size).min(total);

    let mut rows: Vec<Vec<InlineKeyboardButton>> = items[start..end]
        .iter()
        .enumerate()
        .map(|(offset, item)| vec![item_button(start + offset, item)])
        .collect();

    if total_pages > 1 {
        let mut nav_row = Vec::with_capacity(3);
        if page > 0 {
            nav_row.push(InlineKeyboardButton::callback(
                "⬅️ Назад",
                format!("{page_callback_prefix}:{}", page - 1),
            ));
        }
        nav_row.push(InlineKeyboardButton::callback(
            format!("{}/{}", page + 1, total_pages),
            noop_callback(page),
        ));
        if page + 1 < total_pages {
            nav_row.push(InlineKeyboardButton::callback(
                "Вперёд ➡️",
                format!("{page_callback_prefix}:{}", page + 1),
            ));
        }
        rows.push(nav_row);
    }

    rows.extend(extra_rows);
    InlineKeyboardMarkup::new(rows)
}

pub fn build_audio_action_buttons(url_id: u64) -> InlineKeyboardMarkup {
    let row1 = vec![
        InlineKeyboardButton::callback("✂️ Обрезать", format!("clip:{url_id}")),
        InlineKeyboardButton::callback("⚡ Скорость", format!("speed_a:{url_id}")),
    ];
    InlineKeyboardMarkup::new(vec![row1])
}

pub fn build_video_action_buttons(
    url_id: u64,
    is_youtube: bool,
    is_subway: bool,
) -> InlineKeyboardMarkup {
    let row1 = vec![
        InlineKeyboardButton::callback("🎵 Аудио", format!("audio:{url_id}")),
        InlineKeyboardButton::callback("✂️ Обрезать", format!("clip:{url_id}")),
        InlineKeyboardButton::callback("⚡ Скорость", format!("speed:{url_id}")),
    ];
    let mut row2 = Vec::new();
    if !is_subway {
        row2.push(InlineKeyboardButton::callback(
            "🛹 + Subway Surfers",
            format!("subway:{url_id}"),
        ));
    }
    if is_youtube {
        row2.push(InlineKeyboardButton::callback(
            "📑 Главы видео",
            format!("chapters:{url_id}"),
        ));
    }
    let mut rows = vec![row1];
    if !row2.is_empty() {
        rows.push(row2);
    }
    InlineKeyboardMarkup::new(rows)
}

pub fn build_speed_selection_keyboard(url_id: u64, is_audio: bool) -> InlineKeyboardMarkup {
    let tag = if is_audio { "a" } else { "v" };
    let row1 = vec![
        InlineKeyboardButton::callback("0.5x", format!("spd:{tag}:{url_id}:0.5")),
        InlineKeyboardButton::callback("0.75x", format!("spd:{tag}:{url_id}:0.75")),
        InlineKeyboardButton::callback("0.8x", format!("spd:{tag}:{url_id}:0.8")),
        InlineKeyboardButton::callback("0.85x", format!("spd:{tag}:{url_id}:0.85")),
        InlineKeyboardButton::callback("0.9x", format!("spd:{tag}:{url_id}:0.9")),
    ];
    let row2 = vec![
        InlineKeyboardButton::callback("1.05x", format!("spd:{tag}:{url_id}:1.05")),
        InlineKeyboardButton::callback("1.1x", format!("spd:{tag}:{url_id}:1.1")),
        InlineKeyboardButton::callback("1.15x", format!("spd:{tag}:{url_id}:1.15")),
        InlineKeyboardButton::callback("1.2x", format!("spd:{tag}:{url_id}:1.2")),
    ];
    let row3 = vec![
        InlineKeyboardButton::callback("1.25x", format!("spd:{tag}:{url_id}:1.25")),
        InlineKeyboardButton::callback("1.35x", format!("spd:{tag}:{url_id}:1.35")),
        InlineKeyboardButton::callback("1.5x", format!("spd:{tag}:{url_id}:1.5")),
        InlineKeyboardButton::callback("1.75x", format!("spd:{tag}:{url_id}:1.75")),
        InlineKeyboardButton::callback("2.0x", format!("spd:{tag}:{url_id}:2.0")),
    ];
    let back_tag = if is_audio {
        format!("spd:back_a:{url_id}")
    } else {
        format!("spd:back_v:{url_id}")
    };
    let row4 = vec![InlineKeyboardButton::callback("⬅️ Назад", back_tag)];
    InlineKeyboardMarkup::new(vec![row1, row2, row3, row4])
}

pub fn build_chapters_keyboard(
    url_id: u64,
    chapters: &[YouTubeChapter],
    page: usize,
) -> InlineKeyboardMarkup {
    build_paginated_keyboard(
        chapters,
        page,
        CHAPTERS_PAGE_SIZE,
        &format!("ch:p:{url_id}"),
        |_| "noop".to_string(),
        |global_idx, ch| {
            InlineKeyboardButton::callback(ch.button_label(), format!("ch:get:{url_id}:{global_idx}"))
        },
        vec![vec![InlineKeyboardButton::callback("✖️ Закрыть", "ch:close")]],
    )
}

pub fn build_cancel_download_keyboard(user_id: UserId) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![vec![InlineKeyboardButton::callback(
        "✖️ Отменить",
        format!("dl:cancel:{}", user_id.0),
    )]])
}

pub fn build_quality_selection_keyboard(url_id: u64) -> InlineKeyboardMarkup {
    InlineKeyboardMarkup::new(vec![
        vec![
            InlineKeyboardButton::callback("🎬 1080p", format!("q:1080:{url_id}")),
            InlineKeyboardButton::callback("🎬 720p", format!("q:720:{url_id}")),
            InlineKeyboardButton::callback("🎬 480p", format!("q:480:{url_id}")),
        ],
        vec![
            InlineKeyboardButton::callback("🎬 360p", format!("q:360:{url_id}")),
            InlineKeyboardButton::callback("🎬 240p", format!("q:240:{url_id}")),
        ],
        vec![InlineKeyboardButton::callback(
            "🎵 Только аудио",
            format!("audio:{url_id}"),
        )],
        vec![InlineKeyboardButton::callback("✖️ Отмена", "q:cancel")],
    ])
}

pub fn build_settings_keyboard(settings: &UserSettings) -> InlineKeyboardMarkup {
    let q_label = match settings.quality {
        QualityPreference::AutoBest => "🎬 Качество видео: Авто ⚡",
        QualityPreference::AskEveryTime => "🎬 Качество видео: Вручную ❓",
    };

    let speed_label = format!("⚡ Скорость: {}", settings.default_speed.label());

    let ym_label = match settings.ym_quality {
        crate::settings::YandexQualityPreference::Optimal => "🎶 Я.Музыка: AAC 192k ⚡",
        crate::settings::YandexQualityPreference::Lossless => "🎶 Я.Музыка: FLAC 💎",
    };

    let ym_uncensored_label = if settings.ym_uncensored {
        "🔞 Я.Музыка без цензуры: ВКЛ ✅"
    } else {
        "🔞 Я.Музыка без цензуры: ВЫКЛ ❌"
    };

    let search_label = match settings.default_search {
        crate::settings::DefaultSearchProvider::Yandex => "🔍 Поиск в ЛС: Я.Музыка 🎶",
        crate::settings::DefaultSearchProvider::SoundCloud => "🔍 Поиск в ЛС: SoundCloud ☁️",
        crate::settings::DefaultSearchProvider::YouTube => "🔍 Поиск в ЛС: YouTube 🎬",
    };

    let audio_label = if settings.audio_only {
        "🎵 Только аудио: ВКЛ ✅"
    } else {
        "🎵 Только аудио: ВЫКЛ ❌"
    };

    let doc_label = if settings.send_as_document {
        "📎 Отправка файлом: ВКЛ ✅"
    } else {
        "📎 Отправка файлом: ВЫКЛ ❌"
    };

    InlineKeyboardMarkup::new(vec![
        vec![InlineKeyboardButton::callback(q_label, "settings:toggle:quality")],
        vec![InlineKeyboardButton::callback(speed_label, "settings:toggle:speed")],
        vec![InlineKeyboardButton::callback(ym_label, "settings:toggle:ym_quality")],
        vec![InlineKeyboardButton::callback(ym_uncensored_label, "settings:toggle:ym_uncensored")],
        vec![InlineKeyboardButton::callback(search_label, "settings:toggle:search")],
        vec![InlineKeyboardButton::callback(audio_label, "settings:toggle:audio")],
        vec![InlineKeyboardButton::callback(doc_label, "settings:toggle:document")],
        vec![InlineKeyboardButton::callback("✖️ Закрыть", "settings:close")],
    ])
}

pub fn build_track_selection_keyboard(
    search_id: u64,
    tracks: &[YandexTrackInfo],
    page: usize,
) -> InlineKeyboardMarkup {
    build_paginated_keyboard(
        tracks,
        page,
        SEARCH_PAGE_SIZE,
        &format!("ym:p:{search_id}"),
        |p| format!("ym:noop:{search_id}:{p}"),
        |_, track| InlineKeyboardButton::callback(track.button_label(), format!("ym:{}", track.id)),
        vec![
            vec![
                InlineKeyboardButton::callback("☁️ SoundCloud", format!("sw:sc:{search_id}")),
                InlineKeyboardButton::callback("🎬 YouTube", format!("sw:yt:{search_id}")),
            ],
            vec![InlineKeyboardButton::callback("❌ Отмена", "ym:cancel")],
        ],
    )
}

pub fn build_ph_selection_keyboard(
    search_id: u64,
    videos: &[PornhubVideoInfo],
    page: usize,
) -> InlineKeyboardMarkup {
    build_paginated_keyboard(
        videos,
        page,
        SEARCH_PAGE_SIZE,
        &format!("ph:p:{search_id}"),
        |p| format!("ph:noop:{search_id}:{p}"),
        |_, video| InlineKeyboardButton::callback(video.button_label(), format!("ph:{}", video.vkey)),
        vec![vec![InlineKeyboardButton::callback("❌ Отмена", "ph:cancel")]],
    )
}

pub fn build_yt_selection_keyboard(
    search_id: u64,
    videos: &[YouTubeVideoInfo],
    page: usize,
) -> InlineKeyboardMarkup {
    build_paginated_keyboard(
        videos,
        page,
        SEARCH_PAGE_SIZE,
        &format!("yt:p:{search_id}"),
        |p| format!("yt:noop:{search_id}:{p}"),
        |_, video| InlineKeyboardButton::callback(video.button_label(), format!("yt:{}", video.id)),
        vec![
            vec![
                InlineKeyboardButton::callback("🎶 Я.Музыка", format!("sw:ym:{search_id}")),
                InlineKeyboardButton::callback("☁️ SoundCloud", format!("sw:sc:{search_id}")),
            ],
            vec![InlineKeyboardButton::callback("❌ Отмена", "yt:cancel")],
        ],
    )
}

pub fn build_sc_selection_keyboard(
    search_id: u64,
    tracks: &[SoundcloudTrackInfo],
    page: usize,
) -> InlineKeyboardMarkup {
    build_paginated_keyboard(
        tracks,
        page,
        SEARCH_PAGE_SIZE,
        &format!("sc:p:{search_id}"),
        |p| format!("sc:noop:{search_id}:{p}"),
        |item_idx, track| {
            InlineKeyboardButton::callback(track.button_label(), format!("sc:{search_id}:{item_idx}"))
        },
        vec![
            vec![
                InlineKeyboardButton::callback("🎶 Я.Музыка", format!("sw:ym:{search_id}")),
                InlineKeyboardButton::callback("🎬 YouTube", format!("sw:yt:{search_id}")),
            ],
            vec![InlineKeyboardButton::callback("❌ Отмена", "sc:cancel")],
        ],
    )
}

pub fn build_empty_search_keyboard(search_id: u64, current: &str) -> InlineKeyboardMarkup {
    let mut switch_row = Vec::new();
    if current != "ym" {
        switch_row.push(InlineKeyboardButton::callback(
            "🎶 Я.Музыка",
            format!("sw:ym:{search_id}"),
        ));
    }
    if current != "sc" {
        switch_row.push(InlineKeyboardButton::callback(
            "☁️ SoundCloud",
            format!("sw:sc:{search_id}"),
        ));
    }
    if current != "yt" {
        switch_row.push(InlineKeyboardButton::callback(
            "🎬 YouTube",
            format!("sw:yt:{search_id}"),
        ));
    }
    InlineKeyboardMarkup::new(vec![
        switch_row,
        vec![InlineKeyboardButton::callback("❌ Закрыть", "search:close")],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::views::{
        build_settings_text, format_ph_search_text, format_sc_search_text,
        format_ym_search_text, format_yt_search_text,
    };
    use crate::settings::DefaultSearchProvider;

    #[test]
    fn test_format_search_texts() {
        assert_eq!(
            format_ph_search_text("test", 0, 1),
            "Результаты поиска на Pornhub по запросу «test»:"
        );
        assert_eq!(
            format_ph_search_text("test", 1, 3),
            "Результаты поиска на Pornhub по запросу «test» (стр. 2/3):"
        );
        assert_eq!(
            format_ym_search_text("test", 0, 1),
            "Найдено несколько треков по запросу «test». Выбери нужный:"
        );
        assert_eq!(
            format_ym_search_text("test", 0, 2),
            "Найдено несколько треков по запросу «test» (стр. 1/2). Выбери нужный:"
        );
    }

    #[test]
    fn test_build_track_selection_keyboard_single_page() {
        let tracks: Vec<YandexTrackInfo> = (1..=3)
            .map(|i| YandexTrackInfo {
                id: i.to_string(),
                title: format!("Song {i}"),
                version: None,
                artists: vec!["Artist".to_string()],
                duration_ms: Some(180000),
                cover_uri: None,
            })
            .collect();

        let kb = build_track_selection_keyboard(123, &tracks, 0);
        assert_eq!(kb.inline_keyboard.len(), 5);
        assert_eq!(kb.inline_keyboard[3][0].text, "☁️ SoundCloud");
        assert_eq!(kb.inline_keyboard[3][1].text, "🎬 YouTube");
    }

    #[test]
    fn test_build_track_selection_keyboard_pagination() {
        let tracks: Vec<YandexTrackInfo> = (1..=12)
            .map(|i| YandexTrackInfo {
                id: i.to_string(),
                title: format!("Song {i}"),
                version: None,
                artists: vec!["Artist".to_string()],
                duration_ms: Some(180000),
                cover_uri: None,
            })
            .collect();

        let kb_p0 = build_track_selection_keyboard(123, &tracks, 0);
        assert_eq!(kb_p0.inline_keyboard.len(), 8);
        let nav_row_p0 = &kb_p0.inline_keyboard[5];
        assert_eq!(nav_row_p0.len(), 2);
        assert_eq!(nav_row_p0[0].text, "1/3");
        assert_eq!(nav_row_p0[1].text, "Вперёд ➡️");

        let kb_p1 = build_track_selection_keyboard(123, &tracks, 1);
        assert_eq!(kb_p1.inline_keyboard.len(), 8);
        let nav_row_p1 = &kb_p1.inline_keyboard[5];
        assert_eq!(nav_row_p1.len(), 3);
        assert_eq!(nav_row_p1[0].text, "⬅️ Назад");
        assert_eq!(nav_row_p1[1].text, "2/3");
        assert_eq!(nav_row_p1[2].text, "Вперёд ➡️");

        let kb_p2 = build_track_selection_keyboard(123, &tracks, 2);
        assert_eq!(kb_p2.inline_keyboard.len(), 5);
    }

    #[test]
    fn test_build_yt_selection_keyboard() {
        let videos: Vec<YouTubeVideoInfo> = (1..=7)
            .map(|i| YouTubeVideoInfo {
                id: format!("yt_{i}"),
                title: format!("Video {i}"),
                uploader: Some("Channel".to_string()),
                duration_str: Some("5:00".to_string()),
                url: format!("https://youtube.com/watch?v=yt_{i}"),
            })
            .collect();

        let kb = build_yt_selection_keyboard(55, &videos, 0);
        assert_eq!(kb.inline_keyboard.len(), 8);
        assert_eq!(kb.inline_keyboard[6][0].text, "🎶 Я.Музыка");
        assert_eq!(kb.inline_keyboard[6][1].text, "☁️ SoundCloud");
    }

    #[test]
    fn test_build_sc_selection_keyboard() {
        let tracks: Vec<SoundcloudTrackInfo> = (1..=7)
            .map(|i| SoundcloudTrackInfo {
                id: format!("sc_{i}"),
                title: format!("Track {i}"),
                uploader: Some("Artist".to_string()),
                duration_str: Some("2:30".to_string()),
                url: format!("https://soundcloud.com/a/t{i}"),
            })
            .collect();

        let kb = build_sc_selection_keyboard(99, &tracks, 1);
        assert_eq!(kb.inline_keyboard.len(), 5);
        let nav_row = &kb.inline_keyboard[2];
        assert_eq!(nav_row.len(), 2);
        assert_eq!(nav_row[0].text, "⬅️ Назад");
        assert_eq!(nav_row[1].text, "2/2");
        assert_eq!(kb.inline_keyboard[3][0].text, "🎶 Я.Музыка");
        assert_eq!(kb.inline_keyboard[3][1].text, "🎬 YouTube");
    }

    #[test]
    fn test_build_settings_keyboard_and_text() {
        let mut settings = UserSettings::default();
        let kb = build_settings_keyboard(&settings);
        assert_eq!(kb.inline_keyboard.len(), 8);
        assert_eq!(kb.inline_keyboard[0][0].text, "🎬 Качество видео: Авто ⚡");
        assert_eq!(kb.inline_keyboard[1][0].text, "⚡ Скорость: 1.0x (Обычная)");
        assert_eq!(kb.inline_keyboard[2][0].text, "🎶 Я.Музыка: AAC 192k ⚡");
        assert_eq!(kb.inline_keyboard[3][0].text, "🔞 Я.Музыка без цензуры: ВКЛ ✅");
        assert_eq!(kb.inline_keyboard[4][0].text, "🔍 Поиск в ЛС: Я.Музыка 🎶");
        assert_eq!(kb.inline_keyboard[5][0].text, "🎵 Только аудио: ВЫКЛ ❌");
        assert_eq!(kb.inline_keyboard[6][0].text, "📎 Отправка файлом: ВЫКЛ ❌");
        assert_eq!(kb.inline_keyboard[7][0].text, "✖️ Закрыть");

        settings.quality = QualityPreference::AskEveryTime;
        settings.default_speed = crate::settings::SpeedPreference::Faster15;
        settings.ym_quality = crate::settings::YandexQualityPreference::Lossless;
        settings.ym_uncensored = false;
        settings.default_search = DefaultSearchProvider::SoundCloud;
        settings.audio_only = true;
        settings.send_as_document = true;
        let kb_custom = build_settings_keyboard(&settings);
        assert_eq!(kb_custom.inline_keyboard[0][0].text, "🎬 Качество видео: Вручную ❓");
        assert_eq!(kb_custom.inline_keyboard[1][0].text, "⚡ Скорость: 1.5x");
        assert_eq!(kb_custom.inline_keyboard[2][0].text, "🎶 Я.Музыка: FLAC 💎");
        assert_eq!(kb_custom.inline_keyboard[3][0].text, "🔞 Я.Музыка без цензуры: ВЫКЛ ❌");
        assert_eq!(kb_custom.inline_keyboard[4][0].text, "🔍 Поиск в ЛС: SoundCloud ☁️");
        assert_eq!(kb_custom.inline_keyboard[5][0].text, "🎵 Только аудио: ВКЛ ✅");
        assert_eq!(kb_custom.inline_keyboard[6][0].text, "📎 Отправка файлом: ВКЛ ✅");
        assert_eq!(kb_custom.inline_keyboard[7][0].text, "✖️ Закрыть");

        let text = build_settings_text(&settings);
        assert!(text.contains("Вручную"));
        assert!(text.contains("1.5x"));
        assert!(text.contains("FLAC"));
        assert!(text.contains("SoundCloud"));
        assert!(text.contains("Включён"));
        assert!(text.contains("Включена"));
    }

    #[test]
    fn test_build_empty_search_keyboard() {
        let kb_ym = build_empty_search_keyboard(77, "ym");
        assert_eq!(kb_ym.inline_keyboard.len(), 2);
        assert_eq!(kb_ym.inline_keyboard[0].len(), 2);
        assert_eq!(kb_ym.inline_keyboard[0][0].text, "☁️ SoundCloud");
        assert_eq!(kb_ym.inline_keyboard[0][1].text, "🎬 YouTube");
        assert_eq!(kb_ym.inline_keyboard[1][0].text, "❌ Закрыть");
    }

    #[test]
    fn test_format_yt_sc_search_texts() {
        assert_eq!(
            format_yt_search_text("cats", 0, 1),
            "Результаты поиска на YouTube по запросу «cats»:"
        );
        assert_eq!(
            format_yt_search_text("cats", 2, 4),
            "Результаты поиска на YouTube по запросу «cats» (стр. 3/4):"
        );
        assert_eq!(
            format_sc_search_text("phonk", 0, 1),
            "Результаты поиска на SoundCloud по запросу «phonk»:"
        );
        assert_eq!(
            format_sc_search_text("phonk", 1, 2),
            "Результаты поиска на SoundCloud по запросу «phonk» (стр. 2/2):"
        );
    }

    #[test]
    fn test_build_video_action_buttons() {
        let kb_yt = build_video_action_buttons(10, true, false);
        assert_eq!(kb_yt.inline_keyboard.len(), 2);
        assert_eq!(kb_yt.inline_keyboard[0].len(), 3);
        assert_eq!(kb_yt.inline_keyboard[1].len(), 2);

        let kb_tt = build_video_action_buttons(10, false, false);
        assert_eq!(kb_tt.inline_keyboard.len(), 2);
        assert_eq!(kb_tt.inline_keyboard[1].len(), 1);

        let kb_sub_only = build_video_action_buttons(10, false, true);
        assert_eq!(kb_sub_only.inline_keyboard.len(), 1);
    }

    #[test]
    fn test_build_audio_and_speed_keyboards() {
        let kb_aud = build_audio_action_buttons(55);
        assert_eq!(kb_aud.inline_keyboard.len(), 1);
        assert_eq!(kb_aud.inline_keyboard[0].len(), 2);

        let kb_spd_a = build_speed_selection_keyboard(55, true);
        assert_eq!(kb_spd_a.inline_keyboard.len(), 4);
        assert_eq!(kb_spd_a.inline_keyboard[3][0].text, "⬅️ Назад");

        let kb_spd_v = build_speed_selection_keyboard(55, false);
        assert_eq!(kb_spd_v.inline_keyboard.len(), 4);
    }

    #[test]
    fn test_build_chapters_keyboard() {
        let chs: Vec<YouTubeChapter> = (1..=7)
            .map(|i| YouTubeChapter {
                title: format!("Chapter {i}"),
                start_secs: (i - 1) * 60,
                end_secs: i * 60,
            })
            .collect();

        let kb = build_chapters_keyboard(10, &chs, 0);
        assert_eq!(kb.inline_keyboard.len(), 7);
        assert_eq!(kb.inline_keyboard[5].len(), 2);
        assert_eq!(kb.inline_keyboard[5][0].text, "1/2");
        assert_eq!(kb.inline_keyboard[5][1].text, "Вперёд ➡️");
        assert_eq!(kb.inline_keyboard[6][0].text, "✖️ Закрыть");
    }

    #[test]
    fn test_build_cancel_download_keyboard() {
        let kb = build_cancel_download_keyboard(UserId(987654321));
        assert_eq!(kb.inline_keyboard.len(), 1);
        assert_eq!(kb.inline_keyboard[0][0].text, "✖️ Отменить");
    }
}
