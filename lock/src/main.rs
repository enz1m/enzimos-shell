//! Desktop main executable.
use enzimos_shell::i18n;
fn main() -> std::process::ExitCode {
    i18n::initialize();
    match enzimos_lock::run(enzimos_lock::Mode::Lock) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("enzimos-lock: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
