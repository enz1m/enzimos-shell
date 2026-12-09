//! Screen captures the compositor reports: screencopy and image-copy clients,
//! including recorders and screenshot tools that never create a PipeWire stream.

use std::time::Duration;

/// How long a capture still counts after its last frame. The compositor reports a capture
/// as ended half a second after its last copied frame, while a recorder of a still screen
/// stays connected and copies the next change.
pub const LINGER: Duration = Duration::from_secs(10);

/// The number of screen captures a `screencast>>STATE,KIND` event line leaves running, from
/// `running` before it. Window captures never show the desktop's own surfaces, and some come
/// from the desktop itself (window snapshots), so they do not count.
#[must_use]
pub fn apply(running: u32, line: &[u8]) -> u32 {
    if !counts(line) {
        return running;
    }
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    match line
        .strip_prefix(b"screencast>>")
        .and_then(|rest| rest.split(|byte| *byte == b',').next())
    {
        Some(b"1") => running.saturating_add(1),
        Some(b"0") => running.saturating_sub(1),
        _ => running,
    }
}

/// Whether an event line starts or ends a capture that can show the desktop.
fn counts(line: &[u8]) -> bool {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    line.strip_prefix(b"screencast>>")
        .is_some_and(|rest| rest.split(|byte| *byte == b',').nth(1) != Some(b"window".as_slice()))
}

/// Whether the compositor is capturing the screen or part of it, or did within [`LINGER`].
pub fn subscription(socket: Option<std::path::PathBuf>) -> iced::Subscription<bool> {
    iced::Subscription::run_with(socket, |socket| stream(socket.as_ref()))
}

fn stream(socket: Option<&std::path::PathBuf>) -> impl iced::futures::Stream<Item = bool> + use<> {
    use iced::futures::SinkExt;
    use std::os::unix::fs::MetadataExt;
    use tokio::io::AsyncBufReadExt;
    let socket = socket.cloned();
    iced::stream::channel(4, async move |mut output| {
        let Some(socket) = socket else {
            iced::futures::future::pending::<()>().await;
            return;
        };
        let uid = std::fs::metadata("/proc/self").ok().map(|m| m.uid());
        let mut reported = false;
        loop {
            if let Ok(Ok(connection)) = tokio::time::timeout(
                Duration::from_secs(2),
                tokio::net::UnixStream::connect(&socket),
            )
            .await
                && uid.is_some()
                && connection.peer_cred().ok().map(|c| c.uid()) == uid
            {
                let mut lines = tokio::io::BufReader::new(connection).split(b'\n');
                let mut running = 0;
                let mut until: Option<tokio::time::Instant> = None;
                loop {
                    let linger = async move {
                        match until {
                            Some(deadline) => tokio::time::sleep_until(deadline).await,
                            None => iced::futures::future::pending().await,
                        }
                    };
                    tokio::select! {
                        line = lines.next_segment() => {
                            let Ok(Some(line)) = line else { break };
                            if !counts(&line) {
                                continue;
                            }
                            running = apply(running, &line);
                            until = (running == 0).then(|| tokio::time::Instant::now() + LINGER);
                        }
                        () = linger => until = None,
                    }
                    let capturing = running > 0 || until.is_some();
                    if capturing != reported {
                        reported = capturing;
                        if output.send(capturing).await.is_err() {
                            return;
                        }
                    }
                }
            }
            // A lost compositor connection ends what it reported.
            if reported {
                reported = false;
                if output.send(false).await.is_err() {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::apply;

    #[test]
    fn overlapping_captures_count_until_each_ends() {
        let mut running = 0;
        for line in [
            &b"screencast>>1,monitor\n"[..],
            b"screencast>>1,region\n",
            b"screencast>>0,monitor\n",
        ] {
            running = apply(running, line);
        }
        assert_eq!(running, 1);
        running = apply(running, b"screencast>>0,region\n");
        assert_eq!(running, 0);
        assert_eq!(apply(running, b"screencast>>0,monitor\n"), 0);
        assert_eq!(apply(running, b"screencastv2>>1,monitor,DP-1\n"), 0);
        assert_eq!(apply(running, b"workspace>>1\n"), 0);
    }

    #[test]
    fn window_captures_do_not_count() {
        assert_eq!(apply(0, b"screencast>>1,window\n"), 0);
        assert_eq!(apply(1, b"screencast>>0,window\n"), 1);
    }
}
