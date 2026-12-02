use crate::delta::{State, StateMachine};
use crate::paint::{BgShouldFill, StyleSectionSpecifier};
use crate::utils::process;

impl StateMachine<'_> {
    // If this is a line of `git show $revision:/path/to/file.ext` output then
    // syntax-highlight it as language `ext`.
    pub fn handle_git_show_file_line(&mut self) -> std::io::Result<bool> {
        self.painter.emit()?;
        let mut handled_line = false;
        if matches!(self.state, State::Unknown) {
            if let process::CallingProcess::GitShow(_, Some(filename)) =
                &*process::calling_process()
            {
                self.state = State::GitShowFile;
                self.painter.set_syntax(Some(filename));
            } else {
                return Ok(handled_line);
            }
        }
        if matches!(self.state, State::GitShowFile) {
            self.painter.set_highlighter();
            self.painter.syntax_highlight_and_paint_line(
                &self.line,
                StyleSectionSpecifier::Style(self.config.zero_style),
                self.state.clone(),
                BgShouldFill::default(),
            );
            handled_line = true;
        }
        Ok(handled_line)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::integration_test_utils::DeltaTest;

    // `git show revision:path` prints the file. A Lua comment that starts with
    // `---` must stay in that output (#1368).
    #[test]
    fn git_show_file_keeps_lines_after_a_triple_dash_comment() {
        let input = "\
--- Neovim options
local opt = vim.opt
--- more options
opt.number = true
";
        let output = DeltaTest::with_args(&[])
            .with_calling_process("git show HEAD:init.lua")
            .with_input(input);
        assert!(
            output.output.contains("--- Neovim options"),
            "the opening `---` comment was rewritten:\n{}",
            output.output
        );
        assert!(
            output.output.contains("local opt = vim.opt"),
            "code after the opening comment was dropped:\n{}",
            output.output
        );
        assert!(
            output.output.contains("--- more options"),
            "a later `---` comment was rewritten:\n{}",
            output.output
        );
        assert!(
            output.output.contains("opt.number = true"),
            "file contents after a `---` comment were dropped:\n{}",
            output.output
        );
        assert!(
            !output.output.contains('⟶'),
            "a `---` comment was parsed as a diff file header:\n{}",
            output.output
        );
    }

    // A `---` comment after ordinary lines used to end the file at that comment.
    #[test]
    fn git_show_file_keeps_a_triple_dash_comment_after_code() {
        let input = "\
local opt = vim.opt
--- more options
opt.number = true
";
        let output = DeltaTest::with_args(&[])
            .with_calling_process("git show HEAD:init.lua")
            .with_input(input);
        assert!(
            output.output.contains("opt.number = true"),
            "lines after a mid-file `---` comment were dropped:\n{}",
            output.output
        );
        assert!(
            output.output.contains("--- more options"),
            "the mid-file `---` comment was rewritten:\n{}",
            output.output
        );
    }

    const COMMIT_DIFF: &str = "\
commit abc
diff --git a/init.lua b/init.lua
--- a/init.lua
+++ b/init.lua
@@ -1 +1 @@
-old
+new
";

    // `git show <commit>` is a diff. The `a/` and `b/` prefixes are stripped, so the
    // header is the path alone, not `a/init.lua ⟶ b/init.lua`.
    #[test]
    fn git_show_of_a_commit_still_parses_diff_headers() {
        let output = DeltaTest::with_args(&[])
            .with_calling_process("git show HEAD")
            .with_input(COMMIT_DIFF)
            .expect_contains("\ninit.lua\n")
            .expect_contains("\nold\n")
            .expect_contains("\nnew\n");
        assert!(
            !output.output.contains("a/init.lua") && !output.output.contains("b/init.lua"),
            "diff prefixes were left on the header:\n{}",
            output.output
        );
        assert!(
            !output.output.contains('⟶'),
            "same-file header was drawn with an arrow:\n{}",
            output.output
        );
    }

    // `git show :/pattern` selects a commit by message. It is not `git show <rev>:<path>`.
    #[test]
    fn git_show_commit_message_search_strips_diff_prefixes() {
        let output = DeltaTest::with_args(&[])
            .with_calling_process("git show :/something")
            .with_input(COMMIT_DIFF)
            .expect_contains("\ninit.lua\n")
            .expect_contains("\nold\n")
            .expect_contains("\nnew\n");
        assert!(
            !output.output.contains("a/init.lua") && !output.output.contains("b/init.lua"),
            "diff prefixes were left on the header:\n{}",
            output.output
        );
        assert!(
            !output.output.contains('⟶'),
            "same-file header was drawn with an arrow:\n{}",
            output.output
        );
    }
}
