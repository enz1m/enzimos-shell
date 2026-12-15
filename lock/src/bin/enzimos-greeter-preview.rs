//! Opens the production greeter in a window with inert sign-in actions.
use enzimos_shell::i18n;
fn main() -> iced::Result {
    i18n::initialize();
    enzimos_lock::run_preview()
}
