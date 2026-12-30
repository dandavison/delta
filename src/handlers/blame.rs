use chrono::{DateTime, FixedOffset};
use lazy_static::lazy_static;
use regex::Regex;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::ansi::measure_text_width;
use crate::color;
use crate::config;
use crate::config::delta_unreachable;
use crate::delta::{State, StateMachine};
use crate::fatal;
use crate::features::hyperlinks;
use crate::format::{self, FormatStringSimple, Placeholder};
use crate::format::{make_placeholder_regex, parse_line_number_format};
use crate::paint::{self, BgShouldFill, StyleSectionSpecifier};
use crate::style::Style;
use crate::utils::process;

#[derive(Clone, Debug)]
pub enum BlameLineNumbers {
    // "none" equals a fixed string with just a separator
    On(FormatStringSimple),
    PerBlock(FormatStringSimple),
    Every(usize, FormatStringSimple),
}

impl StateMachine<'_> {
    /// If this is a line of git blame output then render it accordingly. If
    /// this is the first blame line, then set the syntax-highlighter language
    /// according to delta.default-language.
    pub fn handle_blame_line(&mut self) -> std::io::Result<bool> {
        // TODO: It should be possible to eliminate some of the .clone()s and
        // .to_owned()s.
        let mut handled_line = false;
        self.painter.emit()?;
        let (previous_key, try_parse) = match &self.state {
            State::Blame(key) => (Some(key.clone()), true),
            State::Unknown => (None, true),
            _ => (None, false),
        };
        if try_parse {
            let line = self.line.to_owned();
            if let Some(blame) = parse_git_blame_line(&line, &self.config.blame_timestamp_format) {
                // Format blame metadata
                let format_data = format::parse_line_number_format(
                    &self.config.blame_format,
                    &BLAME_PLACEHOLDER_REGEX,
                    false,
                );
                let mut formatted_blame_metadata =
                    format_blame_metadata(&format_data, &blame, self.config);
                let key = formatted_blame_metadata.clone();
                let is_repeat = previous_key.as_deref() == Some(&key);
                if is_repeat {
                    formatted_blame_metadata =
                        " ".repeat(measure_text_width(&formatted_blame_metadata))
                };
                let metadata_style =
                    self.blame_metadata_style(&key, previous_key.as_deref(), is_repeat);
                let code_style = self.config.blame_code_style.unwrap_or(metadata_style);
                let separator_style = self.config.blame_separator_style.unwrap_or(code_style);

                let (nr_prefix, line_number, nr_suffix) = format_blame_line_number(
                    &self.config.blame_separator_format,
                    blame.line_number,
                    is_repeat,
                );

                write!(
                    self.painter.writer,
                    "{}{}{}{}",
                    metadata_style.paint(&formatted_blame_metadata),
                    separator_style.paint(nr_prefix),
                    metadata_style.paint(&line_number),
                    separator_style.paint(nr_suffix),
                )?;

                // Emit syntax-highlighted code
                if self.state == State::Unknown {
                    self.painter.set_syntax(self.get_filename().as_deref());
                    self.painter.set_highlighter();
                }
                self.state = State::Blame(key);
                self.painter.syntax_highlight_and_paint_line(
                    &format!("{}\n", blame.code),
                    StyleSectionSpecifier::Style(code_style),
                    self.state.clone(),
                    BgShouldFill::default(),
                );
                handled_line = true
            }
        }
        Ok(handled_line)
    }

    fn get_filename(&self) -> Option<String> {
        match &*process::calling_process() {
            process::CallingProcess::GitBlame(command_line) => command_line.last_arg.clone(),
            _ => None,
        }
    }

    fn blame_metadata_style(
        &mut self,
        key: &str,
        previous_key: Option<&str>,
        is_repeat: bool,
    ) -> Style {
        let mut style = match paint::parse_style_sections(&self.raw_line, self.config).first() {
            Some((style, _)) if style != &Style::default() => {
                // Something like `blame.coloring = highlightRecent` is in effect; honor
                // the color from git, subject to map-styles.
                *style
            }
            _ => {
                // Compute the color ourselves.
                let color = self.get_color(key, previous_key, is_repeat);
                // TODO: This will often be pointlessly updating a key with the
                // value it already has. It might be nicer to do this (and
                // compute the style) in get_color(), but as things stand the
                // borrow checker won't permit that.
                let style = Style::from_colors(
                    None,
                    color::parse_color(&color, true, self.config.git_config()),
                );
                self.blame_key_colors.insert(key.to_owned(), color);
                style
            }
        };

        style.is_syntax_highlighted = true;
        style
    }

    fn get_color(&self, this_key: &str, previous_key: Option<&str>, is_repeat: bool) -> String {
        // Determine color for this line
        let previous_key_color = match previous_key {
            Some(previous_key) => self.blame_key_colors.get(previous_key),
            None => None,
        };

        match (
            self.blame_key_colors.get(this_key),
            previous_key_color,
            is_repeat,
        ) {
            (Some(key_color), Some(previous_key_color), true) => {
                debug_assert!(key_color == previous_key_color);
                // Repeated key: assign same color
                key_color.to_owned()
            }
            (None, Some(previous_key_color), false) => {
                // The key has no color: assign the next color that differs
                // from previous key.
                self.get_next_color(Some(previous_key_color))
            }
            (None, None, _) => {
                // The key has no color, and either there is no previous key or
                // the previous line used a color from git rather than the palette.
                self.get_next_color(None)
            }
            (Some(key_color), Some(previous_key_color), false) => {
                if key_color != previous_key_color {
                    // Consecutive keys differ without a collision
                    key_color.to_owned()
                } else {
                    // Consecutive keys differ; prevent color collision
                    self.get_next_color(Some(key_color))
                }
            }
            (Some(key_color), None, false) => {
                // The previous line used a color from git rather than the palette,
                // so reuse this key's palette color.
                key_color.to_owned()
            }
            (None, Some(_), true) | (Some(_), None, true) => {
                delta_unreachable("is_repeat requires this_key and previous_key to match.")
            }
        }
    }

    fn get_next_color(&self, other_than_color: Option<&str>) -> String {
        let n_keys = self.blame_key_colors.len();
        let n_colors = self.config.blame_palette.len();
        let color = self.config.blame_palette[n_keys % n_colors].clone();
        if Some(color.as_str()) != other_than_color {
            color
        } else {
            self.config.blame_palette[(n_keys + 1) % n_colors].clone()
        }
    }
}

#[derive(Debug)]
pub struct BlameLine<'a> {
    pub commit: &'a str,
    /// The file name, if git printed one (e.g. `git blame -C` or `-f`).
    pub file: Option<&'a str>,
    /// The width in bytes that git padded the file name to, which is the same on every line.
    pub file_column_width: usize,
    pub author: &'a str,
    /// The timestamp as git printed it.
    pub timestamp: &'a str,
    /// The timestamp parsed using blame-timestamp-format. This is None when git blame
    /// was asked for a different date format (e.g. `--date=relative`).
    pub time: Option<DateTime<FixedOffset>>,
    pub line_number: usize,
    pub code: &'a str,
}

// E.g.
//ea82f2d0 (Dan Davison       2021-08-22 18:20:19 -0700 120)             let mut handled_line = self.handle_key_meta_header_line()?

lazy_static! {
    static ref BLAME_LINE_REGEX: Regex = Regex::new(
        r"(?x)
^
(
    \^?[?*]?[0-9a-f]{4,64} # commit hash (in full: 40 digits, or 64 in a SHA-256 repository),
                           # optionally prefixed by markers: ^ boundary commit,
                           # ? ignored line (blame.markIgnoredLines),
                           # * unblamable line (blame.markUnblamableLines)
    |
    [?*]?\ +               # boundary commit hash blanked by `git blame -b`, optionally with a marker
)
(?:\ +([^\ ](?:.*?[^\ ])??))??  # optional file name (lazy so the first ' (' opens the author)
((?:\ +[0-9]+)?\ *)             # padding of the file name, after the original line number if `git blame -n`
[\ ]
\(                 # open ( is the first one after a space, so a path that starts with ( or contains ` (`
                   # is not supported: author names may contain ` (` too (which is more likely)
(
    [^\ ](?:.*?[^\ ])??  # author name (lazy, since some timestamp formats contain spaces)
)
[\ ]+
(                  # timestamp, in one of the formats that `git blame --date` produces
    [0-9]{4}-[0-9]{2}-[0-9]{2}\ [0-9]{2}:[0-9]{2}:[0-9]{2}\ [-+][0-9]{4}  # iso (the default)
    | [0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:Z|[-+][0-9]{2}:[0-9]{2})  # iso-strict
    | [0-9]{4}-[0-9]{2}-[0-9]{2}  # short
    | [A-Z][a-z]{2},\ [0-9]{1,2}\ [A-Z][a-z]{2}\ [0-9]{4}\ [0-9]{2}:[0-9]{2}:[0-9]{2}\ [-+][0-9]{4}  # rfc
    | [A-Z][a-z]{2}\ [A-Z][a-z]{2}\ [0-9]{1,2}\ [0-9]{2}:[0-9]{2}:[0-9]{2}\ [0-9]{4}(?:\ [-+][0-9]{4})?  # default, local
    | [0-9]+\ [a-z]+(?:,\ [0-9]+\ [a-z]+)?\ ago | in\ the\ future  # relative, human
    | [A-Z][a-z]{2}\ [0-9]{1,2}\ [0-9]{4}  # human, an earlier year
    | [A-Z][a-z]{2}\ [A-Z][a-z]{2}\ [0-9]{1,2}\ [0-9]{2}:[0-9]{2}  # human, this year
    | [A-Z][a-z]{2}\ [0-9]{2}:[0-9]{2}(?:\ [-+][0-9]{4})?  # human, the last few days
    | [0-9]+(?:\ [-+][0-9]{4})?  # unix, raw
)
[\ ]+
(
    [0-9]+        # line number
)
\)                # close )
(
    .*            # code, with leading space
)
$
"
    )
    .unwrap();
}

pub fn parse_git_blame_line<'a>(line: &'a str, timestamp_format: &str) -> Option<BlameLine<'a>> {
    let caps = BLAME_LINE_REGEX.captures(line)?;

    let commit = caps.get(1).unwrap().as_str().trim();
    let file = caps.get(2).map(|file| file.as_str());
    let file_column_width = file.map_or(0, |file| file.len() + caps.get(3).unwrap().as_str().len());
    let author = caps.get(4).unwrap().as_str();
    let timestamp = caps.get(5).unwrap().as_str();

    let time = DateTime::parse_from_str(timestamp, timestamp_format).ok();

    let line_number = caps.get(6).unwrap().as_str().parse::<usize>().ok()?;

    let code = caps.get(7).unwrap().as_str();

    Some(BlameLine {
        commit,
        file,
        file_column_width,
        author,
        timestamp,
        time,
        line_number,
        code,
    })
}

lazy_static! {
    // line numbers (`{n}`) change with every line and are set separately via `blame-separator-format`
    pub static ref BLAME_PLACEHOLDER_REGEX: Regex =
        format::make_placeholder_regex(&["timestamp", "author", "initials", "commit", "file"]);
}

pub fn format_blame_metadata(
    format_data: &[format::FormatStringPlaceholderData],
    blame: &BlameLine,
    config: &config::Config,
) -> String {
    let mut s = String::new();
    let mut suffix = "";
    for placeholder in format_data {
        s.push_str(placeholder.prefix.as_str());

        let alignment_spec = placeholder.alignment_spec.unwrap_or(format::Align::Left);
        let default_width = match placeholder.placeholder {
            Some(Placeholder::Str("file")) => blame.file_column_width,
            _ => 15,
        };
        let width = placeholder.width.unwrap_or(default_width);

        let field = match placeholder.placeholder {
            Some(Placeholder::Str("timestamp")) => {
                Some(match (blame.time, &config.blame_timestamp_output_format) {
                    (Some(time), Some(time_format)) => {
                        Cow::from(time.format(time_format).to_string())
                    }
                    (Some(time), None) => {
                        Cow::from(chrono_humanize::HumanTime::from(time).to_string())
                    }
                    (None, _) => Cow::from(blame.timestamp),
                })
            }
            Some(Placeholder::Str("author")) => Some(Cow::from(blame.author)),
            Some(Placeholder::Str("initials")) => Some(Cow::from(initials(blame.author))),
            Some(Placeholder::Str("commit")) if config.hyperlinks => Some(
                hyperlinks::format_commit_hash_with_osc8_hyperlink(blame.commit, config),
            ),
            Some(Placeholder::Str("commit")) => Some(Cow::from(blame.commit)),
            Some(Placeholder::Str("file")) => Some(Cow::from(blame.file.unwrap_or(""))),
            None => None,
            _ => unreachable!("Unexpected `git blame` input"),
        };
        if let Some(field) = field {
            // Pad to a display width: zero-width modifiers need extra chars of padding, double-width
            // characters need fewer.
            let char_width = (width + field.as_ref().chars().count())
                .saturating_sub(UnicodeWidthStr::width(field.as_ref()));
            s.push_str(&format::pad(
                &field,
                char_width,
                alignment_spec,
                placeholder.precision,
            ))
        }
        suffix = placeholder.suffix.as_str();
    }
    s.push_str(suffix);
    s
}

/// The first grapheme of each whitespace-separated word, e.g. "John Doe" -> "JD".
fn initials(author: &str) -> String {
    author
        .split_whitespace()
        .filter_map(|word| word.graphemes(true).next())
        .collect()
}

pub fn format_blame_line_number(
    format: &BlameLineNumbers,
    line_number: usize,
    is_repeat: bool,
) -> (&str, String, &str) {
    let (format, empty) = match &format {
        BlameLineNumbers::PerBlock(format) => (format, is_repeat),
        BlameLineNumbers::Every(n, format) => {
            (format, is_repeat && !line_number.is_multiple_of(*n))
        }
        BlameLineNumbers::On(format) => (format, false),
    };
    let mut result = String::new();

    // depends on defaults being set when parsing arguments
    let line_number = if let Some(width) = format.width {
        format::pad(line_number, width, format.alignment_spec.unwrap(), None)
    } else {
        String::new()
    };

    if empty {
        for _ in 0..measure_text_width(&line_number) {
            result.push(' ');
        }
    } else {
        result.push_str(&line_number);
    }

    (format.prefix.as_str(), result, format.suffix.as_str())
}

pub fn parse_blame_line_numbers(arg: &str) -> BlameLineNumbers {
    if arg == "none" {
        return BlameLineNumbers::On(crate::format::FormatStringSimple::only_string("│"));
    }

    let regex = make_placeholder_regex(&["n"]);
    let f = match parse_line_number_format(arg, &regex, false) {
        v if v.len() > 1 => {
            fatal("Too many format arguments numbers for blame-line-numbers".to_string())
        }
        mut v => v.pop().unwrap(),
    };

    let set_defaults = |mut format: crate::format::FormatStringSimple| {
        format.width = format.width.or(Some(4));
        format.alignment_spec = format.alignment_spec.or(Some(crate::format::Align::Center));

        format
    };

    if f.placeholder.is_none() {
        return BlameLineNumbers::On(crate::format::FormatStringSimple::only_string(
            f.suffix.as_str(),
        ));
    }

    match f.fmt_type.as_str() {
        t if t.is_empty() || t == "every" => BlameLineNumbers::On(set_defaults(f.into_simple())),
        "block" => BlameLineNumbers::PerBlock(set_defaults(f.into_simple())),
        every_n if every_n.starts_with("every-") => {
            let n = every_n["every-".len()..]
                .parse::<usize>()
                .unwrap_or_else(|err| {
                    fatal(format!(
                        "Invalid number for blame-line-numbers in every-N argument: {err}",
                    ))
                });

            if n > 1 {
                BlameLineNumbers::Every(n, set_defaults(f.into_simple()))
            } else {
                BlameLineNumbers::On(set_defaults(f.into_simple()))
            }
        }
        t => fatal(format!(
            "Invalid format type \"{t}\" for blame-line-numbers",
        )),
    }
}

#[cfg(test)]
mod tests {
    use itertools::Itertools;
    use std::{collections::HashMap, io::Cursor};

    use crate::tests::integration_test_utils::{self, DeltaTest};

    use super::*;

    #[test]
    fn test_blame_line_regex() {
        for line in &[
            "ea82f2d0 (Dan Davison       2021-08-22 18:20:19 -0700 120)             let mut handled_line = self.handle_commit_meta_header_line()?",
            "b2257cfa (Dan Davison  2020-07-18 15:34:43 -0400   1) use std::borrow::Cow;",
            "^35876eaa (Nicholas Marriott 2009-06-01 22:58:49 +0000   38) /* Default grid cell data. */",
        ] {
            let caps = BLAME_LINE_REGEX.captures(line);
            assert!(caps.is_some());
            assert!(parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").is_some());
        }
    }

    #[test]
    fn test_blame_line_with_full_length_hash() {
        // `git blame -l` prints full hashes, less one digit for a boundary commit.
        for hash in [
            "ea82f2d0b1c3a4e5f60718293a4b5c6d7e8f9012",
            "f9ad8b4278dec2a3aad30f04756fd5417760b79885351564a87ba62768c29477",
            "^f9ad8b4278dec2a3aad30f04756fd5417760b79885351564a87ba62768c2947",
        ] {
            for file in ["", " src/old name.rs"] {
                let line = format!("{hash}{file} (Dan Davison 2021-08-22 18:20:19 -0700 120) code");
                let blame = parse_git_blame_line(&line, "%Y-%m-%d %H:%M:%S %z").unwrap();
                assert_eq!(blame.commit, hash);
                assert_eq!(blame.author, "Dan Davison");
                assert_eq!(blame.line_number, 120);
                assert_eq!(blame.code, " code");
            }
        }
    }

    #[test]
    fn test_blame_line_with_blank_boundary_commit() {
        // `git blame -b` (blame.blankBoundary) replaces the hash of a boundary commit with spaces.
        for line in &[
            "         (Bob   2026-12-19 18:18:42 +0000 1) a",
            "         f.py (Bob   2026-12-19 18:18:42 +0000 1) a",
        ] {
            let blame = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap();
            assert_eq!(blame.commit, "");
            assert_eq!(blame.author, "Bob");
            assert_eq!(blame.line_number, 1);
            assert_eq!(blame.code, " a");
        }
    }

    #[test]
    fn test_handle_blame_line_with_blank_boundary_commit() {
        let mut writer = Cursor::new(vec![]);
        let config = integration_test_utils::make_config_from_args(&[]);
        let mut machine = StateMachine::new(&mut writer, &config);
        machine.line = "         (Bob   2026-12-19 18:18:42 +0000 1) a".into();
        assert!(machine.handle_blame_line().unwrap());
    }

    #[test]
    fn test_blame_line_with_single_character_author() {
        let line = "3e4c342a (n 2026-12-07 21:45:48 +0100 1) 1";
        let blame_line = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap();
        assert_eq!(blame_line.author, "n");
        assert_eq!(blame_line.line_number, 1);
        assert_eq!(blame_line.code, " 1");
    }

    #[test]
    fn test_blame_line_with_parens_in_name() {
        let line =
            "61f180c8 (Kangwook Lee (이강욱) 2021-06-09 23:33:59 +0900 130)     let mut output_type =";
        let caps = BLAME_LINE_REGEX.captures(line).unwrap();
        assert_eq!(caps.get(4).unwrap().as_str(), "Kangwook Lee (이강욱)");
    }

    #[test]
    fn test_blame_line_with_parens_in_filename() {
        for (line, commit, author, line_number, code) in [
            (
                "^df7ab82 src/(auth)/page.tsx (Alice Smith           2020-01-02 03:04:05 +0000 1) export default function Page() {",
                "^df7ab82",
                "Alice Smith",
                1,
                " export default function Page() {",
            ),
            (
                "^df7ab82 src/(auth)/page.tsx    (Alice Smith 2020-01-02 03:04:05 +0000 12) code",
                "^df7ab82",
                "Alice Smith",
                12,
                " code",
            ),
            (
                "61f180c8 src/(auth)/page.tsx (Kangwook Lee (이강욱) 2021-06-09 23:33:59 +0900 130) code",
                "61f180c8",
                "Kangwook Lee (이강욱)",
                130,
                " code",
            ),
            (
                "         src/(auth)/page.tsx (Bob (Jr) 2026-12-19 18:18:42 +0000 1) a",
                "",
                "Bob (Jr)",
                1,
                " a",
            ),
            (
                "         (Kangwook Lee (이강욱) 2021-06-09 23:33:59 +0900 130) code",
                "",
                "Kangwook Lee (이강욱)",
                130,
                " code",
            ),
            (
                "^df7ab82 src/(auth)/my file.tsx (Alice Smith 2020-01-02 03:04:05 +0000 3) code",
                "^df7ab82",
                "Alice Smith",
                3,
                " code",
            ),
        ] {
            let blame = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap_or_else(|| {
                panic!("failed to parse blame line: {:?}", line);
            });
            assert_eq!(blame.commit, commit);
            assert_eq!(blame.author, author);
            assert_eq!(blame.line_number, line_number);
            assert_eq!(blame.code, code);
        }
    }

    #[test]
    fn test_blame_line_with_ignored_and_unblamable_markers() {
        // Output of `git blame` with blame.markIgnoredLines and blame.markUnblamableLines.
        // The markers are kept in the commit field so that delta displays them.
        for (line, commit) in &[
            (
                "^?a21f62 (Dan Davison 2024-01-01 00:00:00 +0000 1) A",
                "^?a21f62",
            ),
            (
                "?c1a3905 (Dan Davison 2024-01-01 00:00:00 +0000 4) D",
                "?c1a3905",
            ),
            (
                "*0ad4f73 (Dan Davison 2024-01-01 00:00:00 +0000 5) new",
                "*0ad4f73",
            ),
            (
                "^?a21f62e6117ad9f77989b663c248a7434339bf (Dan Davison 2024-01-01 00:00:00 +0000 1) A",
                "^?a21f62e6117ad9f77989b663c248a7434339bf",
            ),
        ] {
            let blame = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap();
            assert_eq!(blame.commit, *commit);
            assert_eq!(blame.author, "Dan Davison");
        }
    }

    #[test]
    fn test_blame_line_with_ignored_marker_and_blank_boundary_commit() {
        // With `git blame -b`, an ignored line attributed to a boundary commit keeps its marker.
        let line = "?        (Alice 2026-12-19 19:03:03 +0000 1) A";
        let blame = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap();
        assert_eq!(blame.commit, "?");
        assert_eq!(blame.author, "Alice");
        assert_eq!(blame.line_number, 1);
        assert_eq!(blame.code, " A");
    }

    #[test]
    fn test_blame_lines_with_git_date_formats() {
        // Output of `git blame --date=<format>` for each format. Timestamps that are
        // not in delta's blame-timestamp-format are displayed as git printed them.
        for (date_format, line, author, timestamp) in [
            (
                "short",
                "^97971b8 (Jo Q Public       2020-03-05 1) a",
                "Jo Q Public",
                "2020-03-05",
            ),
            (
                "iso-strict",
                "^97971b8 (Jo Q Public       2020-03-05T07:08:09+05:30 1) a",
                "Jo Q Public",
                "2020-03-05T07:08:09+05:30",
            ),
            (
                "iso-strict",
                "19233c17 (A                 2026-12-19T18:18:54Z      2) b",
                "A",
                "2026-12-19T18:18:54Z",
            ),
            (
                "rfc",
                "^97971b8 (Jo Q Public       Thu, 5 Mar 2020 07:08:09 +0530  1) a",
                "Jo Q Public",
                "Thu, 5 Mar 2020 07:08:09 +0530",
            ),
            (
                "default",
                "^97971b8 (Jo Q Public       Thu Mar 5 07:08:09 2020 +0530  1) a",
                "Jo Q Public",
                "Thu Mar 5 07:08:09 2020 +0530",
            ),
            (
                "local",
                "19233c17 (A                 Sat Dec 19 18:18:54 2026       2) b",
                "A",
                "Sat Dec 19 18:18:54 2026",
            ),
            (
                "relative",
                "^97971b8 (Jo Q Public       7 years ago            1) a",
                "Jo Q Public",
                "7 years ago",
            ),
            (
                "relative",
                "815d6f34 (Z           1 year, 1 month ago    8) l5",
                "Z",
                "1 year, 1 month ago",
            ),
            (
                "relative",
                "00000000 (Not Committed Yet 0 seconds ago          3) c",
                "Not Committed Yet",
                "0 seconds ago",
            ),
            (
                "human",
                "^97971b8 (Jo Q Public Mar 5 2020       1) a",
                "Jo Q Public",
                "Mar 5 2020",
            ),
            (
                "human",
                "5ee79c7c (Z           3 hours ago      3) c",
                "Z",
                "3 hours ago",
            ),
            (
                "human",
                "41bdf125 (Z           Wed 10:19 -0800  5) l2",
                "Z",
                "Wed 10:19 -0800",
            ),
            (
                "human",
                "12cdc71f (Z           Mon Nov 9 10:19  6) l3",
                "Z",
                "Mon Nov 9 10:19",
            ),
            (
                "unix",
                "^97971b8 (Jo Q Public       1583372289 1) a",
                "Jo Q Public",
                "1583372289",
            ),
            (
                "raw",
                "^97971b8 (Jo Q Public       1583372289 +0530 1) a",
                "Jo Q Public",
                "1583372289 +0530",
            ),
        ] {
            let output = DeltaTest::with_args(&["--blame-format", "{author:<20}|{timestamp:<35}|"])
                .with_input(line)
                .output;
            let output = crate::ansi::strip_ansi_codes(&output);
            assert!(
                output.contains(&format!("{author:<20}|{timestamp:<35}|")),
                "--date={}: {:?} was rendered as {:?}",
                date_format,
                line,
                output
            );
        }
    }

    #[test]
    fn test_blame_lines_with_awkward_author_names_and_git_date_formats() {
        // Author names that resemble part of a timestamp, combined with every timestamp
        // format that `git blame --date=<format>` produces, laid out as git lays them out.
        let authors = [
            "n",
            "Z 1",
            "Jo Q Public",
            "Bot 2",
            "Dan 2020",
            "Release Bot 1583372289",
            "Thu",
            "Mon Nov 9",
            "Wed 10:19",
            "Sat, 5 Mar",
            "Ann 3 hours",
            "Ann 3 hours ago",
            "Ann in the future",
            "2020-03-05",
            "Kangwook Lee (이강욱)",
            "Not Committed Yet",
        ];
        let timestamps = [
            "2020-03-05 07:08:09 +0530",
            "2020-03-05T07:08:09+05:30",
            "2026-12-19T18:18:54Z",
            "2020-03-05",
            "Thu, 5 Mar 2020 07:08:09 +0530",
            "Thu Mar 5 07:08:09 2020 +0530",
            "Sat Dec 19 18:18:54 2026",
            "7 years ago",
            "1 year, 1 month ago",
            "in the future",
            "Mar 5 2020",
            "3 hours ago",
            "Wed 10:19 -0800",
            "Mon Nov 9 10:19",
            "1583372289",
            "1583372289 +0530",
        ];
        let mut failures = vec![];
        for author in authors {
            for timestamp in timestamps {
                for (commit, author_padding, timestamp_padding, line_number) in [
                    ("^97971b8", 1, 1, "1"),
                    ("97971b8f", 6, 4, "  12"),
                    ("        ", 1, 2, "123"),
                ] {
                    let line = format!(
                        "{commit} ({author}{}{timestamp}{}{line_number}) code (x 1) y",
                        " ".repeat(author_padding),
                        " ".repeat(timestamp_padding),
                    );
                    let expected = (
                        commit.trim(),
                        author,
                        timestamp,
                        line_number.trim().parse::<usize>().unwrap(),
                        " code (x 1) y",
                    );
                    match parse_git_blame_line(&line, "%Y-%m-%d %H:%M:%S %z") {
                        Some(blame) => {
                            let actual = (
                                blame.commit,
                                blame.author,
                                blame.timestamp,
                                blame.line_number,
                                blame.code,
                            );
                            if actual != expected {
                                failures.push(format!("{line:?} was parsed as {actual:?}"));
                            }
                        }
                        None => failures.push(format!("{line:?} was not parsed")),
                    }
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} lines were parsed wrongly:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    #[test]
    fn test_format_blame_metadata_with_default_timestamp_output_format() {
        let format_data = make_format_data_with_placeholder("timestamp");
        let blame = make_blame_line_with_time("1996-12-19T16:39:57-08:00");
        let config = integration_test_utils::make_config_from_args(&[]);
        let regex = Regex::new(r"^\d+ years ago$").unwrap();
        let result = format_blame_metadata(&[format_data], &blame, &config);
        assert!(regex.is_match(result.trim()));
    }

    #[test]
    fn test_format_blame_metadata_with_custom_timestamp_output_format() {
        let format_data = make_format_data_with_placeholder("timestamp");
        let blame = make_blame_line_with_time("1996-12-19T16:39:57-08:00");
        let config = integration_test_utils::make_config_from_args(&[
            "--blame-timestamp-output-format=%Y-%m-%d %H:%M",
        ]);
        let result = format_blame_metadata(&[format_data], &blame, &config);
        assert_eq!(result.trim(), "1996-12-19 16:39");
    }

    #[test]
    fn test_format_blame_metadata_with_accent_in_name() {
        let config = integration_test_utils::make_config_from_args(&[]);

        let count_trailing_spaces = |s: String| s.chars().rev().filter(|&c| c == ' ').count();

        let format_data1 = make_format_data_with_placeholder("author");
        let blame1 = make_blame_line_with_author("E\u{301}dith Piaf");
        let result1 = format_blame_metadata(&[format_data1], &blame1, &config);

        let format_data2 = make_format_data_with_placeholder("author");
        let blame2 = make_blame_line_with_author("Edith Piaf");
        let result2 = format_blame_metadata(&[format_data2], &blame2, &config);

        assert_eq!(
            count_trailing_spaces(result1),
            count_trailing_spaces(result2)
        );
    }

    #[test]
    fn test_format_blame_metadata_with_wide_characters_in_name() {
        let config = integration_test_utils::make_config_from_args(&[]);
        let format_data = make_format_data_with_placeholder("author");
        let blame = make_blame_line_with_author("日本語");
        let result = format_blame_metadata(&[format_data], &blame, &config);
        // Default width is 15 columns; each character is 2 columns wide.
        assert_eq!(UnicodeWidthStr::width(result.as_str()), 15);
    }

    #[test]
    fn test_format_blame_metadata_with_initials() {
        let config = integration_test_utils::make_config_from_args(&[]);
        let format = |fmt: &str, author: &str| {
            let format_data =
                format::parse_line_number_format(fmt, &BLAME_PLACEHOLDER_REGEX, false);
            format_blame_metadata(&format_data, &make_blame_line_with_author(author), &config)
        };
        assert_eq!(format("{initials:<3}|", "John Doe"), "JD |");
        assert_eq!(format("{initials}|", "John Doe"), "JD             |");
        assert_eq!(
            format("{initials:<2.2}|", "John Ronald Reuel Tolkien"),
            "JR|"
        );
        assert_eq!(format("{initials:<1}|", "dandavison"), "d|");
        assert_eq!(format("{initials:<2}|", "E\u{301}dith Piaf"), "E\u{301}P|");
    }

    #[test]
    fn test_blame_line_file() {
        let sha256 = "a".repeat(64);
        for (line, commit, file) in [
            // git blame -C, -f
            (
                "c5225204 src/c.rs (A 2026-12-25 22:08:07 +0000  1) x",
                "c5225204",
                Some("src/c.rs"),
            ),
            (
                "^b5a829a a.rs     (A 2026-12-25 22:07:30 +0000  2) x",
                "^b5a829a",
                Some("a.rs"),
            ),
            (
                "c5225204 my file 2.rs (A 2026-12-25 22:08:07 +0000  1) x",
                "c5225204",
                Some("my file 2.rs"),
            ),
            // git blame -b -C
            (
                "         a.rs     (A 2026-12-25 22:07:30 +0000  8) x",
                "",
                Some("a.rs"),
            ),
            // git blame -n -f
            (
                "c5225204 a.rs      7 (A 2026-12-25 22:07:30 +0000  8) x",
                "c5225204",
                Some("a.rs"),
            ),
            // git blame -n
            (
                "c5225204  7 (A 2026-12-25 22:07:30 +0000  8) x",
                "c5225204",
                None,
            ),
            (
                "c5225204 (A 2026-12-25 22:07:30 +0000  8) x",
                "c5225204",
                None,
            ),
            // the first ` (` opens the author
            (
                "^df7ab82 src/(auth)/page.tsx    (Bob (Jr) 2026-12-25 22:07:30 +0000 12) x",
                "^df7ab82",
                Some("src/(auth)/page.tsx"),
            ),
            // git blame -l, in a SHA-256 repository
            (
                &format!("{sha256} (A 2026-12-25 22:07:30 +0000  8) x"),
                &sha256,
                None,
            ),
        ] {
            let blame = parse_git_blame_line(line, "%Y-%m-%d %H:%M:%S %z").unwrap();
            assert_eq!((blame.commit, blame.file), (commit, file), "{line:?}");
        }
    }

    #[test]
    fn test_blame_format_with_file() {
        let format = |fmt: &str, input: &str| {
            let output =
                DeltaTest::with_args(&["--blame-format", fmt, "--blame-separator-format", "none"])
                    .with_input(input)
                    .output;
            crate::ansi::strip_ansi_codes(&output)
        };
        let with_files = "\
c5225204 src/c.rs (A 2026-12-25 22:08:07 +0000  9) x
^b5a829a a.rs     (A 2026-12-25 22:07:30 +0000 10) y";
        let with_files_and_line_numbers = "\
c5225204 src/c.rs  9 (A 2026-12-25 22:08:07 +0000  9) x
^b5a829a a.rs     10 (A 2026-12-25 22:07:30 +0000 10) y";
        let without_files = "\
c5225204 (A 2026-12-25 22:08:07 +0000  9) x
^b5a829a (A 2026-12-25 22:07:30 +0000 10) y";

        // Without a width, the column is as wide as git made it.
        assert_eq!(
            format("{file}|{commit:<8}", with_files),
            "src/c.rs|c5225204│ x\na.rs    |^b5a829a│ y\n"
        );
        assert_eq!(
            format("{file}|{commit:<8}", with_files_and_line_numbers),
            "src/c.rs   |c5225204│ x\na.rs       |^b5a829a│ y\n"
        );
        assert_eq!(
            format("{file}|{commit:<8}", without_files),
            "|c5225204│ x\n|^b5a829a│ y\n"
        );
        // git pads by the number of bytes.
        assert_eq!(
            format(
                "{file}|{commit:<8}",
                "\
^6da76bd é.rs   (A 2026-12-25 22:07:30 +0000 3) x
a9e5fed8 main.rs (A 2026-12-25 22:08:07 +0000 4) y"
            ),
            "é.rs   |^6da76bd│ x\nmain.rs|a9e5fed8│ y\n"
        );
        assert_eq!(
            format("{file:<6.6}|{commit:<8}", with_files),
            "src/c.|c5225204│ x\na.rs  |^b5a829a│ y\n"
        );
    }

    #[test]
    fn test_color_assignment() {
        let mut writer = Cursor::new(vec![0; 512]);
        let config = integration_test_utils::make_config_from_args(&[
            "--blame-format",
            "{author} {commit}",
            "--blame-palette",
            "1 2",
        ]);
        let mut machine = StateMachine::new(&mut writer, &config);

        let blame_lines: HashMap<&str, &str> = vec![
            (
                "A",
                "aaaaaaa (Dan Davison       2021-08-22 18:20:19 -0700 120) A",
            ),
            (
                "B",
                "bbbbbbb (Dan Davison  2020-07-18 15:34:43 -0400   1) B",
            ),
            (
                "C",
                "ccccccc (Dan Davison  2020-07-18 15:34:43 -0400   1) C",
            ),
        ]
        .into_iter()
        .collect();

        // First key gets first color
        machine.line = blame_lines["A"].into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[("Dan Davison     aaaaaaa        ", "1")]
        );

        // Repeat key: same color
        machine.line = blame_lines["A"].into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[("Dan Davison     aaaaaaa        ", "1")]
        );

        // Second distinct key gets second color
        machine.line = blame_lines["B"].into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[
                ("Dan Davison     aaaaaaa        ", "1"),
                ("Dan Davison     bbbbbbb        ", "2")
            ]
        );

        // Third distinct key gets first color (we only have 2 colors)
        machine.line = blame_lines["C"].into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[
                ("Dan Davison     aaaaaaa        ", "1"),
                ("Dan Davison     bbbbbbb        ", "2"),
                ("Dan Davison     ccccccc        ", "1")
            ]
        );

        // Now the first key appears again. It would get the first color, but
        // that would be a consecutive-key-color-collision. So it gets the
        // second color.
        machine.line = blame_lines["A"].into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[
                ("Dan Davison     aaaaaaa        ", "2"),
                ("Dan Davison     bbbbbbb        ", "2"),
                ("Dan Davison     ccccccc        ", "1")
            ]
        );
    }

    #[test]
    fn test_color_assignment_with_git_colored_lines() {
        let mut writer = Cursor::new(vec![]);
        let config = integration_test_utils::make_config_from_args(&[
            "--blame-format",
            "{author} {commit}",
            "--blame-palette",
            "1 2",
        ]);
        let mut machine = StateMachine::new(&mut writer, &config);

        let a = "aaaaaaa (Dan Davison 2021-08-22 18:20:19 -0700 1) A";
        let b = "bbbbbbb (Dan Davison 2021-08-22 18:20:19 -0700 2) B";
        let c = "ccccccc (Dan Davison 2021-08-22 18:20:19 -0700 3) C";

        // Uncolored line followed by a git-colored line, then the first key again
        // (e.g. blame.coloring=highlightRecent with normal/default for older commits).
        machine.line = a.into();
        machine.raw_line = a.into();
        machine.handle_blame_line().unwrap();

        machine.line = b.into();
        machine.raw_line = format!("\x1b[33m{b}\x1b[m");
        machine.handle_blame_line().unwrap();

        machine.line = a.into();
        machine.raw_line = a.into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[("Dan Davison     aaaaaaa        ", "1")]
        );

        // Git-colored line followed by an uncolored repeat of the same key.
        machine.line = c.into();
        machine.raw_line = format!("\x1b[33m{c}\x1b[m");
        machine.handle_blame_line().unwrap();

        machine.line = c.into();
        machine.raw_line = c.into();
        machine.handle_blame_line().unwrap();
        assert_eq!(
            hashmap_items(&machine.blame_key_colors),
            &[
                ("Dan Davison     aaaaaaa        ", "1"),
                ("Dan Davison     ccccccc        ", "2"),
            ]
        );
    }

    #[test]
    fn test_format_blame_line_number_every_n() {
        let format = parse_blame_line_numbers("│{n:^4_every-5}│");
        for (line_number, is_repeat, expected) in [
            (1, false, "  1 "),
            (2, true, "    "),
            (4, true, "    "),
            (5, true, "  5 "),
            (6, true, "    "),
            (7, false, "  7 "),
            (10, true, " 10 "),
        ] {
            assert_eq!(
                format_blame_line_number(&format, line_number, is_repeat),
                ("│", expected.into(), "│")
            );
        }

        let per_block = parse_blame_line_numbers("│{n:^4_block}│");
        assert_eq!(
            format_blame_line_number(&per_block, 1, false),
            ("│", "  1 ".into(), "│")
        );
        assert_eq!(
            format_blame_line_number(&per_block, 5, true),
            ("│", "    ".into(), "│")
        );

        let always = parse_blame_line_numbers("│{n:^4}│");
        assert_eq!(
            format_blame_line_number(&always, 2, true),
            ("│", "  2 ".into(), "│")
        );
    }

    #[test]
    fn test_blame_every_n_line_numbers_output() {
        let input = (1..=6)
            .map(|n| format!("aaaaaaa (Dan Davison 2021-08-22 18:20:19 -0700 {n}) line {n}\n"))
            .collect::<String>();
        let output = crate::tests::integration_test_utils::DeltaTest::with_args(&[
            "--blame-format",
            "{author} {commit}",
            "--blame-separator-format",
            "│{n:^4_every-5}│",
        ])
        .with_input(&input)
        .output;
        let expected = [
            "│  1 │ line 1",
            "│    │ line 2",
            "│    │ line 3",
            "│    │ line 4",
            "│  5 │ line 5",
            "│    │ line 6",
        ];
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(lines.len(), expected.len());
        for (line, needle) in lines.iter().zip(expected) {
            assert!(line.contains(needle), "expected {:?} in {:?}", needle, line);
        }
    }

    fn hashmap_items(hashmap: &HashMap<String, String>) -> Vec<(&str, &str)> {
        hashmap
            .iter()
            .sorted()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect()
    }

    fn make_blame_line_with_time(timestamp: &str) -> BlameLine<'_> {
        let time = chrono::DateTime::parse_from_rfc3339(timestamp).unwrap();
        BlameLine {
            commit: "",
            file: None,
            file_column_width: 0,
            author: "",
            timestamp,
            time: Some(time),
            line_number: 0,
            code: "",
        }
    }

    fn make_format_data_with_placeholder(
        placeholder: &str,
    ) -> format::FormatStringPlaceholderData<'_> {
        format::FormatStringPlaceholderData {
            placeholder: Some(Placeholder::Str(placeholder)),
            ..Default::default()
        }
    }

    fn make_blame_line_with_author(author: &str) -> BlameLine<'_> {
        BlameLine {
            commit: "",
            file: None,
            file_column_width: 0,
            author,
            timestamp: "",
            time: Some(chrono::DateTime::default()),
            line_number: 0,
            code: "",
        }
    }
}
