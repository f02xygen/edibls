use std::path::PathBuf;
use thiserror::Error;

/// Typed errors produced by `yt-dlp` execution and output parsing.
#[derive(Debug, Error)]
pub enum YtDlpError {
    #[error("Размер файла превышает лимит в {max_mb} МБ")]
    FilesizeExceeded { max_mb: u64 },

    #[error("Не удалось скачать медиафайл по указанной ссылке")]
    AuthRequired,

    #[error("Этот трек защищён DRM (SoundCloud Go+) и недоступен для бесплатного скачивания.")]
    DrmProtected,

    #[error("Трек не найден на SoundCloud или был удалён.")]
    SoundCloudNotFound,

    #[error("Видео слишком длинное (максимум {max_minutes} минут)")]
    DurationExceeded { max_minutes: u64 },

    #[error("{0}")]
    Process(String),

    #[error("Не удалось скачать медиафайл по указанной ссылке")]
    DownloadFailed,
}

impl YtDlpError {
    pub fn is_filesize_exceeded(&self) -> bool {
        matches!(self, Self::FilesizeExceeded { .. })
    }

    pub fn is_auth_required(&self) -> bool {
        matches!(self, Self::AuthRequired)
    }
}

/// Unified typed errors across media acquisition and FFmpeg processing.
#[derive(Debug, Error)]
pub enum MediaError {
    #[error("{0}")]
    YtDlp(#[from] YtDlpError),

    #[error("{0}")]
    YandexMusic(String),

    #[error("{0}")]
    FkCensor(String),

    #[error("YANDEX_MUSIC_TOKEN не настроен в .env файле.")]
    MissingYandexToken,

    #[error("Исходный файл {path:?} не существует")]
    SourceMissing { path: PathBuf },

    #[error("Ошибка копирования файла: {0}")]
    IoCopy(#[from] std::io::Error),

    #[error("Ошибка запуска ffmpeg: {0}")]
    FfmpegSpawn(String),

    #[error("{0}")]
    FfmpegFailed(String),

    #[error("В этом видео нет аудиодорожки.")]
    NoAudioTrack,

    #[error("Файл геймплея Subway Surfers не найден в assets/subway_surfers.mp4")]
    SubwayAssetMissing,
}
