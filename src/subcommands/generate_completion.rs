use std::io::{self, Write};

use clap::CommandFactory;
use clap_complete::{generate, Shell};

use crate::cli;

/// Write the completion script for `shell` to `out`.
///
/// `clap_complete::generate` writes to the target it is handed and panics if that
/// write fails, so writing straight to stdout turned a consumer that closed the
/// pipe early (`delta --generate-completion bash | head -0`) into a panic. Build
/// the script in memory and return the write error instead, which is what
/// `main`'s `ErrorKind::BrokenPipe` handling expects from a subcommand.
fn write_completion_file(shell: Shell, out: &mut dyn Write) -> io::Result<()> {
    let mut cmd = cli::Opt::command();
    let bin_name = cmd.get_bin_name().unwrap_or(cmd.get_name()).to_string();
    let mut script = Vec::new();
    generate(shell, &mut cmd, bin_name, &mut script);
    out.write_all(&script)?;
    out.flush()
}

pub fn generate_completion_file(shell: Shell) -> std::io::Result<()> {
    write_completion_file(shell, &mut io::stdout())
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use clap_complete::Shell;

    use super::write_completion_file;

    /// A consumer that has already closed the read end of the pipe.
    struct ClosedPipe;

    impl Write for ClosedPipe {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_stdout_returns_broken_pipe_instead_of_panicking() {
        let error = write_completion_file(Shell::Bash, &mut ClosedPipe)
            .expect_err("writing to a closed pipe should fail");
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn every_shell_produces_a_script() {
        for shell in [
            Shell::Bash,
            Shell::Elvish,
            Shell::Fish,
            Shell::PowerShell,
            Shell::Zsh,
        ] {
            let mut out = Vec::new();
            write_completion_file(shell, &mut out).unwrap();
            assert!(
                !out.is_empty(),
                "{:?} produced an empty completion script",
                shell
            );
        }
    }
}
