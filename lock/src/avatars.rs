use iced::Element;
use iced::widget::image;
use std::{collections::HashMap, sync::Mutex};

/// The account's picture, or its default picture for the backdrop's tone.
pub(crate) fn view<'a, Message: 'a>(
    username: Option<&str>,
    display: &str,
    light: bool,
    side: f32,
    alpha: f32,
) -> Element<'a, Message> {
    // The lock screen has no greeter list; it shows the account that is signed in.
    let login = match username {
        Some(name) => name,
        None => crate::auth::login_name(),
    };
    enzimos_shell::default_avatar::element(login, display, picture(login), !light, side, alpha)
}

// The lock redraws every frame, so look the picture up once per account.
fn picture(login: &str) -> Option<image::Handle> {
    static CACHE: Mutex<Option<HashMap<String, Option<image::Handle>>>> = Mutex::new(None);
    let mut cache = CACHE.lock().expect("avatar cache");
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(handle) = cache.get(login) {
        return handle.clone();
    }
    let handle = enzimos_shell::default_avatar::account_picture(login);
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(login.to_owned(), handle.clone());
    handle
}
