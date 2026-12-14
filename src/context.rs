use std::sync::Arc;
use teloxide::Bot;

use crate::cache::{MediaCache, SearchCache};
use crate::config::Config;
use crate::queue::QueueManager;
use crate::settings::UserSettingsStore;

/// Shared application state passed across bot handlers and pipelines.
#[derive(Clone)]
pub struct AppContext {
    pub bot: Bot,
    pub config: Arc<Config>,
    pub queue: QueueManager,
    pub cache: MediaCache,
    pub search_cache: SearchCache,
    pub settings: UserSettingsStore,
}

impl AppContext {
    pub fn new(
        bot: Bot,
        config: Arc<Config>,
        queue: QueueManager,
        cache: MediaCache,
        settings: UserSettingsStore,
    ) -> Self {
        Self {
            bot,
            config,
            queue,
            cache,
            search_cache: SearchCache::new(),
            settings,
        }
    }
}
