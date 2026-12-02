pub(crate) fn theme() -> (iced::Theme, bool) {
    let store =
        enzui_shell::theme_store::Store::read(&enzui_core::theme_file::ThemePaths::from_env());
    let mut theme = enzui_theme::EnzTheme::dark();
    store
        .document()
        .apply(&mut theme, enzui_theme::EnzThemeMode::Dark);
    (theme.iced_theme(), store.reduced_motion())
}

/// Whether the desktop uses its high-contrast palette.
pub(crate) fn high_contrast(settings: &enzui_shell::settings::Settings) -> bool {
    settings
        .theme_scheme
        .as_deref()
        .and_then(enzui_shell::theme_palette::Scheme::from_id_str)
        .is_some_and(|scheme| scheme.style == enzui_shell::theme_palette::Style::Contrast)
}
