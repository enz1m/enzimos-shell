use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

pub const CHILD_ROLE: &str = "ENZUI_SHELL_CHILD_ROLE";

/// Only for children launched in their own process group. Keep armed through
/// startup so cancellation also stops descendants holding inherited pipes.
pub struct StartupGroup(Option<rustix::process::Pid>);
impl StartupGroup {
    pub fn new(id: Option<u32>) -> Self {
        Self(id.and_then(|pid| rustix::process::Pid::from_raw(pid as i32)))
    }
    pub fn detach(&mut self) {
        self.0 = None;
    }
}
impl Drop for StartupGroup {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
        }
    }
}

// Bundled helpers are native executables. A launcher installed over its
// target can recursively exec itself without ever returning a spawn error.
pub fn available(path: &Path) -> bool {
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
    else {
        return false;
    };
    let Ok(own) = std::fs::metadata("/proc/self/exe") else {
        return false;
    };
    let mut magic = [0; 4];
    file.metadata().is_ok_and(|m| {
        (m.dev(), m.ino()) != (own.dev(), own.ino())
            && m.is_file()
            && m.permissions().mode() & 0o111 != 0
    }) && file.read_exact(&mut magic).is_ok()
        && &magic == b"\x7fELF"
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_after_atomic_upgrade() {
        if let Some(dir) = std::env::var_os("ENZUI_TEST_IMAGE_REPLACEMENT") {
            let dir = std::path::PathBuf::from(dir);
            std::fs::rename(dir.join("update"), dir.join("running")).unwrap();
            assert!(available(&dir.join("running")));
            assert!(!available(&dir.join("alias")));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let image = dir.path().join("running");
        // A child copies it, so no process another test starts can hold it open for writing.
        let copied = std::process::Command::new("install")
            .arg(std::env::current_exe().unwrap())
            .arg(&image)
            .status()
            .unwrap();
        assert!(copied.success());
        std::fs::hard_link(&image, dir.path().join("alias")).unwrap();
        std::fs::copy("/usr/bin/true", dir.path().join("update")).unwrap();
        let status = std::process::Command::new(image)
            .env("ENZUI_TEST_IMAGE_REPLACEMENT", dir.path())
            .arg("validates_after_atomic_upgrade")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn rejects_missing_or_recursive_launchers() {
        let path = std::env::temp_dir().join(format!("launcher-test-{}", std::process::id()));
        assert!(!available(&path));
        let mut file = std::fs::File::create_new(&path).unwrap();
        use std::io::Write;
        file.write_all(b"#!/bin/sh\nexec \"$0\" \"$@\"\n").unwrap();
        file.set_permissions(std::fs::Permissions::from_mode(0o700))
            .unwrap();
        assert!(!available(&path));
        std::fs::remove_file(&path).unwrap();
        let own = std::env::current_exe().unwrap();
        assert!(!available(&own));
        std::os::unix::fs::symlink(own, &path).unwrap();
        assert!(!available(&path));
        std::fs::remove_file(&path).unwrap();
        assert!(available(Path::new("/usr/bin/true")));
    }
}
