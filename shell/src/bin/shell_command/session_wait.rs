use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;

fn watch(fd: i32) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

fn login_signal() -> i32 {
    // The launcher blocks these across both execs until its cleanup handler is installed.
    // SAFETY: Linux sigset_t accepts zeroed storage and signalfd copies the initialized mask.
    #[allow(unsafe_code, reason = "signalfd needs a native signal mask")]
    unsafe {
        let mut set = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in [libc::SIGHUP, libc::SIGTERM, libc::SIGINT] {
            libc::sigaddset(&mut set, signal);
        }
        libc::signalfd(-1, &set, libc::SFD_CLOEXEC)
    }
}

fn wait(first: i32, second: i32, unit: &str) {
    let mut fds = [watch(first), watch(second)];
    if !unit.is_empty() {
        fds[1] = watch(login_signal());
        if fds[1].fd < 0 {
            return;
        }
    }
    let timeout = if unit.is_empty() { -1 } else { 30000 };
    loop {
        // SAFETY: poll borrows this array only for the duration of the call.
        #[allow(unsafe_code, reason = "poll accepts the inherited raw descriptors")]
        let result = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout) };
        if result < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if result != 0 {
            return;
        }
        let active = Command::new("/usr/bin/timeout")
            .args([
                "-k",
                "1",
                "2",
                "systemctl",
                "--user",
                "show",
                unit,
                "-p",
                "ActiveState",
                "--value",
            ])
            .output()
            .is_ok_and(|reply| reply.status.success() && reply.stdout == b"active\n");
        if !active {
            return;
        }
    }
}

pub(super) fn run(mut args: impl Iterator<Item = std::ffi::OsString>) -> ! {
    let mut descriptor = || {
        args.next()
            .and_then(|value| value.to_str()?.parse::<i32>().ok())
    };
    let (Some(first), Some(second)) = (descriptor(), descriptor()) else {
        std::process::exit(2)
    };
    let Some(unit) = args.next().and_then(|value| value.into_string().ok()) else {
        std::process::exit(2)
    };
    if first < 3 || (unit.is_empty() && second < 3) {
        std::process::exit(2)
    }
    wait(first, second, &unit);
    // SAFETY: The launcher transfers ownership of these descriptors across exec.
    #[allow(unsafe_code, reason = "close the inherited descriptors before resuming the launcher")]
    unsafe {
        libc::close(first);
        if unit.is_empty() {
            libc::close(second);
        }
    }
    let Some(python) = args.next() else {
        std::process::exit(2)
    };
    let error = Command::new(python).args(args).exec();
    eprintln!("Cannot resume desktop supervision: {error}");
    std::process::exit(1)
}
