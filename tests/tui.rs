// These run the delta binary, which prints nothing when CI runs the Linux ARM tests under emulation
// with cross.
#![cfg(all(
    feature = "gitu",
    not(all(target_os = "linux", any(target_arch = "arm", target_arch = "aarch64")))
))]

use std::process::{Command, Output};

#[test]
fn test_gitu_is_an_alias_of_tui() {
    for arg in ["--version", "--help"] {
        assert_eq!(delta(&["--gitu", arg]), delta(&["--tui", arg]));
    }
}

#[test]
fn test_tui_help_uses_tui() {
    // --tui, as delta 0.22.0 ran the TUI, still does.
    for tui in ["tui", "--tui"] {
        let help = String::from_utf8(delta(&[tui, "--help"]).stdout).unwrap();
        assert!(help.contains("Usage: delta tui"), "{}", help);
    }
}

// FIXME: stop ignoring this when delta depends on a delta-tui that has --agent-instructions, and
// revert the change that makes delta --agent-instructions print nothing until then.
#[test]
#[ignore]
fn test_agent_instructions_are_the_tuis() {
    let text = String::from_utf8(delta(&["--agent-instructions"]).stdout).unwrap();
    assert!(text.starts_with("---\nname: "), "{}", text);
    let tui = String::from_utf8(delta(&["tui", "--agent-instructions"]).stdout).unwrap();
    assert_eq!(text, tui);
}

#[cfg(unix)]
#[test]
fn test_tui_draws_a_markdown_file_with_line_numbers() {
    let dir = std::env::temp_dir().join(format!("delta-tui-markdown-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.md"), "# Title\n\ntext\n").unwrap();
    let mut tui = pty::Tui::spawn(
        &dir,
        &["tui", "a.md"],
        &[("DELTA_FEATURES", "+line-numbers")],
    );
    let drawn = tui.wait_for("Title", std::time::Duration::from_secs(10));
    let exited = tui.quit(std::time::Duration::from_secs(10));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        drawn,
        "delta tui did not draw the markdown file:\n{}",
        tui.output()
    );
    assert!(exited, "delta tui did not quit on q");
}

#[cfg(unix)]
#[test]
fn test_delta_with_no_arguments_in_a_git_repository_opens_the_status_screen() {
    let dir = temp_dir("delta-bare-in-repo");
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(args)
            .current_dir(&dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status()
            .unwrap();
        assert!(status.success(), "git {:?} failed", args);
    };
    git(&["init", "--quiet", "--initial-branch", "main"]);
    git(&[
        "-c",
        "user.name=A",
        "-c",
        "user.email=a@example.com",
        "commit",
        "--quiet",
        "--allow-empty",
        "--message",
        "first",
    ]);
    let mut tui = pty::Tui::spawn(&dir, &[], &[]);
    let drawn = tui.wait_for("Branch: main", std::time::Duration::from_secs(10));
    let exited = tui.quit(std::time::Duration::from_secs(10));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        drawn,
        "delta did not open the status screen:\n{}",
        tui.output()
    );
    assert!(exited, "delta tui did not quit on q");
}

#[cfg(unix)]
#[test]
fn test_delta_with_no_arguments_outside_a_git_repository_says_how_to_use_delta() {
    let dir = temp_dir("delta-bare-outside-repo");
    let mut tui = pty::Tui::spawn(
        &dir,
        &[],
        &[
            (
                "GIT_CEILING_DIRECTORIES",
                dir.parent().unwrap().to_str().unwrap(),
            ),
            // A pager that waits for q, even with nothing to show.
            ("DELTA_PAGER", "less -R"),
            ("LESS", ""),
        ],
    );
    let exited = tui.exits_within(std::time::Duration::from_secs(10));
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(
        tui.output()
            .contains("To use delta you should normally be in a git repo"),
        "delta did not say how to use it:\n{}",
        tui.output()
    );
    assert!(
        exited,
        "delta did not exit without waiting for a key:\n{}",
        tui.output()
    );
}

#[cfg(unix)]
fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
mod pty {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// delta in an 80x24 terminal of its own, with git's global and system config ignored.
    pub struct Tui {
        child: Child,
        input: File,
        output: Arc<Mutex<Vec<u8>>>,
    }

    impl Tui {
        pub fn spawn(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Self {
            let (master, slave) = open(80, 24);
            let slave_fd = slave.as_raw_fd();
            let mut command = Command::new(env!("CARGO_BIN_EXE_delta"));
            command
                .args(args)
                .current_dir(dir)
                .env("TERM", "xterm-256color")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("DELTA_THREADS_DIR", dir)
                .envs(env.iter().copied())
                .stdin(Stdio::from(slave.try_clone().unwrap()))
                .stdout(Stdio::from(slave.try_clone().unwrap()))
                .stderr(Stdio::from(slave));
            // The terminal is delta's controlling terminal, so that it can open /dev/tty.
            unsafe {
                command.pre_exec(move || {
                    if libc::setsid() == -1 || libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0) == -1
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let child = command.spawn().unwrap();
            let input = File::from(master.try_clone().unwrap());
            let output = Arc::new(Mutex::new(Vec::new()));
            let read_into = Arc::clone(&output);
            std::thread::spawn(move || {
                let mut master = File::from(master);
                let mut buf = [0; 4096];
                while let Ok(n @ 1..) = master.read(&mut buf) {
                    read_into.lock().unwrap().extend_from_slice(&buf[..n]);
                }
            });
            Self {
                child,
                input,
                output,
            }
        }

        /// Whether delta writes `text` within `timeout`.
        pub fn wait_for(&self, text: &str, timeout: Duration) -> bool {
            let start = Instant::now();
            while start.elapsed() < timeout {
                if self.output().contains(text) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            false
        }

        /// Types q, and whether delta exits within `timeout`; it is killed if not.
        pub fn quit(&mut self, timeout: Duration) -> bool {
            self.input.write_all(b"q").unwrap();
            self.exits_within(timeout)
        }

        /// Whether delta exits within `timeout`; it is killed if not.
        pub fn exits_within(&mut self, timeout: Duration) -> bool {
            let start = Instant::now();
            while start.elapsed() < timeout {
                if self.child.try_wait().unwrap().is_some() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            self.child.kill().unwrap();
            self.child.wait().unwrap();
            false
        }

        pub fn output(&self) -> String {
            String::from_utf8_lossy(&self.output.lock().unwrap()).into_owned()
        }
    }

    fn open(cols: u16, rows: u16) -> (OwnedFd, OwnedFd) {
        let (mut master, mut slave) = (0, 0);
        let mut size = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        assert_eq!(opened, 0);
        unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) }
    }
}

fn delta(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_delta"))
        .args(args)
        .output()
        .unwrap()
}
