//! `[delta "dark"]` and `[delta "light"]` apply only when delta renders for a dark or a light
//! background. delta decides the mode as it always has, from everything except these two sections,
//! and neither section (nor any feature it brings in) can change the mode that selected it.

use crate::cli;
use crate::color::ColorMode;
use crate::env::DeltaEnv;
use crate::tests::integration_test_utils;

/// `[delta "dark"]` and `[delta "light"]` each select a theme feature via `features = ...` that
/// sets `plus-style` to its own name, and also set `minus-style` directly.
const PER_MODE: &str = r#"
[delta "dark"]
    features = my-dark
    minus-style = direct-dark
[delta "light"]
    features = my-light
    minus-style = direct-light
[delta "my-dark"]
    plus-style = my-dark
[delta "my-light"]
    plus-style = my-light
"#;

fn options(args: &[&str], delta_features: Option<&str>, git_config: &str) -> cli::Opt {
    options_with_bat_theme(args, delta_features, git_config, None)
}

fn options_with_bat_theme(
    args: &[&str],
    delta_features: Option<&str>,
    git_config: &str,
    bat_theme: Option<&str>,
) -> cli::Opt {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir().join(format!(
        "delta__test_per_mode_features_{}_{}.gitconfig",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let path = path.to_str().unwrap();
    let opt = integration_test_utils::make_options_from_args_and_git_config_with_custom_env(
        DeltaEnv {
            features: delta_features.map(str::to_string),
            bat_theme: bat_theme.map(str::to_string),
            ..DeltaEnv::default()
        },
        args,
        Some(git_config.as_bytes()),
        Some(path),
    );
    std::fs::remove_file(path).unwrap();
    opt
}

/// git config with `extra` in the [delta] section, followed by the per-mode sections.
fn with_per_mode(extra: &str) -> String {
    format!("[delta]\n{extra}{PER_MODE}")
}

#[test]
fn the_section_for_the_mode_applies() {
    let cases: [(&str, &[&str], &str, &str, &str); 6] = [
        ("--dark", &["--dark"], "", "my-dark", "direct-dark"),
        ("--light", &["--light"], "", "my-light", "direct-light"),
        (
            "dark = true",
            &[],
            "    dark = true\n",
            "my-dark",
            "direct-dark",
        ),
        (
            "light = true",
            &[],
            "    light = true\n",
            "my-light",
            "direct-light",
        ),
        (
            "a light syntax theme",
            &[],
            "    syntax-theme = GitHub\n",
            "my-light",
            "direct-light",
        ),
        // In tests delta cannot ask the terminal, and with nothing else to go on it renders for
        // a dark background.
        ("nothing", &[], "", "my-dark", "direct-dark"),
    ];
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(case, args, extra, expected_plus, expected_minus)| {
            let opt = options(args, None, &with_per_mode(extra));
            if opt.plus_style != *expected_plus || opt.minus_style != *expected_minus {
                Some(format!(
                    "{case}: got (plus={:?}, minus={:?}), expected ({expected_plus:?}, {expected_minus:?})",
                    opt.plus_style, opt.minus_style
                ))
            } else {
                None
            }
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn features_in_dark_section_contribute_to_global_features_iff_dark() {
    let git_config =
        with_per_mode("    features = base\n[delta \"base\"]\n    zero-style = base\n");

    let dark_opt = options(&["--dark"], None, &git_config);
    let dark_features: Vec<&str> = dark_opt
        .features
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    assert!(
        dark_features.contains(&"dark"),
        "dark_features={:?}",
        dark_features
    );
    assert!(
        dark_features.contains(&"my-dark"),
        "dark_features={:?}",
        dark_features
    );
    assert!(
        !dark_features.contains(&"light"),
        "dark_features={:?}",
        dark_features
    );
    assert!(
        !dark_features.contains(&"my-light"),
        "dark_features={:?}",
        dark_features
    );
    assert!(
        dark_features.contains(&"base"),
        "dark_features={:?}",
        dark_features
    );

    let light_opt = options(&["--light"], None, &git_config);
    let light_features: Vec<&str> = light_opt
        .features
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    assert!(
        light_features.contains(&"light"),
        "light_features={:?}",
        light_features
    );
    assert!(
        light_features.contains(&"my-light"),
        "light_features={:?}",
        light_features
    );
    assert!(
        !light_features.contains(&"dark"),
        "light_features={:?}",
        light_features
    );
    assert!(
        !light_features.contains(&"my-dark"),
        "light_features={:?}",
        light_features
    );
    assert!(
        light_features.contains(&"base"),
        "light_features={:?}",
        light_features
    );
}

#[test]
fn absent_mode_section_is_not_added_to_features() {
    let git_config = "[delta]\n    features = base\n[delta \"base\"]\n    zero-style = base\n";
    let opt = options(&["--dark"], None, git_config);
    let features: Vec<&str> = opt
        .features
        .as_deref()
        .unwrap_or("")
        .split_whitespace()
        .collect();
    assert_eq!(features, vec!["base"]);
}

/// `[delta "dark"]` (or a feature it brings in) may set `light`, `dark` or a syntax theme for the
/// other mode; the mode that selected it holds, and its syntax theme is used.
#[test]
fn a_per_mode_section_cannot_change_the_mode() {
    let git_config = r#"
[delta]
    features = base
[delta "base"]
    syntax-theme = Nord
[delta "dark"]
    features = d
[delta "light"]
    features = l
[delta "d"]
    light = true
    syntax-theme = GitHub
    plus-style = d
[delta "l"]
    plus-style = l
"#;
    let opt = options(&[], None, git_config);
    assert_eq!(opt.computed.color_mode, ColorMode::Dark);
    assert_eq!(opt.plus_style, "d");
    assert_eq!(opt.syntax_theme.as_deref(), Some("GitHub"));
}

#[test]
fn the_section_for_the_mode_ranks_above_features() {
    let git_config = format!(
        "{}[delta \"base\"]\n    plus-style = base\n    minus-style = base\n",
        with_per_mode("    features = base\n")
    );
    let opt = options(&["--dark"], None, &git_config);
    assert_eq!(opt.plus_style, "my-dark");
    assert_eq!(opt.minus_style, "direct-dark");

    // Options directly in [delta "dark"] beat options in features it lists.
    let git_config = r#"
[delta "dark"]
    features = my-dark
    plus-style = direct-override
[delta "my-dark"]
    plus-style = my-dark
"#;
    assert_eq!(
        options(&["--dark"], None, git_config).plus_style,
        "direct-override"
    );

    // A value in [delta] itself beats features listed by [delta "dark"] (like a theme),
    // while options set directly in [delta "dark"] beat both [delta] and builtin feature sections.
    let git_config = with_per_mode("    plus-style = delta\n");
    assert_eq!(options(&["--dark"], None, &git_config).plus_style, "delta");

    let git_config = r#"
[delta]
    features = line-numbers
    plus-style = delta
    line-numbers = true
[delta "line-numbers"]
    line-numbers = true
[delta "dark"]
    plus-style = direct-dark
    line-numbers = false
"#;
    let opt = options(&["--dark"], None, git_config);
    assert_eq!(opt.plus_style, "direct-dark");
    assert!(!opt.line_numbers);
}

#[test]
fn features_in_mode_and_builtin_sections_beat_features_in_delta() {
    // Features listed inside `[delta "line-numbers"]` beat features in `[delta]`,
    // even when `line-numbers = true` is set in `[delta]` or appears before `base` in `features`.
    for delta_lines in [
        "    features = base\n    line-numbers = true\n",
        "    features = line-numbers base\n",
        "    features = base line-numbers\n",
    ] {
        let git_config = format!(
            r#"[delta]
{delta_lines}[delta "base"]
    plus-style = base
    minus-style = base
[delta "line-numbers"]
    features = ln-style
[delta "ln-style"]
    plus-style = from-ln-feature
    minus-style = from-ln-feature
[delta "dark"]
    features = dark-style
[delta "dark-style"]
    plus-style = from-dark-feature
"#
        );
        let opt = options(&["--dark"], None, &git_config);
        assert_eq!(
            opt.plus_style, "from-dark-feature",
            "dark child feature should beat line-numbers child feature and base ({delta_lines:?})"
        );
        assert_eq!(
            opt.minus_style, "from-ln-feature",
            "line-numbers child feature should beat base ({delta_lines:?})"
        );
    }
}

#[test]
fn features_on_the_command_line_and_the_section_for_the_mode() {
    // A feature of the user's own on the command line beats the features the section lists, but
    // not options set directly in the section, just as it does not beat options set in [delta].
    let git_config = format!(
        "{}[delta \"cli\"]\n    plus-style = cli\n    minus-style = cli\n",
        with_per_mode("")
    );
    let opt = options(&["--dark"], Some("+cli"), &git_config);
    assert_eq!(opt.plus_style, "cli");
    assert_eq!(opt.minus_style, "direct-dark");

    // A builtin style feature asked for on the command line beats the section.
    let git_config = r#"
[delta "dark"]
    file-style = red
    file-decoration-style = blue box
"#;
    let opt = options(&["--dark", "--raw"], None, git_config);
    assert_eq!(opt.file_style, "raw");
    assert_eq!(opt.file_decoration_style, "none");
}

/// `--features`, and DELTA_FEATURES without `+`, replace the features in git config, including
/// `[delta "dark"]` / `[delta "light"]`; DELTA_FEATURES with `+` adds to them.
#[test]
fn features_on_the_command_line_replace_the_section_for_the_mode() {
    let git_config = format!("{}[delta \"x\"]\n    zero-style = x\n", with_per_mode(""));
    let cases: [(&str, &[&str], Option<&str>, &str); 3] = [
        (
            "--features=x",
            &["--dark", "--features=x"],
            None,
            "syntax auto",
        ),
        ("DELTA_FEATURES=x", &["--dark"], Some("x"), "syntax auto"),
        ("DELTA_FEATURES=+x", &["--dark"], Some("+x"), "my-dark"),
    ];
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(case, args, delta_features, expected)| {
            let opt = options(args, *delta_features, &git_config);
            (opt.plus_style != *expected).then(|| {
                format!(
                    "{case}: plus-style is {:?}, not {expected:?}",
                    opt.plus_style
                )
            })
        })
        .collect();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn a_mode_section_or_its_feature_can_be_removed_on_the_command_line() {
    let opt = options(&["--dark"], Some("+-my-dark"), &with_per_mode(""));
    assert_eq!(opt.plus_style, "syntax auto");
    assert_eq!(opt.minus_style, "direct-dark");

    let opt = options(&["--dark"], Some("+-dark"), &with_per_mode(""));
    assert_eq!(opt.plus_style, "syntax auto");
    assert_ne!(opt.minus_style, "direct-dark");
}

#[test]
fn a_builtin_feature_can_be_enabled_in_a_mode_section() {
    let via_features = "[delta \"dark\"]\n    features = side-by-side\n";
    assert!(
        options(&["--dark"], None, via_features)
            .computed
            .side_by_side
    );
    assert!(
        !options(&["--light"], None, via_features)
            .computed
            .side_by_side
    );

    let via_flag = "[delta \"dark\"]\n    side-by-side = true\n";
    assert!(options(&["--dark"], None, via_flag).computed.side_by_side);
    assert!(!options(&["--light"], None, via_flag).computed.side_by_side);
}

/// `dark-features` / `light-features` in [delta] list features for that mode only, like
/// `features` in [delta "dark"] / [delta "light"], and a theme they select overrides
/// $BAT_THEME just as one selected by `features` does.
#[test]
fn dark_and_light_features_apply_only_in_their_mode_and_override_bat_theme() {
    let git_config = r#"
[delta]
    dark-features = my-dark
    light-features = my-light
[delta "my-dark"]
    plus-style = my-dark
    syntax-theme = Nord
[delta "my-light"]
    plus-style = my-light
    syntax-theme = GitHub
"#;
    let dark_opt = options_with_bat_theme(&["--dark"], None, git_config, Some("foo"));
    assert_eq!(dark_opt.plus_style, "my-dark");
    assert_eq!(dark_opt.syntax_theme.as_deref(), Some("Nord"));

    let light_opt = options_with_bat_theme(&["--light"], None, git_config, Some("foo"));
    assert_eq!(light_opt.plus_style, "my-light");
    assert_eq!(light_opt.syntax_theme.as_deref(), Some("GitHub"));
}
