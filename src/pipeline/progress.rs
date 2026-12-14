use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::types::{MessageId, UserId};
use tokio::task::JoinHandle;

use crate::bot::views::{build_cancel_download_keyboard, format_progress_bar};

/// RAII handle that aborts the background progress-updater task when dropped.
pub struct ProgressGuard {
    handle: Option<JoinHandle<()>>,
}

impl ProgressGuard {
    pub fn new(handle: JoinHandle<()>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    pub fn stop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.abort();
        }
    }
}

impl Drop for ProgressGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Reads total transmitted bytes (`tx_bytes`) across non-loopback network interfaces from `/proc/net/dev`.
pub fn read_network_tx_bytes() -> u64 {
    let Ok(content) = std::fs::read_to_string("/proc/net/dev") else {
        return 0;
    };
    let mut total_tx = 0u64;
    for line in content.lines().skip(2) {
        let Some((iface, stats)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        if let Some(tx_str) = stats.split_whitespace().nth(8) {
            if let Ok(tx) = tx_str.parse::<u64>() {
                total_tx = total_tx.saturating_add(tx);
            }
        }
    }
    total_tx
}

pub fn spawn_download_progress(
    bot: Bot,
    chat_id: ChatId,
    msg_id: MessageId,
    user_id: UserId,
    dl_progress: Arc<AtomicU8>,
    dl_shown_pct: Arc<AtomicU8>,
) -> ProgressGuard {
    let handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(1500));
        interval.tick().await;
        let mut last_pct = 0u8;
        loop {
            interval.tick().await;
            let target_pct = dl_progress.load(Ordering::Relaxed);
            let pct = target_pct.min(last_pct.saturating_add(35)).min(99);
            if pct != last_pct {
                last_pct = pct;
                dl_shown_pct.store(pct, Ordering::Relaxed);
                let _ = bot
                    .edit_message_text(chat_id, msg_id, format_progress_bar("📥 Скачивание", pct))
                    .reply_markup(build_cancel_download_keyboard(user_id))
                    .await;
            }
        }
    });
    ProgressGuard::new(handle)
}

pub fn spawn_upload_progress(
    bot: Bot,
    chat_id: ChatId,
    msg_id: MessageId,
    user_id: UserId,
    total_files_bytes: u64,
    start_tx: u64,
    interval_ms: u64,
    ul_shown_pct: Option<Arc<AtomicU8>>,
) -> ProgressGuard {
    let handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(interval_ms));
        interval.tick().await;
        let mut last_pct = 0u8;
        loop {
            interval.tick().await;
            if total_files_bytes > 0 {
                let current_tx = read_network_tx_bytes();
                let sent = current_tx.saturating_sub(start_tx);
                let raw_pct = (sent as f64 / (total_files_bytes as f64 * 1.05)) * 100.0;
                let tx_pct = raw_pct.round().clamp(0.0, 95.0) as u8;
                let pct = if total_files_bytes < 15 * 1024 * 1024 {
                    last_pct.saturating_add(28).min(92)
                } else {
                    let floor_pct = last_pct.saturating_add(8).min(25);
                    tx_pct.max(floor_pct).min(last_pct.saturating_add(25)).min(95)
                };
                if pct != last_pct {
                    last_pct = pct;
                    if let Some(ref shown) = ul_shown_pct {
                        shown.store(pct, Ordering::Relaxed);
                    }
                    let _ = bot
                        .edit_message_text(chat_id, msg_id, format_progress_bar("📤 Отправка", pct))
                        .reply_markup(build_cancel_download_keyboard(user_id))
                        .await;
                }
            }
        }
    });
    ProgressGuard::new(handle)
}

pub fn spawn_subway_ticker(
    bot: Bot,
    chat_id: ChatId,
    msg_id: MessageId,
    user_id: UserId,
) -> ProgressGuard {
    let handle = tokio::spawn(async move {
        let mut sec = 0u32;
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(3));
        interval.tick().await;
        loop {
            interval.tick().await;
            sec += 3;
            let dots = match (sec / 3) % 4 {
                0 => "   ",
                1 => ".  ",
                2 => ".. ",
                _ => "...",
            };
            let _ = bot
                .edit_message_text(
                    chat_id,
                    msg_id,
                    format!("🛹 Рендеринг Subway Surfers{dots} ({sec}с)"),
                )
                .reply_markup(build_cancel_download_keyboard(user_id))
                .await;
        }
    });
    ProgressGuard::new(handle)
}
