//! Executable fixtures for tests that run helper scripts.
//!
//! Tests in this crate fork processes concurrently. A child forked while this
//! process holds a script open for writing keeps that descriptor until its own
//! exec, and running the script in that window fails with ETXTBSY. The script
//! is therefore created by a short-lived child process, so this process never
//! holds a writable descriptor to it.

use std::path::Path;

/// Write `body` to `path` with permission bits `mode`.
pub(crate) fn write_executable(path: &Path, body: impl AsRef<[u8]>, mode: u32) {
    let name = path
        .file_name()
        .expect("fixture file name")
        .to_string_lossy();
    // The staged copy is written here but never executed.
    let staged = path.with_file_name(format!(".{name}.staged"));
    std::fs::write(&staged, body).expect("stage fixture");
    let status = std::process::Command::new("install")
        .arg("-m")
        .arg(format!("{mode:o}"))
        .arg(&staged)
        .arg(path)
        .status();
    std::fs::remove_file(&staged).expect("remove staged fixture");
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => panic!("installing fixture {} failed: {status}", path.display()),
        Err(error) => panic!(
            "installing fixture {} failed: {error} (errno {:?})",
            path.display(),
            error.raw_os_error()
        ),
    }
}
