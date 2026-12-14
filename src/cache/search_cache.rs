use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::cache::bounded::BoundedMap;
use crate::providers::pornhub::PornhubVideoInfo;
use crate::providers::soundcloud::SoundcloudTrackInfo;
use crate::providers::yandex::YandexTrackInfo;
use crate::providers::youtube::{YouTubeChapter, YouTubeVideoInfo};

const MAX_EPHEMERAL_ENTRIES: usize = 500;

struct SearchCacheState {
    search_queries: BoundedMap<u64, String>,
    ph_searches: BoundedMap<u64, (String, Vec<PornhubVideoInfo>)>,
    ym_searches: BoundedMap<u64, (String, Vec<YandexTrackInfo>)>,
    yt_searches: BoundedMap<u64, (String, Vec<YouTubeVideoInfo>)>,
    sc_searches: BoundedMap<u64, (String, Vec<SoundcloudTrackInfo>)>,
    yt_chapters: BoundedMap<u64, Vec<YouTubeChapter>>,
}

impl Default for SearchCacheState {
    fn default() -> Self {
        Self {
            search_queries: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
            ph_searches: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
            ym_searches: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
            yt_searches: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
            sc_searches: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
            yt_chapters: BoundedMap::new(MAX_EPHEMERAL_ENTRIES),
        }
    }
}

/// Ephemeral in-memory store for paginated search results, queries, and YouTube chapters.
#[derive(Clone)]
pub struct SearchCache {
    inner: Arc<Mutex<SearchCacheState>>,
    next_id: Arc<AtomicU64>,
}

impl Default for SearchCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SearchCache {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SearchCacheState::default())),
            next_id: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn store_search_query(&self, query: String) -> u64 {
        let Ok(mut state) = self.inner.lock() else {
            return 0;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.search_queries.insert(id, query);
        id
    }

    pub fn get_search_query(&self, id: u64) -> Option<String> {
        let state = self.inner.lock().ok()?;
        state
            .search_queries
            .get(&id)
            .cloned()
            .or_else(|| state.ym_searches.get(&id).map(|(q, _)| q.clone()))
            .or_else(|| state.sc_searches.get(&id).map(|(q, _)| q.clone()))
            .or_else(|| state.yt_searches.get(&id).map(|(q, _)| q.clone()))
            .or_else(|| state.ph_searches.get(&id).map(|(q, _)| q.clone()))
    }

    pub fn store_ph_search(&self, query: String, videos: Vec<PornhubVideoInfo>) -> u64 {
        let Ok(mut state) = self.inner.lock() else {
            return 0;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.search_queries.insert(id, query.clone());
        state.ph_searches.insert(id, (query, videos));
        id
    }

    pub fn get_ph_search(&self, id: u64) -> Option<(String, Vec<PornhubVideoInfo>)> {
        let state = self.inner.lock().ok()?;
        state.ph_searches.get(&id).cloned()
    }

    pub fn store_ym_search(&self, query: String, tracks: Vec<YandexTrackInfo>) -> u64 {
        let Ok(mut state) = self.inner.lock() else {
            return 0;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.search_queries.insert(id, query.clone());
        state.ym_searches.insert(id, (query, tracks));
        id
    }

    pub fn get_ym_search(&self, id: u64) -> Option<(String, Vec<YandexTrackInfo>)> {
        let state = self.inner.lock().ok()?;
        state.ym_searches.get(&id).cloned()
    }

    pub fn store_yt_search(&self, query: String, videos: Vec<YouTubeVideoInfo>) -> u64 {
        let Ok(mut state) = self.inner.lock() else {
            return 0;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.search_queries.insert(id, query.clone());
        state.yt_searches.insert(id, (query, videos));
        id
    }

    pub fn get_yt_search(&self, id: u64) -> Option<(String, Vec<YouTubeVideoInfo>)> {
        let state = self.inner.lock().ok()?;
        state.yt_searches.get(&id).cloned()
    }

    pub fn store_sc_search(&self, query: String, tracks: Vec<SoundcloudTrackInfo>) -> u64 {
        let Ok(mut state) = self.inner.lock() else {
            return 0;
        };
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        state.search_queries.insert(id, query.clone());
        state.sc_searches.insert(id, (query, tracks));
        id
    }

    pub fn get_sc_search(&self, id: u64) -> Option<(String, Vec<SoundcloudTrackInfo>)> {
        let state = self.inner.lock().ok()?;
        state.sc_searches.get(&id).cloned()
    }

    pub fn store_yt_chapters(&self, url_id: u64, chapters: Vec<YouTubeChapter>) {
        if let Ok(mut state) = self.inner.lock() {
            state.yt_chapters.insert(url_id, chapters);
        }
    }

    pub fn get_yt_chapters(&self, url_id: u64) -> Option<Vec<YouTubeChapter>> {
        let state = self.inner.lock().ok()?;
        state.yt_chapters.get(&url_id).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ph_search_cache_store_and_get() {
        let cache = SearchCache::new();
        let video = PornhubVideoInfo {
            vkey: "ph123".to_string(),
            title: "Test Video".to_string(),
            uploader: Some("Test Channel".to_string()),
            duration: Some("10:00".to_string()),
        };
        let id = cache.store_ph_search("test query".to_string(), vec![video]);
        assert_ne!(id, 0);
        let (query, list) = cache.get_ph_search(id).unwrap();
        assert_eq!(query, "test query");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].vkey, "ph123");
    }

    #[test]
    fn test_ym_search_cache_store_and_get() {
        let cache = SearchCache::new();
        let track = YandexTrackInfo {
            id: "456".to_string(),
            title: "Test Song".to_string(),
            version: None,
            artists: vec!["Artist".to_string()],
            duration_ms: Some(180000),
            cover_uri: None,
        };
        let id = cache.store_ym_search("song query".to_string(), vec![track]);
        assert_ne!(id, 0);
        let (query, list) = cache.get_ym_search(id).unwrap();
        assert_eq!(query, "song query");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "456");
    }

    #[test]
    fn test_yt_search_cache_store_and_get() {
        let cache = SearchCache::new();
        let video = YouTubeVideoInfo {
            id: "yt123".to_string(),
            title: "Test YT Video".to_string(),
            uploader: Some("Channel".to_string()),
            duration_str: Some("2:00".to_string()),
            url: "https://www.youtube.com/watch?v=yt123".to_string(),
        };
        let id = cache.store_yt_search("yt query".to_string(), vec![video]);
        assert_ne!(id, 0);
        let (query, list) = cache.get_yt_search(id).unwrap();
        assert_eq!(query, "yt query");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "yt123");
    }

    #[test]
    fn test_sc_search_cache_store_and_get() {
        let cache = SearchCache::new();
        let track = SoundcloudTrackInfo {
            id: "sc123".to_string(),
            title: "Test SC Track".to_string(),
            uploader: Some("Artist".to_string()),
            duration_str: Some("3:00".to_string()),
            url: "https://soundcloud.com/test".to_string(),
        };
        let id = cache.store_sc_search("sc query".to_string(), vec![track]);
        assert_ne!(id, 0);
        let (query, list) = cache.get_sc_search(id).unwrap();
        assert_eq!(query, "sc query");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "sc123");
    }

    #[test]
    fn test_search_query_retrieval() {
        let cache = SearchCache::new();
        let q_id = cache.store_search_query("Bohemian Rhapsody".to_string());
        assert_eq!(
            cache.get_search_query(q_id).as_deref(),
            Some("Bohemian Rhapsody")
        );
    }

    #[test]
    fn test_yt_chapters_cache() {
        let cache = SearchCache::new();
        let chs = vec![
            YouTubeChapter {
                title: "Intro".to_string(),
                start_secs: 0,
                end_secs: 30,
            },
            YouTubeChapter {
                title: "Drop".to_string(),
                start_secs: 30,
                end_secs: 120,
            },
        ];
        cache.store_yt_chapters(55, chs.clone());
        assert_eq!(cache.get_yt_chapters(55), Some(chs));
        assert_eq!(cache.get_yt_chapters(999), None);
    }
}
