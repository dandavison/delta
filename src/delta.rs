use std::borrow::Cow;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};

use crate::utils::byte_lines::ByteLines;

use crate::ansi;
use crate::cli;
use crate::config::delta_unreachable;
use crate::config::Config;
use crate::config::GrepType;
use crate::features;
use crate::handlers::grep;
use crate::handlers::hunk_header::{AmbiguousDiffMinusCounter, ParsedHunkHeader};
use crate::handlers::{self, merge_conflict};
use crate::paint::Painter;
use crate::style::DecorationStyle;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    CommitMeta,                                             // In commit metadata section
    DiffHeader(DiffType), // In diff metadata section, between (possible) commit metadata and first hunk
    HunkHeader(DiffType, ParsedHunkHeader, String, String), // In hunk metadata line (diff_type, parsed, line, raw_line)
    HunkZero(DiffType, Option<String>), // In hunk; unchanged line (prefix, raw_line)
    HunkMinus(DiffType, Option<String>), // In hunk; removed line (diff_type, raw_line)
    HunkPlus(DiffType, Option<String>), // In hunk; added line (diff_type, raw_line)
    MergeConflict(MergeParents, merge_conflict::MergeConflictCommit),
    SubmoduleLog, // In a submodule section, with gitconfig diff.submodule = log
    SubmoduleShort(String), // In a submodule section, with gitconfig diff.submodule = short
    Blame(String), // In a line of `git blame` output (key).
    GitShowFile,  // In a line of `git show $revision:./path/to/file.ext` output
    Cat,          // In a line of `delta cat` output
    Grep(GrepType, grep::LineType, String, Option<usize>), // In a line of `git grep` output (grep_type, line_type, path, line_number)
    Unknown,
    // The following elements are created when a line is wrapped to display it:
    HunkZeroWrapped,  // Wrapped unchanged line
    HunkMinusWrapped, // Wrapped removed line
    HunkPlusWrapped,  // Wrapped added line
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffType {
    Unified,
    // https://git-scm.com/docs/git-diff#_combined_diff_format
    Combined(MergeParents, InMergeConflict),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeParents {
    Number(usize),  // Number of parent commits == (number of @s in hunk header) - 1
    Prefix(String), // Hunk line prefix, length == number of parent commits
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InMergeConflict {
    Yes,
    No,
}

impl DiffType {
    pub fn n_parents(&self) -> usize {
        use DiffType::*;
        use MergeParents::*;
        match self {
            Combined(Prefix(prefix), _) => prefix.len(),
            Combined(Number(n_parents), _) => *n_parents,
            Unified => 1,
            Combined(Unknown, _) => delta_unreachable("Number of merge parents must be known."),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    GitDiff,     // Coming from a `git diff` command
    DiffUnified, // Coming from a `diff -u` command
    Unknown,
}

// Possible transitions, with actions on entry:
//
//
// | from \ to   | CommitMeta  | DiffHeader  | HunkHeader  | HunkZero    | HunkMinus   | HunkPlus |
// |-------------+-------------+-------------+-------------+-------------+-------------+----------|
// | CommitMeta  | emit        | emit        |             |             |             |          |
// | DiffHeader  |             | emit        | emit        |             |             |          |
// | HunkHeader  |             |             |             | emit        | push        | push     |
// | HunkZero    | emit        | emit        | emit        | emit        | push        | push     |
// | HunkMinus   | flush, emit | flush, emit | flush, emit | flush, emit | push        | push     |
// | HunkPlus    | flush, emit | flush, emit | flush, emit | flush, emit | flush, push | push     |

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
        }
    }
}

pub struct StateMachine<'a> {
    pub line: String,
    pub raw_line: String,
    /// The line ending of the input line currently being handled.
    pub line_ending: LineEnding,
    pub state: State,
    pub source: Source,
    pub minus_file: String,
    pub plus_file: String,
    /// Whether the current file is binary, as reported by a "Binary files ... differ" line.
    pub binary_file: bool,
    pub minus_file_event: handlers::diff_header::FileEvent,
    pub plus_file_event: handlers::diff_header::FileEvent,
    pub diff_line: String,
    pub mode_info: String,
    pub painter: Painter<'a>,
    pub config: &'a Config,

    // When a file is modified, we use lines starting with '---' or '+++' to obtain the file name.
    // When a file is renamed without changes, we use lines starting with 'rename' to obtain the
    // file name (there is no diff hunk and hence no lines starting with '---' or '+++'). But when
    // a file is renamed with changes, both are present, and we rely on the following variables to
    // avoid emitting the file meta header line twice (#245).
    pub current_file_pair: Option<(String, String)>,
    pub handled_diff_header_header_line_file_pair: Option<(String, String)>,
    pub blame_key_colors: HashMap<String, String>,
    pub minus_line_counter: AmbiguousDiffMinusCounter,
    /// With `--color-only`, file header rows written before the file's path is
    /// known (`write_color_only_header_row`).
    pub held_header_rows: Vec<u8>,
    // With --side-by-side=hunk, the layout of the hunk whose header has been read but not yet
    // emitted. See look_ahead_at_hunk.
    pub hunk_side_by_side: Option<bool>,
}

pub fn delta<I>(lines: ByteLines<I>, writer: &mut dyn Write, config: &Config) -> std::io::Result<()>
where
    I: BufRead,
{
    // Announce protocol support as the first output, so a host can probe delta even on
    // an empty diff (which produces no per-line records). See features::diff_line_metadata.
    let handshake = features::diff_line_metadata::handshake();
    if !handshake.is_empty() {
        writer.write_all(handshake.as_bytes())?;
    }
    StateMachine::new(writer, config).consume(lines)
}

impl<'a> StateMachine<'a> {
    pub fn new(writer: &'a mut dyn Write, config: &'a Config) -> Self {
        Self {
            line: "".to_string(),
            raw_line: "".to_string(),
            line_ending: LineEnding::Lf,
            state: State::Unknown,
            source: Source::Unknown,
            minus_file: "".to_string(),
            plus_file: "".to_string(),
            binary_file: false,
            minus_file_event: handlers::diff_header::FileEvent::NoEvent,
            plus_file_event: handlers::diff_header::FileEvent::NoEvent,
            diff_line: "".to_string(),
            mode_info: "".to_string(),
            current_file_pair: None,
            handled_diff_header_header_line_file_pair: None,
            painter: Painter::new(writer, config),
            config,
            blame_key_colors: HashMap::new(),
            minus_line_counter: AmbiguousDiffMinusCounter::not_needed(),
            held_header_rows: Vec::new(),
            hunk_side_by_side: None,
        }
    }

    pub(crate) fn consume<I>(&mut self, mut lines: ByteLines<I>) -> std::io::Result<()>
    where
        I: BufRead,
    {
        // Lines read ahead of the line being handled, see look_ahead_at_hunk.
        let mut lookahead: VecDeque<Vec<u8>> = VecDeque::new();
        loop {
            if let Some(raw_line_bytes) = lookahead.pop_front() {
                self.handle_line(&raw_line_bytes)?;
            } else if let Some(Ok(raw_line_bytes)) = lines.next() {
                self.handle_line(raw_line_bytes)?;
            } else {
                break;
            }
            if self.config.side_by_side
                && self.config.side_by_side_scope == cli::SideBySideScope::Hunk
            {
                if let State::HunkHeader(..) = self.state {
                    self.look_ahead_at_hunk(&mut lines, &mut lookahead);
                }
            }
        }

        self.release_held_header_rows()?;
        self.handle_pending_line_with_diff_name()?;
        self.painter.paint_buffered_minus_and_plus_lines();
        self.painter.emit()?;
        Ok(())
    }

    fn handle_line(&mut self, raw_line_bytes: &[u8]) -> std::io::Result<()> {
        self.ingest_line(raw_line_bytes);

        if matches!(self.state, State::GitShowFile) {
            self.handle_git_show_file_line()?;
            return Ok(());
        }

        if self.source == Source::Unknown {
            let detected = detect_source(&self.line);
            if detected == Source::DiffUnified
                && matches!(
                    &*crate::utils::process::calling_process(),
                    crate::utils::process::CallingProcess::GitShow(_, Some(_))
                )
            {
                // `git show <rev>:<path>` prints a file, not a plain unified diff; lines like
                // `--- ...` (e.g. Lua comments) must not trigger unified diff parsing.
            } else {
                self.source = detected;
                // Handle (rare) plain `diff -u file1 file2` header. Done here to avoid having
                // to introduce and handle a Source::DiffUnifiedAmbiguous variant everywhere.
                if self.source == Source::DiffUnified && self.line.starts_with("--- ") {
                    self.minus_line_counter = AmbiguousDiffMinusCounter::prepare_to_count();
                }
            }
        }

        if !self.held_header_rows.is_empty()
            && !handlers::diff_header::continues_file_header(&self.line)
        {
            self.release_held_header_rows()?;
        }

        // Every method named handle_* must return std::io::Result<bool>.
        // The bool indicates whether the line has been handled by that
        // method (in which case no subsequent handlers are permitted to
        // handle it).
        let _ = self.handle_commit_meta_header_line()?
            || self.handle_diff_stat_line()?
            || self.handle_diff_header_diff_line()?
            || self.handle_diff_header_file_operation_line()?
            || self.handle_diff_header_minus_line()?
            || self.handle_diff_header_plus_line()?
            || self.handle_hunk_header_line()?
            || self.handle_diff_header_mode_line()?
            || self.handle_diff_header_misc_line()?
            || self.handle_submodule_log_line()?
            || self.handle_submodule_short_line()?
            || self.handle_merge_conflict_line()?
            || self.handle_hunk_line()?
            || self.handle_git_show_file_line()?
            || self.handle_blame_line()?
            || self.handle_grep_line()?
            || self.should_skip_line()
            || self.emit_line_unchanged()?;
        Ok(())
    }

    /// With --side-by-side=hunk, decide whether the hunk whose header was just read is displayed
    /// side-by-side. Lines read ahead to decide are queued in `lookahead`, to be handled as usual
    /// afterwards.
    fn look_ahead_at_hunk<I>(&mut self, lines: &mut ByteLines<I>, lookahead: &mut VecDeque<Vec<u8>>)
    where
        I: BufRead,
    {
        let State::HunkHeader(_, parsed_hunk_header, _, _) = &self.state else {
            return;
        };
        self.hunk_side_by_side = Some(match parsed_hunk_header.unified_hunk_lengths() {
            Some((minus_length, plus_length)) => {
                hunk_removes_and_adds_lines(minus_length, plus_length, lines, lookahead)
            }
            // A combined diff hunk (merge commit) keeps the configured layout.
            None => self.config.side_by_side,
        });
    }

    fn ingest_line(&mut self, raw_line_bytes: &[u8]) {
        let (content_bytes, mut line_ending) = match raw_line_bytes {
            [content @ .., b'\r', b'\n'] => (content, LineEnding::CrLf),
            [content @ .., b'\n'] => (content, LineEnding::Lf),
            _ => (raw_line_bytes, LineEnding::Lf),
        };
        self.raw_line = String::from_utf8_lossy(content_bytes).into_owned();
        // When a file has \r\n line endings, git sometimes inserts ANSI escape sequences between
        // the \r and \n, so the \r is not immediately before the \n. Recognize that \r as part of
        // the line ending too, and remove it from the line content. [EndCRLF]
        // TODO: Limit the number of characters we examine when looking for the \r?
        if line_ending == LineEnding::Lf {
            if let Some(cr_index) = self.raw_line.rfind('\r') {
                if ansi::measure_text_width(&self.raw_line[cr_index + 1..]) == 0 {
                    self.raw_line = format!(
                        "{}{}",
                        &self.raw_line[..cr_index],
                        &self.raw_line[cr_index + 1..]
                    );
                    line_ending = LineEnding::CrLf;
                }
            }
        }
        self.line_ending = line_ending;
        if self.config.max_line_length > 0
            && self.raw_line.len() > self.config.max_line_length
            // Do not truncate long hunk headers
            && !self.raw_line.starts_with("@@")
            // Do not truncate ripgrep --json output
            && !self.raw_line.starts_with('{')
        {
            self.raw_line = ansi::truncate_str(
                &self.raw_line,
                self.config.max_line_length,
                &self.config.truncation_symbol,
            )
            .to_string()
        };
        self.line = ansi::strip_ansi_codes(&self.raw_line);
    }

    /// Skip file metadata lines unless a raw diff style has been requested.
    pub fn should_skip_line(&self) -> bool {
        matches!(self.state, State::DiffHeader(_))
            && self.should_handle()
            && !self.config.color_only
    }

    /// Add the original line ending to a prepared line (which ends in `\n`).
    pub fn insert_line_ending(&self, line: &mut String) {
        if self.line_ending == LineEnding::CrLf && line.ends_with('\n') {
            line.pop();
            line.push_str("\r\n");
        }
    }

    /// Emit unchanged any line that delta does not handle.
    pub fn emit_line_unchanged(&mut self) -> std::io::Result<bool> {
        self.painter.emit()?;
        if self.config.color_only && self.is_file_header_row() {
            let row = format!("{}\n", format_raw_line(&self.raw_line, self.config));
            self.write_color_only_header_row(row.as_bytes())?;
            return Ok(true);
        }
        let formatted = if matches!(self.state, State::CommitMeta | State::Unknown) {
            format_commit_message_line(&self.raw_line, self.config)
        } else {
            format_raw_line(&self.raw_line, self.config)
        };
        write!(
            self.painter.writer,
            "{}{}",
            formatted,
            self.line_ending.as_str()
        )?;
        let handled_line = true;
        Ok(handled_line)
    }

    fn is_file_header_row(&self) -> bool {
        matches!(self.state, State::DiffHeader(_))
            && (self.line.starts_with("diff ")
                || handlers::diff_header::continues_file_header(&self.line))
    }

    /// Should a handle_* function be called on this element?
    // TODO: I'm not sure the above description is accurate; I think this
    // function needs a more accurate name.
    pub fn should_handle(&self) -> bool {
        let style = self.config.get_style(&self.state);
        !(style.is_raw && style.decoration_style == DecorationStyle::NoDecoration)
    }
}

/// Whether a unified diff hunk, with the given numbers of minus and plus side lines, contains both
/// removed and added lines. Reads the hunk's lines into `lookahead`, but stops as soon as the
/// answer is known: at once if one side is empty (e.g. an added or deleted file), when both kinds
/// of lines have been seen, or at the end of the hunk, so that it never waits for input beyond it.
fn hunk_removes_and_adds_lines<I>(
    minus_length: usize,
    plus_length: usize,
    lines: &mut ByteLines<I>,
    lookahead: &mut VecDeque<Vec<u8>>,
) -> bool
where
    I: BufRead,
{
    let (mut minus_remaining, mut plus_remaining) = (minus_length, plus_length);
    let (mut has_minus, mut has_plus) = (false, false);
    let mut index = 0;
    // Keep reading while each kind of line not yet seen could still come.
    while (has_minus || minus_remaining > 0)
        && (has_plus || plus_remaining > 0)
        && !(has_minus && has_plus)
    {
        if index == lookahead.len() {
            match lines.next() {
                Some(Ok(raw_line_bytes)) => lookahead.push_back(raw_line_bytes.to_vec()),
                _ => break,
            }
        }
        let line = ansi::strip_ansi_codes(&String::from_utf8_lossy(&lookahead[index]));
        let line = line.strip_suffix('\n').unwrap_or(&line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        index += 1;
        match line.bytes().next() {
            Some(b'-') => {
                has_minus = true;
                minus_remaining = minus_remaining.saturating_sub(1);
            }
            Some(b'+') => {
                has_plus = true;
                plus_remaining = plus_remaining.saturating_sub(1);
            }
            // An empty line is an unchanged line whose trailing space was stripped.
            Some(b' ') | None => {
                minus_remaining = minus_remaining.saturating_sub(1);
                plus_remaining = plus_remaining.saturating_sub(1);
            }
            Some(b'\\') => {} // "\ No newline at end of file"
            Some(_) => break, // Not a hunk line: the hunk is shorter than its header says.
        }
    }
    has_minus && has_plus
}

/// Emit commit hyperlinks on raw/unhandled lines if requested.
pub fn format_raw_line<'a>(line: &'a str, config: &Config) -> Cow<'a, str> {
    if config.hyperlinks {
        features::hyperlinks::format_commit_line_with_osc8_commit_hyperlink(line, config)
    } else {
        Cow::from(line)
    }
}

/// Emit commit and issue/PR hyperlinks on commit message and log lines if requested.
fn format_commit_message_line<'a>(line: &'a str, config: &Config) -> Cow<'a, str> {
    if config.hyperlinks {
        features::hyperlinks::format_commit_message_line_with_osc8_hyperlinks(line, config)
    } else {
        Cow::from(line)
    }
}

/// Try to detect what is producing the input for delta.
///
/// Currently can detect:
/// * git diff
/// * diff -u
fn detect_source(line: &str) -> Source {
    if line.starts_with("commit ")
        || line.starts_with("diff --git ")
        || line.starts_with("diff --cc ")
        || line.starts_with("diff --combined ")
    {
        Source::GitDiff
    } else if line.starts_with("diff -u")
        || line.starts_with("diff -ru")
        || line.starts_with("diff -r -u")
        || line.starts_with("diff -U")
        || line.starts_with("--- ")
        || line.starts_with("Only in ")
    {
        Source::DiffUnified
    } else {
        Source::Unknown
    }
}
