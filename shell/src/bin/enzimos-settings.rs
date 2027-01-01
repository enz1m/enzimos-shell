//! Opens desktop Settings with session-aware access to system controls.
use enzimos_shell::i18n;
#[path = "../settings_app.rs"]
mod settings_app;

fn main() -> std::process::ExitCode {
    i18n::initialize();
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments == [enzimos_shell::fingerprint::OFFER_ARGUMENT] {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return std::process::ExitCode::FAILURE;
        };
        return match runtime.block_on(enzimos_shell::fingerprint::post_approval_offer()) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Could not post fingerprint preference: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == enzimos_shell::controller_vibration::WORKER_ARGUMENT)
    {
        std::process::exit(enzimos_shell::controller_vibration::worker(&arguments[1..]));
    }
    if arguments
        .first()
        .is_some_and(|arg| arg == enzimos_shell::system_settings::display::REVERT_GUARD_ARGUMENT)
    {
        std::process::exit(enzimos_shell::system_settings::display::revert_guard(
            &arguments[1..],
            restore_displays,
        ));
    }
    settings_app::main()
}

fn restore_displays(
    layout: &[enzimos_shell::system_settings::display::Change],
) -> Result<(), String> {
    use enzimos_shell::system_settings::{Request, SystemSettings};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    runtime.block_on(
        SystemSettings::from_environment().apply(&Request::RestoreDisplay(layout.to_vec())),
    )
}
