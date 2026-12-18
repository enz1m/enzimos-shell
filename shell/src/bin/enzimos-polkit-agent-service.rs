//! Register on the system bus without starting the dialog toolkit.
fn main() -> Result<(), String> {
    enzimos_shell::dialog_process::register(enzimos_shell::polkit_agent::run)
}
