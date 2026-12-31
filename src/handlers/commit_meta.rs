use std::borrow::Cow;

use super::draw;
use crate::delta::{State, StateMachine};
use crate::features;
use crate::features::diff_line_metadata::{commit_id, log_commit_regex, write_with_header_osc};
use crate::handlers::blame::parse_git_blame_line;

impl StateMachine<'_> {
    pub fn handle_commit_meta_header_line(&mut self) -> std::io::Result<bool> {
        // `commit-regex` chooses the lines drawn in `commit-style`. For a host
        // asking for records, the first line of each commit in a `git log` with
        // or without `--oneline` and `--graph`, or of each stash in `git stash
        // list`, also starts a commit, passed through undrawn with its record.
        // So does the "From <commit> ..." line that starts each patch of a
        // `git format-patch` series, so that the lines after it are not taken
        // for lines of the previous patch's last hunk.
        // A line of `git blame` output starts with a hash too, but is never a
        // commit header.
        let styled = self.config.commit_regex.is_match(&self.line);
        if !styled && !self.is_unstyled_log_commit_line() && !is_format_patch_from_line(&self.line)
        {
            return Ok(false);
        }
        if parse_git_blame_line(&self.line, &self.config.blame_timestamp_format).is_some() {
            return Ok(false);
        }
        let mut handled_line = false;
        self.painter.paint_buffered_minus_and_plus_lines();
        self.handle_pending_line_with_diff_name()?;
        self.state = State::CommitMeta;
        self.commit_section = CommitSection::start(&self.line);
        if styled && self.should_handle() {
            self.painter.emit()?;
            self._handle_commit_meta_header_line()?;
            handled_line = true
        } else {
            // A raw commit style passes the line through undrawn, so the record
            // is written here instead. Nothing happens when there is none, so
            // the output of a delta no host is asking anything of is unchanged.
            let osc = self.commit_osc();
            if !osc.is_empty() {
                self.painter.emit()?;
                write!(self.painter.writer, "{osc}")?;
            }
        }
        Ok(handled_line)
    }

    fn is_unstyled_log_commit_line(&self) -> bool {
        self.painter.diff_line_metadata.is_some() && log_commit_regex().is_match(&self.line)
    }

    fn _handle_commit_meta_header_line(&mut self) -> std::io::Result<()> {
        if self.config.commit_style.is_omitted {
            return Ok(());
        }
        let (mut draw_fn, pad, decoration_ansi_term_style) =
            draw::get_draw_function(self.config.commit_style.decoration_style);
        let (formatted_line, formatted_raw_line) = if self.config.hyperlinks {
            (
                features::hyperlinks::format_commit_message_line_with_osc8_hyperlinks(
                    &self.line,
                    self.config,
                ),
                features::hyperlinks::format_commit_message_line_with_osc8_hyperlinks(
                    &self.raw_line,
                    self.config,
                ),
            )
        } else {
            (Cow::from(&self.line), Cow::from(&self.raw_line))
        };

        // Prefix every drawn row with the `C` record (no-op when empty), as the
        // file and hunk headers do for theirs.
        let commit_osc = self.commit_osc();
        let config = self.config;
        write_with_header_osc(self.painter.writer, &commit_osc, |w| {
            draw_fn(
                w,
                &format!("{}{}", formatted_line, if pad { " " } else { "" }),
                &format!("{}{}", formatted_raw_line, if pad { " " } else { "" }),
                "",
                &config.decorations_width,
                config.commit_style,
                decoration_ansi_term_style,
            )
        })
    }

    /// The `C` (commit) record for the commit-header line being drawn, or empty
    /// when metadata isn't negotiated or the line names no commit.
    fn commit_osc(&self) -> String {
        let Some(metadata) = self.painter.diff_line_metadata.as_ref() else {
            return String::new();
        };
        commit_id(&self.config.commit_regex, &self.line)
            .map_or(String::new(), |commit| metadata.osc_for_commit(commit))
    }
}

/// The first line of each patch in `git format-patch` output, or in an mbox of
/// patches: "From <commit> Mon Sep 17 00:00:00 2001". Git always uses this date.
fn is_format_patch_from_line(line: &str) -> bool {
    line.strip_prefix("From ")
        .and_then(|line| line.strip_suffix(" Mon Sep 17 00:00:00 2001"))
        .is_some_and(|hash| {
            matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// Position within the standard metadata and message that follow a Git commit.
#[derive(Debug, Default, Clone, Copy)]
pub enum CommitSection {
    #[default]
    None,
    HeaderLine {
        graph: bool,
    },
    Headers {
        graph: bool,
    },
    Message {
        graph: bool,
        prefix_len: usize,
    },
}

fn is_graph_char(c: char) -> bool {
    matches!(c, ' ' | '*' | '|' | '/' | '\\' | '_' | '.' | '-')
}

fn graph_prefix_len(line: &str) -> usize {
    line.find(|c: char| !is_graph_char(c)).unwrap_or(line.len())
}

impl CommitSection {
    fn start(line: &str) -> Self {
        let prefix = graph_prefix_len(line);
        let Some(rest) = line[prefix..].strip_prefix("commit ") else {
            return Self::None;
        };
        let hash = rest.split_whitespace().next().unwrap_or("");
        if (4..=64).contains(&hash.len()) && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            Self::HeaderLine { graph: prefix > 0 }
        } else {
            Self::None
        }
    }
}

/// Map an offset in plain text to the corresponding offset in text containing
/// ANSI escape sequences, such as hyperlinks.
fn formatted_offset(formatted: &str, visible: usize, end: bool) -> usize {
    let mut seen = 0;
    for element in crate::ansi::AnsiElementIterator::new(formatted) {
        if let crate::ansi::Element::Text(start, stop) = element {
            let len = stop - start;
            if visible < seen + len {
                return start + visible - seen;
            }
            seen += len;
            if end && visible == seen {
                return stop;
            }
        }
    }
    formatted.len()
}

pub(crate) fn paint_commit_section(
    formatted: &str,
    range: std::ops::Range<usize>,
    style: crate::style::Style,
) -> String {
    let start = formatted_offset(formatted, range.start, false);
    let end = formatted_offset(formatted, range.end, true);
    format!(
        "{}{}{}",
        &formatted[..start],
        style.paint(&formatted[start..end]),
        &formatted[end..]
    )
}

impl StateMachine<'_> {
    pub(crate) fn format_commit_section(
        &mut self,
    ) -> Option<(std::ops::Range<usize>, crate::style::Style)> {
        let meta = self.config.commit_meta_style;
        let message = self.config.commit_message_style;
        if meta.is_raw && message.is_raw {
            return None;
        }
        if self.state != State::CommitMeta {
            self.commit_section = CommitSection::None;
            return None;
        }

        let line = self.line.as_str();
        let (range, style) = match self.commit_section {
            CommitSection::None => return None,
            CommitSection::HeaderLine { graph } => {
                // A raw commit header is passed through as an unchanged line.
                self.commit_section = CommitSection::Headers { graph };
                return None;
            }
            CommitSection::Headers { graph } => {
                let prefix = if graph { graph_prefix_len(line) } else { 0 };
                let rest = &line[prefix..];
                if rest.is_empty() {
                    self.commit_section = CommitSection::Message {
                        graph,
                        prefix_len: prefix,
                    };
                    return None;
                }
                const FIELDS: &[&str] = &[
                    "Merge:",
                    "Author:",
                    "AuthorDate:",
                    "Date:",
                    "Commit:",
                    "Committer:",
                    "CommitDate:",
                    "Reflog:",
                    "Reflog message:",
                ];
                let field = FIELDS.iter().find(|field| rest.starts_with(**field));
                match field {
                    Some(field) => (prefix..prefix + field.len(), meta),
                    None => {
                        self.commit_section = CommitSection::None;
                        return None;
                    }
                }
            }
            CommitSection::Message { graph, prefix_len } => {
                if line.is_empty() || (graph && graph_prefix_len(line) == line.len()) {
                    return None;
                }
                let start = if line
                    .get(prefix_len..)
                    .is_some_and(|rest| rest.starts_with("    "))
                {
                    Some(prefix_len + 4)
                } else if graph {
                    // The graph may change between lines of the same commit.
                    // Find four spaces that introduce the message after a
                    // graph prefix consisting of two-character columns.
                    (0..line.len())
                        .step_by(2)
                        .take_while(|&i| {
                            line.is_char_boundary(i) && graph_prefix_len(&line[..i]) == i
                        })
                        .find(|&i| {
                            line.is_char_boundary(i + 4.min(line.len() - i))
                                && line[i..].starts_with("    ")
                        })
                        .map(|i| i + 4)
                } else {
                    None
                };
                let Some(start) = start else {
                    self.commit_section = CommitSection::None;
                    return None;
                };
                if start == line.len() {
                    return None;
                }
                (start..line.len(), message)
            }
        };

        // Preserve colors that were already present in the input.
        if style.is_raw
            || style.is_omitted
            || self.config.raw
            || crate::ansi::AnsiElementIterator::new(&self.raw_line)
                .any(|element| matches!(element, crate::ansi::Element::Sgr(..)))
        {
            return None;
        }
        Some((range, style))
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::integration_test_utils::{
        make_config_from_args, run_delta, run_delta_with_diff_line_metadata,
    };
    use insta::assert_snapshot;

    const LOG: &str = "\
commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
Author: Someone <someone@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    A commit
";

    /// Run delta with OSC 1717 metadata emission and render the output for
    /// asserting on the records: each `ESC ] 1717 ; … ESC \` becomes a visible
    /// `⟦…⟧`, colors are stripped.
    fn visible_metadata_records(input: &str, args: &[&str]) -> String {
        let config = make_config_from_args(args);
        let output = run_delta_with_diff_line_metadata(input, &config);
        crate::ansi::strip_ansi_codes(&output.replace("\x1b]1717;", "⟦").replace("\x1b\\", "⟧"))
    }

    #[test]
    fn test_commit_record_on_every_row_the_header_draws() {
        // The record is on the commit row, and on the decoration row the style
        // adds; the rest of the commit block carries nothing.
        assert_snapshot!(visible_metadata_records(LOG, &["--commit-decoration-style", "blue ol"]), @"
        ⟦1;C;;;8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345⟧───────────────────────────────────────────
        ⟦1;C;;;8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345⟧commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
        Author: Someone <someone@example.com>
        Date:   Mon Jan 1 00:00:00 2024 +0000

            A commit
        ");
    }

    #[test]
    fn test_commit_record_on_a_raw_commit_style_passed_through_undrawn() {
        assert_snapshot!(
            visible_metadata_records(
                LOG,
                &["--commit-style", "raw", "--commit-decoration-style", "none"]
            ),
            @r"
        ⟦1;C;;;8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345⟧commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
        Author: Someone <someone@example.com>
        Date:   Mon Jan 1 00:00:00 2024 +0000

            A commit
        "
        );
    }

    #[test]
    fn test_commit_record_on_the_rows_of_a_oneline_graph_log() {
        // Records only: the rows are drawn as they came, so a commit
        // decoration does not draw a box around each one.
        let log = "\
* 8a9c3f2 (HEAD -> main) Merge branch 'feature'
|\\
| * 1b2c3d4 deadbeef in the subject
* | 2c3d4e5 Another commit
|/
* 3d4e5f6
";
        assert_snapshot!(
            visible_metadata_records(log, &["--commit-decoration-style", "box"]),
            @r"
        ⟦1;C;;;8a9c3f2⟧* 8a9c3f2 (HEAD -> main) Merge branch 'feature'
        |\
        ⟦1;C;;;1b2c3d4⟧| * 1b2c3d4 deadbeef in the subject
        ⟦1;C;;;2c3d4e5⟧* | 2c3d4e5 Another commit
        |/
        ⟦1;C;;;3d4e5f6⟧* 3d4e5f6
        "
        );
    }

    #[test]
    fn test_commit_record_on_the_commit_rows_of_a_graph_log() {
        let log = "\
* commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
| Author: Someone <someone@example.com>
|
|     deadbeef0 is in the message, not a commit
|
* commit 1b2c3d4e5f60718293a4b5c6d7e8f9012345678
";
        assert_snapshot!(visible_metadata_records(log, &[]), @r"
        ⟦1;C;;;8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345⟧* commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
        | Author: Someone <someone@example.com>
        |
        |     deadbeef0 is in the message, not a commit
        |
        ⟦1;C;;;1b2c3d4e5f60718293a4b5c6d7e8f9012345678⟧* commit 1b2c3d4e5f60718293a4b5c6d7e8f9012345678
        ");
    }

    #[test]
    fn test_commit_record_on_a_oneline_row_after_a_patch() {
        let log = "\
8a9c3f2 Change a
diff --git a/a b/a
index 1111111..2222222 100644
--- a/a
+++ b/a
@@ -1 +1 @@
-x
+y
1b2c3d4 Change b
";
        let output = visible_metadata_records(log, &["--commit-decoration-style", "box"]);
        assert!(
            output.contains("⟦1;C;;;8a9c3f2⟧8a9c3f2 Change a\n"),
            "{}",
            output
        );
        assert!(
            output.contains("⟦1;C;;;1b2c3d4⟧1b2c3d4 Change b\n"),
            "{}",
            output
        );
    }

    #[test]
    fn test_commit_record_on_oneline_rows_that_a_commit_regex_matches() {
        // The rows are drawn in commit-style; the commit is not the word after
        // the match.
        let log = "* 8a9c3f2 (HEAD -> main) A commit\n| * 1b2c3d4 Another commit\n";
        assert_snapshot!(
            visible_metadata_records(
                log,
                &["--commit-regex", r"^([*|/\\ ]+ )?([0-9a-f]{5,40}|commit) "]
            ),
            @r"
        ⟦1;C;;;8a9c3f2⟧* 8a9c3f2 (HEAD -> main) A commit
        ⟦1;C;;;1b2c3d4⟧| * 1b2c3d4 Another commit
        "
        );
    }

    #[test]
    fn test_commit_record_from_the_commit_group_of_commit_regex() {
        // In this format no word follows the hash.
        let log = "Fix a bug [8a9c3f2]\n    The body\n";
        assert_snapshot!(
            visible_metadata_records(log, &["--commit-regex", r"\[(?<commit>[0-9a-f]{7,})\]$"]),
            @r"
        ⟦1;C;;;8a9c3f2⟧Fix a bug [8a9c3f2]
            The body
        "
        );
    }

    #[test]
    fn test_commit_record_on_the_rows_of_a_custom_format_in_a_graph_log() {
        let log = "\
*
|
| ▸ 8a9c3f2 Ann 2 days ago (HEAD -> main)
|
|     A commit
";
        assert_snapshot!(
            visible_metadata_records(log, &["--commit-regex", r"^([*|\\/ ]*▸|commit )"]),
            @r"
        *
        |
        ⟦1;C;;;8a9c3f2⟧| ▸ 8a9c3f2 Ann 2 days ago (HEAD -> main)
        |
        |     A commit
        "
        );
    }

    #[test]
    fn test_commit_record_on_the_rows_of_a_stash_list() {
        // A stash is stated by its selector: the hash on its row is the commit
        // it was made on.
        let stash_list = "\
stash@{0}: WIP on main: 8a9c3f2 A commit
stash@{1}: On feature: A message
stash@{2 days ago}: On main: Another message
";
        assert_snapshot!(visible_metadata_records(stash_list, &[]), @r"
        ⟦1;C;;;stash@{0}⟧stash@{0}: WIP on main: 8a9c3f2 A commit
        ⟦1;C;;;stash@{1}⟧stash@{1}: On feature: A message
        ⟦1;C;;;stash@{2 days ago}⟧stash@{2 days ago}: On main: Another message
        ");
    }

    #[test]
    fn test_stash_list_is_unchanged_when_no_host_negotiated() {
        let stash_list = "stash@{0}: WIP on main: 8a9c3f2 A commit\n";
        let config = make_config_from_args(&[]);
        assert_eq!(
            crate::ansi::strip_ansi_codes(&run_delta(stash_list, &config)),
            stash_list
        );
    }

    #[test]
    fn test_oneline_rows_are_unchanged_when_no_host_negotiated() {
        let log = "* 8a9c3f2 (HEAD -> main) A commit\n* 1b2c3d4 Another commit\n";
        let config = make_config_from_args(&["--commit-decoration-style", "box"]);
        assert_eq!(crate::ansi::strip_ansi_codes(&run_delta(log, &config)), log);
    }

    #[test]
    fn test_no_commit_record_on_a_blame_line() {
        let blame = "ea82f2d0 (Dan Davison       2021-08-22 18:20:19 -0700 120) fn f() {}\n";
        assert!(!visible_metadata_records(blame, &[]).contains("⟦1;C;"));
    }

    #[test]
    fn test_blame_output_is_unchanged_by_a_commit_regex_matching_its_hashes() {
        let blame = "\
^ea82f2d (Dan Davison 2021-08-22 18:20:19 -0700 1) fn f() {}
1b2c3d4e (Dan Davison 2021-08-23 18:20:19 -0700 2) fn g() {}
1b2c3d4e (Dan Davison 2021-08-23 18:20:19 -0700 3) fn h() {}
";
        let commit_regex = ["--commit-regex", r"^[0-9a-f]{7,} "];
        let default = make_config_from_args(&[]);
        let with_commit_regex = make_config_from_args(&commit_regex);
        // The regex matches from the second line, after the boundary commit, or
        // from the first.
        for input in [blame, blame.split_once('\n').unwrap().1] {
            assert_eq!(
                run_delta(input, &with_commit_regex),
                run_delta(input, &default)
            );
            assert_eq!(
                visible_metadata_records(input, &commit_regex),
                visible_metadata_records(input, &[])
            );
        }
    }

    #[test]
    fn test_no_commit_record_when_no_host_negotiated() {
        let config = make_config_from_args(&["--commit-style", "raw"]);
        assert!(!run_delta(LOG, &config).contains("1717"));
    }

    #[test]
    fn test_colorize_commit_metadata_and_message() {
        let input = "\
commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
Merge: 1111111 2222222
Author: Someone <someone@example.com>
AuthorDate: Mon Jan 1 00:00:00 2024 +0000
Commit: Someone <someone@example.com>
CommitDate: Mon Jan 1 00:00:00 2024 +0000
Date: Mon Jan 1 00:00:00 2024 +0000

    A commit

    Author: mentioned in the message

diff --git a/a b/a
index 1111111..2222222 100644
--- a/a
+++ b/a
@@ -1 +1 @@
-x
+y
Author: outside the commit
";
        let default = make_config_from_args(&[]);
        let config = make_config_from_args(&[
            "--commit-meta-style",
            "red bold",
            "--commit-message-style",
            "green",
        ]);
        let output = run_delta(input, &config);
        let baseline = run_delta(input, &default);
        for field in [
            "Merge:",
            "Author:",
            "AuthorDate:",
            "Commit:",
            "CommitDate:",
            "Date:",
        ] {
            let painted = config.commit_meta_style.paint(field).to_string();
            assert!(output.contains(&painted), "missing {}: {:?}", field, output);
        }
        let message = config.commit_message_style;
        assert!(output.contains(&format!("    {}", message.paint("A commit"))));
        assert!(output.contains(&format!(
            "    {}",
            message.paint("Author: mentioned in the message")
        )));
        assert!(output.contains("\nAuthor: outside the commit\n"));
        assert_eq!(
            crate::ansi::strip_ansi_codes(&output),
            crate::ansi::strip_ansi_codes(&baseline)
        );
        assert!(!baseline.contains(&config.commit_meta_style.paint("Author:").to_string()));

        // Each option can be enabled independently.
        let only_meta = make_config_from_args(&["--commit-meta-style", "blue"]);
        let only_meta_output = run_delta(LOG, &only_meta);
        assert!(only_meta_output.contains(&only_meta.commit_meta_style.paint("Date:").to_string()));
        assert!(only_meta_output.contains("    A commit\n"));
    }

    #[test]
    fn test_colorize_commit_metadata_in_graph_and_preserve_existing_colors() {
        let input = "\
* commit 8a9c3f2b1d4e5f60718293a4b5c6d7e8f9012345
| Author: Someone <someone@example.com>
| Date:   Mon Jan 1 00:00:00 2024 +0000
|\x20
|     First message
|\x20
* commit 1b2c3d4e5f60718293a4b5c6d7e8f9012345678
  \x1b[35mAuthor: Already colored\x1b[0m
  Date:   Mon Jan 1 00:00:00 2024 +0000
\x20\x20
      Second message
";
        let config = make_config_from_args(&[
            "--commit-regex",
            r"^[*| ]*commit ",
            "--commit-meta-style",
            "red",
            "--commit-message-style",
            "yellow",
            "--raw",
        ]);
        // --raw must leave the input unchanged.
        let raw = run_delta(input, &config);
        assert!(!raw.contains(&config.commit_meta_style.paint("Date:").to_string()));

        let config = make_config_from_args(&[
            "--commit-regex",
            r"^[*| ]*commit ",
            "--commit-meta-style",
            "red",
            "--commit-message-style",
            "yellow",
        ]);
        let output = run_delta(input, &config);
        assert_eq!(
            crate::ansi::strip_ansi_codes(&output),
            crate::ansi::strip_ansi_codes(input)
        );
        assert!(output.contains(&format!("| {}", config.commit_meta_style.paint("Author:"))));
        assert!(output.contains(&format!(
            "|     {}",
            config.commit_message_style.paint("First message")
        )));
        assert!(output.contains("  \x1b[35mAuthor: Already colored\x1b[0m"));
        assert!(output.contains(&format!(
            "      {}",
            config.commit_message_style.paint("Second message")
        )));
    }
}
