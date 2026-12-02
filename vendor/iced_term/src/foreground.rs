//! What holds the terminal: the shell itself, or a program it started.
//!
//! gf patch: the shell's pid and a copy of the PTY master are kept before
//! the PTY moves into alacritty's event loop, so the terminal's foreground
//! process group can be asked for at any time (`tcgetpgrp`).

/// Who is in the foreground of a terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Foreground {
    /// The shell is waiting at its prompt.
    Shell,
    /// A program the shell started holds the terminal (its name, when the
    /// system tells it).
    Program(Option<String>),
    /// This platform cannot tell (Windows), or the terminal is gone.
    Unknown,
}

#[cfg(unix)]
pub(crate) struct Watch {
    shell: libc::pid_t,
    master: Option<std::fs::File>,
}

#[cfg(unix)]
impl Watch {
    pub(crate) fn new(pty: &alacritty_terminal::tty::Pty) -> Self {
        Self {
            shell: pty.child().id() as libc::pid_t,
            master: pty.file().try_clone().ok(),
        }
    }

    /// gf patch: reads and discards what the shell still writes until it
    /// is gone. alacritty's event loop stops reading at shutdown and then
    /// waits for the shell, but on macOS a shell exiting with unread output
    /// waits for the terminal to drain it (bash stays in state `E`), so
    /// neither side would ever finish. Runs on its own thread, which ends
    /// when the last copy of the PTY's other end closes.
    pub(crate) fn drain_on_close(&mut self) {
        use std::io::Read;
        let Some(mut master) = self.master.take() else {
            return;
        };
        let _ = std::thread::Builder::new()
            .name("PTY drain".into())
            .spawn(move || {
                use std::os::fd::AsRawFd;
                // The descriptor is non-blocking (alacritty set it so), so
                // wait for output or the hang-up before each read.
                let mut buf = [0u8; 4096];
                loop {
                    match master.read(&mut buf) {
                        Ok(0) => return,
                        Ok(_) => {},
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {},
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            let mut fd = libc::pollfd {
                                fd: master.as_raw_fd(),
                                events: libc::POLLIN,
                                revents: 0,
                            };
                            // SAFETY: `fd` outlives the call and counts one.
                            unsafe { libc::poll(&mut fd, 1, -1) };
                        },
                        Err(_) => return,
                    }
                }
            });
    }

    pub(crate) fn foreground(&self) -> Foreground {
        use std::os::fd::AsRawFd;
        let Some(master) = &self.master else {
            return Foreground::Unknown;
        };
        // SAFETY: the descriptor stays open as long as `master`.
        let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
        if group <= 0 {
            Foreground::Unknown
        } else if group == self.shell {
            Foreground::Shell
        } else {
            Foreground::Program(process_name(group))
        }
    }

    /// gf patch: the shell's working directory (where `cd` took it), not
    /// that of a program it runs.
    pub(crate) fn cwd(&self) -> Option<std::path::PathBuf> {
        process_cwd(self.shell)
    }
}

#[cfg(target_os = "macos")]
fn process_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
    // SAFETY: `info` outlives the call, which writes at most `size` bytes.
    let written = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, info.as_mut_ptr().cast(), size)
    };
    if written != size {
        return None;
    }
    // SAFETY: the call filled the whole struct.
    let info = unsafe { info.assume_init() };
    // SAFETY: `vip_path` is MAXPATHLEN plain bytes in one array.
    let bytes: &[u8] = unsafe {
        std::slice::from_raw_parts(
            info.pvi_cdir.vip_path.as_ptr().cast(),
            std::mem::size_of_val(&info.pvi_cdir.vip_path),
        )
    };
    let end = bytes.iter().position(|&b| b == 0)?;
    (end > 0).then(|| std::ffi::OsStr::from_bytes(&bytes[..end]).into())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_cwd(pid: libc::pid_t) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "macos")]
fn process_name(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: `buf` outlives the call, which writes at most its length.
    let len = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let len = usize::try_from(len).ok().filter(|&n| n > 0)?;
    Some(String::from_utf8_lossy(&buf[..len]).into_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn process_name(pid: libc::pid_t) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim_end().to_owned()).filter(|n| !n.is_empty())
}

#[cfg(not(unix))]
pub(crate) struct Watch;

#[cfg(not(unix))]
impl Watch {
    pub(crate) fn new(_: &alacritty_terminal::tty::Pty) -> Self {
        Self
    }

    pub(crate) fn drain_on_close(&mut self) {}

    pub(crate) fn foreground(&self) -> Foreground {
        Foreground::Unknown
    }

    pub(crate) fn cwd(&self) -> Option<std::path::PathBuf> {
        None
    }
}
