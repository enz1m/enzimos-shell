//! Starts the greetd greeter on the current Wayland display.
use enzimos_shell::i18n;
fn main() -> std::process::ExitCode {
    i18n::initialize();
    match enzimos_lock::run(enzimos_lock::Mode::Greeter) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("enzimos-greeter: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
