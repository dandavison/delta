use lazy_static::lazy_static;
use regex::Regex;
use std::borrow::Cow;

use crate::ansi;
use crate::config::Config;
use crate::delta::{State, StateMachine};
use crate::features;
use crate::utils;

impl StateMachine<'_> {
    #[inline]
    fn test_diff_stat_line(&self) -> bool {
        (self.state == State::CommitMeta || self.state == State::Unknown)
            && self.line.starts_with(' ')
    }

    pub fn handle_diff_stat_line(&mut self) -> std::io::Result<bool> {
        if !self.test_diff_stat_line() {
            return Ok(false);
        }
        let mut handled_line = false;
        if self.config.relative_paths && self.config.cwd_relative_to_repo_root.is_some() {
            if let Some(replacement_line) =
                relativize_path_in_diff_stat_line(&self.raw_line, self.config)
            {
                self.painter.emit()?;
                writeln!(self.painter.writer, "{replacement_line}")?;
                handled_line = true
            }
        }
        Ok(handled_line)
    }
}

// A regex to capture the path, and the content from the pipe onwards, in lines
// like these:
// " src/delta.rs  | 14 ++++++++++----"
// " src/config.rs |  2 ++"
lazy_static! {
    static ref DIFF_STAT_LINE_REGEX: Regex =
        Regex::new(r" ([^| ](?:[^|]*[^| ])?) +(\| +(?:[0-9]+|Bin)\b.*)").unwrap();
}

pub fn relativize_path_in_diff_stat_line(line: &str, config: &Config) -> Option<String> {
    let caps = DIFF_STAT_LINE_REGEX.captures(line)?;
    let mut relative_path = caps.get(1).unwrap().as_str().to_string();
    utils::path::relativize_path_maybe(&mut relative_path, config);
    let relative_path = relative_path.as_str();
    let formatted_path = match (
        config.hyperlinks,
        utils::path::absolute_path(relative_path, config),
    ) {
        (true, Some(absolute_path)) => features::hyperlinks::format_osc8_file_hyperlink(
            absolute_path,
            None,
            relative_path,
            config,
        ),
        _ => Cow::from(relative_path),
    };
    let suffix = caps.get(2).unwrap().as_str();
    let pad_width = config
        .diff_stat_align_width
        .saturating_sub(ansi::measure_text_width(relative_path));
    let padding = " ".repeat(pad_width);
    Some(format!(" {formatted_path}{padding}{suffix}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::integration_test_utils::make_config_from_args;
    use crate::utils::process::tests::FakeParentArgs;

    #[test]
    fn test_diff_stat_aligns_paths_by_display_width() {
        let _args = FakeParentArgs::for_scope("git diff --stat");
        let mut config =
            make_config_from_args(&["--relative-paths", "--diff-stat-align-width", "8"]);
        config.cwd_relative_to_repo_root = Some("src/".into());
        for (line, expected) in [
            (" src/file.rs | 1 +", " file.rs | 1 +"),
            (" src/文.rs | 1 +", " 文.rs   | 1 +"),
            (" src/é.rs | 1 +", " é.rs    | 1 +"),
            (" src/e\u{301}.rs | 1 +", " e\u{301}.rs    | 1 +"),
        ] {
            assert_eq!(
                relativize_path_in_diff_stat_line(line, &config).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn test_diff_stat_line_regex_1() {
        let caps = DIFF_STAT_LINE_REGEX.captures(" src/delta.rs  | 14 ++++++++++----");
        assert!(caps.is_some());
        let caps = caps.unwrap();
        assert_eq!(caps.get(1).unwrap().as_str(), "src/delta.rs");
        assert_eq!(caps.get(2).unwrap().as_str(), "| 14 ++++++++++----");
    }

    #[test]
    fn test_diff_stat_line_regex_2() {
        let caps = DIFF_STAT_LINE_REGEX.captures(" src/config.rs |  2 ++");
        assert!(caps.is_some());
        let caps = caps.unwrap();
        assert_eq!(caps.get(1).unwrap().as_str(), "src/config.rs");
        assert_eq!(caps.get(2).unwrap().as_str(), "|  2 ++");
    }

    #[test]
    fn test_diff_stat_line_regex_binary_short_and_empty() {
        for (line, path, suffix) in [
            (
                " sub/img.bin | Bin 3 -> 4 bytes",
                "sub/img.bin",
                "| Bin 3 -> 4 bytes",
            ),
            (" ab          |   1 +", "ab", "|   1 +"),
            (" a           |   1 +", "a", "|   1 +"),
            (" sub/empty   | 0", "sub/empty", "| 0"),
        ] {
            let caps = DIFF_STAT_LINE_REGEX.captures(line).unwrap();
            assert_eq!(caps.get(1).unwrap().as_str(), path);
            assert_eq!(caps.get(2).unwrap().as_str(), suffix);
        }
    }

    #[test]
    fn test_relative_path() {
        for (path, cwd_relative_to_repo_root, expected) in &[
            ("file.rs", "", "file.rs"),
            ("file.rs", "a/", "../file.rs"),
            ("a/file.rs", "a/", "file.rs"),
            ("a/b/file.rs", "a", "b/file.rs"),
            ("c/d/file.rs", "a/b/", "../../c/d/file.rs"),
        ] {
            assert_eq!(
                pathdiff::diff_paths(path, cwd_relative_to_repo_root),
                Some(expected.into())
            )
        }
    }
}
