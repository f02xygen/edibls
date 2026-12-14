use std::env;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Config {
    pub teloxide_token: String,
    pub yandex_music_token: Option<String>,
    pub max_concurrent_downloads: usize,
    pub cookies_path: Option<PathBuf>,
    pub youtube_pot_url: Option<String>,
    pub yandex_downloader_bin: PathBuf,
    pub telegram_api_url: Option<String>,
    pub telegram_api_id: String,
    pub telegram_api_hash: String,
    pub max_filesize_mb: u64,
    pub max_duration_secs: u64,
    pub has_explicit_max_filesize: bool,
    pub has_explicit_max_duration: bool,
    pub settings_path: PathBuf,
    pub cache_path: PathBuf,
    pub fcensor_enabled: bool,
    pub fcensor_list_url: Option<String>,
}

impl Config {
    pub fn from_env() -> Self {
        dotenvy::dotenv().ok();

        let teloxide_token = env::var("TELOXIDE_TOKEN").unwrap_or_default();
        let yandex_music_token = env::var("YANDEX_MUSIC_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty());

        let max_concurrent_downloads = env::var("MAX_CONCURRENT_DOWNLOADS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3);

        let raw_cookies_path = env::var("COOKIES_PATH").unwrap_or_else(|_| "cookies.txt".to_string());
        let cookies_path = {
            let path = Path::new(&raw_cookies_path);
            if path.is_file() {
                if let Ok(meta) = path.metadata() {
                    if meta.len() > 0 {
                        match std::fs::read_to_string(path) {
                            Ok(content) if content.lines().any(|l| !l.trim().is_empty()) => {
                                Some(PathBuf::from(raw_cookies_path))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        };

        let youtube_pot_url = env::var("YOUTUBE_POT_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());

        let yandex_downloader_bin = if let Ok(bin) = env::var("YANDEX_DOWNLOADER_BIN") {
            PathBuf::from(bin)
        } else if Path::new("./venv/bin/yandex-music-downloader").exists() {
            PathBuf::from("./venv/bin/yandex-music-downloader")
        } else {
            PathBuf::from("yandex-music-downloader")
        };

        let telegram_api_url = env::var("TELEGRAM_API_URL")
            .ok()
            .filter(|s| !s.trim().is_empty());

        let telegram_api_id = env::var("TELEGRAM_API_ID")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "2040".to_string());

        let telegram_api_hash = env::var("TELEGRAM_API_HASH")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "b18441a1ff607e10a989891a5462e627".to_string());

        let explicit_filesize = env::var("MAX_FILESIZE_MB")
            .ok()
            .and_then(|s| s.parse().ok());
        let has_explicit_max_filesize = explicit_filesize.is_some();
        let max_filesize_mb =
            explicit_filesize.unwrap_or(if telegram_api_url.is_some() { 2000 } else { 49 });

        let explicit_duration = env::var("MAX_DURATION_SECS")
            .ok()
            .and_then(|s| s.parse().ok());
        let has_explicit_max_duration = explicit_duration.is_some();
        let max_duration_secs =
            explicit_duration.unwrap_or(if telegram_api_url.is_some() { 7200 } else { 1200 });

        let settings_path = env::var("SETTINGS_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("settings.json"));

        let cache_path = env::var("CACHE_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("cache.json"));

        let fcensor_enabled = env::var("FCENSOR_ENABLED")
            .map(|v| !matches!(v.trim().to_lowercase().as_str(), "0" | "false" | "no" | "off"))
            .unwrap_or(true);

        let fcensor_list_url = env::var("FCENSOR_LIST_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Self {
            teloxide_token,
            yandex_music_token,
            max_concurrent_downloads,
            cookies_path,
            youtube_pot_url,
            yandex_downloader_bin,
            telegram_api_url,
            telegram_api_id,
            telegram_api_hash,
            max_filesize_mb,
            max_duration_secs,
            has_explicit_max_filesize,
            has_explicit_max_duration,
            settings_path,
            cache_path,
            fcensor_enabled,
            fcensor_list_url,
        }
    }
}
