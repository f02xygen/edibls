use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use teloxide::types::FileId;

pub mod bounded;
pub mod search_cache;

pub use crate::parsing::normalize_media_url;
pub use search_cache::SearchCache;

/// Maximum total media size tracked by the cache (5 GB).
const MAX_CACHE_BYTES: u64 = 5 * 1024 * 1024 * 1024;
/// Maximum number of cached entries to bound memory usage.
const MAX_CACHE_ENTRIES: usize = 5_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CachedMedia {
    Video(FileId),
    Audio(Vec<FileId>),
    Photos {
        photo_file_ids: Vec<FileId>,
        audio_file_id: Option<FileId>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MediaCacheKey {
    pub url: String,
    pub audio_only: bool,
    pub max_height: Option<u16>,
    pub send_as_document: bool,
    pub uncensored: bool,
}

#[derive(Clone)]
struct CacheEntry {
    media: CachedMedia,
    size_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct PersistedMediaItem {
    url: String,
    audio_only: bool,
    max_height: Option<u16>,
    #[serde(default)]
    send_as_document: bool,
    #[serde(default)]
    uncensored: bool,
    media: CachedMedia,
    size_bytes: u64,
}

#[derive(Serialize, Deserialize)]
struct PersistedUrlItem {
    id: u64,
    url: String,
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedCache {
    next_id: u64,
    #[serde(default)]
    media_items: Vec<PersistedMediaItem>,
    #[serde(default)]
    url_items: Vec<PersistedUrlItem>,
}

#[derive(Clone, Default)]
pub struct MediaCache {
    inner: Arc<Mutex<CacheState>>,
    next_id: Arc<AtomicU64>,
    storage_path: Option<PathBuf>,
}

#[derive(Default)]
struct CacheState {
    media: HashMap<MediaCacheKey, CacheEntry>,
    media_order: VecDeque<MediaCacheKey>,
    total_bytes: u64,
    url_to_id: HashMap<String, u64>,
    id_to_url: HashMap<u64, String>,
    url_order: VecDeque<(u64, String)>,
}

impl MediaCache {
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(CacheState::default())),
            next_id: Arc::new(AtomicU64::new(1)),
            storage_path: None,
        }
    }

    /// Loads the persistent `MediaCache` from disk if `path` exists, or starts fresh.
    pub fn load_or_create<P: AsRef<Path>>(path: P) -> Self {
        let storage_path = path.as_ref().to_path_buf();
        let mut state = CacheState::default();
        let mut next_id = 1u64;

        if storage_path.exists() {
            match std::fs::read_to_string(&storage_path) {
                Ok(content) => match serde_json::from_str::<PersistedCache>(&content) {
                    Ok(persisted) => {
                        next_id = persisted.next_id.max(1);
                        for item in persisted.media_items {
                            let key = MediaCacheKey {
                                url: item.url,
                                audio_only: item.audio_only,
                                max_height: item.max_height,
                                send_as_document: item.send_as_document,
                                uncensored: item.uncensored,
                            };
                            state.total_bytes = state.total_bytes.saturating_add(item.size_bytes);
                            state.media_order.push_back(key.clone());
                            state.media.insert(
                                key,
                                CacheEntry {
                                    media: item.media,
                                    size_bytes: item.size_bytes,
                                },
                            );
                        }
                        for u in persisted.url_items {
                            if u.id >= next_id {
                                next_id = u.id + 1;
                            }
                            state.url_to_id.insert(u.url.clone(), u.id);
                            state.id_to_url.insert(u.id, u.url.clone());
                            state.url_order.push_back((u.id, u.url));
                        }
                        log::info!(
                            "Loaded MediaCache from {:?} ({} media entries, {} URLs)",
                            storage_path,
                            state.media.len(),
                            state.url_to_id.len()
                        );
                    }
                    Err(e) => {
                        log::warn!(
                            "Failed to parse cache file {:?}: {}, starting fresh",
                            storage_path,
                            e
                        );
                    }
                },
                Err(e) => {
                    log::warn!(
                        "Failed to read cache file {:?}: {}, starting fresh",
                        storage_path,
                        e
                    );
                }
            }
        }

        Self {
            inner: Arc::new(Mutex::new(state)),
            next_id: Arc::new(AtomicU64::new(next_id)),
            storage_path: Some(storage_path),
        }
    }

    fn save_locked(&self, state: &CacheState) {
        let Some(path) = &self.storage_path else {
            return;
        };

        let media_items: Vec<PersistedMediaItem> = state
            .media_order
            .iter()
            .filter_map(|key| {
                state.media.get(key).map(|entry| PersistedMediaItem {
                    url: key.url.clone(),
                    audio_only: key.audio_only,
                    max_height: key.max_height,
                    send_as_document: key.send_as_document,
                    uncensored: key.uncensored,
                    media: entry.media.clone(),
                    size_bytes: entry.size_bytes,
                })
            })
            .collect();

        let url_items: Vec<PersistedUrlItem> = state
            .url_order
            .iter()
            .map(|(id, url)| PersistedUrlItem {
                id: *id,
                url: url.clone(),
            })
            .collect();

        let persisted = PersistedCache {
            next_id: self.next_id.load(Ordering::Relaxed),
            media_items,
            url_items,
        };

        match serde_json::to_string(&persisted) {
            Ok(json) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                }
                let tmp_path = path.with_extension("tmp");
                if let Err(e) = std::fs::write(&tmp_path, json) {
                    log::error!("Failed to write temporary MediaCache to {:?}: {}", tmp_path, e);
                } else if let Err(e) = std::fs::rename(&tmp_path, path) {
                    log::error!("Failed to atomic rename MediaCache to {:?}: {}", path, e);
                }
            }
            Err(e) => log::error!("Failed to serialize MediaCache: {}", e),
        }
    }

    /// Retrieves cached Telegram `FileId`(s) for the given URL, mode (`audio_only`), resolution (`max_height`), and format (`send_as_document`).
    #[cfg(test)]
    pub fn get(
        &self,
        url: &str,
        audio_only: bool,
        max_height: Option<u16>,
        send_as_document: bool,
    ) -> Option<CachedMedia> {
        self.get_with_uncensored(url, audio_only, max_height, send_as_document, false)
    }

    /// Retrieves cached Telegram `FileId`(s) taking `uncensored` mode into account.
    pub fn get_with_uncensored(
        &self,
        url: &str,
        audio_only: bool,
        max_height: Option<u16>,
        send_as_document: bool,
        uncensored: bool,
    ) -> Option<CachedMedia> {
        let key = MediaCacheKey {
            url: normalize_media_url(url),
            audio_only,
            max_height,
            send_as_document,
            uncensored,
        };
        let state = self.inner.lock().ok()?;
        state.media.get(&key).map(|entry| entry.media.clone())
    }

    /// Looks up any cached video `FileId` for the given URL, preferring one that matches `preferred_height` if specified.
    pub fn get_cached_video_file_id(&self, url: &str, preferred_height: Option<u16>) -> Option<FileId> {
        let normalized = normalize_media_url(url);
        let state = self.inner.lock().ok()?;
        let mut fallback = None;
        for (key, entry) in &state.media {
            if !key.audio_only && key.url == normalized {
                if let CachedMedia::Video(ref fid) = entry.media {
                    if key.max_height == preferred_height {
                        return Some(fid.clone());
                    }
                    if fallback.is_none() {
                        fallback = Some(fid.clone());
                    }
                }
            }
        }
        fallback
    }

    /// Looks up any cached audio `FileId` for the given URL.
    pub fn get_cached_audio_file_id(&self, url: &str) -> Option<FileId> {
        self.get_cached_audio_file_id_with_uncensored(url, false)
    }

    /// Looks up any cached audio `FileId` for the given URL and `uncensored` mode.
    pub fn get_cached_audio_file_id_with_uncensored(
        &self,
        url: &str,
        uncensored: bool,
    ) -> Option<FileId> {
        let normalized = normalize_media_url(url);
        let state = self.inner.lock().ok()?;
        for (key, entry) in &state.media {
            if key.audio_only && key.uncensored == uncensored && key.url == normalized {
                if let CachedMedia::Audio(ref fids) = entry.media {
                    if let Some(first) = fids.first() {
                        return Some(first.clone());
                    }
                }
            }
        }
        None
    }

    /// Stores Telegram `FileId`(s) for the given URL, mode (`audio_only`), resolution (`max_height`), and format (`send_as_document`).
    pub fn insert(
        &self,
        url: &str,
        audio_only: bool,
        max_height: Option<u16>,
        send_as_document: bool,
        media: CachedMedia,
        size_bytes: u64,
    ) {
        self.insert_with_uncensored(
            url,
            audio_only,
            max_height,
            send_as_document,
            false,
            media,
            size_bytes,
        );
    }

    /// Stores Telegram `FileId`(s) with explicit `uncensored` mode flag.
    pub fn insert_with_uncensored(
        &self,
        url: &str,
        audio_only: bool,
        max_height: Option<u16>,
        send_as_document: bool,
        uncensored: bool,
        media: CachedMedia,
        size_bytes: u64,
    ) {
        let key = MediaCacheKey {
            url: normalize_media_url(url),
            audio_only,
            max_height,
            send_as_document,
            uncensored,
        };
        if let Ok(mut state) = self.inner.lock() {
            if let Some(old) = state.media.remove(&key) {
                state.total_bytes = state.total_bytes.saturating_sub(old.size_bytes);
                state.media_order.retain(|k| k != &key);
            }

            while (!state.media_order.is_empty()
                && state.total_bytes.saturating_add(size_bytes) > MAX_CACHE_BYTES)
                || state.media_order.len() >= MAX_CACHE_ENTRIES
            {
                if let Some(oldest_key) = state.media_order.pop_front() {
                    if let Some(removed) = state.media.remove(&oldest_key) {
                        state.total_bytes = state.total_bytes.saturating_sub(removed.size_bytes);
                    }
                } else {
                    break;
                }
            }

            state.total_bytes = state.total_bytes.saturating_add(size_bytes);
            state.media_order.push_back(key.clone());
            state.media.insert(key, CacheEntry { media, size_bytes });
            self.save_locked(&state);
        }
    }

    /// Registers a URL and returns a compact numeric ID suitable for Telegram's 64-byte `callback_data`.
    pub fn register_url(&self, url: &str) -> u64 {
        let normalized = normalize_media_url(url);
        if let Ok(mut state) = self.inner.lock() {
            if let Some(&id) = state.url_to_id.get(&normalized) {
                return id;
            }

            while state.url_order.len() >= MAX_CACHE_ENTRIES {
                if let Some((old_id, old_url)) = state.url_order.pop_front() {
                    state.id_to_url.remove(&old_id);
                    state.url_to_id.remove(&old_url);
                }
            }

            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            state.url_to_id.insert(normalized.clone(), id);
            state.id_to_url.insert(id, normalized.clone());
            state.url_order.push_back((id, normalized));
            self.save_locked(&state);
            id
        } else {
            0
        }
    }

    /// Resolves a compact numeric ID back to the original URL.
    pub fn resolve_url(&self, id: u64) -> Option<String> {
        let state = self.inner.lock().ok()?;
        state.id_to_url.get(&id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::NamedTempFile;

    #[test]
    fn test_media_cache_persistence() {
        let tmp = NamedTempFile::new().unwrap();
        let cache = MediaCache::load_or_create(tmp.path());

        let url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        let url_id = cache.register_url(url);
        assert_eq!(url_id, 1);

        cache.insert(
            url,
            false,
            Some(720),
            false,
            CachedMedia::Video(FileId::from("test_file_id_720")),
            10_000_000,
        );

        let reloaded = MediaCache::load_or_create(tmp.path());
        assert_eq!(reloaded.resolve_url(url_id).as_deref(), Some(url));
        assert_eq!(
            reloaded.get(url, false, Some(720), false),
            Some(CachedMedia::Video(FileId::from("test_file_id_720")))
        );
        assert_eq!(reloaded.get(url, false, Some(720), true), None);

        let url2_id = reloaded.register_url("https://soundcloud.com/artist/track");
        assert!(url2_id > url_id);
    }

    #[test]
    fn test_normalize_media_url() {
        assert_eq!(
            normalize_media_url("https://youtu.be/dQw4w9WgXcQ?si=abc12345"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_media_url("https://www.youtube.com/shorts/dQw4w9WgXcQ?feature=share"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        );
        assert_eq!(
            normalize_media_url("https://music.yandex.ru/album/123/track/456?utm_source=telegram"),
            "https://music.yandex.ru/track/456"
        );
        assert_eq!(
            normalize_media_url("https://soundcloud.com/artist/track?si=abc&utm_medium=sharing"),
            "https://soundcloud.com/artist/track"
        );
        assert_eq!(
            normalize_media_url("https://youtu.be/dQw4w9WgXcQ?si=abc#clip=10-20"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#clip=10-20"
        );
        assert_eq!(
            normalize_media_url("https://www.youtube.com/watch?v=dQw4w9WgXcQ#subway"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#subway"
        );
        assert_eq!(
            normalize_media_url("https://youtu.be/dQw4w9WgXcQ?si=abc#speed=1.50"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#speed=1.50"
        );
        assert_eq!(
            normalize_media_url("https://youtu.be/dQw4w9WgXcQ?si=abc#clip=10-30#speed=2.00"),
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ#clip=10-30#speed=2.00"
        );
    }

    #[test]
    fn test_get_cached_video_file_id() {
        let cache = MediaCache::new();
        let url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ#clip=10-20";
        cache.insert(
            url,
            false,
            Some(720),
            false,
            CachedMedia::Video(FileId("file_video_720".to_string())),
            1000,
        );

        assert_eq!(
            cache.get_cached_video_file_id(url, Some(720)),
            Some(FileId("file_video_720".to_string()))
        );
        assert_eq!(
            cache.get_cached_video_file_id(url, None),
            Some(FileId("file_video_720".to_string()))
        );
        assert_eq!(
            cache.get_cached_video_file_id(url, Some(1080)),
            Some(FileId("file_video_720".to_string()))
        );
        assert_eq!(
            cache.get_cached_video_file_id("https://youtu.be/other", None),
            None
        );
    }

    #[test]
    fn test_get_cached_audio_file_id() {
        let cache = MediaCache::new();
        let url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
        cache.insert(
            url,
            true,
            None,
            false,
            CachedMedia::Audio(vec![FileId("file_audio_123".to_string())]),
            5000,
        );

        assert_eq!(
            cache.get_cached_audio_file_id(url),
            Some(FileId("file_audio_123".to_string()))
        );
        assert_eq!(
            cache.get_cached_audio_file_id("https://youtu.be/dQw4w9WgXcQ"),
            Some(FileId("file_audio_123".to_string()))
        );
        assert_eq!(
            cache.get_cached_audio_file_id("https://youtu.be/missing"),
            None
        );
    }

    #[test]
    fn test_uncensored_cache_separation_and_backwards_compat() {
        let tmp = NamedTempFile::new().unwrap();
        let legacy_json = r#"{
            "next_id": 2,
            "media_items": [
                {
                    "url": "https://music.yandex.ru/track/123",
                    "audio_only": true,
                    "max_height": null,
                    "send_as_document": false,
                    "media": {"Audio": ["legacy_fid"]},
                    "size_bytes": 1000
                }
            ],
            "url_items": []
        }"#;
        std::fs::write(tmp.path(), legacy_json).unwrap();

        let cache = MediaCache::load_or_create(tmp.path());
        let url = "https://music.yandex.ru/track/123";
        assert_eq!(
            cache.get_with_uncensored(url, true, None, false, false),
            Some(CachedMedia::Audio(vec![FileId::from("legacy_fid")]))
        );
        assert_eq!(
            cache.get_with_uncensored(url, true, None, false, true),
            None
        );

        cache.insert_with_uncensored(
            url,
            true,
            None,
            false,
            true,
            CachedMedia::Audio(vec![FileId::from("uncensored_fid")]),
            2000,
        );

        assert_eq!(
            cache.get_cached_audio_file_id_with_uncensored(url, false),
            Some(FileId::from("legacy_fid"))
        );
        assert_eq!(
            cache.get_cached_audio_file_id_with_uncensored(url, true),
            Some(FileId::from("uncensored_fid"))
        );
    }
}
