use std::cmp::min;

use lazy_static::lazy_static;

use crate::config::{delta_unreachable, Config};
use crate::delta::{DiffType, InMergeConflict, MergeParents, State, StateMachine};
use crate::paint::{prepare, prepare_raw_line};
use crate::style;
use crate::utils::process::{self, CallingProcess};
use crate::utils::tabs;
use crate::{ansi, cli};

// HACK: WordDiff should probably be a distinct top-level line state
pub fn is_word_diff() -> bool {
    #[cfg(not(test))]
    {
        *CACHED_IS_WORD_DIFF
    }
    #[cfg(test)]
    {
        compute_is_word_diff()
    }
}

lazy_static! {
    static ref CACHED_IS_WORD_DIFF: bool = compute_is_word_diff();
}

fn compute_is_word_diff() -> bool {
    match &*process::calling_process() {
        CallingProcess::GitDiff(cmd_line)
        | CallingProcess::GitShow(cmd_line, _)
        | CallingProcess::GitLog(cmd_line)
        | CallingProcess::GitReflog(cmd_line) => {
            // Apply the options in order, as git does.
            let mut is_word_diff = false;
            for option in &cmd_line.long_options {
                let (name, value) = option
                    .split_once('=')
                    .map_or((option.as_str(), None), |(n, v)| (n, Some(v)));
                match name {
                    "--word-diff" => is_word_diff = value != Some("none"),
                    "--color-words" | "--word-diff-regex" => is_word_diff = true,
                    _ => {}
                }
            }
            is_word_diff
        }
        _ => false,
    }
}

impl StateMachine<'_> {
    #[inline]
    fn test_hunk_line(&self) -> bool {
        matches!(
            self.state,
            State::HunkHeader(_, _, _, _)
                | State::HunkZero(_, _)
                | State::HunkMinus(_, _)
                | State::HunkPlus(_, _)
        )
    }

    pub fn is_colored_word_diff_hunk_line(&self) -> bool {
        is_word_diff()
            && self.test_hunk_line()
            && ansi::string_starts_with_ansi_style_sequence(&self.raw_line)
            && [self.config.git_minus_style, self.config.git_plus_style]
                .iter()
                .any(|style| style.is_applied_to(&self.raw_line))
    }

    /// Handle a hunk line, i.e. a minus line, a plus line, or an unchanged line.
    // In the case of a minus or plus line, we store the line in a
    // buffer. When we exit the changed region we process the collected
    // minus and plus lines jointly, in order to paint detailed
    // highlighting according to inferred edit operations. In the case of
    // an unchanged line, we paint it immediately.
    pub fn handle_hunk_line(&mut self) -> std::io::Result<bool> {
        use DiffType::*;
        use State::*;

        // A true hunk line should start with one of: '+', '-', ' '. However, handle_hunk_line
        // handles all lines until the state transitions away from the hunk states.
        if !self.test_hunk_line() {
            return Ok(false);
        }
        // Don't let the line buffers become arbitrarily large -- if we
        // were to allow that, then for a large deleted/added file we
        // would process the entire file before painting anything.
        if self.painter.minus_lines.len() > self.config.line_buffer_size
            || self.painter.plus_lines.len() > self.config.line_buffer_size
        {
            self.painter.paint_full_line_buffers();
        }
        if let State::HunkHeader(_, parsed_hunk_header, line, raw_line) = &self.state.clone() {
            self.emit_hunk_header_line(parsed_hunk_header, line, raw_line)?;
        }
        // An empty line is an unchanged line whose leading space was stripped, as with
        // `diff.suppressBlankEmpty` or `diff -u --suppress-blank-empty`, while the hunk header
        // says both sides still have lines left.
        let empty_line_is_unchanged = self.line.is_empty()
            && self.hunk_lines_remaining.0 > 0
            && self.hunk_lines_remaining.1 > 0
            && !is_word_diff();
        let new_state = new_line_state(
            &self.line,
            &self.raw_line,
            &self.state,
            empty_line_is_unchanged,
            self.config,
        );
        if let (
            Some(
                HunkMinus(Combined(MergeParents::Prefix(prefix), _), _)
                | HunkZero(Combined(MergeParents::Prefix(prefix), _), _)
                | HunkPlus(Combined(MergeParents::Prefix(prefix), _), _),
            ),
            Some(metadata),
        ) = (&new_state, self.painter.diff_line_metadata.as_mut())
        {
            metadata.hold_combined_line(prefix);
        }
        self.state = match new_state {
            Some(HunkMinus(diff_type, raw_line)) => {
                if let HunkPlus(_, _) = self.state {
                    // We have just entered a new subhunk; process the previous one
                    // and flush the line buffers.
                    self.painter.paint_buffered_minus_and_plus_lines();
                }
                let n_parents = diff_type.n_parents();
                let line = self.prepare_with_line_ending(n_parents);
                let state = HunkMinus(diff_type, raw_line);
                self.painter.minus_lines.push((line, state.clone()));
                self.minus_line_counter.count_line();
                self.hunk_lines_remaining.0 = self.hunk_lines_remaining.0.saturating_sub(1);
                state
            }
            Some(HunkPlus(diff_type, raw_line)) => {
                let n_parents = diff_type.n_parents();
                let line = self.prepare_with_line_ending(n_parents);
                let state = HunkPlus(diff_type, raw_line);
                self.painter.plus_lines.push((line, state.clone()));
                self.hunk_lines_remaining.1 = self.hunk_lines_remaining.1.saturating_sub(1);
                state
            }
            Some(HunkZero(diff_type, raw_line)) => {
                // We are in a zero (unchanged) line, therefore we have just exited a subhunk (a
                // sequence of consecutive minus (removed) and/or plus (added) lines). Process that
                // subhunk and flush the line buffers.
                self.painter.paint_buffered_minus_and_plus_lines();
                let n_parents = if is_word_diff() {
                    0
                } else {
                    diff_type.n_parents()
                };
                let line = if self.config.raw {
                    self.prepare_with_line_ending(n_parents)
                } else {
                    prepare(&self.line, n_parents, self.config)
                };
                let state = State::HunkZero(diff_type, raw_line);
                self.painter
                    .paint_zero_line(&line, state.clone(), !empty_line_is_unchanged);
                self.minus_line_counter.count_line();
                self.hunk_lines_remaining.0 = self.hunk_lines_remaining.0.saturating_sub(1);
                self.hunk_lines_remaining.1 = self.hunk_lines_remaining.1.saturating_sub(1);
                state
            }
            _ if self.line.starts_with('\\')
                && matches!(self.state, HunkMinus(Unified, _))
                && !self.painter.minus_lines.is_empty() =>
            {
                // "\ No newline at end of file" after removed lines. Added lines may follow, so
                // don't paint the removed lines yet.
                let mut marker = tabs::expand(&self.raw_line, &self.config.tab_cfg);
                marker.push('\n');
                self.painter.minus_no_newline_marker = Some(marker);
                self.state.clone()
            }
            _ => {
                if !self.line.starts_with('\\') {
                    // Not a hunk line: the hunk is shorter than its header says.
                    self.hunk_lines_remaining = (0, 0);
                }
                // The first character here could be e.g. '\' from '\ No newline at end of file'. This
                // is not a hunk line, but the parser does not have a more accurate state corresponding
                // to this.
                // A removed "-- " line followed by a line that is not a hunk line is the signature
                // separator in `git format-patch` output, followed by the signature: by default,
                // the git version. So show it unchanged.
                let signature_separator = !self.line.is_empty()
                    && !self.line.starts_with('\\')
                    && self.painter.plus_lines.is_empty()
                    && matches!(
                        self.painter.minus_lines.last(),
                        Some((line, HunkMinus(Unified, _))) if line == "- \n" || line == "- \r\n"
                    );
                if signature_separator {
                    self.painter.minus_lines.pop();
                }
                self.painter.paint_buffered_minus_and_plus_lines();
                if signature_separator {
                    self.painter.output_buffer.push_str("-- \n");
                }
                self.painter
                    .output_buffer
                    .push_str(&tabs::expand(&self.raw_line, &self.config.tab_cfg));
                if self.line_ends_with_cr && self.config.raw {
                    self.painter.output_buffer.push('\r');
                }
                self.painter.output_buffer.push('\n');
                State::HunkZero(Unified, None)
            }
        };
        self.painter.emit()?;
        Ok(true)
    }

    /// Like `prepare`, but keeping the CR of a CR LF line ending: "line\r\n".
    fn prepare_with_line_ending(&self, n_parents: usize) -> String {
        let mut line = prepare(&self.line, n_parents, self.config);
        if self.line_ends_with_cr {
            line.insert(line.len() - 1, '\r');
        }
        line
    }
}

// Return Some(prepared_raw_line) if delta should emit this line raw.
fn maybe_raw_line(
    raw_line: &str,
    state_style_is_raw: bool,
    n_parents: usize,
    non_raw_styles: &[style::Style],
    config: &Config,
) -> Option<String> {
    let emit_raw_line = is_word_diff()
        || config.inspect_raw_lines == cli::InspectRawLines::True
            && style::line_has_style_other_than(raw_line, non_raw_styles)
        || state_style_is_raw;
    if emit_raw_line {
        Some(prepare_raw_line(raw_line, n_parents, config))
    } else {
        None
    }
}

// Return the new state corresponding to `new_line`, given the previous state. A return value of
// None means that `new_line` is not recognized as a hunk line.
fn new_line_state(
    new_line: &str,
    new_raw_line: &str,
    prev_state: &State,
    empty_line_is_unchanged: bool,
    config: &Config,
) -> Option<State> {
    use DiffType::*;
    use MergeParents::*;
    use State::*;

    if is_word_diff() {
        return Some(HunkZero(
            Unified,
            maybe_raw_line(new_raw_line, config.zero_style.is_raw, 0, &[], config),
        ));
    }

    // 1. Given the previous line state, compute the new line diff type. These are basically the
    //    same, except that a string prefix is converted into an integer number of parents (prefix
    //    length).
    let diff_type = match prev_state {
        HunkMinus(Unified, _)
        | HunkZero(Unified, _)
        | HunkPlus(Unified, _)
        | HunkHeader(Unified, _, _, _) => Unified,
        HunkHeader(Combined(Number(n), InMergeConflict::No), _, _, _) => {
            Combined(Number(*n), InMergeConflict::No)
        }
        // The prefixes are specific to the previous line, but the number of merge parents remains
        // equal to the prefix length.
        HunkHeader(Combined(Prefix(prefix), InMergeConflict::No), _, _, _) => {
            Combined(Number(prefix.len()), InMergeConflict::No)
        }
        HunkMinus(Combined(Prefix(prefix), in_merge_conflict), _)
        | HunkZero(Combined(Prefix(prefix), in_merge_conflict), _)
        | HunkPlus(Combined(Prefix(prefix), in_merge_conflict), _) => {
            Combined(Number(prefix.len()), in_merge_conflict.clone())
        }
        HunkMinus(Combined(Number(n), in_merge_conflict), _)
        | HunkZero(Combined(Number(n), in_merge_conflict), _)
        | HunkPlus(Combined(Number(n), in_merge_conflict), _) => {
            Combined(Number(*n), in_merge_conflict.clone())
        }
        _ => delta_unreachable(&format!(
            "Unexpected state in new_line_state: {prev_state:?}",
        )),
    };

    // 2. Given the new diff state, and the new line, compute the new prefix.
    let (prefix_char, prefix, in_merge_conflict) = match diff_type.clone() {
        Unified if empty_line_is_unchanged => (Some(' '), None, None),
        Unified => (new_line.chars().next(), None, None),
        Combined(Number(n_parents), in_merge_conflict) => {
            // A hunk line's prefix is ASCII, so a line whose prefix would end inside a
            // multi-byte character is not a hunk line.
            let prefix = new_line.get(..min(n_parents, new_line.len()))?;
            let prefix_char = match prefix.chars().find(|c| c == &'-' || c == &'+') {
                Some(c) => Some(c),
                None => match prefix.chars().find(|c| c != &' ') {
                    None => Some(' '),
                    Some(_) => None,
                },
            };
            (
                prefix_char,
                Some(prefix.to_string()),
                Some(in_merge_conflict),
            )
        }
        _ => delta_unreachable(""),
    };

    let maybe_minus_raw_line = || {
        maybe_raw_line(
            new_raw_line,
            config.minus_style.is_raw,
            diff_type.n_parents(),
            &[*style::GIT_DEFAULT_MINUS_STYLE, config.git_minus_style],
            config,
        )
    };
    let maybe_zero_raw_line = || {
        maybe_raw_line(
            new_raw_line,
            config.zero_style.is_raw,
            diff_type.n_parents(),
            &[],
            config,
        )
    };
    let maybe_plus_raw_line = || {
        maybe_raw_line(
            new_raw_line,
            config.plus_style.is_raw,
            diff_type.n_parents(),
            &[*style::GIT_DEFAULT_PLUS_STYLE, config.git_plus_style],
            config,
        )
    };

    // 3. Given the new prefix, compute the full new line state...except without its raw_line, which
    //    is added later. TODO: that is not a sensible design.
    match (prefix_char, prefix, in_merge_conflict) {
        (Some('-'), None, None) => Some(HunkMinus(Unified, maybe_minus_raw_line())),
        (Some(' '), None, None) => Some(HunkZero(Unified, maybe_zero_raw_line())),
        (Some('+'), None, None) => Some(HunkPlus(Unified, maybe_plus_raw_line())),
        (Some('-'), Some(prefix), Some(in_merge_conflict)) => Some(HunkMinus(
            Combined(Prefix(prefix), in_merge_conflict),
            maybe_minus_raw_line(),
        )),
        (Some(' '), Some(prefix), Some(in_merge_conflict)) => Some(HunkZero(
            Combined(Prefix(prefix), in_merge_conflict),
            maybe_zero_raw_line(),
        )),
        (Some('+'), Some(prefix), Some(in_merge_conflict)) => Some(HunkPlus(
            Combined(Prefix(prefix), in_merge_conflict),
            maybe_plus_raw_line(),
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::ansi::strip_ansi_codes;
    use crate::tests::integration_test_utils::{
        make_config_from_args, run_delta, run_delta_with_diff_line_metadata, DeltaTest,
    };

    const DIFF_WITH_MINUS_NO_NEWLINE_MARKER: &str = r#"diff --git i/test.json w/test.json
index d89de76..34d7810 100644
--- i/test.json
+++ w/test.json
@@ -1,4 +1,4 @@
 {
   "foo": "bar",
-  "baz": "qux"
-}
\ No newline at end of file
+  "baz": ""
+}
"#;

    #[test]
    fn test_minus_no_newline_marker_does_not_change_other_lines() {
        let without_marker =
            DIFF_WITH_MINUS_NO_NEWLINE_MARKER.replace("\\ No newline at end of file\n", "");
        for args in [
            &[][..],
            &["--line-numbers"],
            &["--side-by-side"],
            &["--color-only"],
        ] {
            let config = make_config_from_args(args);
            let output = run_delta(DIFF_WITH_MINUS_NO_NEWLINE_MARKER, &config);
            let marker = output
                .lines()
                .find(|line| strip_ansi_codes(line) == "\\ No newline at end of file")
                .unwrap_or_else(|| panic!("no marker line in output with args {:?}", args));
            assert_eq!(
                output.replacen(&format!("{marker}\n"), "", 1),
                run_delta(&without_marker, &config),
                "args: {args:?}"
            );
        }
    }

    #[test]
    fn test_minus_no_newline_marker_keeps_its_position_with_color_only() {
        let config = make_config_from_args(&["--color-only"]);
        let output = run_delta(DIFF_WITH_MINUS_NO_NEWLINE_MARKER, &config);
        assert_eq!(strip_ansi_codes(&output), DIFF_WITH_MINUS_NO_NEWLINE_MARKER);
    }

    const FORMAT_PATCH_TAIL: &str = "\
diff --git a/a.txt b/a.txt
index 94954ab..543b7f1 100644
--- a/a.txt
+++ b/a.txt
@@ -1,2 +1,2 @@
 hello
-world
+world1
-- 
2.55.0
";

    #[test]
    fn test_format_patch_signature_after_hunk_is_not_a_removed_line() {
        let output = run_delta(FORMAT_PATCH_TAIL, &make_config_from_args(&[]));
        assert!(output.lines().any(|line| line == "-- "), "{}", output);
        assert!(output.lines().any(|line| line == "2.55.0"), "{}", output);
    }

    const DIFF_WITH_SPACE_CONTEXT_LINES: &str = "\
commit 1111111111111111111111111111111111111111
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    first

diff --git a/a.rs b/a.rs
index 1111111..2222222 100644
--- a/a.rs
+++ b/a.rs
@@ -1,6 +1,6 @@
 fn a() {}
 
-fn b() {}
+fn b2() {}
 
 fn c() {}
 

commit 2222222222222222222222222222222222222222
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    second

diff --git a/b.rs b/b.rs
index 3333333..4444444 100644
--- a/b.rs
+++ b/b.rs
@@ -1,3 +1,3 @@
 
-let x = 1;
+let x = 2;
 let y = 3;
";

    const DIFF_WITH_EMPTY_CONTEXT_LINES: &str = "\
commit 1111111111111111111111111111111111111111
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    first

diff --git a/a.rs b/a.rs
index 1111111..2222222 100644
--- a/a.rs
+++ b/a.rs
@@ -1,6 +1,6 @@
 fn a() {}

-fn b() {}
+fn b2() {}

 fn c() {}


commit 2222222222222222222222222222222222222222
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    second

diff --git a/b.rs b/b.rs
index 3333333..4444444 100644
--- a/b.rs
+++ b/b.rs
@@ -1,3 +1,3 @@

-let x = 1;
+let x = 2;
 let y = 3;
";

    #[test]
    fn test_empty_context_lines_match_space_context_lines() {
        for args in [
            &[][..],
            &["--line-numbers"],
            &["--side-by-side"],
            &["--side-by-side=hunk"],
            &[
                "--line-numbers",
                "--hyperlinks",
                "--hyperlinks-file-link-format",
                "file://{path}:{line}",
            ],
        ] {
            let config = make_config_from_args(args);
            for run in [run_delta, run_delta_with_diff_line_metadata] {
                assert_eq!(
                    run(DIFF_WITH_EMPTY_CONTEXT_LINES, &config),
                    run(DIFF_WITH_SPACE_CONTEXT_LINES, &config),
                    "args: {args:?}"
                );
            }
        }
    }

    #[test]
    fn test_empty_context_lines_with_color_only() {
        let config = make_config_from_args(&["--color-only"]);
        let output = run_delta(DIFF_WITH_EMPTY_CONTEXT_LINES, &config);
        assert_eq!(strip_ansi_codes(&output), DIFF_WITH_EMPTY_CONTEXT_LINES);

        let config = make_config_from_args(&["--color-only", "--line-numbers"]);
        let output = strip_ansi_codes(&run_delta(DIFF_WITH_EMPTY_CONTEXT_LINES, &config));
        assert!(
            output.contains(
                "\
  1 ⋮  1 │ fn a() {}
  2 ⋮  2 │
  3 ⋮    │-fn b() {}
    ⋮  3 │+fn b2() {}
  4 ⋮  4 │
  5 ⋮  5 │ fn c() {}
  6 ⋮  6 │

commit 2222222222222222222222222222222222222222"
            ),
            "unexpected output:\n{}",
            output
        );
    }

    #[test]
    fn test_empty_context_lines_with_zero_style_raw() {
        let config = make_config_from_args(&["--zero-style=raw", "--line-numbers"]);
        assert_eq!(
            run_delta(DIFF_WITH_EMPTY_CONTEXT_LINES, &config),
            run_delta(DIFF_WITH_SPACE_CONTEXT_LINES, &config),
        );
    }

    #[test]
    fn test_format_patch_signature() {
        let input = "From 0000000000000000000000000000000000000000 Mon Sep 17 00:00:00 2001\n\
From: Example <example@example.com>\n\
Date: Thu, 24 Sep 2026 00:00:00 +0000\n\
Subject: [PATCH] Remove hyphens\n\n\
---\n\
 file.txt | 2 --\n\
 1 file changed, 2 deletions(-)\n\n\
diff --git a/file.txt b/file.txt\n\
index 1234567..e69de29 100644\n\
--- a/file.txt\n\
+++ b/file.txt\n\
@@ -1,2 +0,0 @@\n\
--\n\
-- \n\
-- \n\
Custom signature\n\n";
        DeltaTest::with_args(&[
            "--color-only",
            "--minus-style",
            "red",
            "--minus-emph-style",
            "red",
            "--whitespace-error-style",
            "red",
        ])
        .explain_ansi()
        .with_input(input)
        .expect_contains("(red)--(normal)")
        .expect_contains("(red)-- (normal)")
        .expect_raw_contains("\n-- \nCustom signature\n\n");
    }

    const FORMAT_PATCH_SERIES: &str = "\
From 1111111111111111111111111111111111111111 Mon Sep 17 00:00:00 2001
Subject: [PATCH 1/2] One

---
 f | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/f b/f
--- a/f
+++ b/f
@@ -1 +1 @@
-a
+b
-- 
2.55.0

From 2222222222222222222222222222222222222222 Mon Sep 17 00:00:00 2001
Subject: [PATCH 2/2] Two

---
 f | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/f b/f
--- a/f
+++ b/f
@@ -1 +1 @@
-b
+c
-- 
2.55.0
";

    #[test]
    fn test_format_patch_series_later_patch_is_not_a_hunk() {
        // The "---" line and the diffstat of the second patch are not lines of the first patch's
        // hunk: they are shown unchanged, as those of the first patch are.
        let output = run_delta(FORMAT_PATCH_SERIES, &make_config_from_args(&[]));
        let output = strip_ansi_codes(&output);
        assert_eq!(
            output.matches("\n---\n f | 2 +-\n").count(),
            2,
            "{}",
            output
        );
        DeltaTest::with_args(&["--color-only"])
            .with_input(FORMAT_PATCH_SERIES)
            .expect_raw_contains("\nSubject: [PATCH 2/2] Two\n\n---\n f | 2 +-\n");
    }

    #[test]
    fn test_format_patch_series_after_mode_change() {
        // A patch with no hunk, here a mode change, used to hide the patches after it.
        let input = "\
From 1111111111111111111111111111111111111111 Mon Sep 17 00:00:00 2001
Subject: [PATCH 1/2] Make f executable

---
 f | 0
 1 file changed, 0 insertions(+), 0 deletions(-)
 mode change 100644 => 100755 f

diff --git a/f b/f
old mode 100644
new mode 100755
-- 
2.55.0

From 2222222222222222222222222222222222222222 Mon Sep 17 00:00:00 2001
Subject: [PATCH 2/2] Two

---
 f | 2 +-
 1 file changed, 1 insertion(+), 1 deletion(-)

diff --git a/f b/f
--- a/f
+++ b/f
@@ -1 +1 @@
-b
+c
-- 
2.55.0
";
        DeltaTest::with_args(&[])
            .with_input(input)
            .expect_contains("\nf (mode +x)\n")
            .expect_contains("\nSubject: [PATCH 2/2] Two\n\n---\n f | 2 +-\n");
    }

    // `git log -p --cc --format=%s`: the subject of the next commit follows the merge commit's
    // combined diff hunk directly, without the indentation of the default format.
    const COMBINED_DIFF_FOLLOWED_BY_MULTIBYTE_LINE: &str = "\
merge

diff --cc f
index 797be14,0c02ccc..db3c03a
--- a/f
+++ b/f
@@@ -1,3 -1,3 +1,3 @@@
  a
- Y
 -X
++Z
  c
✨ add Y
";

    #[test]
    fn test_line_starting_with_multibyte_char_after_combined_diff_hunk() {
        for args in [&[][..], &["--side-by-side"]] {
            let output = run_delta(
                COMBINED_DIFF_FOLLOWED_BY_MULTIBYTE_LINE,
                &make_config_from_args(args),
            );
            assert!(
                strip_ansi_codes(&output)
                    .lines()
                    .any(|line| line == "✨ add Y"),
                "args: {:?}\n{}",
                args,
                output
            );
        }
        let output = run_delta(
            COMBINED_DIFF_FOLLOWED_BY_MULTIBYTE_LINE,
            &make_config_from_args(&["--color-only"]),
        );
        assert_eq!(
            strip_ansi_codes(&output),
            COMBINED_DIFF_FOLLOWED_BY_MULTIBYTE_LINE
        );
    }

    mod word_diff {
        use super::*;
        use crate::handlers::hunk::compute_is_word_diff;
        use crate::utils::process::tests::FakeParentArgs;

        #[test]
        fn test_is_word_diff() {
            for (command, expected) in [
                ("git diff", false),
                ("git diff --word-diff", true),
                ("git diff --word-diff=color", true),
                ("git show --word-diff=plain", true),
                ("git log -p --word-diff=porcelain", true),
                ("git diff --color-words", true),
                ("git diff --color-words=.", true),
                ("git diff --word-diff-regex=.", true),
                ("git diff --word-diff=none", false),
                ("git show --word-diff=none", false),
                ("git log -p --word-diff=none", false),
                ("git reflog -p --word-diff=none", false),
                ("git diff --word-diff --word-diff=none", false),
                ("git diff --color-words --word-diff=none", false),
                ("git diff --word-diff=none --word-diff", true),
                ("git diff --word-diff=none --color-words", true),
                // --word-diff-regex turns on word diff if it is not already on.
                ("git diff --word-diff=none --word-diff-regex=.", true),
                ("git diff --word-diff-regex=. --word-diff=none", false),
            ] {
                let _args = FakeParentArgs::for_scope(command);
                assert_eq!(compute_is_word_diff(), expected, "{command}");
            }
        }

        #[test]
        fn test_word_diff_none_is_rendered_as_normal_diff() {
            let config = make_config_from_args(&[]);
            let expected = run_delta(GIT_DIFF_WITH_COLOR, &config);
            let _args = FakeParentArgs::for_scope("git diff --word-diff=none");
            assert_eq!(run_delta(GIT_DIFF_WITH_COLOR, &config), expected);
        }

        #[test]
        fn test_word_diff() {
            DeltaTest::with_args(&[])
                .with_calling_process("git diff --word-diff")
                .explain_ansi()
                .with_input(GIT_DIFF_WORD_DIFF)
                .expect_after_skip(
                    11,
                    "
#indent_mark
(blue)───(blue)┐(normal)
(blue)1(normal): (blue)│(normal)
(blue)───(blue)┘(normal)
    (red)[-aaa-](green){+bbb+}(normal)
",
                );
        }

        #[test]
        fn test_color_words() {
            DeltaTest::with_args(&[])
                .with_calling_process("git diff --color-words")
                .explain_ansi()
                .with_input(GIT_DIFF_COLOR_WORDS)
                .expect_after_skip(
                    11,
                    "
#indent_mark
(blue)───(blue)┐(normal)
(blue)1(normal): (blue)│(normal)
(blue)───(blue)┘(normal)
    (red)aaa(green)bbb(normal)
",
                );
        }

        #[test]
        fn test_color_words_preserves_colored_patch_content() {
            let input = concat!(
                "\x1b[1mdiff --git a/outer.patch b/outer.patch\x1b[m\n",
                "\x1b[1m--- /dev/null\x1b[m\n",
                "\x1b[1m+++ b/outer.patch\x1b[m\n",
                "\x1b[36m@@ -0,0 +1,4 @@\x1b[m\n",
                "\x1b[32mdiff --git a/inner b/inner\x1b[m\n",
                "\x1b[32m--- a/inner\x1b[m\n",
                "\x1b[32m+++ b/inner\x1b[m\n",
                "\x1b[32m@@ -1 +1 @@\x1b[m\n",
                "\x1b[1mdiff --git a/second b/second\x1b[m\n",
                "\x1b[1m--- a/second\x1b[m\n",
                "\x1b[1m+++ b/second\x1b[m\n",
                "\x1b[36m@@ -1 +1 @@\x1b[m\n",
                "\x1b[31mold\x1b[m\x1b[32mnew\x1b[m\n",
            );

            DeltaTest::with_args(&[])
                .with_calling_process("git diff --color-words")
                .with_input(input)
                .expect_contains("diff --git a/inner b/inner")
                .expect_contains("--- a/inner")
                .expect_contains("+++ b/inner")
                .expect_contains("@@ -1 +1 @@")
                .expect_contains("\nsecond\n");
        }

        #[test]
        #[ignore] // FIXME
        fn test_color_words_map_styles() {
            DeltaTest::with_args(&[
                "--map-styles",
                "red => bold yellow #dddddd, green => bold blue #dddddd",
            ])
            .with_calling_process("git diff --color-words")
            .explain_ansi()
            .with_input(GIT_DIFF_COLOR_WORDS)
            .inspect()
            .expect_after_skip(
                11,
                r##"
#indent_mark
(blue)───(blue)┐(normal)
(blue)1(normal): (blue)│(normal)
(blue)───(blue)┘(normal)
    (bold yellow "#dddddd")aaa(bold blue "#dddddd")bbb(normal)
"##,
            );
        }

        #[test]
        fn test_hunk_line_style_raw() {
            DeltaTest::with_args(&["--minus-style", "raw", "--plus-style", "raw"])
                .explain_ansi()
                .with_input(GIT_DIFF_WITH_COLOR)
                .expect_after_skip(
                    14,
                    "
(red)aaa(normal)
(green)bbb(normal)
",
                );
        }

        #[test]
        fn test_hunk_line_style_raw_map_styles() {
            DeltaTest::with_args(&[
                "--minus-style",
                "raw",
                "--plus-style",
                "raw",
                "--map-styles",
                "red => bold blue, green => dim yellow",
            ])
            .explain_ansi()
            .with_input(GIT_DIFF_WITH_COLOR)
            .expect_after_skip(
                14,
                "
(bold blue)aaa(normal)
(dim yellow)bbb(normal)
",
            );
        }

        #[test]
        fn test_map_styles_to_delta_style_name() {
            DeltaTest::with_args(&[
                "--minus-emph-style",
                "bold blue",
                "--plus-emph-style",
                "dim yellow",
                "--map-styles",
                "#010101 => minus-emph-style, #010201 => plus-emph-style",
            ])
            .explain_ansi()
            .with_input(DIFF_WITH_PRIVATE_COLORS)
            .expect_after_skip(
                7,
                "
(bold blue)aaa(normal)
(dim yellow)bbb(normal)
",
            );
        }

        #[test]
        fn test_map_styles_line_ending_in_emph_is_filled_in_non_emph_style() {
            DeltaTest::with_args(&[
                "--side-by-side",
                "--width",
                "24",
                "--line-numbers-left-format",
                "",
                "--line-numbers-right-format",
                "",
                "--minus-non-emph-style",
                "normal red",
                "--minus-emph-style",
                "normal blue",
                "--plus-non-emph-style",
                "normal green",
                "--plus-emph-style",
                "normal yellow",
                "--map-styles",
                "#010102 => minus-non-emph-style, #010101 => minus-emph-style, \
                 #010202 => plus-non-emph-style, #010201 => plus-emph-style",
            ])
            .explain_ansi()
            .with_input(DIFF_ENDING_IN_PRIVATE_EMPH_COLOR)
            .expect_after_skip(
                7,
                "
(normal red)a (normal blue)b(normal red)         (normal green)a (normal yellow)c(normal)
",
            );
        }

        // A diff whose lines a program other than git colored, with colors that git does not use.
        const DIFF_WITH_PRIVATE_COLORS: &str = "\
diff --git a/file b/file
index 72943a1..f761ec1 100644
--- a/file
+++ b/file
@@ -1 +1 @@
\x1b[38;2;1;1;1m-aaa\x1b[0m
\x1b[38;2;1;2;1m+bbb\x1b[0m
";

        // As DIFF_WITH_PRIVATE_COLORS, with each line ending in a second color.
        const DIFF_ENDING_IN_PRIVATE_EMPH_COLOR: &str = "\
diff --git a/file b/file
index 72943a1..f761ec1 100644
--- a/file
+++ b/file
@@ -1 +1 @@
\x1b[38;2;1;1;2m-a \x1b[38;2;1;1;1mb\x1b[0m
\x1b[38;2;1;2;2m+a \x1b[38;2;1;2;1mc\x1b[0m
";

        const GIT_DIFF_WITH_COLOR: &str = r#"\
[33mcommit 3ef7fba7258fe473f1d8befff367bb793c786107[m
Author: Dan Davison <dandavison7@gmail.com>
Date:   Mon Dec 13 22:54:43 2021 -0500

    753 Test file

[1mdiff --git a/file b/file[m
[1mindex 72943a1..f761ec1 100644[m
[1m--- a/file[m
[1m+++ b/file[m
[31m@@ -1 +1 @@[m
[31m-aaa[m
[32m+[m[32mbbb[m
"#;

        const GIT_DIFF_COLOR_WORDS: &str = r#"\
[33mcommit 6feea4949c20583aaf16eee84f38d34d6a7f1741[m
Author: Dan Davison <dandavison7@gmail.com>
Date:   Sat Dec 11 17:08:56 2021 -0500

    file v2

[1mdiff --git a/file b/file[m
[1mindex c005da6..962086f 100644[m
[1m--- a/file[m
[1m+++ b/file[m
[31m@@ -1 +1 @@[m
    [31maaa[m[32mbbb[m
"#;

        const GIT_DIFF_WORD_DIFF: &str = r#"\
[33mcommit 6feea4949c20583aaf16eee84f38d34d6a7f1741[m
Author: Dan Davison <dandavison7@gmail.com>
Date:   Sat Dec 11 17:08:56 2021 -0500

    file v2

[1mdiff --git a/file b/file[m
[1mindex c005da6..962086f 100644[m
[1m--- a/file[m
[1m+++ b/file[m
[31m@@ -1 +1 @@[m
    [31m[-aaa-][m[32m{+bbb+}[m
"#;
    }
}
