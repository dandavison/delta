use crate::tests::integration_test_utils::DeltaTest;

#[test]
fn numbered_git_grep_groups_matches_by_revision_and_path() {
    let input = "snapshot:data-one.txt:2:needle alpha\nsnapshot:data-two.txt:3:needle beta\n";
    for flag in ["-n", "--line-number"] {
        let result = DeltaTest::with_args(&["--grep-output-type=ripgrep"])
            .with_calling_process(&format!(
                "git grep --color=never {flag} -F needle snapshot --"
            ))
            .with_input(input);
        let lines: Vec<_> = result.output.lines().map(str::trim_end).collect();
        assert_eq!(
            lines,
            [
                "snapshot:data-one.txt",
                "2:needle alpha",
                "",
                "snapshot:data-two.txt",
                "3:needle beta",
            ],
            "git grep {flag}"
        );
    }
}

#[test]
fn unnumbered_git_grep_preserves_numeric_fields_in_match_text() {
    let result = DeltaTest::with_args(&["--grep-output-type=ripgrep"])
        .with_calling_process("git grep --color=never -n --no-line-number -F needle")
        .with_input("data.txt:literal:2:needle\n");
    let lines: Vec<_> = result.output.lines().map(str::trim_end).collect();
    assert_eq!(lines, ["data.txt", "literal:2:needle"]);
}
