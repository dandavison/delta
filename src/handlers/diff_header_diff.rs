use crate::delta::{format_raw_line, DiffType, InMergeConflict, MergeParents, State, StateMachine};
use crate::handlers::diff_header::{get_repeated_file_path_from_diff_line, FileEvent};

impl StateMachine<'_> {
    #[inline]
    fn test_diff_header_diff_line(&self) -> bool {
        self.line.starts_with("diff ")
    }

    #[allow(clippy::unnecessary_wraps)]
    pub fn handle_diff_header_diff_line(&mut self) -> std::io::Result<bool> {
        if !self.test_diff_header_diff_line() {
            return Ok(false);
        }
        self.painter.paint_buffered_minus_and_plus_lines();
        self.painter.emit()?;
        self.state =
            if self.line.starts_with("diff --cc ") || self.line.starts_with("diff --combined ") {
                // We will determine the number of parents when we see the hunk header.
                State::DiffHeader(DiffType::Combined(
                    MergeParents::Unknown,
                    InMergeConflict::No,
                ))
            } else {
                State::DiffHeader(DiffType::Unified)
            };
        self.handle_pending_line_with_diff_name()?;
        self.handled_diff_header_header_line_file_pair = None;
        self.diff_line.clone_from(&self.line);

        // Pre-fill header fields from the diff line. For added, removed or renamed files
        // these are updated precisely on actual header minus and header plus lines.
        // But for modified binary files which are not added, removed or renamed, there
        // are no minus and plus lines. Without the code below, in such cases the file names
        // would remain unchanged from the previous diff, or empty for the very first diff.
        let name = get_repeated_file_path_from_diff_line(&self.line).unwrap_or_default();
        self.minus_file.clone_from(&name);
        self.plus_file.clone_from(&name);
        self.binary_file = false;
        self.minus_file_event = FileEvent::Change;
        self.plus_file_event = FileEvent::Change;
        self.current_file_pair = Some((self.minus_file.clone(), self.plus_file.clone()));

        if !self.should_skip_line() {
            self.emit_line_unchanged()?;
        }
        Ok(true)
    }

    /// `diff -r` without `-u` writes the normal diff format: the `diff` line of a file is followed
    /// by change commands such as `2c2` and `<`/`>` lines, not by `---`/`+++` lines and hunks.
    /// Delta doesn't parse this format, so leave the diff header and pass the section through
    /// unchanged. Otherwise its lines would be skipped as diff header lines.
    pub fn handle_normal_diff_change_command_line(&mut self) -> std::io::Result<bool> {
        if !matches!(self.state, State::DiffHeader(DiffType::Unified))
            || !is_normal_diff_change_command(&self.line)
        {
            return Ok(false);
        }
        self.painter.emit()?;
        if self.should_skip_line() {
            // The diff line was skipped, print it now.
            writeln!(
                self.painter.writer,
                "{}",
                format_raw_line(&self.diff_line, self.config)
            )?;
        }
        // There is no file header to draw for this file.
        self.handled_diff_header_header_line_file_pair
            .clone_from(&self.current_file_pair);
        self.state = State::Unknown;
        self.emit_line_unchanged()
    }
}

/// Whether `line` is a change command of the normal diff format, e.g. `2c2`, `3,4d2` or `5a6,7`.
fn is_normal_diff_change_command(line: &str) -> bool {
    fn is_line_range(s: &str) -> bool {
        let mut parts = s.splitn(2, ',');
        parts.all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    }
    match line.find(['a', 'c', 'd']) {
        Some(i) => is_line_range(&line[..i]) && is_line_range(&line[i + 1..]),
        None => false,
    }
}
