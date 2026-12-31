//! `delta tui`: gitu, an interactive git client and pager, with delta as its
//! renderer. `delta --tui` and `delta --gitu`, as delta 0.22.0 ran it, still do.

use std::ffi::OsString;
use std::sync::Arc;
use std::{backtrace::Backtrace, env, panic};

use ::delta_tui::cli::Args;
use ::delta_tui::config::{
    self, ColorMode, Config, EnabledFeatures, MarkdownRenderer, MarkdownSubject, RendererGitConfig,
    RendererOptions, RendererSideBySide,
};
use ::delta_tui::{error::Error, term, Res};
use clap::CommandFactory;

use crate::git_config::GitConfig;

const ABOUT: &str = "An interactive git client and pager, with delta as its renderer.

Based on gitu by altsem (https://github.com/altsem/gitu), a git client inspired \
by Magit, embedded via the delta-tui crate (https://github.com/dandavison/delta-tui).";

/// Where delta's own options go, for a user who gave them to `delta tui`.
const DELTA_OPTIONS_GO_IN_GIT_CONFIG: &str = "delta's own options cannot be given with delta tui. \
Set them in git config's [delta] section, or turn delta features on and off in the TUI with S, L and H.";

/// Run gitu with `args`, which start after `tui`, `--tui` or `--gitu`,
/// returning the exit code.
pub fn main(args: impl IntoIterator<Item = OsString>) -> i32 {
    let args = match parse(args) {
        Ok(args) => args,
        Err(err) => {
            let message = error_message(&err);
            if err.use_stderr() {
                eprint!("{message}");
            } else {
                print!("{message}");
            }
            return err.exit_code();
        }
    };
    match run(&args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("Error: {err}");
            2
        }
    }
}

/// Whether this delta-tui has `--agent-instructions`.
pub fn has_agent_instructions() -> bool {
    Args::command()
        .get_arguments()
        .any(|arg| arg.get_long() == Some("agent-instructions"))
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, clap::Error> {
    ::delta_tui::cli::try_parse_with(
        Args::command()
            .name("delta tui")
            .bin_name("delta tui")
            .about(ABOUT),
        std::iter::once("delta tui".into()).chain(args),
    )
}

/// What clap says of `err`, and, for an argument gitu does not take, where
/// delta's options go: that argument is most likely one of them.
fn error_message(err: &clap::Error) -> String {
    let mut message = err.render().to_string();
    if err.kind() == clap::error::ErrorKind::UnknownArgument {
        message.push_str(&format!("\n{DELTA_OPTIONS_GO_IN_GIT_CONFIG}\n"));
    }
    message
}

/// What to tell a user whose `--tui` is not delta's first argument (`args`
/// include the program), where delta would take it as one of its own options
/// and go on to read a diff that is not coming.
pub fn misplaced_tui(args: impl IntoIterator<Item = OsString>) -> Option<String> {
    let mut args = args.into_iter().skip(1);
    if args.next().is_some_and(|arg| arg == "--" || is_tui(&arg)) {
        return None;
    }
    args.take_while(|arg| arg != "--").any(|arg| is_tui_option(&arg)).then(|| {
        format!("To run the TUI, tui must be delta's first argument, as in `delta tui`. {DELTA_OPTIONS_GO_IN_GIT_CONFIG}")
    })
}

/// Whether `arg`, as delta's first argument, runs the TUI: `tui`, as `git` and
/// `rg` run those programs, or `--tui`, or its alias `--gitu`.
pub fn is_tui(arg: &OsString) -> bool {
    arg == "tui" || is_tui_option(arg)
}

/// Whether `arg` is `--tui` or its alias `--gitu`, which delta would take as one
/// of its own options anywhere but first.
fn is_tui_option(arg: &OsString) -> bool {
    arg == "--tui" || arg == "--gitu"
}

fn run(args: &Args) -> Res<i32> {
    if args.version {
        println!("delta {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    // A search command that is not to open a pipeline app, as `rg` aliased to `delta tui rg` with its
    // output redirected, runs as it is before anything else.
    if let Some(result) = ::delta_tui::pass_through(args) {
        return result;
    }
    if args.log {
        simple_logging::log_to_file(::delta_tui::LOG_FILE_NAME, log::LevelFilter::Debug)
            .map_err(Error::OpenLogFile)?;
    }

    let mut config = config::init_config(args.config.clone())?;
    let delta = env::current_exe().map_err(Error::Term)?;
    use_delta_as_renderer(&mut config, &delta.to_string_lossy());
    let env = crate::env::DeltaEnv::init();
    let opt = delta_options(&env, GitConfig::try_create(&env));
    tell_gitu_about_delta(&mut config, &opt);
    // The deltas gitu runs, and in-process option helpers that run while gitu owns the terminal,
    // must not ask the terminal its background.
    if let Some(mode) = crate::options::theme::terminal_color_mode_for_child_deltas(&opt) {
        env::set_var(crate::env::DELTA_TERMINAL_COLOR_MODE, mode);
    }
    let config = Arc::new(config);

    panic::set_hook(Box::new(move |panic_info| {
        if let Err(err) = term::backend().reset_term() {
            eprintln!("Error: {err}");
        }
        eprintln!("{panic_info}");
        eprintln!("trace: \n{}", Backtrace::force_capture());
    }));

    ::delta_tui::run(config, args, &mut term::backend())
}

/// Make gitu render diffs with this delta executable, whatever gitu's own config
/// says about the diff renderer, so that host and renderer agree on the protocol
/// version and nothing has to be on `PATH`.
fn use_delta_as_renderer(config: &mut Config, delta: &str) {
    let diff = &mut config.general.diff_renderer;
    diff.command = vec![delta.into()];
    diff.cat_command = vec![
        delta.into(),
        "--paging=never".into(),
        "cat".into(),
        "--color=always".into(),
    ];
    diff.grep_command = vec![
        delta.into(),
        "--paging=never".into(),
        "--grep-output-type=classic".into(),
    ];
}

/// Tell gitu what delta does with the user's config: the mode it renders in, so
/// gitu can offer the themes for that mode first, how to ask which features the
/// user's config enables, so gitu can show them as on and turn them off, how
/// delta opens git config, so that gitu offers themes delta can find, and how to
/// ask what the user's config sets options gitu draws with to, such as
/// `comment-style`, so they are set as delta's own are, and how to ask whether
/// delta draws side by side at a width, so that gitu lays out difftastic's view
/// as delta draws it.
fn tell_gitu_about_delta(config: &mut Config, opt: &crate::cli::Opt) {
    let renderer = &mut config.general.diff_renderer;
    renderer.color_mode = Some(color_mode(opt));
    renderer.enabled_features = EnabledFeatures::new(|dir| {
        let env = crate::env::DeltaEnv {
            current_dir: Some(dir.to_path_buf()),
            ..crate::env::DeltaEnv::init()
        };
        enabled_features(&env, GitConfig::try_create(&env))
    });
    renderer.cat_enabled_features = EnabledFeatures::new(|dir| {
        let env = crate::env::DeltaEnv {
            current_dir: Some(dir.to_path_buf()),
            ..crate::env::DeltaEnv::init()
        };
        cat_enabled_features(&env, GitConfig::try_create(&env))
    });
    renderer.git_config = RendererGitConfig::new(|dir| crate::git_config::open(Some(dir)).1);
    renderer.options = RendererOptions::new(
        |dir, features, names| {
            let env = options_env(dir, features);
            option_values(&env, GitConfig::try_create(&env), names)
        },
        |dir, features, names| {
            let env = options_env(dir, features);
            option_lists(&env, GitConfig::try_create(&env), names)
        },
    );
    renderer.side_by_side = RendererSideBySide::new(|dir, features, columns| {
        let env = crate::env::DeltaEnv {
            columns: Some(columns.to_string()),
            ..options_env(dir, features)
        };
        draws_side_by_side(&env, GitConfig::try_create(&env))
    });
    // Read the user's config again on each render, so that markdown follows a change to it made
    // during the session, such as switching between light and dark.
    config.general.markdown_renderer =
        MarkdownRenderer::new(|dir, features, input, width, file_path, subject| {
            let Some(dir) = dir else {
                return Err("markdown was rendered before gitu resolved its config".to_owned());
            };
            let env = options_env(dir, features);
            render_markdown(
                input,
                width,
                file_path,
                markdown_options(&env, GitConfig::try_create(&env), subject),
                subject,
            )
        });
}

/// delta's options for drawing markdown, `subject`: those of `delta cat` for a file shown whole.
fn markdown_options(
    env: &crate::env::DeltaEnv,
    git_config: Option<GitConfig>,
    subject: MarkdownSubject,
) -> crate::cli::Opt {
    match subject {
        MarkdownSubject::File => {
            crate::cli::Opt::from_iter_and_git_config_for_cat(env, ["delta"], git_config)
        }
        MarkdownSubject::AddedFile | MarkdownSubject::Comment => delta_options(env, git_config),
    }
}

/// Render raw markdown, `subject`, in-process using `pulldown-cmark-mdcat` with OSC 1717 V1
/// source-line metadata, with the syntax set, syntax theme, and light/dark mode of delta's options
/// `opt`. A file, but not a comment, has line numbers if `opt` turns them on.
fn render_markdown(
    input: &str,
    width: usize,
    file_path: &str,
    opt: crate::cli::Opt,
    subject: MarkdownSubject,
) -> Result<String, String> {
    use pulldown_cmark::{Options, Parser};
    use pulldown_cmark_mdcat::resources::NoopResourceHandler;
    use pulldown_cmark_mdcat::terminal::{TerminalProgram, TerminalSize};
    use pulldown_cmark_mdcat::{CodeBlockWidth, Environment, HeadingRules, Settings, Theme};

    let options = Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS;
    let mode = color_mode(&opt);
    let line_numbers = opt.line_numbers && subject != MarkdownSubject::Comment;
    let header_width = width;
    let width = if line_numbers {
        width.saturating_sub(crate::subcommands::cat::LINE_NUMBER_GUTTER_WIDTH)
    } else {
        width
    };
    let parser = Parser::new_ext(input, options);
    let settings = Settings {
        terminal_capabilities: TerminalProgram::Ansi.capabilities(),
        terminal_size: TerminalSize {
            columns: std::convert::TryFrom::try_from(width).unwrap_or(u16::MAX),
            ..TerminalSize::default()
        },
        syntax_set: &opt.computed.syntax_set,
        syntax_theme: opt.computed.syntax_theme.clone().unwrap_or_default(),
        theme: if matches!(mode, ColorMode::Light) {
            Theme::light()
        } else {
            Theme::dark()
        },
        heading_rules: HeadingRules::default(),
        code_block_width: CodeBlockWidth::Variable,
        tab_width: 8,
        hard_breaks: true,
    };
    let base_dir = env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let md_env = Environment::for_local_directory(&base_dir)
        .map_err(|e| format!("markdown renderer environment error: {e}"))?;
    let mut out = Vec::new();
    pulldown_cmark_mdcat::push_tty_with_line_metadata(
        &settings,
        &md_env,
        &NoopResourceHandler,
        &mut out,
        input,
        file_path,
        parser.into_offset_iter(),
    )
    .map_err(|e| format!("markdown renderer error: {e}"))?;
    let rendered =
        String::from_utf8(out).map_err(|e| format!("markdown renderer UTF-8 error: {e}"))?;
    let styles = crate::parse_styles::parse_styles(&opt);
    let rendered = if line_numbers {
        with_line_numbers(&rendered, &styles)
    } else {
        rendered
    };
    let file_style = styles["file-style"];
    if subject != MarkdownSubject::File || file_style.is_omitted {
        return Ok(rendered);
    }
    // A file shown whole has the header `delta cat` draws, after the handshake row.
    let mut header = Vec::new();
    crate::subcommands::cat::write_styled_file_header(
        file_path,
        file_path,
        file_style,
        &crate::cli::Width::Fixed(header_width),
        true,
        Some(&crate::features::diff_line_metadata::DiffLineMetadata::v1()),
        &mut header,
    )
    .map_err(|e| format!("markdown renderer error: {e}"))?;
    let header =
        String::from_utf8(header).map_err(|e| format!("markdown renderer UTF-8 error: {e}"))?;
    let (handshake, body) = rendered
        .split_once('\n')
        .ok_or("the markdown renderer wrote no handshake row")?;
    Ok(format!("{handshake}\n{header}{body}"))
}

/// `rendered`, markdown drawn with OSC 1717 records, with a line-number gutter, as `delta cat`
/// draws one, after each row's record: the number of the row's source line on the first row of
/// that line, and no number on the rows after it or on a row with no record, such as a blank row.
/// The handshake row is left as it is.
fn with_line_numbers(
    rendered: &str,
    styles: &std::collections::HashMap<String, crate::style::Style>,
) -> String {
    const HANDSHAKE: &str = "\x1b]1717;1\x1b\\";
    const RECORD: &str = "\x1b]1717;1;c;";
    const END: &str = "\x1b\\";
    let gutter = |number: Option<usize>| {
        let number = number.map_or_else(|| " ".repeat(4), |n| format!("{n:>4}"));
        crate::subcommands::cat::line_number_gutter(
            &styles["line-numbers-zero-style"].paint(number).to_string(),
            styles["line-numbers-right-style"],
        )
    };
    let mut out = String::with_capacity(rendered.len());
    let mut previous = None;
    for row in rendered.split_inclusive('\n') {
        if row.trim_end_matches('\n') == HANDSHAKE {
            out.push_str(row);
            continue;
        }
        let record = row.strip_prefix(RECORD).and_then(|rest| {
            let line = rest.split(';').next()?.parse::<usize>().ok()?;
            let end = RECORD.len() + rest.find(END)? + END.len();
            Some((line, end))
        });
        match record {
            Some((line, end)) => {
                let number = (previous != Some(line)).then_some(line);
                previous = Some(line);
                out.push_str(&row[..end]);
                out.push_str(&gutter(number));
                out.push_str(&row[end..]);
            }
            None => {
                out.push_str(&gutter(None));
                out.push_str(row);
            }
        }
    }
    out
}

/// Whether delta draws side by side in `env`, whose `COLUMNS` is the width it draws at: a
/// minimum width such as `side-by-side = 120` must be met.
fn draws_side_by_side(env: &crate::env::DeltaEnv, git_config: Option<GitConfig>) -> bool {
    crate::cli::Opt::from_iter_and_git_config(env, ["delta"], git_config)
        .computed
        .side_by_side
}

/// delta's environment in `dir`, with `features` in force as `DELTA_FEATURES` gives them.
fn options_env(dir: &std::path::Path, features: Option<&str>) -> crate::env::DeltaEnv {
    let env = crate::env::DeltaEnv::init();
    crate::env::DeltaEnv {
        current_dir: Some(dir.to_path_buf()),
        // gitu sets DELTA_FEATURES for the deltas it runs only when it turns features on
        // or off; otherwise they take it from the environment, as this does.
        features: features.map(String::from).or(env.features),
        ..env
    }
}

/// The features that `git_config`, as it is now, enables, by delta's name: those it names, not
/// those a builtin feature brings in as its defaults. gitu asks this
/// during the session, so the user's git config is read again each time. A feature
/// enabled with a minimum width, such as side-by-side = 140, counts whatever the
/// terminal's width: the user's rule decides whether it is in effect.
fn enabled_features(env: &crate::env::DeltaEnv, git_config: Option<GitConfig>) -> Vec<String> {
    enabled_features_for_mode(env, git_config, false)
}

fn cat_enabled_features(env: &crate::env::DeltaEnv, git_config: Option<GitConfig>) -> Vec<String> {
    enabled_features_for_mode(env, git_config, true)
}

fn enabled_features_for_mode(
    env: &crate::env::DeltaEnv,
    git_config: Option<GitConfig>,
    is_cat: bool,
) -> Vec<String> {
    let env = crate::env::DeltaEnv {
        // Wider than any minimum width a config gives, so that every one is met. delta only
        // settles its options here; nothing is rendered at this width.
        columns: Some(u32::MAX.to_string()),
        ..env.clone()
    };
    let opt = if is_cat {
        crate::cli::Opt::from_iter_and_git_config_for_cat(&env, ["delta"], git_config)
    } else {
        crate::cli::Opt::from_iter_and_git_config(&env, ["delta"], git_config)
    };
    // What a builtin feature brings in as a default, such as side-by-side's line numbers, is not
    // enabled by the user's config.
    opt.features
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .filter(|feature| opt.computed.features_named_by_user.contains(*feature))
        .map(String::from)
        .collect()
}

/// What `git_config` sets each of `names` to, as delta takes its own options from git config
/// and the features in force, with `env`'s features (`DELTA_FEATURES`) in force too: `None` for
/// one not set. The names are of options gitu draws with and delta does not use, such as
/// `comment-style`; delta reads nothing but these values for them.
fn option_values(
    env: &crate::env::DeltaEnv,
    git_config: Option<GitConfig>,
    names: &[&str],
) -> Vec<Option<String>> {
    let mut opt = crate::cli::Opt::from_iter_and_git_config(env, ["delta"], git_config);
    let mut git_config = opt.git_config.take();
    let builtin_features = crate::features::make_builtin_features();
    names
        .iter()
        .map(|name| {
            crate::options::get::get_option_value::<String>(
                name,
                &builtin_features,
                &opt,
                &mut git_config,
            )
        })
        .collect()
}

/// The items `git_config` gives each of `names`, a list gitu takes from delta's config such as
/// `command`, lowest precedence first: those of each feature in force in turn, those
/// `DELTA_FEATURES` or the command line turns on after those git config does, then those of
/// `[delta]`. This is the order in which delta takes its own options, but simpler: it does not
/// give a builtin feature's section, such as `[delta "side-by-side"]`, precedence over other
/// features, as delta does for a single value.
fn option_lists(
    env: &crate::env::DeltaEnv,
    git_config: Option<GitConfig>,
    names: &[&str],
) -> Vec<Vec<String>> {
    let mut opt = crate::cli::Opt::from_iter_and_git_config(env, ["delta"], git_config);
    let Some(git_config) = opt.git_config.take() else {
        return vec![vec![]; names.len()];
    };
    let features: Vec<&str> = opt
        .features
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .collect();
    let from_command_line =
        |feature: &&&str| opt.computed.command_line_features.contains(**feature);
    let sections: Vec<String> = features
        .iter()
        .filter(|feature| !from_command_line(feature))
        .chain(features.iter().filter(from_command_line))
        .map(|feature| format!("delta.{feature}"))
        .chain(["delta".to_owned()])
        .collect();
    names
        .iter()
        .map(|name| {
            let mut items = vec![];
            for section in &sections {
                let regex = format!("^{}\\.{}$", regex::escape(section), regex::escape(name));
                git_config.for_each(&regex, |_, value| items.extend(value.map(String::from)));
            }
            items
        })
        .collect()
}

/// delta's options as `git_config` and the terminal settle them. They are settled
/// before gitu takes over the terminal, so the terminal can still be asked.
fn delta_options(env: &crate::env::DeltaEnv, git_config: Option<GitConfig>) -> crate::cli::Opt {
    crate::cli::Opt::from_iter_and_git_config(env, ["delta"], git_config)
}

/// The mode delta renders in, light or dark: from git config and, unless that
/// says, the terminal's background.
fn color_mode(opt: &crate::cli::Opt) -> ColorMode {
    match opt.computed.color_mode {
        crate::color::ColorMode::Dark => ColorMode::Dark,
        crate::color::ColorMode::Light => ColorMode::Light,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use super::*;

    const DELTA: &str = "/path to/delta";

    fn os_args(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    #[test]
    fn test_deltas_options_given_to_delta_tui_say_where_they_go() {
        let err = parse(os_args(&["--side-by-side"])).unwrap_err();
        let message = error_message(&err);
        assert!(message.contains("'--side-by-side'"), "{}", message);
        assert!(message.contains("[delta]"), "{}", message);
    }

    /// `delta tui` is `delta --tui`, as `delta git` and `delta rg` run git and rg: as delta's first
    /// argument only, so that a file named tui after another is a file to diff.
    #[test]
    fn test_tui_as_the_first_argument_is_the_tui() {
        assert!(is_tui(&"tui".into()));
        // As delta 0.22.0 ran it.
        assert!(is_tui(&"--tui".into()));
        assert!(is_tui(&"--gitu".into()));
        assert_eq!(misplaced_tui(os_args(&["delta", "tui"])), None);
        assert_eq!(misplaced_tui(os_args(&["delta", "a", "tui"])), None);
    }

    #[test]
    fn test_the_tuis_help_says_delta_tui() {
        let help = parse(os_args(&["--help"]))
            .unwrap_err()
            .render()
            .to_string();
        assert!(help.contains("Usage: delta tui"), "{}", help);
    }

    #[test]
    fn test_tui_after_other_arguments_says_it_must_come_first() {
        let message = misplaced_tui(os_args(&["delta", "--side-by-side", "--tui"])).unwrap();
        assert!(message.contains("first"), "{}", message);
        assert!(message.contains("[delta]"), "{}", message);
        assert_eq!(misplaced_tui(os_args(&["delta", "--tui"])), None);
        assert_eq!(misplaced_tui(os_args(&["delta", "a", "b"])), None);
    }

    #[test]
    fn test_tui_aliases_after_double_dash_are_file_names() {
        assert_eq!(
            misplaced_tui(os_args(&["delta", "--", "--tui", "file"])),
            None
        );
        assert_eq!(
            misplaced_tui(os_args(&["delta", "file", "--", "--gitu"])),
            None
        );
    }

    #[test]
    fn test_renderers_without_config_file() {
        let config = configure("");
        let diff = &config.general.diff_renderer;
        assert_eq!(diff.command, [DELTA]);
    }

    #[test]
    fn test_diff_renderer_is_always_this_delta() {
        let config = configure(
            r#"
            [general]
            diff_renderer.command = ["delta", "--color-only"]
            "#,
        );
        let diff = &config.general.diff_renderer;
        assert_eq!(diff.command, [DELTA]);
    }

    /// gitu is told the mode delta renders in, so that it can offer the themes
    /// for that mode first.
    #[test]
    fn test_gitu_is_told_the_mode_delta_renders_in() {
        assert_eq!(
            color_mode_with("[delta]\n    light = true\n"),
            ColorMode::Light
        );
        assert_eq!(
            color_mode_with("[delta]\n    dark = true\n"),
            ColorMode::Dark
        );
    }

    #[test]
    fn test_a_feature_in_git_config_can_set_the_mode() {
        assert_eq!(
            color_mode_with("[delta]\n    features = mine\n[delta \"mine\"]\n    light = true\n"),
            ColorMode::Light
        );
    }

    fn color_mode_with(git_config: &str) -> ColorMode {
        color_mode(&options_with(git_config))
    }

    /// gitu offers themes from the git config delta reads, so that a theme it offers is one delta
    /// can find.
    #[test]
    fn test_gitu_reads_the_git_config_delta_reads() {
        let repo = std::env::temp_dir().join(format!(
            "delta-tui-test-repo-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let git_repo = git2::Repository::init(&repo).unwrap();
        git_repo
            .config()
            .unwrap()
            .set_bool("delta.mine.dark", true)
            .unwrap();

        let mut config = configure("");
        tell_gitu_about_delta(&mut config, &options_with("[delta]\n"));
        let git_config = config.general.diff_renderer.git_config.open(&repo);
        fs::remove_dir_all(&repo).unwrap();

        let git_config = git_config
            .expect("delta says how it opens git config")
            .unwrap();
        assert_eq!(git_config.get_bool("delta.mine.dark").ok(), Some(true));
    }

    /// gitu is told whether delta draws side by side at a width, with features in force as
    /// `DELTA_FEATURES` gives them, so that difftastic's view is laid out as delta draws it.
    #[test]
    fn test_gitu_is_told_whether_delta_draws_side_by_side_at_a_width() {
        let cases = [
            ("[delta]\n    side-by-side = 120\n", None, 119, false),
            ("[delta]\n    side-by-side = 120\n", None, 120, true),
            (
                "[delta]\n    side-by-side = 120\n",
                Some("-side-by-side"),
                200,
                false,
            ),
            ("[delta]\n", Some("+side-by-side"), 80, true),
            ("[delta]\n", None, 200, false),
        ];
        for (git_config, features, columns, expected) in cases {
            assert_eq!(
                side_by_side_with(git_config, features, columns),
                expected,
                "{git_config:?} {features:?} {columns}"
            );
        }
    }

    /// Whether gitu is told delta draws side by side with `git_config` and `features` in force as
    /// `DELTA_FEATURES` gives them, at a width of `columns`.
    fn side_by_side_with(git_config: &str, features: Option<&str>, columns: usize) -> bool {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-side-by-side-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        let env = crate::env::DeltaEnv {
            features: features.map(String::from),
            columns: Some(columns.to_string()),
            ..crate::env::DeltaEnv::default()
        };
        let git_config = crate::tests::integration_test_utils::make_git_config(
            &env,
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let side_by_side = draws_side_by_side(&env, Some(git_config));
        fs::remove_file(path).unwrap();
        side_by_side
    }

    /// gitu is told the features the user's config enables, so that it shows them
    /// as on and turns them off when toggled.
    #[test]
    fn test_gitu_is_told_the_features_delta_uses() {
        let in_force = enabled_with(
            "[delta]\n    side-by-side = true\n    features = mine\n[delta \"mine\"]\n    navigate = true\n",
        );
        for feature in ["side-by-side", "mine", "navigate"] {
            assert!(
                in_force.iter().any(|f| f == feature),
                "{}: {:?}",
                feature,
                in_force
            );
        }
        // side-by-side brings in line numbers as one of its defaults: the user's config does not
        // enable them.
        for feature in ["line-numbers", "keep-plus-minus-markers"] {
            assert!(
                !in_force.iter().any(|f| f == feature),
                "{}: {:?}",
                feature,
                in_force
            );
        }
    }

    /// A key toggles a feature between enabled and disabled, starting from whether the user's
    /// config enables it. That is decided as delta decides it, for any name: a builtin switch
    /// feature, a builtin style feature, the user's own feature, or a builtin name the user also
    /// has a section for. A switch feature enabled with a minimum width is enabled whatever the
    /// width: the user's rule decides whether it is in effect.
    #[test]
    fn test_gitu_is_told_each_feature_the_users_config_enables_whatever_the_width() {
        let cases: [(&str, &str, bool); 19] = [
            // What a builtin feature brings in as a default is not enabled by the user's config,
            // unless the user's config also names it.
            ("[delta]\n    side-by-side = true\n", "line-numbers", false),
            ("[delta]\n    side-by-side = 99999\n", "line-numbers", false),
            ("[delta]\n    raw = true\n", "keep-plus-minus-markers", false),
            (
                "[delta]\n    side-by-side = true\n    line-numbers = true\n",
                "line-numbers",
                true,
            ),
            (
                "[delta]\n    features = side-by-side line-numbers\n",
                "line-numbers",
                true,
            ),
            (
                "[delta]\n    side-by-side = true\n    features = mine\n[delta \"mine\"]\n    line-numbers = true\n",
                "line-numbers",
                true,
            ),
            ("[delta]\n    side-by-side = 99999\n", "side-by-side", true),
            ("[delta]\n    side-by-side = hunk,99999\n", "side-by-side", true),
            ("[delta]\n    features = side-by-side\n", "side-by-side", true),
            (
                "[delta]\n    features = mine\n[delta \"mine\"]\n    side-by-side = 99999\n",
                "side-by-side",
                true,
            ),
            (
                "[delta]\n    side-by-side = false\n    features = side-by-side\n",
                "side-by-side",
                false,
            ),
            (
                "[delta \"side-by-side\"]\n    line-numbers-left-format = x\n",
                "side-by-side",
                false,
            ),
            (
                "[delta]\n    side-by-side = true\n[delta \"side-by-side\"]\n    line-numbers-left-format = x\n",
                "side-by-side",
                true,
            ),
            ("[delta]\n    raw = true\n", "raw", true),
            ("[delta \"raw\"]\n    file-style = red\n", "raw", false),
            (
                "[delta]\n    features = raw\n[delta \"raw\"]\n    file-style = red\n",
                "raw",
                true,
            ),
            ("[delta \"mine\"]\n    file-style = red\n", "mine", false),
            (
                "[delta]\n    features = mine\n[delta \"mine\"]\n    file-style = red\n",
                "mine",
                true,
            ),
            (
                "[delta]\n    features = mine\n[delta \"mine\"]\n    features = child\n[delta \"child\"]\n    file-style = red\n",
                "child",
                true,
            ),
        ];
        let failures: Vec<String> = cases
            .iter()
            .filter_map(|(git_config, feature, expected)| {
                let in_force = enabled_with(git_config);
                let enabled = in_force.iter().any(|f| f == feature);
                (enabled != *expected).then(|| {
                    format!(
                        "{feature} should be {} with {git_config:?}: {in_force:?}",
                        if *expected { "enabled" } else { "disabled" }
                    )
                })
            })
            .collect();
        assert!(failures.is_empty(), "\n{}", failures.join("\n"));
    }

    fn options_with(git_config: &str) -> crate::cli::Opt {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        let env = crate::env::DeltaEnv::default();
        let git_config = crate::tests::integration_test_utils::make_git_config(
            &env,
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let opt = delta_options(&env, Some(git_config));
        fs::remove_file(path).unwrap();
        opt
    }

    /// The features gitu is told `git_config` enables, when it asks.
    fn enabled_with(git_config: &str) -> Vec<String> {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-enabled-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        let env = crate::env::DeltaEnv::default();
        let git_config = crate::tests::integration_test_utils::make_git_config(
            &env,
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let enabled = enabled_features(&env, Some(git_config));
        fs::remove_file(path).unwrap();
        enabled
    }

    /// What gitu is told `git_config` sets `names` to, with `features` in force as
    /// `DELTA_FEATURES` gives them.
    fn values_with(
        git_config: &str,
        features: Option<&str>,
        names: &[&str],
    ) -> Vec<Option<String>> {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-values-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        let env = crate::env::DeltaEnv {
            features: features.map(String::from),
            ..crate::env::DeltaEnv::default()
        };
        let git_config = crate::tests::integration_test_utils::make_git_config(
            &env,
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let values = option_values(&env, Some(git_config), names);
        fs::remove_file(path).unwrap();
        values
    }

    #[test]
    fn test_gitu_is_told_an_option_set_in_the_delta_section() {
        assert_eq!(
            values_with(
                "[delta]\n\tcomment-style = red bold\n",
                None,
                &["comment-style", "comment-author-style"],
            ),
            [Some("red bold".to_owned()), None]
        );
    }

    #[test]
    fn test_gitu_is_told_an_option_set_by_a_feature_git_config_enables() {
        let git_config =
            "[delta]\n\tfeatures = my-theme\n[delta \"my-theme\"]\n\tcomment-style = red\n";
        assert_eq!(
            values_with(git_config, None, &["comment-style"]),
            [Some("red".to_owned())]
        );
    }

    #[test]
    fn test_gitu_is_told_an_option_set_by_a_feature_it_turns_on() {
        let git_config = "[delta \"my-theme\"]\n\tcomment-style = red\n";
        assert_eq!(values_with(git_config, None, &["comment-style"]), [None]);
        assert_eq!(
            values_with(git_config, Some("+my-theme"), &["comment-style"]),
            [Some("red".to_owned())]
        );
    }

    /// The items gitu is told `git_config` gives the lists `names`, with `features` in force as
    /// `DELTA_FEATURES` gives them.
    fn lists_with(git_config: &str, features: Option<&str>, names: &[&str]) -> Vec<Vec<String>> {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-lists-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        let env = crate::env::DeltaEnv {
            features: features.map(String::from),
            ..crate::env::DeltaEnv::default()
        };
        let git_config = crate::tests::integration_test_utils::make_git_config(
            &env,
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let lists = option_lists(&env, Some(git_config), names);
        fs::remove_file(path).unwrap();
        lists
    }

    #[test]
    fn test_gitu_is_told_a_lists_items_in_the_delta_section_and_each_feature_in_force() {
        let git_config = "[delta]\n\tfeatures = a b\n\tcommand = x delta\n\
                          [delta \"a\"]\n\tcommand = x a\n\tcommand = y a\n\
                          [delta \"b\"]\n\tcommand = x b\n\
                          [delta \"off\"]\n\tcommand = x off\n";
        assert_eq!(
            lists_with(git_config, None, &["command", "view"]),
            [vec!["x a", "y a", "x b", "x delta"], vec![]]
        );
    }

    #[test]
    fn test_gitu_is_told_a_lists_items_in_a_feature_it_turns_on_after_git_configs() {
        let git_config = "[delta]\n\tfeatures = b\n\
                          [delta \"a\"]\n\tcommand = x a\n\
                          [delta \"b\"]\n\tcommand = x b\n";
        assert_eq!(
            lists_with(git_config, Some("+a"), &["command"]),
            [vec!["x b", "x a"]]
        );
    }

    /// gitu's settings are options in delta's config that delta does not use, so none can have
    /// the name of one delta does.
    #[test]
    fn test_no_setting_gitu_takes_from_deltas_config_is_a_delta_option() {
        let deltas: Vec<String> = crate::cli::Opt::command()
            .get_arguments()
            .filter_map(|argument| argument.get_long().map(String::from))
            .collect();
        let taken: Vec<String> = config::delta_option_names()
            .into_iter()
            .filter(|name| deltas.contains(name))
            .collect();
        assert!(taken.is_empty(), "{:?}", taken);
    }

    /// The TUI's config as gitu resolves it from `git_config` through delta's own resolution of
    /// options, with `features` in force as `DELTA_FEATURES` gives them.
    fn tui_config_with(git_config: &str, features: Option<&str>) -> Config {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-tui-config-{}-{:?}.gitconfig",
            std::process::id(),
            std::thread::current().id()
        ));
        crate::tests::integration_test_utils::make_git_config(
            &crate::env::DeltaEnv::default(),
            git_config.as_bytes(),
            path.to_str().unwrap(),
            false,
        );
        let env_with = |features: Option<&str>| crate::env::DeltaEnv {
            features: features.map(String::from),
            ..crate::env::DeltaEnv::default()
        };
        let git_config_at = |path: &std::path::Path| {
            Some(GitConfig::from_path(
                &crate::env::DeltaEnv::default(),
                path,
                false,
            ))
        };
        let mut config = configure("");
        let (values_path, lists_path) = (path.clone(), path.clone());
        config.general.diff_renderer.options = RendererOptions::new(
            move |_, features, names| {
                option_values(&env_with(features), git_config_at(&values_path), names)
            },
            move |_, features, names| {
                option_lists(&env_with(features), git_config_at(&lists_path), names)
            },
        );
        let resolved = config.resolved(&std::env::temp_dir(), features).unwrap();
        fs::remove_file(path).unwrap();
        resolved
    }

    /// A feature holding TUI settings: a setting, a style, a command and the command's key.
    const TUI_FEATURE: &str = "[delta \"tui\"]\n\
                               \tstart-folded = auto\n\
                               \thash-style = red\n\
                               \tcommand = hello echo hello\n\
                               \tfeature-key = hello t\n";

    /// gitu's style types are its own, so the style is read from how it prints.
    fn is_red(style: &config::StyleConfigEntry) -> bool {
        format!("{style:?}").contains("fg: Some(Red)")
    }

    fn holds_the_tui_feature(config: &Config) -> bool {
        config.general.start_folded == config::StartFolded::Auto
            && is_red(&config.style.hash)
            && config.general.commands.get("hello").map(String::as_str) == Some("echo hello")
            && config
                .general
                .diff_renderer
                .feature_keys
                .get("hello")
                .is_some_and(|key| *key == 't')
    }

    #[test]
    fn test_the_tuis_settings_in_a_feature_git_config_enables_are_in_force() {
        let git_config = format!("[delta]\n\tfeatures = tui\n{TUI_FEATURE}");
        assert!(holds_the_tui_feature(&tui_config_with(&git_config, None)));
    }

    #[test]
    fn test_the_tuis_settings_in_a_feature_turned_on_by_delta_features_are_in_force() {
        assert!(holds_the_tui_feature(&tui_config_with(
            TUI_FEATURE,
            Some("+tui")
        )));
    }

    #[test]
    fn test_the_tuis_settings_in_a_feature_not_in_force_are_not() {
        let config = tui_config_with(TUI_FEATURE, None);
        assert_ne!(config.general.start_folded, config::StartFolded::Auto);
        assert!(!is_red(&config.style.hash));
        assert!(config.general.commands.is_empty());
        assert!(!config
            .general
            .diff_renderer
            .feature_keys
            .contains_key("hello"));
    }

    #[test]
    fn test_in_process_helpers_respect_autodetected_terminal_color_mode() {
        let git_config_text = "\
[delta \"light\"]
\tfeatures = comments-light
\tcommand = hi echo light
\tside-by-side = true
[delta \"comments-light\"]
\tcomment-decoration-style = \"#0550ae box\"
[delta \"dark\"]
\tfeatures = comments-dark
[delta \"comments-dark\"]
\tcomment-decoration-style = \"#388bfd box\"
";
        let path = config_file(git_config_text);
        let open = || {
            Some(GitConfig::from_path(
                &crate::env::DeltaEnv::default(),
                &path,
                false,
            ))
        };
        let light_env = crate::env::DeltaEnv {
            terminal_color_mode: Some("light".into()),
            columns: Some("200".into()),
            ..crate::env::DeltaEnv::default()
        };
        assert_eq!(
            option_values(&light_env, open(), &["comment-decoration-style"]),
            vec![Some("#0550ae box".to_owned())]
        );
        assert_eq!(
            option_lists(&light_env, open(), &["command"]),
            vec![vec!["hi echo light".to_owned()]]
        );
        assert!(enabled_features(&light_env, open()).contains(&"comments-light".to_owned()));
        assert!(draws_side_by_side(&light_env, open()));

        // An empty DELTA_TERMINAL_COLOR_MODE (detection skipped/failed) falls back to dark without
        // querying the terminal.
        let unset_env = crate::env::DeltaEnv {
            terminal_color_mode: Some(String::new()),
            ..crate::env::DeltaEnv::default()
        };
        assert_eq!(
            option_values(&unset_env, open(), &["comment-decoration-style"]),
            vec![Some("#388bfd box".to_owned())]
        );
        fs::remove_file(path).unwrap();

        // Explicit dark = true in git config overrides DELTA_TERMINAL_COLOR_MODE=light.
        let dark_path = config_file(&format!("[delta]\n\tdark = true\n{git_config_text}"));
        let open_dark = || {
            Some(GitConfig::from_path(
                &crate::env::DeltaEnv::default(),
                &dark_path,
                false,
            ))
        };
        assert_eq!(
            option_values(&light_env, open_dark(), &["comment-decoration-style"]),
            vec![Some("#388bfd box".to_owned())]
        );
        fs::remove_file(dark_path).unwrap();
    }

    #[test]
    fn in_process_markdown_renderer_emits_osc1717_and_respects_light_and_dark() {
        let md = "# Heading\n\n```rust\nfn main() {}\n```\n";

        let light_opt = options_with("[delta]\n    light = true\n");
        let light =
            render_markdown(md, 80, "notes.md", light_opt, MarkdownSubject::Comment).unwrap();
        assert!(light.starts_with("\x1b]1717;1\x1b\\\n"), "{:?}", light);
        assert!(
            light.contains("\x1b]1717;1;c;1;;notes.md\x1b\\"),
            "{:?}",
            light
        );
        assert!(light.contains("48;5;254"), "{:?}", light);

        let dark_opt = options_with("[delta]\n    dark = true\n");
        let dark = render_markdown(md, 80, "notes.md", dark_opt, MarkdownSubject::Comment).unwrap();
        assert!(dark.contains("48;5;235"), "{:?}", dark);
    }

    /// The rows of `rendered` after its handshake and its file header, as they show.
    fn visible_rows(rendered: &str) -> Vec<String> {
        rendered
            .lines()
            .skip(1)
            .filter(|row| !row.starts_with("\x1b]1717;1;f;"))
            .map(crate::ansi::strip_ansi_codes)
            .collect()
    }

    #[test]
    fn in_process_markdown_renderer_draws_line_numbers_on_files_and_not_comments() {
        let md = "# Heading\n\nfirst\nsecond\n";
        let options = || options_with("[delta]\n    line-numbers = true\n");

        for subject in [MarkdownSubject::File, MarkdownSubject::AddedFile] {
            let rendered = render_markdown(md, 80, "notes.md", options(), subject).unwrap();
            let rows = visible_rows(&rendered);
            assert!(rows[0].starts_with("   1 │ Heading"), "{:?}", rows);
            assert!(rows[1].starts_with("     │ "), "{:?}", rows);
            assert!(rows.contains(&"   3 │ first".to_owned()), "{:?}", rows);
            assert!(rows.contains(&"   4 │ second".to_owned()), "{:?}", rows);
            assert!(
                rendered.contains("\x1b]1717;1;c;3;;notes.md\x1b\\"),
                "{:?}",
                rendered
            );
        }

        let comment =
            render_markdown(md, 80, "notes.md", options(), MarkdownSubject::Comment).unwrap();
        let rows = visible_rows(&comment);
        assert!(rows.contains(&"first".to_owned()), "{:?}", rows);
        assert!(!rows.iter().any(|row| row.contains('│')), "{:?}", rows);
    }

    /// A markdown file shown whole has the file header `delta cat` draws, so that it looks like
    /// any other file shown whole; markdown in a diff or a comment has none.
    #[test]
    fn markdown_drawn_as_a_file_has_delta_cats_file_header() {
        let md = "# Heading\n\nfirst\n";
        let options = || options_with("[delta]\n    line-numbers = true\n");
        let header = "\x1b]1717;1;f;;;notes.md\x1b\\";

        let file = render_markdown(md, 80, "notes.md", options(), MarkdownSubject::File).unwrap();
        let rows: Vec<&str> = file.lines().skip(1).collect();
        assert!(rows[0].starts_with(header), "{:?}", rows);
        assert_eq!(
            crate::ansi::strip_ansi_codes(rows[0]).trim(),
            "notes.md",
            "{:?}",
            rows
        );
        let first_content = rows
            .iter()
            .position(|row| !row.starts_with(header))
            .unwrap();
        for row in &rows[..first_content] {
            assert!(crate::ansi::measure_text_width(row) <= 80, "{:?}", rows);
        }
        assert!(
            crate::ansi::strip_ansi_codes(rows[first_content]).starts_with("   1 │ Heading"),
            "{:?}",
            rows
        );

        for subject in [MarkdownSubject::AddedFile, MarkdownSubject::Comment] {
            let rendered = render_markdown(md, 80, "notes.md", options(), subject).unwrap();
            assert!(!rendered.contains(header), "{:?}", rendered);
        }
    }

    #[test]
    fn markdown_with_line_numbers_fits_its_width() {
        let md = "a paragraph with many words that wraps over several rows at this width\n";
        let opt = options_with("[delta]\n    line-numbers = true\n");
        let rendered = render_markdown(md, 30, "notes.md", opt, MarkdownSubject::File).unwrap();
        let rows = visible_rows(&rendered);
        assert!(rows.len() > 2, "{:?}", rows);
        assert!(rows[0].starts_with("   1 │ a paragraph"), "{:?}", rows);
        assert!(rows[1].starts_with("     │ "), "{:?}", rows);
        for row in &rows {
            assert!(
                crate::ansi::measure_text_width(row) <= 30,
                "{:?} in {:?}",
                row,
                rows
            );
        }
    }

    #[test]
    fn markdown_drawn_as_a_file_takes_delta_cats_options() {
        let path = config_file(
            "[delta]\n\tline-numbers = true\n[delta \"cat\"]\n\tline-numbers = false\n",
        );
        let env = crate::env::DeltaEnv::default();
        let open = || Some(GitConfig::from_path(&env, &path, false));
        assert!(!markdown_options(&env, open(), MarkdownSubject::File).line_numbers);
        assert!(markdown_options(&env, open(), MarkdownSubject::AddedFile).line_numbers);
        assert!(markdown_options(&env, open(), MarkdownSubject::Comment).line_numbers);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn tell_gitu_about_delta_sets_cat_enabled_features() {
        let mut config = configure("");
        let opt = options_with("");
        tell_gitu_about_delta(&mut config, &opt);
        assert!(config.general.diff_renderer.cat_enabled_features.is_set());
    }

    #[test]
    fn cat_enabled_features_respects_cat_mode_section() {
        let path = config_file(
            "[delta]\n\tfeatures = navigate line-numbers\n[delta \"cat\"]\n\tline-numbers = false\n",
        );
        let env = crate::env::DeltaEnv::default();
        let open = || Some(GitConfig::from_path(&env, &path, false));

        let diff_enabled = enabled_features(&env, open());
        assert!(
            diff_enabled.contains(&"line-numbers".to_owned()),
            "{:?}",
            diff_enabled
        );
        assert!(
            diff_enabled.contains(&"navigate".to_owned()),
            "{:?}",
            diff_enabled
        );

        let cat_enabled = cat_enabled_features(&env, open());
        assert!(
            cat_enabled.contains(&"navigate".to_owned()),
            "{:?}",
            cat_enabled
        );
        assert!(
            !cat_enabled.contains(&"line-numbers".to_owned()),
            "{:?}",
            cat_enabled
        );

        fs::remove_file(path).unwrap();
    }

    fn configure(toml: &str) -> Config {
        let path = config_file(toml);
        let mut config = config::init_config(Some(path.clone())).unwrap();
        fs::remove_file(path).unwrap();
        use_delta_as_renderer(&mut config, DELTA);
        config
    }

    fn config_file(toml: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "delta-tui-test-{}-{:?}.toml",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::write(&path, toml).unwrap();
        path
    }
}
