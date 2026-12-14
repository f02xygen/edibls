use teloxide::Bot;

use crate::config::Config;

/// Connects to an external or embedded local `telegram-bot-api` server when available,
/// falling back to the official cloud API (`api.telegram.org`).
pub async fn setup_bot_client(
    config: &mut Config,
    client: &reqwest::Client,
) -> (Bot, Option<tokio::process::Child>) {
    let mut bot = Bot::with_client(&config.teloxide_token, client.clone());
    let mut local_api_child: Option<tokio::process::Child> = None;
    let mut connected_api_url: Option<reqwest::Url> = None;

    if let Some(api_url) = config.telegram_api_url.clone() {
        if let Ok(url) = reqwest::Url::parse(&api_url) {
            for attempt in 1..=5 {
                if client
                    .get(url.clone())
                    .timeout(std::time::Duration::from_secs(2))
                    .send()
                    .await
                    .is_ok()
                {
                    connected_api_url = Some(url.clone());
                    break;
                }
                log::warn!(
                    "Waiting for custom Telegram Bot API at {} (attempt {}/5)...",
                    url,
                    attempt
                );
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
        } else {
            log::error!("Failed to parse TELEGRAM_API_URL: {}", api_url);
        }
    }

    if connected_api_url.is_none() {
        let local_url = reqwest::Url::parse("http://127.0.0.1:8081").expect("valid localhost URL");
        if let Ok(resp) = client
            .get(
                local_url
                    .join(&format!("bot{}/getMe", config.teloxide_token))
                    .unwrap_or_else(|_| local_url.clone()),
            )
            .timeout(std::time::Duration::from_secs(1))
            .send()
            .await
        {
            if resp.status().is_success() {
                connected_api_url = Some(local_url.clone());
            }
        }

        if connected_api_url.is_none() {
            let binary_exists = tokio::process::Command::new("telegram-bot-api")
                .arg("--version")
                .output()
                .await
                .map(|o| o.status.success() || !o.stdout.is_empty() || !o.stderr.is_empty())
                .unwrap_or(false);

            if binary_exists {
                let base_dir = if std::fs::create_dir_all("/app/.telegram-bot-api").is_ok() {
                    std::path::PathBuf::from("/app/.telegram-bot-api")
                } else {
                    let p = std::env::temp_dir().join("edibls-telegram-bot-api");
                    let _ = std::fs::create_dir_all(&p);
                    p
                };
                let temp_dir = base_dir.join("tmp");
                let _ = std::fs::create_dir_all(&temp_dir);

                let token_dir = base_dir.join(&config.teloxide_token);
                if !token_dir.exists() {
                    let logout_url = format!(
                        "https://api.telegram.org/bot{}/logOut",
                        config.teloxide_token
                    );
                    let _ = client
                        .post(&logout_url)
                        .timeout(std::time::Duration::from_secs(5))
                        .send()
                        .await;
                }

                if let Ok(child) = tokio::process::Command::new("telegram-bot-api")
                    .args([
                        "--local",
                        &format!("--api-id={}", config.telegram_api_id),
                        &format!("--api-hash={}", config.telegram_api_hash),
                        "--http-port=8081",
                        &format!("--dir={}", base_dir.display()),
                        &format!("--temp-dir={}", temp_dir.display()),
                    ])
                    .kill_on_drop(true)
                    .spawn()
                {
                    log::info!("Spawned embedded local telegram-bot-api process on 127.0.0.1:8081");
                    local_api_child = Some(child);
                    for _ in 1..=10 {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        if client
                            .get(local_url.clone())
                            .timeout(std::time::Duration::from_secs(1))
                            .send()
                            .await
                            .is_ok()
                        {
                            connected_api_url = Some(local_url);
                            break;
                        }
                    }
                }
            }
        }
    }

    if let Some(url) = connected_api_url {
        log::info!("Connected to local Telegram API URL: {}", url);
        bot = bot.set_api_url(url.clone());
        config.telegram_api_url = Some(url.to_string());
        if !config.has_explicit_max_filesize {
            config.max_filesize_mb = 2000;
        }
        if !config.has_explicit_max_duration {
            config.max_duration_secs = 7200;
        }
    } else {
        log::warn!(
            "Local Telegram Bot API is unavailable; using official api.telegram.org (49MB limit)"
        );
        config.telegram_api_url = None;
        if !config.has_explicit_max_filesize {
            config.max_filesize_mb = 49;
        }
    }

    (bot, local_api_child)
}
