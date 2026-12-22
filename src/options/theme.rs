//! Delta doesn't have a formal concept of a "theme". What it has is
//!
//! 1. The choice of "theme". This is the language syntax highlighting theme; you have to make this
//!    choice when using `bat` also.
//! 2. The choice of "light vs dark mode". This determines whether the background colors should be
//!    chosen for a light or dark terminal background. (`bat` has no equivalent.)
//!
//! Basically:
//! 1. The theme is specified by the `--syntax-theme` option (also settable in git config as
//!    `syntax-theme`). If neither is supplied then the `BAT_THEME` environment variable is used.
//! 2. Light vs dark mode is specified by the `--light` or `--dark` options. If these aren't
//!    supplied then it detected from the terminal. If this fails it is inferred from the chosen theme.
//!
//! In the absence of other factors, the default assumes a dark terminal background.

use std::io::{stdout, IsTerminal};

use bat;
use bat::assets::HighlightingAssets;
#[cfg(not(test))]
use terminal_colorsaurus::{color_scheme, QueryOptions};

use crate::cli::{self, DetectDarkLight};
use crate::color::{ColorMode, ColorMode::*};
use crate::tests::TESTING;

/// Decide the mode delta renders in, light or dark: from `--light`, `--dark` or git config, else
/// from the terminal's background, else from the syntax theme, else dark. It is decided before
/// `[delta "dark"]` or `[delta "light"]` is added, so that neither can change the mode that
/// selects it.
pub fn set_color_mode(opt: &mut cli::Opt) {
    let terminal_color_mode = if !opt.light && !opt.dark && should_detect_color_mode(opt) {
        detect_color_mode()
    } else {
        None
    };
    opt.computed.color_mode = get_color_mode_and_syntax_theme_name(
        opt.syntax_theme.as_ref(),
        get_color_mode(opt, terminal_color_mode),
    )
    .0;
    opt.computed.terminal_color_mode = terminal_color_mode;
}

/// The value of `DELTA_TERMINAL_COLOR_MODE` that a delta about to hand the terminal to other
/// programs (`delta tui`, `delta rgi`) sets for the deltas they run, whose output goes to pipes and
/// which therefore cannot ask the terminal its background: what this delta found ("" if it did not
/// ask or got no answer). `None` when a delta that started this one already set it, as this delta
/// did not ask the terminal then.
pub fn terminal_color_mode_for_child_deltas(opt: &cli::Opt) -> Option<&'static str> {
    if opt.env.terminal_color_mode.is_some() {
        return None;
    }
    Some(match opt.computed.terminal_color_mode {
        Some(Dark) => "dark",
        Some(Light) => "light",
        None => "",
    })
}

/// Set the syntax theme, and the syntax set, for the mode [`set_color_mode`] decided.
#[allow(non_snake_case)]
pub fn set__syntax_theme__syntax_set(opt: &mut cli::Opt, assets: HighlightingAssets) {
    let (_, syntax_theme_name) = get_color_mode_and_syntax_theme_name(
        opt.syntax_theme.as_ref(),
        Some(opt.computed.color_mode),
    );

    opt.computed.syntax_theme = if is_no_syntax_highlighting_syntax_theme_name(&syntax_theme_name) {
        None
    } else {
        Some(assets.get_theme(&syntax_theme_name).clone())
    };
    opt.computed.syntax_set = assets.get_syntax_set().unwrap().clone();
}

pub fn is_light_syntax_theme(theme: &str) -> bool {
    LIGHT_SYNTAX_THEMES.contains(&theme) || theme.to_lowercase().contains("light")
}

pub fn color_mode_from_syntax_theme(theme: &str) -> ColorMode {
    if is_light_syntax_theme(theme) {
        ColorMode::Light
    } else {
        ColorMode::Dark
    }
}

const LIGHT_SYNTAX_THEMES: [&str; 7] = [
    "Catppuccin Latte",
    "GitHub",
    "gruvbox-light",
    "gruvbox-white",
    "Monokai Extended Light",
    "OneHalfLight",
    "Solarized (light)",
];

const DEFAULT_LIGHT_SYNTAX_THEME: &str = "GitHub";
const DEFAULT_DARK_SYNTAX_THEME: &str = "Monokai Extended";

fn is_no_syntax_highlighting_syntax_theme_name(theme_name: &str) -> bool {
    theme_name.to_lowercase() == "none"
}

/// Return a (theme_name, color_mode) tuple.
/// theme_name == None in return value means syntax highlighting is disabled.
fn get_color_mode_and_syntax_theme_name(
    syntax_theme: Option<&String>,
    mode: Option<ColorMode>,
) -> (ColorMode, String) {
    match (syntax_theme, mode) {
        (Some(theme), None) => (color_mode_from_syntax_theme(theme), theme.to_string()),
        (Some(theme), Some(mode)) => (mode, theme.to_string()),
        (None, None | Some(Dark)) => (Dark, DEFAULT_DARK_SYNTAX_THEME.to_string()),
        (None, Some(Light)) => (Light, DEFAULT_LIGHT_SYNTAX_THEME.to_string()),
    }
}

/// `terminal_color_mode` is what the terminal said, if it was asked.
fn get_color_mode(opt: &cli::Opt, terminal_color_mode: Option<ColorMode>) -> Option<ColorMode> {
    if opt.light {
        Some(Light)
    } else if opt.dark {
        Some(Dark)
    } else if should_detect_color_mode(opt) {
        terminal_color_mode
    } else if opt.detect_dark_light != DetectDarkLight::Never {
        // Output that is not the terminal, or in-process TUI helpers while gitu owns the terminal:
        // `delta tui` asked the terminal before taking it over and recorded what it found.
        match opt.env.terminal_color_mode.as_deref() {
            Some("dark") => Some(Dark),
            Some("light") => Some(Light),
            _ => None,
        }
    } else {
        None
    }
}

/// See [`cli::Opt::detect_dark_light`] for a detailed explanation.
fn should_detect_color_mode(opt: &cli::Opt) -> bool {
    if opt.env.terminal_color_mode.is_some() {
        return false;
    }
    match opt.detect_dark_light {
        // Tests do not ask the terminal (see `detect_color_mode`), so they behave as if stdout
        // were not a terminal, wherever they are run.
        DetectDarkLight::Auto => opt.color_only || (!TESTING && stdout().is_terminal()),
        DetectDarkLight::Always => true,
        DetectDarkLight::Never => false,
    }
}

#[cfg(not(test))]
fn detect_color_mode() -> Option<ColorMode> {
    color_scheme(QueryOptions::default())
        .ok()
        .map(ColorMode::from)
}

impl From<terminal_colorsaurus::ColorScheme> for ColorMode {
    fn from(value: terminal_colorsaurus::ColorScheme) -> Self {
        match value {
            terminal_colorsaurus::ColorScheme::Dark => ColorMode::Dark,
            terminal_colorsaurus::ColorScheme::Light => ColorMode::Light,
        }
    }
}

#[cfg(test)]
fn detect_color_mode() -> Option<ColorMode> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color;
    use crate::env::DeltaEnv;
    use crate::tests::integration_test_utils;

    // TODO: Test influence of BAT_THEME env var. E.g. see utils::process::tests::FakeParentArgs.
    #[test]
    fn test_syntax_theme_selection() {
        for (
            syntax_theme,
            mode, // (--light, --dark)
            expected_syntax_theme,
            expected_mode,
        ) in vec![
            (None, None, DEFAULT_DARK_SYNTAX_THEME, Dark),
            (Some("GitHub"), None, "GitHub", Light),
            (Some("Nord"), None, "Nord", Dark),
            (None, Some(Dark), DEFAULT_DARK_SYNTAX_THEME, Dark),
            (None, Some(Light), DEFAULT_LIGHT_SYNTAX_THEME, Light),
            (Some("GitHub"), Some(Light), "GitHub", Light),
            (Some("GitHub"), Some(Dark), "GitHub", Dark),
            (Some("Nord"), Some(Light), "Nord", Light),
            (Some("Nord"), Some(Dark), "Nord", Dark),
            (Some("none"), None, "none", Dark),
            (Some("none"), Some(Dark), "none", Dark),
            (Some("None"), Some(Light), "none", Light),
        ] {
            let mut args = vec![];
            if let Some(syntax_theme) = syntax_theme {
                args.push("--syntax-theme");
                args.push(syntax_theme);
            }
            let is_true_color = true;
            if is_true_color {
                args.push("--true-color");
                args.push("always");
            } else {
                args.push("--true-color");
                args.push("never");
            }
            match mode {
                Some(Light) => {
                    args.push("--light");
                }
                Some(Dark) => {
                    args.push("--dark");
                }
                None => {}
            }
            let config = integration_test_utils::make_config_from_args(&args);
            assert_eq!(
                &config
                    .syntax_theme
                    .clone()
                    .map(|t| t.name.unwrap())
                    .unwrap_or("none".to_string()),
                expected_syntax_theme
            );
            if is_no_syntax_highlighting_syntax_theme_name(expected_syntax_theme) {
                assert!(config.syntax_theme.is_none())
            } else {
                assert_eq!(
                    config.syntax_theme.unwrap().name.as_ref().unwrap(),
                    expected_syntax_theme
                );
            }
            assert_eq!(
                config.minus_style.ansi_term_style.background.unwrap(),
                color::get_minus_background_color_default(expected_mode, is_true_color)
            );
            assert_eq!(
                config.minus_emph_style.ansi_term_style.background.unwrap(),
                color::get_minus_emph_background_color_default(expected_mode, is_true_color)
            );
            assert_eq!(
                config.plus_style.ansi_term_style.background.unwrap(),
                color::get_plus_background_color_default(expected_mode, is_true_color)
            );
            assert_eq!(
                config.plus_emph_style.ansi_term_style.background.unwrap(),
                color::get_plus_emph_background_color_default(expected_mode, is_true_color)
            );
        }
    }

    /// A delta whose output is not the terminal, as under `delta tui`, cannot ask
    /// the terminal its background, so it takes the background from whoever could.
    #[test]
    fn test_terminal_color_mode_from_env_var_when_stdout_is_not_the_terminal() {
        let mode = |terminal: &str, args: &[&str]| {
            integration_test_utils::make_options_from_args_and_git_config_with_custom_env(
                DeltaEnv {
                    bat_theme: Some("GitHub".into()),
                    terminal_color_mode: Some(terminal.into()),
                    ..DeltaEnv::default()
                },
                args,
                None,
                None,
            )
            .computed
            .color_mode
        };
        assert_eq!(mode("dark", &[]), Dark);
        assert_eq!(
            mode("light", &["--syntax-theme", "Monokai Extended"]),
            Light
        );
        assert_eq!(mode("dark", &["--light"]), Light);
        assert_eq!(mode("dark", &["--detect-dark-light", "never"]), Light);
    }

    #[test]
    fn test_terminal_color_mode_for_child_deltas() {
        let opt = |inherited: Option<&str>, found: Option<ColorMode>| {
            let mut opt =
                integration_test_utils::make_options_from_args_and_git_config_with_custom_env(
                    DeltaEnv {
                        terminal_color_mode: inherited.map(Into::into),
                        ..DeltaEnv::default()
                    },
                    &[],
                    None,
                    None,
                );
            opt.computed.terminal_color_mode = found;
            opt
        };
        assert_eq!(
            terminal_color_mode_for_child_deltas(&opt(None, Some(Light))),
            Some("light")
        );
        assert_eq!(
            terminal_color_mode_for_child_deltas(&opt(None, Some(Dark))),
            Some("dark")
        );
        assert_eq!(
            terminal_color_mode_for_child_deltas(&opt(None, None)),
            Some("")
        );
        // `delta rgi` run by `delta tui` keeps what `delta tui` found.
        assert_eq!(
            terminal_color_mode_for_child_deltas(&opt(Some("light"), None)),
            None
        );
    }

    /// color-only makes delta ask the terminal its background even when stdout is not the
    /// terminal. When the command line turns off the color-only that git config turns on, delta
    /// does not ask, so it takes the background from the env var as it would without color-only.
    #[test]
    fn test_color_only_turned_off_on_the_command_line_does_not_ask_the_terminal() {
        let path = std::env::temp_dir().join(format!(
            "delta__test_color_only_turned_off_{}.gitconfig",
            std::process::id()
        ));
        let path = path.to_str().unwrap();
        let opt = integration_test_utils::make_options_from_args_and_git_config_with_custom_env(
            DeltaEnv {
                terminal_color_mode: Some("light".into()),
                ..DeltaEnv::default()
            },
            &["--features=-color-only"],
            Some(b"[delta]\n    color-only = true\n"),
            Some(path),
        );
        std::fs::remove_file(path).unwrap();
        assert!(!opt.color_only);
        assert_eq!(opt.computed.color_mode, Light);
    }
}
