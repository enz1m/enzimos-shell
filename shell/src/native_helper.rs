use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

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
    let mut magic = [0; 4];
    file.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        && file.read_exact(&mut magic).is_ok()
        && &magic == b"\x7fELF"
}

#[cfg(test)]
mod tests {
    use super::*;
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
        std::fs::remove_file(path).unwrap();
        assert!(available(&std::env::current_exe().unwrap()));
    }
}
