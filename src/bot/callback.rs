#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchProviderType {
    Yandex,
    SoundCloud,
    YouTube,
    Pornhub,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsToggle {
    Quality,
    Speed,
    YmQuality,
    YmUncensored,
    DefaultSearch,
    AudioOnly,
    SendAsDocument,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallbackAction {
    CancelDownload { user_id: u64 },
    CloseSearch,
    SwitchSearch { target: SearchProviderType, search_id: u64 },
    SettingsClose,
    SettingsToggle(SettingsToggle),
    Noop,
    Subway { url_id: u64 },
    SpeedMenu { url_id: u64, is_audio: bool },
    SpeedBack { url_id: u64, is_audio: bool },
    SpeedApply { url_id: u64, speed: f32, is_audio: bool },
    ClipPrompt { url_id: u64 },
    ChaptersMenu { url_id: u64 },
    ChaptersPage { url_id: u64, page: usize },
    ChaptersGet { url_id: u64, chapter_idx: usize },
    ChaptersClose,
    ExtractAudio { url_id: u64 },
    QualityCancel,
    QualitySelect { height: u16, url_id: u64 },
    SearchCancel(SearchProviderType),
    SearchPage { provider: SearchProviderType, search_id: u64, page: usize },
    SearchNoop { provider: SearchProviderType, search_id: u64, page: usize },
    SearchSelectYm { track_id: String },
    SearchSelectYt { video_id: String },
    SearchSelectSc { search_id: u64, item_idx: usize },
    SearchSelectPh { viewkey: String },
    Unknown(String),
}

fn parse_two_u64(s: &str) -> Option<(u64, u64)> {
    let (a, b) = s.split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn parse_two_usize(s: &str) -> Option<(u64, usize)> {
    let (a, b) = s.split_once(':')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn parse_search_callback(
    rest: &str,
    provider: SearchProviderType,
    on_select: impl FnOnce(&str) -> Option<CallbackAction>,
) -> Option<CallbackAction> {
    if rest == "cancel" {
        return Some(CallbackAction::SearchCancel(provider));
    }
    if let Some(p_str) = rest.strip_prefix("p:") {
        let (sid, page) = parse_two_usize(p_str)?;
        return Some(CallbackAction::SearchPage {
            provider,
            search_id: sid,
            page,
        });
    }
    if let Some(n_str) = rest.strip_prefix("noop:") {
        let (sid, page) = parse_two_usize(n_str)?;
        return Some(CallbackAction::SearchNoop {
            provider,
            search_id: sid,
            page,
        });
    }
    on_select(rest)
}

impl CallbackAction {
    pub fn parse(data: &str) -> Self {
        if let Some(uid_str) = data.strip_prefix("dl:cancel:") {
            if let Ok(uid) = uid_str.parse::<u64>() {
                return Self::CancelDownload { user_id: uid };
            }
        }

        if data == "search:close" {
            return Self::CloseSearch;
        }

        if let Some(sw) = data.strip_prefix("sw:") {
            if let Some((prov_str, sid_str)) = sw.split_once(':') {
                if let Ok(sid) = sid_str.parse::<u64>() {
                    let provider = match prov_str {
                        "ym" => Some(SearchProviderType::Yandex),
                        "sc" => Some(SearchProviderType::SoundCloud),
                        "yt" => Some(SearchProviderType::YouTube),
                        _ => None,
                    };
                    if let Some(p) = provider {
                        return Self::SwitchSearch {
                            target: p,
                            search_id: sid,
                        };
                    }
                }
            }
        }

        if let Some(sub) = data.strip_prefix("settings:") {
            return match sub {
                "close" => Self::SettingsClose,
                "toggle:quality" | "q:auto" | "q:manual" => Self::SettingsToggle(SettingsToggle::Quality),
                "toggle:speed" => Self::SettingsToggle(SettingsToggle::Speed),
                "toggle:ym_quality" | "ym:optimal" | "ym:lossless" => Self::SettingsToggle(SettingsToggle::YmQuality),
                "toggle:ym_uncensored" => Self::SettingsToggle(SettingsToggle::YmUncensored),
                "toggle:search" => Self::SettingsToggle(SettingsToggle::DefaultSearch),
                "toggle:audio" => Self::SettingsToggle(SettingsToggle::AudioOnly),
                "toggle:document" => Self::SettingsToggle(SettingsToggle::SendAsDocument),
                _ => Self::Unknown(data.to_string()),
            };
        }

        if data == "noop" {
            return Self::Noop;
        }

        if data == "ch:close" {
            return Self::ChaptersClose;
        }

        if let Some(id_str) = data.strip_prefix("subway:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::Subway { url_id: uid };
            }
        }

        if let Some(id_str) = data.strip_prefix("speed:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::SpeedMenu { url_id: uid, is_audio: false };
            }
        }

        if let Some(id_str) = data.strip_prefix("speed_a:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::SpeedMenu { url_id: uid, is_audio: true };
            }
        }

        if let Some(id_str) = data.strip_prefix("spd:back_v:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::SpeedBack { url_id: uid, is_audio: false };
            }
        }

        if let Some(id_str) = data.strip_prefix("spd:back_a:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::SpeedBack { url_id: uid, is_audio: true };
            }
        }

        if let Some(spd_payload) = data.strip_prefix("spd:") {
            let (is_audio, rest) = if let Some(r) = spd_payload.strip_prefix("a:") {
                (true, r)
            } else if let Some(r) = spd_payload.strip_prefix("v:") {
                (false, r)
            } else {
                (false, spd_payload)
            };
            if let Some((uid_str, spd_str)) = rest.split_once(':') {
                if let (Ok(uid), Ok(spd)) = (uid_str.parse::<u64>(), spd_str.parse::<f32>()) {
                    return Self::SpeedApply {
                        url_id: uid,
                        speed: spd,
                        is_audio,
                    };
                }
            }
        }

        if let Some(id_str) = data.strip_prefix("clip:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::ClipPrompt { url_id: uid };
            }
        }

        if let Some(id_str) = data.strip_prefix("chapters:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::ChaptersMenu { url_id: uid };
            }
        }

        if let Some(p_payload) = data.strip_prefix("ch:p:") {
            if let Some((uid, page)) = parse_two_usize(p_payload) {
                return Self::ChaptersPage { url_id: uid, page };
            }
        }

        if let Some(get_payload) = data.strip_prefix("ch:get:") {
            if let Some((uid, idx)) = parse_two_usize(get_payload) {
                return Self::ChaptersGet {
                    url_id: uid,
                    chapter_idx: idx,
                };
            }
        }

        if let Some(id_str) = data.strip_prefix("audio:") {
            if let Ok(uid) = id_str.parse::<u64>() {
                return Self::ExtractAudio { url_id: uid };
            }
        }

        if let Some(q_payload) = data.strip_prefix("q:") {
            if q_payload == "cancel" {
                return Self::QualityCancel;
            }
            if let Some((h, uid)) = parse_two_u64(q_payload) {
                return Self::QualitySelect {
                    height: h as u16,
                    url_id: uid,
                };
            }
        }

        if let Some(ph) = data.strip_prefix("ph:") {
            if let Some(action) = parse_search_callback(ph, SearchProviderType::Pornhub, |v| {
                Some(Self::SearchSelectPh {
                    viewkey: v.to_string(),
                })
            }) {
                return action;
            }
        }

        if let Some(ym) = data.strip_prefix("ym:") {
            if let Some(action) = parse_search_callback(ym, SearchProviderType::Yandex, |t| {
                Some(Self::SearchSelectYm {
                    track_id: t.to_string(),
                })
            }) {
                return action;
            }
        }

        if let Some(yt) = data.strip_prefix("yt:") {
            if let Some(action) = parse_search_callback(yt, SearchProviderType::YouTube, |v| {
                Some(Self::SearchSelectYt {
                    video_id: v.to_string(),
                })
            }) {
                return action;
            }
        }

        if let Some(sc) = data.strip_prefix("sc:") {
            if let Some(action) = parse_search_callback(sc, SearchProviderType::SoundCloud, |s| {
                let (sid, idx) = parse_two_usize(s)?;
                Some(Self::SearchSelectSc {
                    search_id: sid,
                    item_idx: idx,
                })
            }) {
                return action;
            }
        }

        Self::Unknown(data.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_callback_actions() {
        assert_eq!(
            CallbackAction::parse("dl:cancel:12345"),
            CallbackAction::CancelDownload { user_id: 12345 }
        );
        assert_eq!(CallbackAction::parse("search:close"), CallbackAction::CloseSearch);
        assert_eq!(
            CallbackAction::parse("sw:yt:99"),
            CallbackAction::SwitchSearch { target: SearchProviderType::YouTube, search_id: 99 }
        );
        assert_eq!(
            CallbackAction::parse("settings:toggle:speed"),
            CallbackAction::SettingsToggle(SettingsToggle::Speed)
        );
        assert_eq!(
            CallbackAction::parse("settings:toggle:ym_uncensored"),
            CallbackAction::SettingsToggle(SettingsToggle::YmUncensored)
        );
        assert_eq!(
            CallbackAction::parse("spd:a:42:1.15"),
            CallbackAction::SpeedApply { url_id: 42, speed: 1.15, is_audio: true }
        );
        assert_eq!(
            CallbackAction::parse("spd:v:42:1.25"),
            CallbackAction::SpeedApply { url_id: 42, speed: 1.25, is_audio: false }
        );
        assert_eq!(
            CallbackAction::parse("spd:42:1.5"),
            CallbackAction::SpeedApply { url_id: 42, speed: 1.5, is_audio: false }
        );
        assert_eq!(
            CallbackAction::parse("q:720:55"),
            CallbackAction::QualitySelect { height: 720, url_id: 55 }
        );
        assert_eq!(
            CallbackAction::parse("ym:123456"),
            CallbackAction::SearchSelectYm { track_id: "123456".to_string() }
        );
    }
}
