use crate::delta::{State, StateMachine};
use crate::paint::{BgShouldFill, StyleSectionSpecifier};
use crate::utils::process;

impl StateMachine<'_> {
    // If this is a line of `git show $revision:/path/to/file.ext` output then
    // syntax-highlight it as language `ext`.
    pub fn handle_git_show_file_line(&mut self) -> std::io::Result<bool> {
        self.painter.emit()?;
        if matches!(self.state, State::Unknown) {
            if let process::CallingProcess::GitShow(_, Some(filename)) =
                &*process::calling_process()
            {
                self.state = State::GitShowFile(0);
                self.painter.set_syntax(Some(filename));
            } else {
                return Ok(false);
            }
        }
        let State::GitShowFile(lineno) = &mut self.state else {
            return Ok(false);
        };
        *lineno += 1;
        self.painter.paint_file_line_number(*lineno, None);
        self.painter.set_highlighter();
        self.painter.syntax_highlight_and_paint_line(
            &self.line,
            StyleSectionSpecifier::Style(self.config.zero_style),
            self.state.clone(),
            BgShouldFill::default(),
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::integration_test_utils::DeltaTest;

    #[test]
    fn test_git_show_file_line_numbers() {
        let input = "--- Lua doc comment\n\nlocal x = 1\n";
        let render = |args: &[&str]| {
            DeltaTest::with_args(args)
                .with_calling_process("git show HEAD:init.lua")
                .with_input(input)
        };
        let plain = render(&["--zero-style", "syntax"]);
        let numbered = render(&["--zero-style", "syntax", "--line-numbers"]);
        assert_eq!(plain.output, input);
        assert_eq!(
            numbered.output,
            "   1 │ --- Lua doc comment\n   2 │ \n   3 │ local x = 1\n"
        );
        let code = plain.raw_output.lines().last().unwrap();
        assert!(code.contains('\x1b'));
        assert!(numbered.raw_output.lines().last().unwrap().ends_with(code));
    }

    #[test]
    fn test_git_show_file_starting_with_triple_dash() {
        let input = "\
--- Lua doc comment
local x = 1
return x
";
        let test = DeltaTest::with_args(&[])
            .with_calling_process("git show HEAD:init.lua")
            .with_input(input);
        assert_eq!(test.output, input);
    }

    #[test]
    fn test_git_show_file_containing_triple_dash_after_code() {
        let input = "\
local x = 1
--- Lua doc comment
return x
";
        let test = DeltaTest::with_args(&[])
            .with_calling_process("git show HEAD:init.lua")
            .with_input(input);
        assert_eq!(test.output, input);
    }

    #[test]
    fn test_git_show_commit_still_parses_diff() {
        let input = "\
commit 0123456789abcdef0123456789abcdef01234567
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    msg

diff --git a/init.lua b/init.lua
index 1111111..2222222 100644
--- a/init.lua
+++ b/init.lua
@@ -1 +1 @@
-old
+new
";
        let test = DeltaTest::with_args(&["--line-numbers"])
            .with_calling_process("git show 0123456")
            .with_input(input);
        assert!(test.output.contains("init.lua"));
        assert!(!test.output.contains("--- a/init.lua"));
        assert!(test.output.contains("  1 ⋮    │old"));
        assert!(test.output.contains("    ⋮  1 │new"));
    }

    #[test]
    fn test_git_show_commit_message_search_still_parses_diff() {
        let input = "\
commit 0123456789abcdef0123456789abcdef01234567
Author: Test <test@example.com>
Date:   Mon Jan 1 00:00:00 2024 +0000

    msg

diff --git a/init.lua b/init.lua
index 1111111..2222222 100644
--- a/init.lua
+++ b/init.lua
@@ -1 +1 @@
-old
+new
";
        let test = DeltaTest::with_args(&[])
            .with_calling_process("git show :/msg")
            .with_input(input);
        assert!(test.output.contains("init.lua"));
        assert!(!test.output.contains("--- a/init.lua"));
    }
}
