/// The lock's theme, the light theme its glass takes over a light backdrop,
/// and whether motion is reduced.
pub(crate) fn theme() -> (iced::Theme, iced::Theme, bool) {
    let store =
        enzimos_shell::theme_store::Store::read(&enzui_core::theme_file::ThemePaths::from_env());
    let mut theme = enzui_theme::EnzTheme::dark();
    store
        .document()
        .apply(&mut theme, enzui_theme::EnzThemeMode::Dark);
    let mut light = enzui_theme::EnzTheme::light();
    store
        .document()
        .apply(&mut light, enzui_theme::EnzThemeMode::Light);
    (
        theme.iced_theme(),
        light.iced_theme(),
        store.reduced_motion(),
    )
}

/// Whether the desktop uses its high-contrast palette.
pub(crate) fn high_contrast(settings: &enzimos_shell::settings::Settings) -> bool {
    settings
        .theme_scheme
        .as_deref()
        .and_then(enzimos_shell::theme_palette::Scheme::from_id_str)
        .is_some_and(|scheme| scheme.style == enzimos_shell::theme_palette::Style::Contrast)
}
