use std::borrow::Cow;
use std::io::Write;
use std::path::Path;

use unicode_segmentation::UnicodeSegmentation;

use super::draw;
use crate::config::{Config, HunkHeaderIncludeFilePath};
use crate::delta::{DiffType, Source, State, StateMachine};
use crate::{features, utils};

// https://git-scm.com/docs/git-config#Documentation/git-config.txt-diffmnemonicPrefix
// "1/" and "2/" are the prefixes of git diff --no-index.
const DIFF_PREFIXES: [&str; 8] = ["a/", "b/", "c/", "i/", "o/", "w/", "1/", "2/"];

#[derive(Debug, PartialEq, Eq)]
pub enum FileEvent {
    Added,
    Change,
    Copy,
    Rename,
    Removed,
    NoEvent,
}

impl StateMachine<'_> {
    /// Check for the old mode|new mode lines and cache their info for later use.
    pub fn handle_diff_header_mode_line(&mut self) -> std::io::Result<bool> {
        let mut handled_line = false;
        if let Some(line_suf) = self.line.strip_prefix("old mode ") {
            self.state = State::DiffHeader(DiffType::Unified);
            if self.should_handle() && !self.config.color_only {
                self.mode_info = line_suf.to_string();
                handled_line = true;
            }
        } else if let Some(line_suf) = self.line.strip_prefix("new mode ") {
            self.state = State::DiffHeader(DiffType::Unified);
            if self.should_handle() && !self.config.color_only && !self.mode_info.is_empty() {
                self.mode_info = match (self.mode_info.as_str(), line_suf) {
                    // 100755 for executable and 100644 for non-executable are the only file modes Git records.
                    // https://medium.com/@tahteche/how-git-treats-changes-in-file-permissions-f71874ca239d
                    ("100644", "100755") => "mode +x".to_string(),
                    ("100755", "100644") => "mode -x".to_string(),
                    _ => format!(
                        "mode {} {} {}",
                        self.mode_info, self.config.right_arrow, line_suf
                    ),
                };
                handled_line = true;
            }
        }
        Ok(handled_line)
    }

    fn should_write_generic_diff_header_header_line(&mut self) -> std::io::Result<bool> {
        // In color_only mode, raw_line's structure shouldn't be changed.
        // So it needs to avoid fn _handle_diff_header_header_line
        // (it connects the plus_file and minus_file),
        // and to call fn handle_generic_diff_header_header_line directly.
        if self.config.color_only {
            let mut row = Vec::new();
            write_generic_diff_header_header_line(
                &self.line,
                &self.raw_line,
                &mut row,
                &mut self.mode_info,
                self.config,
                "",
            )?;
            self.write_color_only_header_row(&row)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    #[inline]
    fn test_diff_header_minus_line(&self) -> bool {
        (matches!(self.state, State::DiffHeader(_)) || self.source == Source::DiffUnified)
            && ((self.line.starts_with("--- ") && self.minus_line_counter.three_dashes_expected())
                || self.line.starts_with("rename from ")
                || self.line.starts_with("copy from "))
    }

    /// Check for and handle the "--- filename ..." line.
    pub fn handle_diff_header_minus_line(&mut self) -> std::io::Result<bool> {
        if !self.test_diff_header_minus_line() {
            return Ok(false);
        }

        let (mut path_or_mode, file_event) =
            parse_diff_header_line(&self.line, self.source == Source::GitDiff);

        if !is_stripped_absolute_rename_or_copy_path(
            &self.minus_file,
            &self.minus_file_event,
            &path_or_mode,
            &file_event,
        ) {
            utils::path::relativize_path_maybe(&mut path_or_mode, self.config);
            self.minus_file = path_or_mode;
            self.minus_file_event = file_event;

            if self.source == Source::DiffUnified {
                self.state = State::DiffHeader(DiffType::Unified);
                // The `---` line starts a new file section, and with no `diff --git`
                // line in this format, nothing has reset `plus_file`: it still holds
                // the previous file's path. Clear it so the stale path cannot leak
                // into this file's metadata (`diff_header_osc`) before the `+++`
                // line sets the real one.
                self.plus_file.clear();
                self.painter
                    .set_syntax(get_filename_from_marker_line(&self.line));
            } else {
                self.painter
                    .set_syntax(get_filename_from_diff_header_line_file_path(
                        &self.minus_file,
                    ));
            }
        }

        self.painter.paint_buffered_minus_and_plus_lines();
        self.should_write_generic_diff_header_header_line()
    }

    #[inline]
    fn test_diff_header_plus_line(&self) -> bool {
        matches!(self.state, State::DiffHeader(_))
            && (self.line.starts_with("+++ ")
                || self.line.starts_with("rename to ")
                || self.line.starts_with("copy to "))
    }

    /// Check for and handle the "+++ filename ..." line.
    pub fn handle_diff_header_plus_line(&mut self) -> std::io::Result<bool> {
        if !self.test_diff_header_plus_line() {
            return Ok(false);
        }
        let mut handled_line = false;
        let (mut path_or_mode, file_event) =
            parse_diff_header_line(&self.line, self.source == Source::GitDiff);

        if !is_stripped_absolute_rename_or_copy_path(
            &self.plus_file,
            &self.plus_file_event,
            &path_or_mode,
            &file_event,
        ) {
            utils::path::relativize_path_maybe(&mut path_or_mode, self.config);
            self.plus_file = path_or_mode;
            self.plus_file_event = file_event;
        }
        // For a removed file the plus file is /dev/null: keep the syntax set from the minus file.
        if let Some(filename) = get_filename_from_diff_header_line_file_path(&self.plus_file) {
            self.painter.set_syntax(Some(filename));
        }
        self.current_file_pair = Some((self.minus_file.clone(), self.plus_file.clone()));

        self.painter.paint_buffered_minus_and_plus_lines();
        if self.should_write_generic_diff_header_header_line()? {
            handled_line = true;
        } else if self.should_handle()
            && self.handled_diff_header_header_line_file_pair != self.current_file_pair
        {
            self.painter.emit()?;
            self._handle_diff_header_header_line(self.source == Source::DiffUnified)?;
            self.handled_diff_header_header_line_file_pair
                .clone_from(&self.current_file_pair);
        }
        Ok(handled_line)
    }

    #[inline]
    fn test_diff_header_file_operation_line(&self) -> bool {
        (matches!(self.state, State::DiffHeader(_)) || self.source == Source::DiffUnified)
            && (self.line.starts_with("deleted file mode ")
                || self.line.starts_with("new file mode "))
    }

    /// Check for and handle the "deleted file ..."  line.
    pub fn handle_diff_header_file_operation_line(&mut self) -> std::io::Result<bool> {
        if !self.test_diff_header_file_operation_line() {
            return Ok(false);
        }
        let mut handled_line = false;
        let (_mode_info, file_event) =
            parse_diff_header_line(&self.line, self.source == Source::GitDiff);
        let name = get_repeated_file_path_from_diff_line(&self.diff_line).unwrap_or_default();
        match file_event {
            FileEvent::Removed => {
                self.minus_file = name;
                self.plus_file = "/dev/null".into();
                self.minus_file_event = FileEvent::Change;
                self.plus_file_event = FileEvent::Change;
                self.current_file_pair = Some((self.minus_file.clone(), self.plus_file.clone()));
            }
            FileEvent::Added => {
                self.minus_file = "/dev/null".into();
                self.plus_file = name;
                self.minus_file_event = FileEvent::Change;
                self.plus_file_event = FileEvent::Change;
                self.current_file_pair = Some((self.minus_file.clone(), self.plus_file.clone()));
            }
            _ => (),
        }

        if self.should_write_generic_diff_header_header_line()?
            || (self.should_handle()
                && self.handled_diff_header_header_line_file_pair != self.current_file_pair)
        {
            handled_line = true;
        }
        Ok(handled_line)
    }

    /// The `f` (file-header) record for the current file, or an empty string
    /// when no host negotiated emission. The path is selected exactly as the
    /// hunk header selects it (`plus_file`, or `minus_file` for a deletion).
    /// delta renders the file header before it has parsed the first `@@`, so
    /// the record's new-line is left empty (`osc_for_file_header`).
    ///
    /// The path can still be unknown at some header rows -- a rename's rows
    /// before `rename to` has been parsed, or a `---` row that no `diff --git`
    /// line pre-filled. For those this is empty: a record naming a wrong or
    /// empty path would hand the host a second file identity.
    pub(crate) fn diff_header_osc(&self) -> String {
        match self.painter.diff_line_metadata.as_ref() {
            Some(md) => {
                let file = if self.plus_file == "/dev/null" {
                    &self.minus_file
                } else {
                    &self.plus_file
                };
                if file.is_empty() {
                    String::new()
                } else {
                    md.osc_for_file_header(file)
                }
            }
            None => String::new(),
        }
    }

    /// With `--color-only`, write a file header row carrying the file's `f`
    /// record. A row written before the file's path is known (a rename's rows
    /// before `rename to`, the `---` row of `diff -u`) is held, and written with
    /// the record once the path is known.
    pub(crate) fn write_color_only_header_row(&mut self, row: &[u8]) -> std::io::Result<()> {
        if self.painter.diff_line_metadata.is_none() {
            return self.painter.writer.write_all(row);
        }
        let osc = self.diff_header_osc();
        if osc.is_empty() {
            self.held_header_rows.extend_from_slice(row);
            return Ok(());
        }
        let held = std::mem::take(&mut self.held_header_rows);
        features::diff_line_metadata::write_with_header_osc(self.painter.writer, &osc, |w| {
            w.write_all(&held)?;
            w.write_all(row)
        })
    }

    /// Write, without a record, the rows held for a file header that ended
    /// with the file's path still unknown.
    pub(crate) fn release_held_header_rows(&mut self) -> std::io::Result<()> {
        let held = std::mem::take(&mut self.held_header_rows);
        self.painter.writer.write_all(&held)
    }

    /// Construct file change line from minus and plus file and write with DiffHeader styling.
    fn _handle_diff_header_header_line(&mut self, comparing: bool) -> std::io::Result<()> {
        let line = get_file_change_description_from_file_paths(
            &self.minus_file,
            &self.plus_file,
            self.binary_file,
            comparing,
            &self.minus_file_event,
            &self.plus_file_event,
            self.config,
        );
        let osc = self.diff_header_osc();
        // A rename or copy can be the whole diff. Keep its description when
        // file names are requested in hunk headers and file headers are omitted.
        if self.config.file_style.is_omitted
            && !self.config.hunk_header_style.is_omitted
            && matches!(
                self.config.hunk_header_style_include_file_path,
                HunkHeaderIncludeFilePath::Yes
            )
            && matches!(
                (&self.minus_file_event, &self.plus_file_event),
                (FileEvent::Rename, FileEvent::Rename) | (FileEvent::Copy, FileEvent::Copy)
            )
        {
            let description = self.config.hunk_header_file_style.paint(&line);
            return features::diff_line_metadata::write_with_header_osc(
                self.painter.writer,
                &osc,
                |w| writeln!(w, "{description}"),
            );
        }
        // FIXME: no support for 'raw'
        write_generic_diff_header_header_line(
            &line,
            &line,
            self.painter.writer,
            &mut self.mode_info,
            self.config,
            &osc,
        )
    }

    #[inline]
    fn test_pending_line_with_diff_name(&self) -> bool {
        matches!(self.state, State::DiffHeader(_))
            // In State::Unknown a section of normal format `diff -r` output is passed through.
            || (self.source == Source::DiffUnified && !matches!(self.state, State::Unknown))
    }

    pub fn handle_pending_line_with_diff_name(&mut self) -> std::io::Result<()> {
        if !self.test_pending_line_with_diff_name() {
            return Ok(());
        }

        if !self.mode_info.is_empty() {
            let format_label = |label: &str| {
                if !label.is_empty() {
                    format!("{label} ")
                } else {
                    "".to_string()
                }
            };
            let format_file = |file| match (
                self.config.hyperlinks,
                utils::path::absolute_path(file, self.config),
            ) {
                (true, Some(absolute_path)) => features::hyperlinks::format_osc8_file_hyperlink(
                    absolute_path,
                    None,
                    file,
                    self.config,
                ),
                _ => Cow::from(file),
            };
            let label = format_label(&self.config.file_modified_label);
            let name = get_repeated_file_path_from_diff_line(&self.diff_line).unwrap_or_default();
            let line = format!("{}{}", label, format_file(&name));
            let osc = self.diff_header_osc();
            write_generic_diff_header_header_line(
                &line,
                &line,
                self.painter.writer,
                &mut self.mode_info,
                self.config,
                &osc,
            )
        } else if !self.config.color_only
            && self.should_handle()
            && self.handled_diff_header_header_line_file_pair != self.current_file_pair
        {
            self._handle_diff_header_header_line(self.source == Source::DiffUnified)?;
            self.handled_diff_header_header_line_file_pair
                .clone_from(&self.current_file_pair);
            Ok(())
        } else {
            Ok(())
        }
    }
}

/// Write `line` with DiffHeader styling.
pub fn write_generic_diff_header_header_line(
    line: &str,
    raw_line: &str,
    writer: &mut dyn Write,
    mode_info: &mut String,
    config: &Config,
    metadata_osc: &str,
) -> std::io::Result<()> {
    // If file_style is "omit", we'll skip the process and print nothing.
    // However in the case of color_only mode,
    // we won't skip because we can't change raw_line structure.
    if config.file_style.is_omitted && !config.color_only {
        return Ok(());
    }
    let (mut draw_fn, pad, decoration_ansi_term_style) =
        draw::get_draw_function(config.file_style.decoration_style);
    if !config.color_only && !config.compact_headers {
        writeln!(writer)?;
    }
    crate::features::diff_line_metadata::write_with_header_osc(writer, metadata_osc, |w| {
        draw_fn(
            w,
            &format!("{}{}", line, if pad { " " } else { "" }),
            &format!("{}{}", raw_line, if pad { " " } else { "" }),
            mode_info,
            &config.decorations_width,
            config.file_style,
            decoration_ansi_term_style,
        )
    })?;
    if !mode_info.is_empty() {
        mode_info.clear();
    }
    Ok(())
}

#[allow(clippy::tabs_in_doc_comments)]
/// Whether `line` is one of the rows git writes after a `diff` row to head a
/// file's diff (`git help diff`, "Generating patch text with -p").
pub fn continues_file_header(line: &str) -> bool {
    [
        "index ",
        "old mode ",
        "new mode ",
        "deleted file mode ",
        "new file mode ",
        "similarity index ",
        "dissimilarity index ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
        "--- ",
        "+++ ",
        "Binary files ",
    ]
    .iter()
    .any(|prefix| line.starts_with(prefix))
}

/// Given input like
/// "--- a/zero/one.rs\t2019-11-20 06:16:08.000000000 +0100"
/// Return "one.rs"
fn get_filename_from_marker_line(line: &str) -> Option<&str> {
    line.split('\t')
        .next()
        .and_then(|column| column.split(' ').nth(1))
        .and_then(get_filename_from_diff_header_line_file_path)
}

fn get_filename_from_diff_header_line_file_path(path: &str) -> Option<&str> {
    Path::new(path).file_name().and_then(|filename| {
        if path != "/dev/null" {
            filename.to_str()
        } else {
            None
        }
    })
}

/// When `git diff` compares absolute paths outside a repository, `rename from`/`rename to`
/// and `copy from`/`copy to` keep the leading `/`, while `---`/`+++` drop it (and prepend any
/// diff prefix). Keep the earlier absolute path so the file header is not printed twice with a
/// broken relative path.
fn is_stripped_absolute_rename_or_copy_path(
    prev_path: &str,
    prev_event: &FileEvent,
    new_path: &str,
    new_event: &FileEvent,
) -> bool {
    matches!(prev_event, FileEvent::Rename | FileEvent::Copy)
        && *new_event == FileEvent::Change
        && prev_path
            .strip_prefix('/')
            .is_some_and(|stripped| !stripped.is_empty() && new_path.ends_with(stripped))
}

fn parse_diff_header_line(line: &str, git_diff_name: bool) -> (String, FileEvent) {
    match line {
        line if line.starts_with("--- ") || line.starts_with("+++ ") => {
            let offset = 4;
            let file = _parse_file_path(&line[offset..], git_diff_name);
            (file, FileEvent::Change)
        }
        // Git quotes these paths like the ones in `---`/`+++` lines, so remove the
        // quotes here too: otherwise the paths don't match and the file header is
        // printed twice.
        line if line.starts_with("rename from ") => (
            remove_surrounding_quotes(&line[12..]).to_string(), // "rename from ".len()
            FileEvent::Rename,
        ),
        line if line.starts_with("rename to ") => (
            remove_surrounding_quotes(&line[10..]).to_string(), // "rename to ".len()
            FileEvent::Rename,
        ),
        line if line.starts_with("copy from ") => (
            remove_surrounding_quotes(&line[10..]).to_string(), // "copy from ".len()
            FileEvent::Copy,
        ),
        line if line.starts_with("copy to ") => (
            remove_surrounding_quotes(&line[8..]).to_string(), // "copy to ".len()
            FileEvent::Copy,
        ),
        line if line.starts_with("new file mode ") => {
            (line[14..].to_string(), FileEvent::Added) // "new file mode ".len()
        }
        line if line.starts_with("deleted file mode ") => {
            (line[18..].to_string(), FileEvent::Removed) // "deleted file mode ".len()
        }
        _ => ("".to_string(), FileEvent::NoEvent),
    }
}

/// Given input like "diff --git a/src/my file.rs b/src/my file.rs"
/// return Some("src/my file.rs")
pub fn get_repeated_file_path_from_diff_line(line: &str) -> Option<String> {
    if let Some(line) = line.strip_prefix("diff --git ") {
        let line: Vec<&str> = line.graphemes(true).collect();
        let midpoint = line.len() / 2;
        if line.get(midpoint) == Some(&" ") {
            let first_path = _parse_file_path(&line[..midpoint].join(""), true);
            let second_path = _parse_file_path(&line[midpoint + 1..].join(""), true);
            if first_path == second_path {
                return Some(first_path);
            }
        }
    }
    None
}

/// Remove the surrounding quotes, and decode the escapes inside them (`\303\274` is `ü`).
/// A name that would contain control characters, or that is not UTF-8, stays escaped: it
/// must not send escape sequences to the terminal.
fn remove_surrounding_quotes(path: &str) -> Cow<'_, str> {
    match path
        .strip_prefix('"')
        .and_then(|path| path.strip_suffix('"'))
    {
        Some(quoted) => unescape_path(quoted).map_or(Cow::from(quoted), Cow::from),
        None => Cow::from(path),
    }
}

fn unescape_path(path: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match *rest {
            [c @ (b'"' | b'\\'), ..] => {
                bytes.push(c);
                rest = &rest[1..];
            }
            [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', ..] => {
                bytes.push((a - b'0') << 6 | (b - b'0') << 3 | (c - b'0'));
                rest = &rest[3..];
            }
            // The other escapes, e.g. \n and \t, are control characters.
            _ => return None,
        }
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|path| !path.contains(char::is_control))
}

fn _parse_file_path(path: &str, git_diff_name: bool) -> String {
    // Git and GNU diff quote a name containing special characters, e.g. a space,
    // a non-ASCII character (git with 'core.quotepath = true', the default), a
    // backslash, or a quote; remove these quotes, and decode the characters escaped
    // inside them. Neither leaves a tab unescaped in a name.
    // A tab may follow the name: git appends one if the name contains a space,
    // and diff -u appends one followed by a timestamp. Both put it after the
    // closing quote, so remove it first. E.g.
    // $ git diff --no-index "a b" "c d" | cat -A
    // ---·a/a·b├──┤␊
    // $ diff -u "a b" "c d" | cat -A
    // ---·"a·b"├──┤2026-12-22·12:40:33.255622566·+0000␊
    let path = path.split('\t').next().unwrap_or(path);
    let path = remove_surrounding_quotes(path);
    match path.as_ref() {
        path if git_diff_name && DIFF_PREFIXES.iter().any(|s| path.starts_with(s)) => &path[2..],
        path => path,
    }
    .to_string()
}

pub fn get_file_change_description_from_file_paths(
    minus_file: &str,
    plus_file: &str,
    binary_file: bool,
    comparing: bool,
    minus_file_event: &FileEvent,
    plus_file_event: &FileEvent,
    config: &Config,
) -> String {
    let format_label = |label: &str| {
        if !label.is_empty() {
            format!("{label} ")
        } else {
            "".to_string()
        }
    };
    if comparing {
        format!(
            "{}{} {} {}",
            format_label(&config.file_modified_label),
            minus_file,
            config.right_arrow,
            plus_file
        )
    } else {
        let format_file_with_hyperlink = |file, hyperlink| {
            let formatted_file = if let Some(regex_replacement) = &config.file_regex_replacement {
                regex_replacement.execute(file)
            } else {
                Cow::from(file)
            };
            if hyperlink && config.hyperlinks {
                if let Some(absolute_path) = utils::path::absolute_path(file, config) {
                    return features::hyperlinks::format_osc8_file_hyperlink(
                        absolute_path,
                        None,
                        &formatted_file,
                        config,
                    );
                }
            }
            formatted_file
        };
        let format_file = |file| format_file_with_hyperlink(file, true);
        let description = match (minus_file, plus_file, minus_file_event, plus_file_event) {
            (minus_file, plus_file, _, _) if minus_file == plus_file => format!(
                "{}{}",
                format_label(&config.file_modified_label),
                format_file(minus_file)
            ),
            (minus_file, "/dev/null", _, _) => format!(
                "{}{}",
                format_label(&config.file_removed_label),
                // The removed path no longer exists, so it is not hyperlinked,
                // exactly like the old path of a rename.
                format_file_with_hyperlink(minus_file, false)
            ),
            ("/dev/null", plus_file, _, _) => format!(
                "{}{}",
                format_label(&config.file_added_label),
                format_file(plus_file)
            ),
            // minus_file_event == plus_file_event
            (minus_file, plus_file, file_event, _) => format!(
                "{}{} {} {}",
                format_label(match file_event {
                    FileEvent::Rename => &config.file_renamed_label,
                    FileEvent::Copy => &config.file_copied_label,
                    _ => &config.file_modified_label,
                }),
                format_file_with_hyperlink(minus_file, *file_event != FileEvent::Rename),
                config.right_arrow,
                format_file(plus_file)
            ),
        };
        if binary_file {
            format!("{description} (binary file)")
        } else {
            description
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::integration_test_utils::{
        make_config_from_args, run_delta_with_diff_line_metadata, DeltaTest,
    };
    use insta::assert_snapshot;

    #[test]
    fn test_get_filename_from_marker_line() {
        assert_eq!(
            get_filename_from_marker_line("--- src/one.rs	2019-11-20 06:47:56.000000000 +0100"),
            Some("one.rs")
        );
    }

    #[test]
    fn test_get_filename_from_diff_header_line() {
        assert_eq!(
            get_filename_from_diff_header_line_file_path("a/src/parse.rs"),
            Some("parse.rs")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("b/src/pa rse.rs"),
            Some("pa rse.rs")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("src/pa rse.rs"),
            Some("pa rse.rs")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("wat hello.rs"),
            Some("wat hello.rs")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("/dev/null"),
            None
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("Dockerfile"),
            Some("Dockerfile")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("Makefile"),
            Some("Makefile")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("a/src/Makefile"),
            Some("Makefile")
        );
        assert_eq!(
            get_filename_from_diff_header_line_file_path("src/Makefile"),
            Some("Makefile")
        );
    }

    // We should only strip the prefixes if they are "a/" or "b/". This will be correct except for
    // the case of a user with `diff.noprefix = true` who has directories named "a" or "b", which
    // is an irresolvable ambiguity. Ideally one would only strip the prefixes if we have confirmed
    // that we are looking at something like
    //
    // --- a/src/parse.rs
    // +++ b/src/parse.rs
    //
    // as opposed to something like
    //
    // --- a/src/parse.rs
    // +++ sibling_of_a/src/parse.rs
    //
    // but we don't attempt that currently.
    #[test]
    fn test_get_file_path_from_git_diff_header_line() {
        assert_eq!(
            parse_diff_header_line("--- /dev/null", true),
            ("/dev/null".to_string(), FileEvent::Change)
        );
        for prefix in &DIFF_PREFIXES {
            assert_eq!(
                parse_diff_header_line(&format!("--- {prefix}src/delta.rs"), true),
                ("src/delta.rs".to_string(), FileEvent::Change)
            );
        }
        assert_eq!(
            parse_diff_header_line("--- src/delta.rs", true),
            ("src/delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ src/delta.rs", true),
            ("src/delta.rs".to_string(), FileEvent::Change)
        );

        assert_eq!(
            parse_diff_header_line("+++ \".\\delta.rs\"", true),
            (".\\delta.rs".to_string(), FileEvent::Change)
        );
    }

    #[test]
    fn test_get_file_path_from_git_diff_header_line_containing_spaces() {
        assert_eq!(
            parse_diff_header_line("+++ a/my src/delta.rs", true),
            ("my src/delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ my src/delta.rs", true),
            ("my src/delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ a/src/my delta.rs", true),
            ("src/my delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ a/my src/my delta.rs", true),
            ("my src/my delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ b/my src/my enough/my delta.rs", true),
            (
                "my src/my enough/my delta.rs".to_string(),
                FileEvent::Change
            )
        );
    }

    #[test]
    fn test_get_file_path_from_git_diff_header_line_rename() {
        assert_eq!(
            parse_diff_header_line("rename from nospace/file2.el", true),
            ("nospace/file2.el".to_string(), FileEvent::Rename)
        );
    }

    #[test]
    fn test_get_file_path_from_git_diff_header_line_rename_containing_spaces() {
        assert_eq!(
            parse_diff_header_line("rename from with space/file1.el", true),
            ("with space/file1.el".to_string(), FileEvent::Rename)
        );
    }

    #[test]
    fn test_parse_diff_header_line() {
        assert_eq!(
            parse_diff_header_line("--- src/delta.rs", false),
            ("src/delta.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("+++ src/delta.rs", false),
            ("src/delta.rs".to_string(), FileEvent::Change)
        );
    }

    #[test]
    fn test_parse_diff_header_line_quoted_path_with_trailing_tab() {
        // Git appends a tab after the closing quote when the name contains a space.
        assert_eq!(
            parse_diff_header_line("+++ \"b/\\303\\274 x.txt\"\t", true),
            ("ü x.txt".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line("--- \"a/\\303\\274 x.txt\"\t", true),
            ("ü x.txt".to_string(), FileEvent::Change)
        );
    }

    #[test]
    fn test_parse_diff_header_line_quoted_path_with_timestamp() {
        // GNU diff quotes a name containing a space and appends a tab and timestamp.
        assert_eq!(
            parse_diff_header_line(
                "--- \"a/my file.rs\"\t2026-12-22 12:40:33.255622566 +0000",
                false
            ),
            ("a/my file.rs".to_string(), FileEvent::Change)
        );
        assert_eq!(
            parse_diff_header_line(
                "+++ \"b/my file.rs\"\t2026-12-22 12:40:33.255622566 +0000",
                false
            ),
            ("b/my file.rs".to_string(), FileEvent::Change)
        );
    }

    #[test]
    fn test_parse_diff_header_line_decodes_escapes() {
        let parse = |line| parse_diff_header_line(line, true).0;
        assert_eq!(parse(r#"+++ "b/\303\274n\303\257.txt""#), "ünï.txt");
        assert_eq!(parse(r#"+++ "b/a \"b\" \\303.txt""#), r#"a "b" \303.txt"#);
        // Not quoted: a backslash is only a backslash.
        assert_eq!(parse(r"+++ b/\303\274.txt"), r"\303\274.txt");
        // Control characters (ESC, newline, C1) and bytes that are not UTF-8 stay escaped.
        for name in [
            r"\033[31m\303\274",
            r"\303\274\nb",
            r"\302\233",
            r"\303",
            r"\3",
            r"\",
        ] {
            let line = format!(r#"+++ "b/{name}""#);
            assert_eq!(parse_diff_header_line(&line, true).0, name);
        }
        assert_eq!(
            get_repeated_file_path_from_diff_line(
                r#"diff --git "a/\303\274.txt" "b/\303\274.txt""#
            ),
            Some("ü.txt".to_string())
        );
    }

    #[test]
    fn test_quoted_rename_and_copy_print_one_header() {
        for (event, label) in [("rename", "renamed"), ("copy", "copied")] {
            let input = format!(
                r#"diff --git "a/\303\274.txt" "b/a \"b\".txt"
similarity index 80%
{event} from "\303\274.txt"
{event} to "a \"b\".txt"
index 0ddd0f3..b8cb000 100644
--- "a/\303\274.txt"
+++ "b/a \"b\".txt"
@@ -2,2 +2,3 @@ l1
 l2
 l3
+l4
"#
            );
            let output = DeltaTest::with_args(&[]).with_input(&input).output;
            assert!(
                output.contains(&format!("{label}: ü.txt ⟶   a \"b\".txt\n")),
                "{}",
                output
            );
            assert_eq!(output.matches('⟶').count(), 1, "{output}");
        }
    }

    #[test]
    fn test_parse_diff_header_line_lone_quote() {
        assert_eq!(
            parse_diff_header_line("--- \"", false),
            ("\"".to_string(), FileEvent::Change)
        );
    }

    #[test]
    fn test_get_repeated_file_path_from_diff_line() {
        // A truncated header has nothing after "diff --git ".
        assert_eq!(get_repeated_file_path_from_diff_line("diff --git "), None);
        assert_eq!(
            get_repeated_file_path_from_diff_line("diff --git a/src/main.rs b/src/main.rs"),
            Some("src/main.rs".to_string())
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line("diff --git a/a b/a"),
            Some("a".to_string())
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line("diff --git a/a b b/a b"),
            Some("a b".to_string())
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line("diff --git a/a b/aa"),
            None
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line(
                "diff --git a/.config/Code - Insiders/User/settings.json b/.config/Code - Insiders/User/settings.json"),
            Some(".config/Code - Insiders/User/settings.json".to_string())
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line(r#"diff --git "a/quoted" "b/quoted""#),
            Some("quoted".to_string())
        );
        assert_eq!(
            get_repeated_file_path_from_diff_line("diff --git 1/src/main.rs 2/src/main.rs"),
            Some("src/main.rs".to_string())
        );
    }

    #[test]
    fn test_diff_header_with_mode_change_in_last_hunk() {
        let input = "\
diff --git a/a.txt b/a.txt
index 44371ed..e69de29 100644
--- a/a.txt
+++ b/a.txt
@@ -1 +0,0 @@
-A-content
diff --git a/b.txt b/b.txt
old mode 100644
new mode 100755
";

        let result = DeltaTest::with_args(&[]).with_input(input);

        assert_snapshot!(result.output, @r"
        a.txt
        ───────────────────────────────────────────

        ───┐
        0: │
        ───┘
        A-content

        b.txt (mode +x)
        ───────────────────────────────────────────
        ");
    }

    #[test]
    fn test_diff_header_with_2x_mode_change() {
        let input = "\
diff --git a/a.txt b/a.txt
index 44371ed..e69de29 100644
--- a/a.txt
+++ b/a.txt
@@ -1 +0,0 @@
-A-content
diff --git a/b.txt b/b.txt
old mode 100644
new mode 100755
--- a/b.txt
+++ b/b.txt
diff --git a/c.txt b/c.txt
old mode 100644
new mode 100755
";

        let result = DeltaTest::with_args(&[]).with_input(input);

        assert_snapshot!(result.output, @r"
        a.txt
        ───────────────────────────────────────────

        ───┐
        0: │
        ───┘
        A-content

        b.txt (mode +x)
        ───────────────────────────────────────────

        c.txt (mode +x)
        ───────────────────────────────────────────
        ");
    }

    pub const BIN_AND_TXT_FILE_ADDED: &str = "\
diff --git a/BIN b/BIN
new file mode 100644
index 0000000..a5d0c46
Binary files /dev/null and b/BIN differ
diff --git a/TXT b/TXT
new file mode 100644
index 0000000..323fae0
--- /dev/null
+++ b/TXT
@@ -0,0 +1 @@
+plain text";

    #[test]
    fn test_diff_header_relative_paths() {
        // rustfmt ignores the assert macro arguments, so do the setup outside
        let mut cfg = make_config_from_args(&["--relative-paths", "-s"]);
        cfg.cwd_relative_to_repo_root = Some("src/utils/".into());
        let result = DeltaTest::with_config(&cfg)
            .with_input(BIN_AND_TXT_FILE_ADDED)
            .output;
        // convert windows '..\' to unix '../' paths
        insta::with_settings!({filters => vec![(r"\.\.\\", "../")]}, {
            assert_snapshot!(result, @r###"

            added: ../../BIN (binary file)
            ───────────────────────────────────────────

            added: ../../TXT
            ───────────────────────────────────────────

            ───┐
            1: │
            ───┘
            │    │                │  1 │plain text
            "###)
        });
    }

    pub const DIFF_AMBIGUOUS_HEADER_3X_MINUS: &str = r#"--- a.lua
+++ b.lua
@@ -1,5 +1,4 @@
 #!/usr/bin/env lua
 
 print("Hello")
--- World?
 print("..")
"#;
    pub const DIFF_AMBIGUOUS_HEADER_3X_MINUS_LAST_LINE: &str = r#"--- c.lua
+++ d.lua
@@ -1,4 +1,3 @@
 #!/usr/bin/env lua
 
 print("Hello")
--- World?
"#;

    pub const DIFF_AMBIGUOUS_HEADER_MULTIPLE_HUNKS: &str = r#"--- e.lua	2024-08-04 20:50:27.257726606 +0200
+++ f.lua	2024-08-04 20:50:35.345795405 +0200
@@ -3,3 +3,2 @@
 print("Hello")
--- World?
 print("")
@@ -7,2 +6,3 @@
 print("")
+print("World")
 print("")
@@ -10,2 +10 @@
 print("")
--- End
"#;

    #[test]
    fn test_diff_header_ambiguous_3x_minus() {
        // check ansi output to ensure output is highlighted
        let result = DeltaTest::with_args(&[])
            .explain_ansi()
            .with_input(DIFF_AMBIGUOUS_HEADER_3X_MINUS);

        assert_snapshot!(result.output, @r###"
        (normal)
        (blue)a.lua ⟶   b.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (203)#(231)!(203)/(231)usr(203)/(231)bin(203)/(231)env lua(normal)

        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        (81)print(231)((186)".."(231))(normal)

        "###);
    }

    #[test]
    fn test_diff_header_ambiguous_3x_minus_concatenated() {
        let result = DeltaTest::with_args(&[])
            .explain_ansi()
            .with_input(&format!(
                "{}{}{}",
                DIFF_AMBIGUOUS_HEADER_MULTIPLE_HUNKS,
                DIFF_AMBIGUOUS_HEADER_3X_MINUS,
                DIFF_AMBIGUOUS_HEADER_3X_MINUS_LAST_LINE
            ));

        assert_snapshot!(result.output, @r###"
        (normal)
        (blue)e.lua ⟶   f.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)3(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        (81)print(231)((186)""(231))(normal)

        (blue)───(blue)┐(normal)
        (blue)6(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (81)print(231)((186)""(231))(normal)
        (81 22)print(231)((186)"World"(231))(normal)
        (81)print(231)((186)""(231))(normal)

        (blue)────(blue)┐(normal)
        (blue)10(normal): (blue)│(normal)
        (blue)────(blue)┘(normal)
        (81)print(231)((186)""(231))(normal)
        (normal 52)-- End(normal)

        (blue)a.lua ⟶   b.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (203)#(231)!(203)/(231)usr(203)/(231)bin(203)/(231)env lua(normal)

        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        (81)print(231)((186)".."(231))(normal)

        (blue)c.lua ⟶   d.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (203)#(231)!(203)/(231)usr(203)/(231)bin(203)/(231)env lua(normal)

        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        "###);
    }

    pub const DIFF_AMBIGUOUS_HEADER_3X_PLUS: &str = r#"--- a.txt
+++ b.txt
@@ -1,4 +1,5 @@
 first
 second
+++ added line
 third
 fourth
"#;

    pub const DIFF_AMBIGUOUS_HEADER_3X_PLUS_LAST_LINE: &str = r#"--- c.txt
+++ d.txt
@@ -1,2 +1,3 @@
 first
 second
+++ last line
"#;

    #[test]
    fn test_diff_header_ambiguous_3x_plus() {
        let result = DeltaTest::with_args(&[])
            .explain_ansi()
            .with_input(DIFF_AMBIGUOUS_HEADER_3X_PLUS);

        assert_snapshot!(result.output, @r###"
        (normal)
        (blue)a.txt ⟶   b.txt(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (231)first(normal)
        (231)second(normal)
        (231 22)++ added line(normal)
        (231)third(normal)
        (231)fourth(normal)
        "###);
    }

    #[test]
    fn test_diff_header_ambiguous_3x_plus_concatenated() {
        let result = DeltaTest::with_args(&[])
            .explain_ansi()
            .with_input(&format!(
                "{}{}",
                DIFF_AMBIGUOUS_HEADER_3X_PLUS_LAST_LINE, DIFF_AMBIGUOUS_HEADER_3X_PLUS
            ));

        assert_snapshot!(result.output, @r###"
        (normal)
        (blue)c.txt ⟶   d.txt(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (231)first(normal)
        (231)second(normal)
        (231 22)++ last line(normal)

        (blue)a.txt ⟶   b.txt(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (231)first(normal)
        (231)second(normal)
        (231 22)++ added line(normal)
        (231)third(normal)
        (231)fourth(normal)
        "###);
    }

    #[test]
    fn test_diff_header_ambiguous_3x_plus_diff_ru() {
        let input = r#"diff -ru dir1/a.txt dir2/a.txt
--- dir1/a.txt
+++ dir2/a.txt
@@ -1,2 +1,3 @@
 first
+++ added line
 second
"#;
        let result = DeltaTest::with_args(&[]).explain_ansi().with_input(input);

        assert_snapshot!(result.output, @r###"
        (normal)
        (blue)dir1/a.txt ⟶   dir2/a.txt(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (231)first(normal)
        (231 22)++ added line(normal)
        (231)second(normal)
        "###);
    }

    /// Run delta with OSC 1717 metadata emission and render the output for
    /// asserting on the records: each `ESC ] 1717 ; … ESC \` becomes a
    /// visible `⟦…⟧`, colors are stripped.
    fn visible_metadata_records(input: &str, args: &[&str]) -> String {
        let config = make_config_from_args(args);
        let output = run_delta_with_diff_line_metadata(input, &config);
        crate::ansi::strip_ansi_codes(&output.replace("\x1b]1717;", "⟦").replace("\x1b\\", "⟧"))
    }

    #[test]
    fn test_file_header_records_in_color_only_unified_diff() {
        // Plain `diff -u` input has no `diff --git` line, so at a `---` row the
        // new-file path is not known yet. The row is held until the `+++` row
        // names the file, and then carries that file's record -- not an empty
        // path (first file) or the previous file's (later files). File 1's
        // content records must name file 1 even though delta's buffering emits
        // them after file 2's header rows (a delta `--color-only` quirk that
        // predates the metadata feature).
        let input = "\
--- old1.txt
+++ new1.txt
@@ -1 +1 @@
-foo
+bar
--- old2.txt
+++ new2.txt
@@ -1 +1 @@
-foo
+bar
";
        assert_snapshot!(visible_metadata_records(input, &["--color-only"]), @r"
        ⟦1;f;;;new1.txt⟧--- old1.txt
        ⟦1;f;;;new1.txt⟧+++ new1.txt
        ⟦1;h;1;;new1.txt⟧@@ -1 +1 @@
        ⟦1;f;;;new2.txt⟧--- old2.txt
        ⟦1;f;;;new2.txt⟧+++ new2.txt
        ⟦1;d;1;1;new1.txt⟧-foo
        ⟦1;a;1;;new1.txt⟧+bar
        ⟦1;h;1;;new2.txt⟧@@ -1 +1 @@
        ⟦1;d;1;1;new2.txt⟧-foo
        ⟦1;a;1;;new2.txt⟧+bar
        ");
    }

    #[test]
    fn test_file_header_records_for_rename_in_color_only_mode() {
        // For a rename the two paths in the `diff --git` line differ, so
        // nothing pre-fills `plus_file`: the header rows are held until the
        // `rename to` row names the file, and then all carry its record.
        let input = "\
diff --git a/old.txt b/new.txt
similarity index 90%
rename from old.txt
rename to new.txt
";
        assert_snapshot!(visible_metadata_records(input, &["--color-only"]), @r"
        ⟦1;f;;;new.txt⟧diff --git a/old.txt b/new.txt
        ⟦1;f;;;new.txt⟧similarity index 90%
        ⟦1;f;;;new.txt⟧rename from old.txt
        ⟦1;f;;;new.txt⟧rename to new.txt
        ");
    }

    #[test]
    fn test_every_header_row_carries_the_file_record_in_color_only_mode() {
        // Including the rows delta passes through unhandled, and the only rows
        // of a binary file and a mode-only change.
        let input = "\
diff --git a/img.png b/img.png
index 0000000..a5d0c46 100644
Binary files a/img.png and b/img.png differ
diff --git a/run.sh b/run.sh
old mode 100644
new mode 100755
diff --git a/one.txt b/one.txt
index 257cc56..5716ca5 100644
--- a/one.txt
+++ b/one.txt
@@ -1 +1 @@
-foo
+bar
";
        assert_snapshot!(visible_metadata_records(input, &["--color-only"]), @r"
        ⟦1;f;;;img.png⟧diff --git a/img.png b/img.png
        ⟦1;f;;;img.png⟧index 0000000..a5d0c46 100644
        ⟦1;f;;;img.png⟧Binary files a/img.png and b/img.png differ
        ⟦1;f;;;run.sh⟧diff --git a/run.sh b/run.sh
        ⟦1;f;;;run.sh⟧old mode 100644
        ⟦1;f;;;run.sh⟧new mode 100755
        ⟦1;f;;;one.txt⟧diff --git a/one.txt b/one.txt
        ⟦1;f;;;one.txt⟧index 257cc56..5716ca5 100644
        ⟦1;f;;;one.txt⟧--- a/one.txt
        ⟦1;f;;;one.txt⟧+++ b/one.txt
        ⟦1;h;1;;one.txt⟧@@ -1 +1 @@
        ⟦1;d;1;1;one.txt⟧-foo
        ⟦1;a;1;;one.txt⟧+bar
        ");
    }

    #[test]
    fn test_no_file_header_record_on_only_in_row() {
        // An "Only in dir: file" row names a file delta never parses into
        // `minus_file`/`plus_file`; it must not carry the previous file's `f`
        // record.
        let input = "\
--- dir1/f.txt
+++ dir2/f.txt
@@ -1 +1 @@
-foo
+bar
Only in dir1: g.txt
";
        assert_snapshot!(visible_metadata_records(input, &[]), @r"
        ⟦1;f;;;dir2/f.txt⟧dir1/f.txt ⟶   dir2/f.txt
        ⟦1;f;;;dir2/f.txt⟧───────────────────────────────────────────

        ⟦1;h;1;;dir2/f.txt⟧───┐
        ⟦1;h;1;;dir2/f.txt⟧1: │
        ⟦1;h;1;;dir2/f.txt⟧───┘
        ⟦1;d;1;1;dir2/f.txt⟧foo
        ⟦1;a;1;;dir2/f.txt⟧bar

        Only in dir1: g.txt
        ───────────────────────────────────────────
        ");
    }

    #[test]
    fn test_hunk_header_record_when_hunk_header_row_is_skipped() {
        // Without a code fragment after `@@`, and with neither file nor line
        // number in the hunk header style, delta draws no hunk-header row. The
        // `h` record must still be emitted (on the blank line above), so a host
        // can tell where the hunk starts.
        let input = "\
--- a.txt
+++ b.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
";
        assert_snapshot!(visible_metadata_records(input, &["--hunk-header-style", "syntax"]), @r"
        ⟦1;f;;;b.txt⟧a.txt ⟶   b.txt
        ⟦1;f;;;b.txt⟧───────────────────────────────────────────
        ⟦1;h;1;;b.txt⟧
        ⟦1;c;1;;b.txt⟧one
        ⟦1;d;2;2;b.txt⟧two
        ⟦1;a;2;;b.txt⟧TWO
        ⟦1;c;3;;b.txt⟧three
        ");

        for style in ["syntax", "omit"] {
            let compact = visible_metadata_records(
                input,
                &["--compact-headers", "--hunk-header-style", style],
            );
            assert!(compact.contains("⟦1;h;1;;b.txt⟧\n⟦1;c;1;;b.txt⟧one"));
        }
    }

    #[test]
    fn test_file_header_record_on_submodule_rows_names_the_submodule() {
        // A submodule's rows announce the submodule, whose path is nowhere but
        // on the row itself: `minus_file`/`plus_file` still hold the file above
        // it, so a record built from those would name that file.
        let input = "\
diff --git a/one.txt b/one.txt
index 257cc56..5716ca5 100644
--- a/one.txt
+++ b/one.txt
@@ -1 +1 @@
-foo
+bar
Submodule sub/mod contains untracked content
Submodule sub/mod a32f27c..2d9f921 (rewind):
  < make it so
";
        assert_snapshot!(visible_metadata_records(input, &[]), @r"
        ⟦1;f;;;one.txt⟧one.txt
        ⟦1;f;;;one.txt⟧───────────────────────────────────────────

        ⟦1;h;1;;one.txt⟧───┐
        ⟦1;h;1;;one.txt⟧1: │
        ⟦1;h;1;;one.txt⟧───┘
        ⟦1;d;1;1;one.txt⟧foo
        ⟦1;a;1;;one.txt⟧bar

        ⟦1;f;;;sub/mod⟧Submodule sub/mod contains untracked content
        ⟦1;f;;;sub/mod⟧───────────────────────────────────────────

        ⟦1;f;;;sub/mod⟧Submodule sub/mod a32f27c..2d9f921 (rewind):
        ⟦1;f;;;sub/mod⟧───────────────────────────────────────────
          < make it so
        ");
    }

    #[test]
    fn test_hunk_header_record_on_submodule_short_row() {
        // With diff.submodule=short, delta draws the submodule's hunk as one
        // row of commits. That row stands in for the hunk header, so it must
        // carry the `h` record: without it a host cannot place the row.
        let input = "\
diff --git a/sub b/sub
index 64a392c..676de96 160000
--- a/sub
+++ b/sub
@@ -1 +1 @@
-Subproject commit 64a392c2ccaeea0acaef893ddb0024f3c939ffd9
+Subproject commit 676de96c0a8aefe32c4195376be47ebcce2b6703-dirty
";
        assert_snapshot!(visible_metadata_records(input, &[]), @r"
        ⟦1;f;;;sub⟧sub
        ⟦1;f;;;sub⟧───────────────────────────────────────────
        ⟦1;h;1;;sub⟧64a392c2ccae..676de96c0a8a (dirty)
        ");
    }

    #[test]
    fn test_no_file_header_record_on_an_unreadable_submodule_row() {
        // A row that opens with "Submodule " but states no submodule carries no
        // record: an empty path would hand the host a second file identity.
        let input = "\
diff --git a/one.txt b/one.txt
index 257cc56..5716ca5 100644
--- a/one.txt
+++ b/one.txt
@@ -1 +1 @@
-foo
+bar
Submodule support was added
";
        assert_snapshot!(visible_metadata_records(input, &[]), @r"
        ⟦1;f;;;one.txt⟧one.txt
        ⟦1;f;;;one.txt⟧───────────────────────────────────────────

        ⟦1;h;1;;one.txt⟧───┐
        ⟦1;h;1;;one.txt⟧1: │
        ⟦1;h;1;;one.txt⟧───┘
        ⟦1;d;1;1;one.txt⟧foo
        ⟦1;a;1;;one.txt⟧bar

        Submodule support was added
        ───────────────────────────────────────────
        ");
    }

    #[test]
    fn test_binary_file_header_record_carries_the_real_path() {
        // The rendered header says "img.png (binary file)", but the display
        // suffix is appended to `plus_file` in place; the record must carry
        // the real path.
        let input = "\
diff --git a/img.png b/img.png
index 0000000..a5d0c46 100644
Binary files a/img.png and b/img.png differ
";
        assert_snapshot!(visible_metadata_records(input, &[]), @r"
        ⟦1;f;;;img.png⟧img.png (binary file)
        ⟦1;f;;;img.png⟧───────────────────────────────────────────
        ");
    }

    #[test]
    fn test_binary_file_hyperlink_targets_the_real_path() {
        let input = "\
diff --git a/img.png b/img.png
index 0000000..a5d0c46 100644
Binary files a/img.png and b/img.png differ
";
        let path = utils::path::fake_delta_cwd_for_tests().join("img.png");
        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
        ])
        .with_input(input)
        .expect_raw_contains(&format!(
            "\x1b]8;;file://{}\x1b\\img.png\x1b]8;;\x1b\\ (binary file)",
            path.display()
        ));
    }

    #[test]
    fn test_renamed_file_does_not_hyperlink_old_path() {
        let input = "\
diff --git a/old.rs b/new.rs
similarity index 100%
rename from old.rs
rename to new.rs
";
        let new_path = utils::path::fake_delta_cwd_for_tests().join("new.rs");
        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
        ])
        .with_input(input)
        .expect_raw_contains(&format!(
            "renamed: old.rs ⟶   \x1b]8;;file://{}\x1b\\new.rs\x1b]8;;\x1b\\",
            new_path.display()
        ));

        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
            "--file-transformation",
            "s/\\.rs$/.txt/",
        ])
        .with_input(input)
        .expect_raw_contains(&format!(
            "renamed: old.txt ⟶   \x1b]8;;file://{}\x1b\\new.txt\x1b]8;;\x1b\\",
            new_path.display()
        ));
    }

    #[test]
    fn test_copied_file_hyperlinks_both_paths() {
        let input = "\
diff --git a/old.rs b/new.rs
similarity index 100%
copy from old.rs
copy to new.rs
";
        let cwd = utils::path::fake_delta_cwd_for_tests();
        let old_path = cwd.join("old.rs");
        let new_path = cwd.join("new.rs");
        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
        ])
        .with_input(input)
        .expect_raw_contains(&format!(
            "copied: \x1b]8;;file://{}\x1b\\old.rs\x1b]8;;\x1b\\ ⟶   \x1b]8;;file://{}\x1b\\new.rs\x1b]8;;\x1b\\",
            old_path.display(),
            new_path.display()
        ));
    }

    #[test]
    fn test_removed_file_does_not_hyperlink_path() {
        let input = "\
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
index 257cc56..0000000
--- a/gone.rs
+++ /dev/null
";
        // The removed path no longer exists, so it must not be hyperlinked,
        // exactly like the old path of a rename.
        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
        ])
        .with_input(input)
        .expect_raw_contains("removed: gone.rs");

        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
            "--file-transformation",
            "s/\\.rs$/.txt/",
        ])
        .with_input(input)
        .expect_raw_contains("removed: gone.txt");
    }

    #[test]
    fn test_diff_no_index_mnemonic_prefix() {
        let input = "\
diff --git 1/d1/f.rs 2/d2/f.rs
index 7898192..6178079 100644
--- 1/d1/f.rs
+++ 2/d2/f.rs
@@ -1 +1 @@
-a
+b
";
        let cwd = utils::path::fake_delta_cwd_for_tests();
        let path1 = cwd.join("d1").join("f.rs");
        let path2 = cwd.join("d2").join("f.rs");
        DeltaTest::with_args(&[
            "--hyperlinks",
            "--hyperlinks-file-link-format",
            "file://{path}",
        ])
        .with_input(input)
        .expect_raw_contains(&format!(
            "\x1b]8;;file://{}\x1b\\d1/f.rs\x1b]8;;\x1b\\ ⟶   \x1b]8;;file://{}\x1b\\d2/f.rs\x1b]8;;\x1b\\",
            path1.display(),
            path2.display()
        ));

        // Standalone diff (not git) must keep 1/ and 2/ prefixes.
        let standalone_input = "\
--- 1/f.rs\t2026-01-01 00:00:00.000000000 +0000
+++ 2/f.rs\t2026-01-01 00:00:00.000000000 +0000
@@ -1 +1 @@
-a
+b
";
        DeltaTest::with_args(&[])
            .with_input(standalone_input)
            .expect_contains("1/f.rs ⟶   2/f.rs");
    }

    #[test]
    fn test_diff_header_ambiguous_3x_minus_extra_and_concatenated() {
        let result = DeltaTest::with_args(&[])
            .explain_ansi()
            .with_input(&format!(
                "extra 1\n\n{}\nextra 2\n{}\nextra 3\n{}",
                DIFF_AMBIGUOUS_HEADER_MULTIPLE_HUNKS,
                DIFF_AMBIGUOUS_HEADER_3X_MINUS,
                DIFF_AMBIGUOUS_HEADER_3X_MINUS_LAST_LINE
            ));

        assert_snapshot!(result.output, @r###"
        (normal)extra 1


        (blue)e.lua ⟶   f.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)3(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        (81)print(231)((186)""(231))(normal)

        (blue)───(blue)┐(normal)
        (blue)6(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (81)print(231)((186)""(231))(normal)
        (81 22)print(231)((186)"World"(231))(normal)
        (81)print(231)((186)""(231))(normal)

        (blue)────(blue)┐(normal)
        (blue)10(normal): (blue)│(normal)
        (blue)────(blue)┘(normal)
        (81)print(231)((186)""(231))(normal)
        (normal 52)-- End(normal)

        extra 2

        (blue)a.lua ⟶   b.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (203)#(231)!(203)/(231)usr(203)/(231)bin(203)/(231)env lua(normal)

        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        (81)print(231)((186)".."(231))(normal)

        extra 3

        (blue)c.lua ⟶   d.lua(normal)
        (blue)───────────────────────────────────────────(normal)

        (blue)───(blue)┐(normal)
        (blue)1(normal): (blue)│(normal)
        (blue)───(blue)┘(normal)
        (203)#(231)!(203)/(231)usr(203)/(231)bin(203)/(231)env lua(normal)

        (81)print(231)((186)"Hello"(231))(normal)
        (normal 52)-- World?(normal)
        "###);
    }

    #[test]
    fn test_renamed_file_header_is_written_once() {
        // The paths in the `---` and `+++` lines can differ from those in the rename lines.
        for (rename_root, minus_root, plus_root) in [
            ("", "a/", "b/"),
            ("/tmp/", "a/tmp/", "b/tmp/"), // git diff /tmp/dir-1 /tmp/dir-2
            ("/tmp/", "tmp/", "tmp/"),     // with diff.noprefix
            ("/tmp/", "1/tmp/", "2/tmp/"), // with diff.mnemonicPrefix
            ("/tmp/", "old/tmp/", "new/tmp/"), // with --src-prefix and --dst-prefix
        ] {
            for (operation, label) in [("rename", "renamed"), ("copy", "copied")] {
                let input = format!(
                    "\
diff --git {minus_root}dir-1/one.rs {plus_root}dir-2/two.rs
similarity index 96%
{operation} from {rename_root}dir-1/one.rs
{operation} to {rename_root}dir-2/two.rs
index 0b4d47c..7c07815 100644
--- {minus_root}dir-1/one.rs
+++ {plus_root}dir-2/two.rs
@@ -1 +1,2 @@
 fn one() {{}}
+fn two() {{}}
diff --git a/other.rs b/other.rs
index 0b4d47c..7c07815 100644
--- a/other.rs
+++ b/other.rs
@@ -1 +1,2 @@
 fn one() {{}}
+fn two() {{}}
"
                );
                let output = DeltaTest::with_args(&["--hunk-header-style", "file"])
                    .with_input(&input)
                    .output;
                let file_lines: Vec<_> = output.lines().filter(|l| l.contains(".rs")).collect();
                let minus_file = format!("{rename_root}dir-1/one.rs");
                let plus_file = format!("{rename_root}dir-2/two.rs");
                assert_eq!(
                    file_lines,
                    [
                        format!("{label}: {minus_file} ⟶   {plus_file}"),
                        format!("{plus_file}: │"),
                        "other.rs".to_string(),
                        "other.rs: │".to_string(),
                    ],
                    "{input}"
                );
            }
        }
    }

    #[test]
    fn test_renamed_file_with_absolute_paths_after_plain_diff() {
        let input = "\
--- a.txt
+++ b.txt
@@ -1 +1 @@
-old
+new
diff --git a/tmp/dir-1/one.rs b/tmp/dir-2/two.rs
similarity index 80%
rename from /tmp/dir-1/one.rs
rename to /tmp/dir-2/two.rs
index 94053253..a82821df 100644
--- a/tmp/dir-1/one.rs
+++ b/tmp/dir-2/two.rs
@@ -1 +1 @@
-b
+c
";
        let result = DeltaTest::with_args(&[]).with_input(input);
        assert_snapshot!(result.output, @r"

        a.txt ⟶   b.txt
        ───────────────────────────────────────────

        ───┐
        1: │
        ───┘
        old
        new

        /tmp/dir-1/one.rs ⟶   /tmp/dir-2/two.rs
        ───────────────────────────────────────────

        ───┐
        1: │
        ───┘
        b
        c
        ");
    }

    #[test]
    fn test_renamed_file_in_submodule_keeps_submodule_prefix() {
        let input = "\
diff --git a/sub/old.rs b/sub/new.rs
similarity index 80%
rename from old.rs
rename to new.rs
index 94053253..a82821df 100644
--- a/sub/old.rs
+++ b/sub/new.rs
@@ -1 +1 @@
-b
+c
";
        let result = DeltaTest::with_args(&["--hunk-header-style", "file"]).with_input(input);
        assert_snapshot!(result.output, @r"

        renamed: old.rs ⟶   new.rs
        ───────────────────────────────────────────

        sub/old.rs ⟶   sub/new.rs
        ───────────────────────────────────────────

        ────────────┐
        sub/new.rs: │
        ────────────┘
        b
        c
        ");
    }
}
