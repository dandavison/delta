use std::borrow::Cow;
use std::path::Path;

use lazy_static::lazy_static;
use regex::Regex;

use crate::ansi::{osc8_hyperlink_uri, AnsiElementIterator, Element};
use crate::config::Config;
use crate::features::OptionValueFunction;

#[cfg(test)]
use crate::git_config::GitConfig;

pub fn make_feature() -> Vec<(String, OptionValueFunction)> {
    builtin_feature!([
        (
            "hyperlinks",
            bool,
            None,
            _opt => true
        )
    ])
}

lazy_static! {
    // Commit hashes can be abbreviated to 7 characters, these necessarily become longer
    // when more objects are in a repository.
    // Note: pure numbers are filtered out later again.
    static ref COMMIT_HASH_REGEX: Regex = Regex::new(r"\b[0-9a-f]{7,40}\b").unwrap();
}

/// Examine at most this many hash-like matches per line, since an exhaustive `find_iter` is
/// O(len(line) * len(regex)^2).
const MAX_COMMIT_HASH_MATCHES_PER_LINE: usize = 13;

/// Link commit hashes using the configured commit link format or the remote's commit URL format.
/// Skips ANSI escape sequences and existing OSC 8 hyperlinks.
pub fn format_commit_line_with_osc8_commit_hyperlink<'a>(
    line: &'a str,
    config: &Config,
) -> Cow<'a, str> {
    if let Some(commit_link_format) = &config.hyperlinks_commit_link_format {
        format_commit_hyperlinks(line, |commit| {
            commit_link_format.replace("{commit}", commit)
        })
    } else if let Some(repo) = config
        .git_config()
        .and_then(|gc| gc.get_remote_url(&config.hyperlinks_host_types).as_ref())
    {
        format_commit_hyperlinks(line, |commit| repo.format_commit_url(commit))
    } else {
        Cow::Borrowed(line)
    }
}

fn format_commit_hyperlinks<'a>(
    line: &'a str,
    commit_url: impl Fn(&str) -> String,
) -> Cow<'a, str> {
    let mut in_osc8_link = false;
    let mut result: Option<String> = None;
    let mut copied_up_to = 0;
    let mut matches_examined = 0;

    for element in AnsiElementIterator::new(line) {
        match element {
            Element::Osc(start, end) => {
                if let Some(uri) = osc8_hyperlink_uri(&line[start..end]) {
                    in_osc8_link = !uri.is_empty();
                }
            }
            Element::Text(seg_start, seg_end) if !in_osc8_link => {
                for m in COMMIT_HASH_REGEX.find_iter(&line[seg_start..seg_end]) {
                    if matches_examined == MAX_COMMIT_HASH_MATCHES_PER_LINE {
                        break;
                    }
                    matches_examined += 1;
                    let commit = m.as_str();
                    // Do not link numbers, require at least one non-decimal:
                    if !commit.contains(|c| matches!(c, 'a'..='f')) {
                        continue;
                    }
                    let out = result.get_or_insert_with(|| String::with_capacity(line.len() + 64));
                    out.push_str(&line[copied_up_to..seg_start + m.start()]);
                    out.push_str(&format_osc8_hyperlink(&commit_url(commit), commit));
                    copied_up_to = seg_start + m.end();
                }
            }
            _ => {}
        }
    }

    match result {
        Some(mut out) => {
            out.push_str(&line[copied_up_to..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(line),
    }
}

/// Format commit hashes and `#123` / `owner/repo#123` issue and PR references as OSC 8 hyperlinks.
pub fn format_commit_message_line_with_osc8_hyperlinks<'a>(
    line: &'a str,
    config: &Config,
) -> Cow<'a, str> {
    let line = format_commit_line_with_osc8_commit_hyperlink(line, config);
    match line {
        Cow::Borrowed(s) => format_issue_hyperlinks(s, config),
        Cow::Owned(s) => match format_issue_hyperlinks(&s, config) {
            Cow::Borrowed(_) => Cow::Owned(s),
            Cow::Owned(linked) => Cow::Owned(linked),
        },
    }
}

const MAX_ISSUE_HYPERLINKS_PER_LINE: usize = 32;

/// Link `#123` and `owner/repo#123` references using the configured remote's issue URL format.
/// Skips ANSI escape sequences and existing OSC 8 hyperlinks.
fn format_issue_hyperlinks<'a>(line: &'a str, config: &Config) -> Cow<'a, str> {
    let Some(repo) = config
        .git_config()
        .and_then(|gc| gc.get_remote_url(&config.hyperlinks_host_types).as_ref())
    else {
        return Cow::Borrowed(line);
    };
    if !repo.supports_issue_urls() || !line.contains('#') {
        return Cow::Borrowed(line);
    }

    let mut in_osc8_link = false;
    let mut prev_visible_char: Option<char> = None;
    let mut result: Option<String> = None;
    let mut copied_up_to = 0;
    let mut matches_found = 0;

    for element in AnsiElementIterator::new(line) {
        match element {
            Element::Osc(start, end) => {
                if let Some(uri) = osc8_hyperlink_uri(&line[start..end]) {
                    in_osc8_link = !uri.is_empty();
                }
            }
            Element::Text(seg_start, seg_end) => {
                let seg = &line[seg_start..seg_end];
                if !in_osc8_link
                    && matches_found < MAX_ISSUE_HYPERLINKS_PER_LINE
                    && seg.contains('#')
                {
                    let mut search_from = 0;
                    let mut min_prefix_start = 0;
                    while matches_found < MAX_ISSUE_HYPERLINKS_PER_LINE {
                        let Some(rel_hash) = seg[search_from..].find('#') else {
                            break;
                        };
                        let hash_idx = search_from + rel_hash;
                        let num_len = parse_positive_issue_number_len(&seg[hash_idx + 1..]);
                        if num_len == 0 {
                            search_from = hash_idx + 1;
                            continue;
                        }
                        let num_end = hash_idx + 1 + num_len;
                        let number = &seg[hash_idx + 1..num_end];

                        let (match_start, cross_slug) = if let Some((owner_start, slug)) =
                            find_cross_repo_prefix(
                                seg,
                                hash_idx,
                                min_prefix_start,
                                prev_visible_char,
                            ) {
                            (owner_start, Some(slug))
                        } else {
                            let prev_char =
                                seg[..hash_idx].chars().next_back().or(prev_visible_char);
                            if !is_valid_bare_issue_boundary(prev_char) {
                                search_from = num_end;
                                continue;
                            }
                            (hash_idx, None)
                        };

                        if let Some(url) = repo.format_issue_url(cross_slug, number) {
                            let abs_start = seg_start + match_start;
                            let abs_end = seg_start + num_end;
                            let out = result
                                .get_or_insert_with(|| String::with_capacity(line.len() + 64));
                            out.push_str(&line[copied_up_to..abs_start]);
                            out.push_str(&format_osc8_hyperlink(&url, &line[abs_start..abs_end]));
                            copied_up_to = abs_end;
                            matches_found += 1;
                        }
                        search_from = num_end;
                        min_prefix_start = num_end;
                    }
                }
                if let Some(last_ch) = seg.chars().next_back() {
                    prev_visible_char = Some(last_ch);
                }
            }
            Element::Sgr(..) | Element::Csi(..) | Element::Esc(..) => {}
        }
    }

    match result {
        Some(mut out) => {
            out.push_str(&line[copied_up_to..]);
            Cow::Owned(out)
        }
        None => Cow::Borrowed(line),
    }
}

fn parse_positive_issue_number_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !matches!(bytes[0], b'1'..=b'9') {
        return 0;
    }
    let mut n = 1;
    while n < bytes.len() && bytes[n].is_ascii_digit() {
        n += 1;
    }
    if let Some(next_ch) = s[n..].chars().next() {
        if next_ch.is_alphanumeric() || next_ch == '_' {
            return 0;
        }
    }
    n
}

fn is_valid_bare_issue_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !c.is_alphanumeric() && !matches!(c, '_' | '#' | '&' | '/'),
    }
}

fn is_valid_cross_repo_boundary(prev: Option<char>) -> bool {
    match prev {
        None => true,
        Some(c) => !c.is_alphanumeric() && !matches!(c, '_' | '/' | ':' | '.' | '-' | '#' | '&'),
    }
}

/// If `seg[min_start..hash_idx]` ends with a valid GitHub `owner/repo` at a clean boundary,
/// return `(owner_start, "owner/repo")`.
fn find_cross_repo_prefix(
    seg: &str,
    hash_idx: usize,
    min_start: usize,
    prev_visible_char: Option<char>,
) -> Option<(usize, &str)> {
    let bytes = seg.as_bytes();
    let mut repo_start = hash_idx;
    while repo_start > min_start
        && (bytes[repo_start - 1].is_ascii_alphanumeric()
            || matches!(bytes[repo_start - 1], b'.' | b'_' | b'-'))
    {
        repo_start -= 1;
    }
    let repo = &seg[repo_start..hash_idx];
    if repo.is_empty()
        || repo == "."
        || repo == ".."
        || !repo.bytes().any(|b| b.is_ascii_alphanumeric())
    {
        return None;
    }
    if repo_start <= min_start || bytes[repo_start - 1] != b'/' {
        return None;
    }
    let slash_idx = repo_start - 1;
    let mut owner_start = slash_idx;
    while owner_start > min_start
        && (bytes[owner_start - 1].is_ascii_alphanumeric() || bytes[owner_start - 1] == b'-')
    {
        owner_start -= 1;
    }
    let owner = &seg[owner_start..slash_idx];
    if owner.is_empty()
        || owner.len() > 39
        || !owner.as_bytes()[0].is_ascii_alphanumeric()
        || !owner.as_bytes()[owner.len() - 1].is_ascii_alphanumeric()
        || owner.contains("--")
    {
        return None;
    }
    let prev_char = if owner_start > 0 {
        seg[..owner_start].chars().next_back()
    } else {
        prev_visible_char
    };
    if !is_valid_cross_repo_boundary(prev_char) {
        return None;
    }
    Some((owner_start, &seg[owner_start..hash_idx]))
}

/// Create a file hyperlink, displaying `text`.
pub fn format_osc8_file_hyperlink<'a, P>(
    absolute_path: P,
    line_number: Option<usize>,
    text: &str,
    config: &Config,
) -> Cow<'a, str>
where
    P: AsRef<Path>,
    P: std::fmt::Debug,
{
    debug_assert!(absolute_path.as_ref().is_absolute());
    let mut url = config
        .hyperlinks_file_link_format
        .replace("{path}", &absolute_path.as_ref().to_string_lossy());
    if let Some(host) = &config.hostname {
        url = url.replace("{host}", host)
    }
    let n = line_number.unwrap_or(1);
    url = url.replace("{line}", &format!("{n}"));
    Cow::from(format_osc8_hyperlink(&url, text))
}

fn format_osc8_hyperlink(url: &str, text: &str) -> String {
    format!(
        "{osc}8;;{url}{st}{text}{osc}8;;{st}",
        url = url,
        text = text,
        osc = "\x1b]",
        st = "\x1b\\"
    )
}

#[cfg(not(target_os = "windows"))]
#[cfg(test)]
pub mod tests {
    use std::iter::FromIterator;
    use std::path::PathBuf;

    use pretty_assertions::assert_eq;

    use super::*;

    use crate::{
        tests::integration_test_utils::{self, make_config_from_args, DeltaTest},
        utils,
    };

    #[test]
    fn test_file_hyperlink_line_number_defaults_to_one() {
        let config =
            make_config_from_args(&["--hyperlinks-file-link-format", "file://{path}:{line}"]);

        let result =
            format_osc8_file_hyperlink("/absolute/path/to/file.rs", Some(42), "file.rs", &config);
        assert_eq!(
            result,
            "\u{1b}]8;;file:///absolute/path/to/file.rs:42\u{1b}\\file.rs\u{1b}]8;;\u{1b}\\",
        );

        let result =
            format_osc8_file_hyperlink("/absolute/path/to/file.rs", None, "file.rs", &config);
        assert_eq!(
            result,
            "\u{1b}]8;;file:///absolute/path/to/file.rs:1\u{1b}\\file.rs\u{1b}]8;;\u{1b}\\",
        );
    }

    #[test]
    fn test_formatted_hyperlinks() {
        let config = make_config_from_args(&["--hyperlinks-commit-link-format", "HERE:{commit}"]);

        let line = "001234abcdf";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "\u{1b}]8;;HERE:001234abcdf\u{1b}\\001234abcdf\u{1b}]8;;\u{1b}\\",
        );

        let line = "a2272718f0b398e48652ace17fca85c1962b3fc22"; // length: 41 > 40
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(result, "a2272718f0b398e48652ace17fca85c1962b3fc22",);

        let line = "a2272718f0+b398e48652ace17f,ca85c1962b3fc2";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(result, "\u{1b}]8;;HERE:a2272718f0\u{1b}\\a2272718f0\u{1b}]8;;\u{1b}\\+\u{1b}]8;;\
        HERE:b398e48652ace17f\u{1b}\\b398e48652ace17f\u{1b}]8;;\u{1b}\\,\u{1b}]8;;HERE:ca85c1962b3fc2\
        \u{1b}\\ca85c1962b3fc2\u{1b}]8;;\u{1b}\\");

        let line = "This 01234abcdf Hash";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "This \u{1b}]8;;HERE:01234abcdf\u{1b}\\01234abcdf\u{1b}]8;;\u{1b}\\ Hash",
        );

        let line =
            "Another 01234abcdf hash but also this one: dc623b084ad2dd14fe5d90189cacad5d49bfbfd3!";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "Another \u{1b}]8;;HERE:01234abcdf\u{1b}\\01234abcdf\u{1b}]8;;\u{1b}\\ hash but \
         also this one: \u{1b}]8;;HERE:dc623b084ad2dd14fe5d90189cacad5d49bfbfd3\u{1b}\
         \\dc623b084ad2dd14fe5d90189cacad5d49bfbfd3\u{1b}]8;;\u{1b}\\!"
        );

        let line = "01234abcdf 03043baf30 12abcdef0 12345678";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "\u{1b}]8;;HERE:01234abcdf\u{1b}\\01234abcdf\u{1b}]8;;\u{1b}\\ \u{1b}]8;;\
        HERE:03043baf30\u{1b}\\03043baf30\u{1b}]8;;\u{1b}\\ \u{1b}]8;;HERE:12abcdef0\u{1b}\\\
        12abcdef0\u{1b}]8;;\u{1b}\\ 12345678"
        );
    }

    #[test]
    fn test_commit_hyperlinks_do_not_modify_existing_hyperlinks() {
        let config = make_config_from_args(&["--hyperlinks-commit-link-format", "HERE:{commit}"]);

        for terminator in ["\u{1b}\\", "\u{7}"] {
            let existing = format!(
                "\u{1b}]8;id=1;https://example.org/commit/abcdef0{terminator}abcdef0\u{1b}]8;;{terminator}"
            );
            let line = format!("{existing} then 1234abcd");
            let result = format_commit_line_with_osc8_commit_hyperlink(&line, &config);
            assert_eq!(
                result,
                format!(
                    "{existing} then {}",
                    format_osc8_hyperlink("HERE:1234abcd", "1234abcd")
                )
            );
        }

        let line = "\u{1b}]0;title abcdef0\u{7}x";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(result, line);
    }

    #[test]
    fn test_commit_hyperlinks_on_colored_commit_hash() {
        let config = make_config_from_args(&["--hyperlinks-commit-link-format", "HERE:{commit}"]);

        let line = "\u{1b}[33m9e52d03f\u{1b}[m Update README";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            format!(
                "\u{1b}[33m{}\u{1b}[m Update README",
                format_osc8_hyperlink("HERE:9e52d03f", "9e52d03f")
            )
        );
    }

    #[test]
    fn test_hyperlinks_to_repo() {
        let mut config = make_config_from_args(&["--hyperlinks"]);
        config.git_config = GitConfig::for_testing();

        let line = "This a589ff9debaefdd delta commit";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "This \u{1b}]8;;https://github.com/dandavison/delta/commit/a589ff9debaefdd\u{1b}\
            \\a589ff9debaefdd\u{1b}]8;;\u{1b}\\ delta commit",
        );

        let line =
            "Another a589ff9debaefdd hash but also this one: c5696757c0827349a87daa95415656!";
        let result = format_commit_line_with_osc8_commit_hyperlink(line, &config);
        assert_eq!(
            result,
            "Another \u{1b}]8;;https://github.com/dandavison/delta/commit/a589ff9debaefdd\
        \u{1b}\\a589ff9debaefdd\u{1b}]8;;\u{1b}\\ hash but also this one: \u{1b}]8;;\
        https://github.com/dandavison/delta/commit/c5696757c0827349a87daa95415656\u{1b}\
        \\c5696757c0827349a87daa95415656\u{1b}]8;;\
         \u{1b}\\!"
        );
    }

    #[test]
    fn test_paths_and_hyperlinks_user_in_repo_root_dir() {
        // Expectations are uninfluenced by git's --relative and delta's relative_paths options.
        let input_type = InputType::GitDiff;
        let true_location_of_file_relative_to_repo_root = PathBuf::from("a");
        let git_prefix_env_var = Some("");

        for (delta_relative_paths_option, calling_cmd) in [
            (false, Some("git diff")),
            (false, Some("git diff --relative")),
            (true, Some("git diff")),
            (true, Some("git diff --relative")),
        ] {
            run_test(FilePathsTestCase {
                name: &format!(
                    "delta relative_paths={delta_relative_paths_option} calling_cmd={calling_cmd:?}",
                ),
                true_location_of_file_relative_to_repo_root:
                    true_location_of_file_relative_to_repo_root.as_path(),
                git_prefix_env_var,
                delta_relative_paths_option,
                input_type,
                calling_cmd,
                path_in_delta_input: "a",
                expected_displayed_path: "a",
            })
        }
    }

    #[test]
    fn test_paths_and_hyperlinks_user_in_subdir_file_in_same_subdir() {
        let input_type = InputType::GitDiff;
        let true_location_of_file_relative_to_repo_root = PathBuf::from_iter(&["b", "a"]);
        let git_prefix_env_var = Some("b");

        run_test(FilePathsTestCase {
            name: "b/a from b",
            input_type,
            calling_cmd: Some("git diff"),
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            delta_relative_paths_option: false,
            path_in_delta_input: "b/a",
            expected_displayed_path: "b/a",
        });
        run_test(FilePathsTestCase {
            name: "b/a from b",
            input_type,
            calling_cmd: Some("git diff --relative"),
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            delta_relative_paths_option: false,
            path_in_delta_input: "a",
            // delta saw a and wasn't configured to make any changes
            expected_displayed_path: "a",
        });
        run_test(FilePathsTestCase {
            name: "b/a from b",
            input_type,
            calling_cmd: Some("git diff"),
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            delta_relative_paths_option: true,
            path_in_delta_input: "b/a",
            // delta saw b/a and changed it to a
            expected_displayed_path: "a",
        });
        run_test(FilePathsTestCase {
            name: "b/a from b",
            input_type,
            calling_cmd: Some("git diff --relative"),
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            delta_relative_paths_option: true,
            path_in_delta_input: "a",
            // delta saw a and didn't change it
            expected_displayed_path: "a",
        });
    }

    #[test]
    fn test_paths_and_hyperlinks_user_in_subdir_file_in_different_subdir() {
        let input_type = InputType::GitDiff;
        let true_location_of_file_relative_to_repo_root = PathBuf::from_iter(&["b", "a"]);
        let git_prefix_env_var = Some("c");

        run_test(FilePathsTestCase {
            name: "b/a from c",
            input_type,
            calling_cmd: Some("git diff"),
            delta_relative_paths_option: false,
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            path_in_delta_input: "b/a",
            expected_displayed_path: "b/a",
        });
        run_test(FilePathsTestCase {
            name: "b/a from c",
            input_type,
            calling_cmd: Some("git diff --relative"),
            delta_relative_paths_option: false,
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            path_in_delta_input: "../b/a",
            expected_displayed_path: "../b/a",
        });
        run_test(FilePathsTestCase {
            name: "b/a from c",
            input_type,
            calling_cmd: Some("git diff"),
            delta_relative_paths_option: true,
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var,
            path_in_delta_input: "b/a",
            expected_displayed_path: "../b/a",
        });
    }

    #[test]
    fn test_paths_and_hyperlinks_git_grep_user_in_root() {
        let input_type = InputType::Grep;
        let true_location_of_file_relative_to_repo_root = PathBuf::from_iter(&["b", "a.txt"]);

        run_test(FilePathsTestCase {
            name: "git grep: b/a.txt from root dir",
            input_type,
            calling_cmd: Some("git grep foo"),
            delta_relative_paths_option: false,
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var: Some(""),
            path_in_delta_input: "b/a.txt",
            expected_displayed_path: "b/a.txt:",
        });
    }

    #[test]
    fn test_paths_and_hyperlinks_grep_user_in_subdir_file_in_same_subdir() {
        _run_test_grep_user_in_subdir_file_in_same_subdir(Some("git grep foo"));
        _run_test_grep_user_in_subdir_file_in_same_subdir(Some("rg foo"));
    }

    fn _run_test_grep_user_in_subdir_file_in_same_subdir(calling_cmd: Option<&str>) {
        let input_type = InputType::Grep;
        let true_location_of_file_relative_to_repo_root = PathBuf::from_iter(&["b", "a.txt"]);
        run_test(FilePathsTestCase {
            name: "git grep: b/a.txt from b/ dir",
            input_type,
            calling_cmd,
            delta_relative_paths_option: false,
            true_location_of_file_relative_to_repo_root:
                true_location_of_file_relative_to_repo_root.as_path(),
            git_prefix_env_var: Some("b/"),
            path_in_delta_input: "a.txt",
            expected_displayed_path: "a.txt:",
        });
    }

    #[test]
    fn test_paths_and_hyperlinks_diff_stat_user_in_subdir() {
        for (calling_cmd, path_in_delta_input) in [
            ("git diff --stat", "b/a.txt"),
            ("git diff --stat --relative", "a.txt"),
        ] {
            let config = make_config_for_user_in_subdir_b(&["--relative-paths"], None);
            DeltaTest::with_config(&config)
                .with_calling_process(calling_cmd)
                .with_input(&format!(" {path_in_delta_input} | 2 +-\n"))
                .expect_raw_contains(&format!(
                    " {} ",
                    make_expected_hyperlink_for_file_b_a_txt("a.txt")
                ));
        }
    }

    #[test]
    fn test_paths_and_hyperlinks_diff_relative_git_config_user_in_subdir() {
        let git_config = b"[diff]\n    relative = true\n";
        for relative_paths_option in [&[][..], &["--relative-paths"]] {
            let config = make_config_for_user_in_subdir_b(relative_paths_option, Some(git_config));
            DeltaTest::with_config(&config)
                .with_calling_process("git diff")
                .with_input(&GIT_DIFF_OUTPUT.replace("__path__", "a.txt"))
                .expect_raw_contains(&format!(
                    "Δ {}",
                    make_expected_hyperlink_for_file_b_a_txt("a.txt")
                ));
        }
        let config = make_config_for_user_in_subdir_b(&["--relative-paths"], Some(git_config));
        DeltaTest::with_config(&config)
            .with_calling_process("git diff --stat")
            .with_input(" a.txt | 2 +-\n")
            .expect_raw_contains(&format!(
                " {} ",
                make_expected_hyperlink_for_file_b_a_txt("a.txt")
            ));
        // --no-relative overrides diff.relative
        DeltaTest::with_config(&config)
            .with_calling_process("git diff --no-relative")
            .with_input(&GIT_DIFF_OUTPUT.replace("__path__", "b/a.txt"))
            .expect_raw_contains(&format!(
                "Δ {}",
                make_expected_hyperlink_for_file_b_a_txt("a.txt")
            ));
    }

    /// Config for delta invoked by git as its pager, with the user in directory b of the repo.
    fn make_config_for_user_in_subdir_b(args: &[&str], git_config: Option<&[u8]>) -> Config {
        let args = [
            &[
                "--navigate",
                "--hyperlinks",
                "--hyperlinks-file-link-format",
                "{path}",
            ],
            args,
        ]
        .concat();
        let git_config_path = "delta__test_paths_and_hyperlinks_user_in_subdir.gitconfig";
        let mut config = integration_test_utils::make_config_from_args_and_git_config(
            &args,
            git_config,
            git_config.map(|_| git_config_path),
        );
        if git_config.is_some() {
            std::fs::remove_file(git_config_path).unwrap();
        }
        config.cwd_relative_to_repo_root = Some("b".into());
        config.cwd_of_user_shell_process = utils::path::cwd_of_user_shell_process(
            config.cwd_of_delta_process.as_ref(),
            config.cwd_relative_to_repo_root.as_deref(),
        );
        config
    }

    fn make_expected_hyperlink_for_file_b_a_txt(text: &str) -> String {
        let path = utils::path::fake_delta_cwd_for_tests().join(PathBuf::from_iter(["b", "a.txt"]));
        format_osc8_hyperlink(&path.to_string_lossy(), text)
    }

    const GIT_DIFF_OUTPUT: &str = r#"
diff --git a/__path__ b/__path__
index 587be6b..975fbec 100644
--- a/__path__
+++ b/__path__
@@ -1 +1 @@
-x
+y
    "#;

    const GIT_GREP_OUTPUT: &str = "\
__path__:  some matching line
";

    struct FilePathsTestCase<'a> {
        // True location of file in repo
        true_location_of_file_relative_to_repo_root: &'a Path,

        // Git spawns delta from repo root, and stores in this env var the cwd in which the user invoked delta.
        git_prefix_env_var: Option<&'a str>,

        delta_relative_paths_option: bool,
        input_type: InputType,
        calling_cmd: Option<&'a str>,
        path_in_delta_input: &'a str,
        expected_displayed_path: &'a str,
        #[allow(dead_code)]
        name: &'a str,
    }

    #[derive(Debug)]
    enum GitDiffRelative {
        Yes,
        No,
    }

    #[derive(Debug)]
    enum CallingProcess {
        GitDiff(GitDiffRelative),
        GitGrep,
        OtherGrep,
    }

    #[derive(Clone, Copy, Debug)]
    enum InputType {
        GitDiff,
        Grep,
    }

    impl<'a> FilePathsTestCase<'a> {
        pub fn get_args(&self) -> Vec<String> {
            let mut args = vec![
                "--navigate", // helps locate the file path in the output
                "--line-numbers",
                "--hyperlinks",
                "--hyperlinks-file-link-format",
                "{path}",
                "--grep-file-style",
                "raw",
                "--grep-line-number-style",
                "raw",
                "--grep-output-type",
                "classic",
                "--hunk-header-file-style",
                "raw",
                "--hunk-header-line-number-style",
                "raw",
                "--line-numbers-plus-style",
                "raw",
                "--line-numbers-left-style",
                "raw",
                "--line-numbers-right-style",
                "raw",
                "--line-numbers-left-format",
                "{nm}અ",
                "--line-numbers-right-format",
                "{np}જ",
            ];
            if self.delta_relative_paths_option {
                args.push("--relative-paths");
            }
            args.iter().map(|s| s.to_string()).collect()
        }

        pub fn calling_process(&self) -> CallingProcess {
            match (&self.input_type, self.calling_cmd) {
                (InputType::GitDiff, Some(s)) if s.starts_with("git diff --relative") => {
                    CallingProcess::GitDiff(GitDiffRelative::Yes)
                }
                (InputType::GitDiff, Some(s)) if s.starts_with("git diff") => {
                    CallingProcess::GitDiff(GitDiffRelative::No)
                }
                (InputType::Grep, Some(s)) if s.starts_with("git grep") => CallingProcess::GitGrep,
                (InputType::Grep, Some(s)) if s.starts_with("rg") => CallingProcess::OtherGrep,
                (InputType::Grep, None) => CallingProcess::GitGrep,
                _ => panic!(
                    "Unexpected calling spec: {:?} {:?}",
                    self.input_type, self.calling_cmd
                ),
            }
        }

        pub fn path_in_git_output(&self) -> String {
            match self.calling_process() {
                CallingProcess::GitDiff(GitDiffRelative::No) => self
                    .true_location_of_file_relative_to_repo_root
                    .to_string_lossy()
                    .to_string(),
                CallingProcess::GitDiff(GitDiffRelative::Yes) => pathdiff::diff_paths(
                    self.true_location_of_file_relative_to_repo_root,
                    self.git_prefix_env_var.unwrap(),
                )
                .unwrap()
                .to_string_lossy()
                .into(),
                _ => panic!("Unexpected calling process: {:?}", self.calling_process()),
            }
        }

        /// Return the relative path as it would appear in grep output, i.e. accounting for facts
        /// such as that the user may have invoked the grep command from a non-root directory
        /// in the repo.
        pub fn path_in_grep_output(&self) -> String {
            use CallingProcess::*;
            match (self.calling_process(), self.git_prefix_env_var) {
                (GitGrep, None) => self
                    .true_location_of_file_relative_to_repo_root
                    .to_string_lossy()
                    .into(),
                (GitGrep, Some(dir)) => {
                    // Delta must have been invoked as core.pager since GIT_PREFIX env var is set.
                    // Note that it is possible that `true_location_of_file_relative_to_repo_root`
                    // is not under `git_prefix_env_var` since one can do things like `git grep foo
                    // ..`
                    pathdiff::diff_paths(self.true_location_of_file_relative_to_repo_root, dir)
                        .unwrap()
                        .to_string_lossy()
                        .into()
                }
                (OtherGrep, None) => {
                    // Output from e.g. rg has been piped to delta.
                    // Therefore
                    // (a) the cwd that the delta process reports is the user's shell process cwd
                    // (b) the file in question must be under this cwd
                    // (c) grep output will contain the path relative to this cwd

                    // So to compute the path as it would appear in grep output, we could form the
                    // absolute path to the file and strip off the config.cwd_of_delta_process
                    // prefix. The absolute path to the file could be constructed as (absolute path
                    // to repo root) + true_location_of_file_relative_to_repo_root). But I don't
                    // think we know the absolute path to repo root.
                    panic!("Not implemented")
                }
                _ => panic!("Not implemented"),
            }
        }

        pub fn expected_hyperlink_path(&self) -> PathBuf {
            utils::path::fake_delta_cwd_for_tests()
                .join(self.true_location_of_file_relative_to_repo_root)
        }
    }

    fn run_test(test_case: FilePathsTestCase) {
        let mut config = integration_test_utils::make_config_from_args(
            test_case
                .get_args()
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<&str>>()
                .as_slice(),
        );
        // The test is simulating delta invoked by git hence these are the same
        config.cwd_relative_to_repo_root = test_case.git_prefix_env_var.map(|s| s.to_string());
        config.cwd_of_user_shell_process = utils::path::cwd_of_user_shell_process(
            config.cwd_of_delta_process.as_ref(),
            config.cwd_relative_to_repo_root.as_deref(),
        );
        let mut delta_test = DeltaTest::with_config(&config);
        if let Some(cmd) = test_case.calling_cmd {
            delta_test = delta_test.with_calling_process(cmd)
        }
        let delta_test = match test_case.calling_process() {
            CallingProcess::GitDiff(_) => {
                assert_eq!(
                    test_case.path_in_delta_input,
                    test_case.path_in_git_output()
                );
                delta_test
                    .with_input(&GIT_DIFF_OUTPUT.replace("__path__", test_case.path_in_delta_input))
            }
            CallingProcess::GitGrep => {
                assert_eq!(
                    test_case.path_in_delta_input,
                    test_case.path_in_grep_output()
                );
                delta_test
                    .with_input(&GIT_GREP_OUTPUT.replace("__path__", test_case.path_in_delta_input))
            }
            CallingProcess::OtherGrep => delta_test
                .with_input(&GIT_GREP_OUTPUT.replace("__path__", test_case.path_in_delta_input)),
        };
        let make_expected_hyperlink = |text| {
            format_osc8_hyperlink(&test_case.expected_hyperlink_path().to_string_lossy(), text)
        };
        match test_case.calling_process() {
            CallingProcess::GitDiff(_) => {
                let line_number = "1";
                delta_test
                    .inspect_raw()
                    // file hyperlink
                    .expect_raw_contains(&format!(
                        "Δ {}",
                        make_expected_hyperlink(test_case.expected_displayed_path)
                    ))
                    // hunk header hyperlink
                    .expect_raw_contains(&format!("• {}", make_expected_hyperlink(line_number)))
                    // line number hyperlink
                    .expect_raw_contains(&format!("અ{}જ", make_expected_hyperlink(line_number)));
            }
            CallingProcess::GitGrep | CallingProcess::OtherGrep => {
                delta_test
                    .inspect_raw()
                    .expect_raw_contains(&make_expected_hyperlink(
                        test_case.expected_displayed_path,
                    ));
            }
        }
    }

    #[test]
    fn test_github_issue_and_pr_hyperlinks_in_commit_message() {
        let mut config = make_config_from_args(&["--hyperlinks"]);
        config.git_config = GitConfig::for_testing();

        let input = "\
commit a589ff9debaefdd
Author: Dan Davison <dandavison7@gmail.com>
Date:   Sat Dec 6 10:00:00 2026 -0500

    delta rgi (#2397)

    Fixes #42, #99 and rust-lang/rust#12345.
    Ignore #0 #000 #123abc &#123; ##123 https://example.com/page#123 https://example.com/#123 https://github.com/a/b#123.

diff --git a/src/foo.rs b/src/foo.rs
index 1111111..2222222 100644
--- a/src/foo.rs
+++ b/src/foo.rs
@@ -1 +1 @@
-let x = 1;
+let x = 2; // Fixes #999
Submodule sub 1111111..2222222:
  > Submodule fix (#888)
";
        let output = integration_test_utils::run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/issues/2397",
            "#2397"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/issues/42",
            "#42"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/issues/99",
            "#99"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/rust-lang/rust/issues/12345",
            "rust-lang/rust#12345"
        )));
        // False positives and non-commit-message lines must not be linked.
        assert!(!output.contains("/issues/0\x1b"));
        assert!(!output.contains("/issues/000\x1b"));
        assert!(!output.contains("/issues/123\x1b"));
        assert!(!output.contains("/issues/999\x1b"));
        assert!(!output.contains("/issues/888\x1b"));
    }

    #[test]
    fn test_github_issue_and_pr_hyperlinks_in_oneline_log() {
        let mut config = make_config_from_args(&["--hyperlinks"]);
        config.git_config = GitConfig::for_testing();

        let input = "\
2d54add3 delta rgi (#2397)
\x1b[33m#42\x1b[0m leading colored issue
Already \x1b]8;;https://example.com\x1b\\#77\x1b]8;;\x1b\\ linked
";
        let output = integration_test_utils::run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/commit/2d54add3",
            "2d54add3"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/issues/2397",
            "#2397"
        )));
        assert!(output.contains(&format!(
            "\x1b[33m{}\x1b[0m leading colored issue",
            format_osc8_hyperlink("https://github.com/dandavison/delta/issues/42", "#42")
        )));
        assert!(!output.contains("/issues/77"));
    }

    #[test]
    fn test_github_issue_and_pr_hyperlinks_in_styled_commit_header() {
        let mut config = make_config_from_args(&["--hyperlinks", "--commit-style", "blue"]);
        config.git_config = GitConfig::for_testing();

        let input = "commit a589ff9debaefdd Fix bug (#2397)\n";
        let output = integration_test_utils::run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/commit/a589ff9debaefdd",
            "a589ff9debaefdd"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.com/dandavison/delta/issues/2397",
            "#2397"
        )));
    }

    #[test]
    fn test_no_github_issue_hyperlinks_when_hyperlinks_disabled() {
        let mut config = make_config_from_args(&[]);
        config.git_config = GitConfig::for_testing();

        let input = "2d54add3 delta rgi (#2397)\n";
        let output = integration_test_utils::run_delta(input, &config);

        assert!(!output.contains("\x1b]8;"));
    }
}

#[cfg(test)]
mod custom_host_tests {
    use super::*;
    use crate::tests::integration_test_utils::{
        make_config_from_args, make_config_from_args_and_git_config, run_delta,
    };

    #[test]
    fn test_custom_github_enterprise_commit_and_issue_hyperlinks() {
        let mut config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "github.company.com => github",
        ]);
        config.git_config =
            GitConfig::for_testing_with_remote_url("git@github.company.com:acme/service.git");

        let input = "2d54add3 Fix bug (#42) and see acme/other#7\n";
        let output = run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/service/commit/2d54add3",
            "2d54add3"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/service/issues/42",
            "#42"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/other/issues/7",
            "acme/other#7"
        )));
    }

    #[test]
    fn test_custom_gitlab_subgroup_commit_and_issue_hyperlinks() {
        let mut config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "http://gitlab.internal:8080 => gitlab",
        ]);
        config.git_config =
            GitConfig::for_testing_with_remote_url("http://gitlab.internal:8080/team/sub/repo.git");

        let input = "a589ff9d Refactor (#123)\n";
        let output = run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "http://gitlab.internal:8080/team/sub/repo/-/commit/a589ff9d",
            "a589ff9d"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "http://gitlab.internal:8080/team/sub/repo/-/issues/123",
            "#123"
        )));
    }

    #[test]
    fn test_hyperlinks_host_types_loaded_from_gitconfig() {
        let path = std::env::temp_dir().join(format!(
            "delta_test_host_types_{}_{}.gitconfig",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_str().unwrap();
        let contents = b"\
[delta]
    hyperlinks = true
    hyperlinks-host-types = github.company.com => github
";
        let mut config = make_config_from_args_and_git_config(&[], Some(contents), Some(path_str));
        assert!(config.hyperlinks);
        config.git_config =
            GitConfig::for_testing_with_remote_url("git@github.company.com:acme/app.git");

        let output = run_delta("deadbeef Fix (#9)\n", &config);
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/app/commit/deadbeef",
            "deadbeef"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/app/issues/9",
            "#9"
        )));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn test_commit_link_format_overrides_host_types_for_commits() {
        let mut config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "github.company.com => github",
            "--hyperlinks-commit-link-format",
            "https://override.example/c/{commit}",
        ]);
        config.git_config =
            GitConfig::for_testing_with_remote_url("git@github.company.com:acme/service.git");

        let input = "2d54add3 Fix bug (#42)\n";
        let output = run_delta(input, &config);

        assert!(output.contains(&format_osc8_hyperlink(
            "https://override.example/c/2d54add3",
            "2d54add3"
        )));
        assert!(output.contains(&format_osc8_hyperlink(
            "https://github.company.com/acme/service/issues/42",
            "#42"
        )));
    }

    #[test]
    fn test_http_and_https_origins_route_independently() {
        let mut https_config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "https://git.example.org:443 => gitlab, http://git.example.org:80 => gitea",
        ]);
        https_config.git_config =
            GitConfig::for_testing_with_remote_url("https://git.example.org:443/org/repo.git");

        let https_output = run_delta("2d54add3 Fix (#1)\n", &https_config);
        assert!(https_output.contains(&format_osc8_hyperlink(
            "https://git.example.org/org/repo/-/commit/2d54add3",
            "2d54add3"
        )));
        assert!(https_output.contains(&format_osc8_hyperlink(
            "https://git.example.org/org/repo/-/issues/1",
            "#1"
        )));

        let mut http_config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "https://git.example.org:443 => gitlab, http://git.example.org:80 => gitea",
        ]);
        http_config.git_config =
            GitConfig::for_testing_with_remote_url("http://git.example.org:80/org/repo.git");

        let http_output = run_delta("2d54add3 Fix (#1)\n", &http_config);
        assert!(http_output.contains(&format_osc8_hyperlink(
            "http://git.example.org/org/repo/commit/2d54add3",
            "2d54add3"
        )));
        assert!(http_output.contains(&format_osc8_hyperlink(
            "http://git.example.org/org/repo/issues/1",
            "#1"
        )));
    }

    #[test]
    fn test_ambiguous_ssh_skips_auto_links_but_allows_commit_override() {
        let mut config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "http://git.example.org:8080 => gitea, https://git.example.org:8443 => gitlab",
        ]);
        config.git_config =
            GitConfig::for_testing_with_remote_url("git@git.example.org:org/repo.git");

        let output = run_delta("2d54add3 Fix (#1)\n", &config);
        assert!(!output.contains("\x1b]8;"));

        let mut override_config = make_config_from_args(&[
            "--hyperlinks",
            "--hyperlinks-host-types",
            "http://git.example.org:8080 => gitea, https://git.example.org:8443 => gitlab",
            "--hyperlinks-commit-link-format",
            "https://override.example/c/{commit}",
        ]);
        override_config.git_config =
            GitConfig::for_testing_with_remote_url("git@git.example.org:org/repo.git");

        let override_output = run_delta("2d54add3 Fix (#1)\n", &override_config);
        assert!(override_output.contains(&format_osc8_hyperlink(
            "https://override.example/c/2d54add3",
            "2d54add3"
        )));
        assert!(!override_output.contains("/issues/1"));
    }
}
