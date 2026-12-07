//! Starting the Login keyring over when nobody knows its password any more.
//!
//! A password reset without the previous password leaves the Login keyring encrypted with
//! that previous password. Starting over sets the keyring file aside as a backup, which the
//! previous password can still open, and lets oo7 create an empty Login keyring that the
//! account password unlocks.

use std::path::{Path, PathBuf};

const DAEMON: &str = "oo7-daemon.service";

/// Where oo7 keeps keyrings for this account.
fn data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
}

/// The folder that keeps set-aside keyrings, for display: `~` stands for the home folder.
#[must_use]
pub fn backup_folder() -> String {
    let folder = data_dir().map_or_else(
        || PathBuf::from("~/.local/share/keyrings/backup"),
        |data| data.join("keyrings/backup"),
    );
    match std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|home| folder.strip_prefix(home).ok().map(Path::to_path_buf))
    {
        Some(relative) => format!("~/{}", relative.display()),
        None => folder.display().to_string(),
    }
}

/// Moves the Login keyring files out of oo7's sight into `keyrings/backup`, returning where
/// each went. oo7 does not look inside subdirectories of its keyring directories.
fn set_aside(data: &Path, stamp: u64) -> std::io::Result<Vec<PathBuf>> {
    use std::os::unix::fs::DirBuilderExt;
    let keyrings = data.join("keyrings");
    let current = keyrings.join("v1/login.keyring");
    let legacy = keyrings.join("login.keyring");
    // A legacy keyring that oo7 has not yet migrated is the Login keyring too.
    let migrated = legacy.with_file_name("login.keyring.migrated").exists();
    let mut sources = vec![current];
    if !migrated {
        sources.push(legacy);
    }
    let sources: Vec<_> = sources
        .into_iter()
        .filter(|path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file()))
        .collect();
    if sources.is_empty() {
        return Ok(Vec::new());
    }
    let backup = keyrings.join("backup");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&backup)?;
    let mut moved = Vec::new();
    for source in sources {
        let version = if source.parent() == Some(keyrings.as_path()) {
            "v0"
        } else {
            "v1"
        };
        let mut target = backup.join(format!("login-{stamp}-{version}.keyring"));
        let mut suffix = 1;
        while target.exists() {
            target = backup.join(format!("login-{stamp}-{version}-{suffix}.keyring"));
            suffix += 1;
        }
        std::fs::rename(&source, &target)?;
        moved.push(target);
    }
    Ok(moved)
}

async fn systemctl(verb: &str) -> Result<(), String> {
    let status = tokio::process::Command::new("systemctl")
        .args(["--user", verb, DAEMON])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map_err(|error| error.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("systemctl {verb} {DAEMON}: {status}"))
    }
}

/// Stops oo7, sets the Login keyring aside and starts oo7 again with an empty one.
///
/// # Errors
///
/// Fails when the keyring service cannot be stopped or the files cannot be moved. oo7 is
/// started again in either case.
pub async fn start_over() -> Result<Vec<PathBuf>, String> {
    let data = data_dir().ok_or("no data directory")?;
    systemctl("stop").await?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let moved = set_aside(&data, stamp).map_err(|error| error.to_string());
    let started = systemctl("start").await;
    let moved = moved?;
    started?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_keyring_is_kept_as_a_backup() {
        let temp = tempfile::tempdir().unwrap();
        let keyrings = temp.path().join("keyrings");
        std::fs::create_dir_all(keyrings.join("v1")).unwrap();
        std::fs::write(keyrings.join("v1/login.keyring"), b"current").unwrap();
        std::fs::write(keyrings.join("v1/work.keyring"), b"other").unwrap();
        std::fs::write(keyrings.join("login.keyring"), b"legacy").unwrap();
        std::fs::write(keyrings.join("login.keyring.migrated"), b"").unwrap();

        let moved = set_aside(temp.path(), 7).unwrap();
        assert_eq!(moved, [keyrings.join("backup/login-7-v1.keyring")]);
        assert_eq!(std::fs::read(&moved[0]).unwrap(), b"current");
        assert!(!keyrings.join("v1/login.keyring").exists());
        // Other keyrings and an already migrated legacy file stay where they are.
        assert!(keyrings.join("v1/work.keyring").exists());
        assert!(keyrings.join("login.keyring").exists());
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(keyrings.join("backup"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);

        // A second start over keeps the first backup.
        std::fs::write(keyrings.join("v1/login.keyring"), b"again").unwrap();
        let again = set_aside(temp.path(), 7).unwrap();
        assert_eq!(again, [keyrings.join("backup/login-7-v1-1.keyring")]);
        assert_eq!(std::fs::read(&moved[0]).unwrap(), b"current");

        assert!(set_aside(temp.path(), 8).unwrap().is_empty());
    }

    #[test]
    fn an_unmigrated_legacy_login_keyring_is_set_aside() {
        let temp = tempfile::tempdir().unwrap();
        let keyrings = temp.path().join("keyrings");
        std::fs::create_dir_all(&keyrings).unwrap();
        std::fs::write(keyrings.join("login.keyring"), b"legacy").unwrap();
        assert_eq!(
            set_aside(temp.path(), 3).unwrap(),
            [keyrings.join("backup/login-3-v0.keyring")]
        );
        assert!(!keyrings.join("login.keyring").exists());
    }
}
