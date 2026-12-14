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
        // or without `--oneline` and `--graph` also starts a commit, passed
        // through undrawn with its record.
        let styled = self.config.commit_regex.is_match(&self.line);
        if !styled
            && (self.painter.diff_line_metadata.is_none()
                || !log_commit_regex().is_match(&self.line))
        {
            return Ok(false);
        }
        // A commit-regex for --oneline can also match the hash on a blame line.
        // Always exclude blame from automatic log detection. For an explicit
        // match, defer only in states where the blame handler can take over.
        if (!styled || matches!(self.state, State::Unknown | State::Blame(_)))
            && parse_git_blame_line(&self.line, &self.config.blame_timestamp_format).is_some()
        {
            return Ok(false);
        }
        let mut handled_line = false;
        self.painter.paint_buffered_minus_and_plus_lines();
        self.handle_pending_line_with_diff_name()?;
        self.state = State::CommitMeta;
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

#[cfg(test)]
mod tests {
    use crate::tests::integration_test_utils::{
        make_config_from_args, run_delta, run_delta_with_diff_line_metadata,
    };
    use crate::utils::process::tests::FakeParentArgs;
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
    fn test_commit_regex_does_not_interrupt_blame() {
        let _caller = FakeParentArgs::for_scope("git blame example.rs");
        let blame = "\
^1234567 (First Author 2021-08-22 18:20:19 -0700 1) first
ea82f2d0 (Next Author  2021-08-23 18:20:19 -0700 2) second
ea82f2d0 (Next Author  2021-08-23 18:20:19 -0700 3) third
";
        let args = [
            "--blame-format",
            "blame:{commit}",
            "--commit-regex",
            r"^([*|/\\ ]+ )?([0-9a-f]{5,40}|commit) ",
        ];
        let config = make_config_from_args(&args);

        // The regex can match the first line, or start matching after a boundary commit.
        for input in [blame, blame.split_once('\n').unwrap().1] {
            let raw = run_delta(input, &config);
            let output = crate::ansi::strip_ansi_codes(&raw);
            assert!(output.contains("blame:ea82f2d0"), "{}", output);
            assert!(!output.contains("(Next Author"), "{}", output);
            assert_eq!(visible_metadata_records(input, &args), output);
        }
    }

    #[test]
    fn test_no_commit_record_when_no_host_negotiated() {
        let config = make_config_from_args(&["--commit-style", "raw"]);
        assert!(!run_delta(LOG, &config).contains("1717"));
    }
}
