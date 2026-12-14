use teloxide::prelude::*;

use crate::context::AppContext;

pub mod callback;
pub mod handlers;
pub mod views;

pub use handlers::{
    handle_message, handle_pornhub_search, handle_soundcloud_search, handle_yandex_search,
    handle_youtube_search,
};

pub async fn handle_callback(ctx: &AppContext, q: CallbackQuery) -> ResponseResult<()> {
    let Some(data) = q.data.as_deref() else {
        return Ok(());
    };

    let action = callback::CallbackAction::parse(data);
    handlers::handle_callback_action(ctx, q, action).await
}
