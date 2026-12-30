//! delta reading its input as the output of a command it is told of (`--input-from`), as delta
//! tui tells it of the command that wrote rows it already has, in place of finding the command
//! running.

use std::io::Write;
use std::process::{Command, Stdio};

/// What delta, told that `command` wrote `input`, writes for it, with OSC 1717 records.
fn drawn(command: &str, input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_delta"))
        .args([
            "--no-gitconfig",
            "--paging=never",
            "--grep-output-type=classic",
            "--input-from",
            command,
        ])
        .env("OSC1717", "V1")
        .env_remove("DELTA_FEATURES")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8(output.stdout).unwrap()
}

/// Rows from a grep command, or from a command delta does not know, are drawn as grep output,
/// each marked with its file and line.
#[test]
fn grep_rows_from_a_command_delta_is_told_of_are_drawn_with_their_file_and_line() {
    for command in [
        "git grep -n foo",
        "rg -n foo",
        "grep -rn foo .",
        "my-search foo",
    ] {
        let out = drawn(command, "src/a.rs:2:let foo = 1;\n");
        assert!(
            out.contains("\x1b]1717;1;c;2;;src/a.rs"),
            "{}: {:?}",
            command,
            out
        );
    }
}

/// Without line numbers, a row is still drawn as a match in its file.
#[test]
fn grep_rows_without_line_numbers_are_drawn_as_matches_in_their_file() {
    let out = drawn("git grep foo", "src/a.rs:let foo = 1;\n");
    assert!(out.contains("src/a.rs"), "{:?}", out);
    assert!(out.contains("\x1b]1717;1;"), "{:?}", out);
}

/// Told that `git show <rev>:<path>` wrote its input, delta highlights the input as that file's
/// language, as when it finds git running that command; told of `git show <rev>`, it passes the
/// same text through.
#[test]
fn a_file_from_git_show_is_highlighted_as_its_language() {
    let input = "fn main() {}\n";
    let file = drawn("git show HEAD:src/main.rs", input);
    assert!(file.contains("\x1b[38;"), "{:?}", file);
    assert!(!drawn("git show HEAD", input).contains("\x1b[38;"));
}

/// A git command delta does not parse is not taken for a grep, as when delta finds it running.
#[test]
fn rows_from_a_git_command_delta_does_not_parse_are_not_drawn_as_grep_output() {
    let out = drawn("git status", "src/a.rs:2:let foo = 1;\n");
    assert!(!out.contains("\x1b]1717;1;c;"), "{:?}", out);
}
