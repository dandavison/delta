mod align;
mod ansi;
mod cli;
mod color;
mod colors;
mod config;
mod delta;
mod edits;
mod env;
mod features;
mod format;
mod git_config;
mod handlers;
mod minusplus;
mod options;
mod paint;
mod parse_style;
mod parse_styles;
mod style;
mod utils;
mod wrapping;

mod subcommands;

mod tests;

use std::ffi::{OsStr, OsString};
use std::io::{self, BufRead, Cursor, ErrorKind, IsTerminal, Write};
use std::process::{self, Command, Stdio};

use crate::cli::Call;
use crate::config::delta_unreachable;
use crate::delta::delta;
use crate::subcommands::{SubCmdKind, SubCommand};
use crate::utils::bat::assets::list_languages;
use crate::utils::bat::output::{OutputType, PagingMode};

pub fn fatal<T>(errmsg: T) -> !
where
    T: AsRef<str> + std::fmt::Display,
{
    #[cfg(not(test))]
    {
        eprintln!("{errmsg}");
        // As in Config::error_exit_code: use 2 for error
        // because diff uses 0 and 1 for non-error.
        process::exit(2);
    }
    #[cfg(test)]
    panic!("{}\n", errmsg);
}

pub mod errors {
    pub use anyhow::{anyhow, Context, Error, Result};
}

#[cfg(not(tarpaulin_include))]
fn main() -> std::io::Result<()> {
    #[cfg(feature = "tui")]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| subcommands::gitu::is_tui(&arg))
    {
        process::exit(subcommands::gitu::main(std::env::args_os().skip(2)));
    }
    // `delta` typed alone in a git repository opens the TUI's status screen. With input piped to it,
    // or outside a git repository, it is the plain renderer, as always.
    #[cfg(feature = "tui")]
    if std::env::args_os().len() == 1
        && io::stdin().is_terminal()
        && git2::Repository::open_from_env().is_ok()
    {
        process::exit(subcommands::gitu::main(std::iter::empty()));
    }
    #[cfg(feature = "tui")]
    if let Some(message) = subcommands::gitu::misplaced_tui(std::env::args_os()) {
        eprintln!("{message}");
        process::exit(2);
    }
    git_config::init();

    // Do this first because both parsing all the input in `run_app()` and
    // listing all processes takes about 50ms on Linux.
    // It also improves the chance that the calling process is still around when
    // input is piped into delta (e.g. `git show  --word-diff=color | delta`).
    // `--input-from` gives the calling process, so none is looked for.
    if !std::env::args_os().any(|arg| {
        arg.to_str()
            .is_some_and(|arg| arg == "--input-from" || arg.starts_with("--input-from="))
    }) {
        utils::process::start_determining_calling_process_in_thread();
    }

    // Ignore ctrl-c (SIGINT) to avoid leaving an orphaned pager process.
    // See https://github.com/dandavison/delta/issues/681
    ctrlc::set_handler(|| {})
        .unwrap_or_else(|err| eprintln!("Failed to set ctrl-c handler: {err}"));
    let exit_code = run_app(std::env::args_os().collect::<Vec<_>>(), None)?;
    // when you call process::exit, no drop impls are called, so we want to do it only once, here
    process::exit(exit_code);
}

#[cfg(not(tarpaulin_include))]
// An Ok result contains the desired process exit code. Note that 1 is used to
// report that two files differ when delta is called with two positional
// arguments and without standard input; 2 is used to report a real problem.
pub fn run_app(
    args: Vec<OsString>,
    capture_output: Option<&mut Cursor<Vec<u8>>>,
) -> std::io::Result<i32> {
    let env = env::DeltaEnv::init();
    let assets = utils::bat::assets::load_highlighting_assets();
    let (call, opt) = cli::Opt::from_args_and_git_config(args, &env, assets);

    if let Call::Version(msg) = call {
        writeln!(std::io::stdout(), "{}", msg.trim_end())?;
        return Ok(0);
    } else if let Call::Help(msg) = call {
        OutputType::oneshot_write(msg)?;
        return Ok(0);
    } else if let Call::SubCommand(_, cmd) = &call {
        // Set before creating the Config, which already asks for the calling process
        // (not required for Call::DeltaDiff)
        utils::process::set_calling_process(
            &cmd.args
                .iter()
                .map(|arg| OsStr::to_string_lossy(arg).to_string())
                .collect::<Vec<_>>(),
        );
    }
    let opt = opt.unwrap_or_else(|| delta_unreachable("Opt is set"));
    match (&opt.input_from, &call) {
        (Some(_), Call::SubCommand(..)) => {
            fatal("--input-from can't be given with a command for delta to run.")
        }
        // Set before creating the Config, which asks for the calling process.
        (Some(command), _) => match shell_words::split(command) {
            Ok(args) if !args.is_empty() => {
                utils::process::set_calling_process_from_command_line(&args)
            }
            Ok(_) => fatal("--input-from was given no command."),
            Err(err) => fatal(format!(
                "Couldn't read --input-from's command {command}: {err}"
            )),
        },
        // main() does not start it if an argument looked like `--input-from`.
        #[cfg(not(test))]
        (None, _) => utils::process::start_determining_calling_process_in_thread(),
        #[cfg(test)]
        (None, _) => {}
    }

    #[cfg(feature = "tui")]
    if opt.agent_instructions {
        // FIXME: revert this. delta-gitu 0.1.27 does not have --agent-instructions, so until delta
        // depends on one that does, delta --agent-instructions prints nothing and exits 0 instead
        // of failing.
        if !subcommands::gitu::has_agent_instructions() {
            return Ok(0);
        }
        return Ok(subcommands::gitu::main([OsString::from(
            "--agent-instructions",
        )]));
    }

    let subcommand_result = if let Some(shell) = opt.generate_completion {
        Some(subcommands::generate_completion::generate_completion_file(
            shell,
        ))
    } else if opt.list_languages {
        Some(list_languages())
    } else if opt.list_syntax_themes {
        Some(subcommands::list_syntax_themes::list_syntax_themes())
    } else if opt.show_syntax_themes {
        Some(subcommands::show_syntax_themes::show_syntax_themes())
    } else if opt.show_themes {
        Some(subcommands::show_themes::show_themes(
            opt.dark,
            opt.light,
            opt.computed.color_mode,
        ))
    } else if opt.show_colors {
        Some(subcommands::show_colors::show_colors())
    } else if opt.parse_ansi {
        Some(subcommands::parse_ansi::parse_ansi())
    } else {
        None
    };
    if let Some(result) = subcommand_result {
        if let Err(error) = result {
            match error.kind() {
                ErrorKind::BrokenPipe => {}
                _ => fatal(format!("{error}")),
            }
        }
        return Ok(0);
    };

    if opt.show_config {
        let stdout = io::stdout();
        let mut stdout = stdout.lock();
        subcommands::show_config::show_config(opt, &mut stdout)?;
        return Ok(0);
    }
    // On unless the features turn it off.
    let render_markdown_feature = !opt.computed.features_kept_out.contains("render-markdown");
    let color_mode = opt.computed.color_mode;
    let config = config::Config::from(opt);

    enum RunAction {
        Cat(subcommands::cat::CatArgs),
        File(io::BufReader<std::fs::File>),
        Stdin,
        SubCommand(SubCommand),
    }

    // Build the diff command or open the input file before spawning the pager so errors
    // (e.g. missing file, directory, broken symlinks, invalid --diff-args, or no input) exit immediately
    // without opening an empty pager.
    let action = match call {
        Call::Cat(_, cat_args) => RunAction::Cat(cat_args),
        // Not paged: its output is a pipeline's input, as at the end of a delta tui pipeline app's line.
        #[cfg(feature = "tui")]
        Call::Filter(_, filter_args) => {
            return Ok(subcommands::filter::run(
                &filter_args,
                config.error_exit_code,
            ))
        }
        Call::DeltaFile(_, path) => {
            let file = match std::fs::File::open(&path) {
                Ok(file) => file,
                Err(err) => {
                    eprintln!("{}: {err}", path.display());
                    return Ok(config.error_exit_code);
                }
            };
            if file.metadata().is_ok_and(|m| m.is_dir()) {
                eprintln!("{}: Is a directory", path.display());
                return Ok(config.error_exit_code);
            }
            RunAction::File(io::BufReader::new(file))
        }
        Call::DeltaDiff(_, minus, plus) => {
            match subcommands::diff::build_diff_cmd(&minus, &plus, &config) {
                Err(code) => return Ok(code),
                Ok(val) => RunAction::SubCommand(val),
            }
        }
        Call::SubCommand(_, subcmd) => RunAction::SubCommand(subcmd),
        Call::Delta(_) => {
            if io::stdin().is_terminal() {
                eprintln!(
                    "\
                        To use delta you should normally be in a git repo, or pipe some input to it. \
                        See https://github.com/dandavison/delta#get-started. \
                        You can also use `delta cat`, or diff two files: `delta file_A file_B`."
                );
                return Ok(config.error_exit_code);
            }
            RunAction::Stdin
        }
        Call::Help(_) | Call::Version(_) => delta_unreachable("handled earlier"),
    };

    // The following block structure is because of `writer` and related lifetimes:
    let pager_cfg = (&config).into();
    let paging_mode = if capture_output.is_some() {
        PagingMode::Capture
    } else {
        config.paging_mode
    };
    let mut output_type =
        OutputType::from_mode(&env, paging_mode, config.pager.clone(), &pager_cfg).unwrap();
    let mut writer: &mut dyn Write = if paging_mode == PagingMode::Capture {
        &mut capture_output.unwrap()
    } else {
        output_type.handle().unwrap()
    };

    let subcmd = match action {
        RunAction::Cat(cat_args) => {
            return match subcommands::cat::run(
                &cat_args,
                &config,
                cat_args.render_markdown.unwrap_or(render_markdown_feature),
                color_mode,
                writer,
            ) {
                Ok(code) => Ok(code),
                Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(0),
                Err(error) => {
                    eprintln!("{error}");
                    Ok(config.error_exit_code)
                }
            };
        }
        RunAction::File(reader) => {
            let res = delta(reader, &mut writer, &config);
            if let Err(error) = res {
                match error.kind() {
                    ErrorKind::BrokenPipe => return Ok(0),
                    _ => {
                        eprintln!("{error}");
                        return Ok(config.error_exit_code);
                    }
                }
            }
            return Ok(0);
        }
        RunAction::Stdin => SubCommand::none(),
        RunAction::SubCommand(subcmd) => subcmd,
    };

    if subcmd.is_none() {
        // Default delta run: read input from stdin, write to stdout or pager (pager started already^).

        let res = delta(io::stdin().lock(), &mut writer, &config);

        if let Err(error) = res {
            match error.kind() {
                ErrorKind::BrokenPipe => return Ok(0),
                _ => {
                    eprintln!("{error}");
                    return Ok(config.error_exit_code);
                }
            }
        }

        Ok(0)
    } else {
        // First start a subcommand, and pipe input from it to delta(). Also handle
        // subcommand exit code and stderr (maybe truncate it, e.g. for git and diff logic).

        let (subcmd_bin, subcmd_args) = subcmd.args.split_first().unwrap();
        let subcmd_kind = subcmd.kind; // for easier {} formatting

        let subcmd_bin_path = match grep_cli::resolve_binary(std::path::PathBuf::from(subcmd_bin)) {
            Ok(path) => path,
            Err(err) => {
                eprintln!("Failed to resolve command {subcmd_bin:?}: {err}");
                return Ok(config.error_exit_code);
            }
        };

        let cmd = Command::new(subcmd_bin)
            .args(subcmd_args.iter())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();

        if let Err(err) = cmd {
            eprintln!("Failed to execute the command {subcmd_bin:?}: {err}");
            return Ok(config.error_exit_code);
        }
        let cmd = cmd.unwrap();
        let (subcmd_status, stderr_lines) =
            match run_piped_subcommand(cmd, &subcmd_kind, &mut writer, &config) {
                SubCmdOutcome::EarlyExit(code) => return Ok(code),
                SubCmdOutcome::Finished {
                    status,
                    stderr_lines,
                } => (status, stderr_lines),
            };

        let mut stderr_lines = stderr_lines.into_iter();
        if let Some(line1) = stderr_lines.next() {
            // prefix the first error line with the called subcommand
            eprintln!(
                "{}: {}",
                subcmd_kind,
                line1.unwrap_or("<delta: could not parse stderr line>".into())
            );
        }

        // On `git diff` unknown option error: stop after printing the first line above (which is
        // an error message), because the entire --help text follows.
        if !(subcmd_status == 129
            && matches!(subcmd_kind, SubCmdKind::GitDiff | SubCmdKind::Git(_)))
        {
            for line in stderr_lines {
                eprintln!(
                    "{}",
                    line.unwrap_or("<delta: could not parse stderr line>".into())
                );
            }
        }

        if matches!(subcmd_kind, SubCmdKind::GitDiff | SubCmdKind::Diff) && subcmd_status >= 2 {
            eprintln!(
                "{subcmd_kind:?} process failed with exit status {subcmd_status}. Command was: {}",
                format_args!(
                    "{} {}",
                    subcmd_bin_path.display(),
                    shell_words::join(
                        subcmd_args
                            .iter()
                            .map(|arg0: &OsString| std::ffi::OsStr::to_string_lossy(arg0))
                    ),
                )
            );
        }

        Ok(subcmd_status)
    }

    // `output_type` drop impl runs here
}

enum SubCmdOutcome {
    EarlyExit(i32),
    Finished {
        status: i32,
        stderr_lines: Vec<io::Result<String>>,
    },
}

fn run_piped_subcommand(
    mut cmd: process::Child,
    subcmd_kind: &SubCmdKind,
    writer: &mut dyn Write,
    config: &config::Config,
) -> SubCmdOutcome {
    let cmd_stdout = cmd
        .stdout
        .take()
        .unwrap_or_else(|| panic!("Failed to open stdout"));
    let cmd_stderr = cmd
        .stderr
        .take()
        .unwrap_or_else(|| panic!("Failed to open stderr"));
    // Drain stderr concurrently while reading stdout so a child that fills the
    // OS stderr pipe buffer before closing stdout cannot deadlock.
    let stderr_handle = std::thread::spawn(move || {
        io::BufReader::new(cmd_stderr)
            .lines()
            .collect::<Vec<io::Result<String>>>()
    });
    let cmd_stdout_buf = io::BufReader::new(cmd_stdout);

    let res = delta(cmd_stdout_buf, writer, config);

    if let Err(error) = res {
        let _ = cmd.wait(); // for clippy::zombie_processes
        let _ = stderr_handle.join();
        return match error.kind() {
            ErrorKind::BrokenPipe => SubCmdOutcome::EarlyExit(0),
            _ => {
                eprintln!("{error}");
                SubCmdOutcome::EarlyExit(config.error_exit_code)
            }
        };
    }

    let status = cmd
        .wait()
        .unwrap_or_else(|_| {
            delta_unreachable(&format!("{subcmd_kind:?} process not running."));
        })
        .code()
        .unwrap_or_else(|| {
            eprintln!("delta: {subcmd_kind:?} process terminated without exit status.");
            config.error_exit_code
        });

    let stderr_lines = stderr_handle.join().unwrap_or_default();

    SubCmdOutcome::Finished {
        status,
        stderr_lines,
    }
}

#[cfg(test)]
mod main_tests {
    use super::*;
    use crate::tests::integration_test_utils::DeltaTest;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("delta-single-file-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn test_single_file_arg_displays_diff() {
        let patch = "\
diff --git a/foo.txt b/foo.txt
index 1234567..89abcdef 100644
--- a/foo.txt
+++ b/foo.txt
@@ -1 +1 @@
-old
+new
";
        let dir = TempDir::new();
        let patch_path = dir.0.join("test.patch");
        std::fs::write(&patch_path, patch).unwrap();

        let mut writer = Cursor::new(vec![]);
        let exit_code = run_app(
            vec![
                OsString::from("--no-gitconfig"),
                OsString::from("--true-color=always"),
                OsString::from("--width=80"),
                patch_path.as_os_str().to_os_string(),
            ],
            Some(&mut writer),
        )
        .unwrap();
        assert_eq!(exit_code, 0);

        let expected = DeltaTest::with_args(&["--true-color=always", "--width=80"])
            .with_input(patch)
            .raw_output;
        let actual = String::from_utf8(writer.into_inner()).unwrap();
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_single_file_arg_missing_file_returns_error() {
        let dir = TempDir::new();
        let missing = dir.0.join("does-not-exist.patch");

        let mut writer = Cursor::new(vec![]);
        let exit_code = run_app(
            vec![
                OsString::from("--no-gitconfig"),
                missing.as_os_str().to_os_string(),
            ],
            Some(&mut writer),
        )
        .unwrap();
        assert_eq!(exit_code, 2);
    }

    #[test]
    fn test_single_file_arg_directory_returns_error() {
        let dir = TempDir::new();

        let mut writer = Cursor::new(vec![]);
        let exit_code = run_app(
            vec![
                OsString::from("--no-gitconfig"),
                dir.0.as_os_str().to_os_string(),
            ],
            Some(&mut writer),
        )
        .unwrap();
        assert_eq!(exit_code, 2);
    }

    #[cfg(windows)]
    #[test]
    fn stderr_flood_helper() {
        if std::env::var_os("DELTA_TEST_STDERR_FLOOD").is_none() {
            return;
        }
        let mut err = io::stderr().lock();
        let line = "w".repeat(1024);
        for _ in 0..256 {
            writeln!(err, "{line}").unwrap();
        }
        err.flush().unwrap();
        let mut out = io::stdout().lock();
        writeln!(
            out,
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-old\n+new"
        )
        .unwrap();
        out.flush().unwrap();
    }

    #[test]
    fn test_subcommand_large_stderr_does_not_deadlock() {
        #[cfg(unix)]
        let child = Command::new("sh")
            .args([
                "-c",
                "line='wwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwwww'; \
                 line=\"$line$line$line$line$line$line$line$line$line$line$line$line$line$line$line$line\"; \
                 i=0; while [ $i -lt 256 ]; do printf '%s\\n' \"$line\" >&2; i=$((i + 1)); done; \
                 printf 'diff --git a/f b/f\\n--- a/f\\n+++ b/f\\n@@ -1 +1 @@\\n-old\\n+new\\n'",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        #[cfg(windows)]
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "main_tests::stderr_flood_helper", "--nocapture"])
            .env("DELTA_TEST_STDERR_FLOOD", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let child_id = child.id();

        let (tx, rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut writer = Cursor::new(vec![]);
            let cfg = crate::tests::integration_test_utils::make_config_from_args(&[
                "--true-color=always",
                "--width=80",
            ]);
            let outcome = run_piped_subcommand(child, &SubCmdKind::Diff, &mut writer, &cfg);
            let _ = tx.send((outcome, writer.into_inner()));
        });

        match rx.recv_timeout(std::time::Duration::from_secs(15)) {
            Ok((
                SubCmdOutcome::Finished {
                    status,
                    stderr_lines,
                },
                out_bytes,
            )) => {
                handle.join().unwrap();
                assert_eq!(status, 0);
                assert!(
                    stderr_lines.len() >= 256,
                    "expected >=256 stderr lines, got {}",
                    stderr_lines.len()
                );
                let out_str = String::from_utf8(out_bytes).unwrap();
                assert!(
                    out_str.contains("new"),
                    "expected diff output, got: {}",
                    out_str
                );
            }
            Ok((SubCmdOutcome::EarlyExit(code), _)) => {
                panic!("unexpected early exit with code {}", code);
            }
            Err(_) => {
                // Clean up deadlocked child before failing the test.
                #[cfg(windows)]
                let _ = Command::new("taskkill")
                    .args(["/PID", &child_id.to_string(), "/F"])
                    .output();
                #[cfg(unix)]
                let _ = Command::new("kill")
                    .args(["-9", &child_id.to_string()])
                    .output();
                let _ = handle.join();
                panic!("run_piped_subcommand deadlocked when child wrote >256KB to stderr");
            }
        }
    }
}
