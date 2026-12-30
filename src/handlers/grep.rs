use std::borrow::Cow;

use lazy_static::lazy_static;
use regex::Regex;
use serde::Deserialize;

use crate::ansi;
use crate::config::{
    delta_unreachable, GrepType, HunkHeaderIncludeCodeFragment, HunkHeaderIncludeFilePath,
    HunkHeaderIncludeLineNumber,
};
use crate::delta::{State, StateMachine};
use crate::handlers::{self, ripgrep_json};
use crate::paint::{self, BgShouldFill, StyleSectionSpecifier};
use crate::style::Style;
use crate::utils::{process, tabs};

use super::diff_header::remove_surrounding_quotes;
use super::hunk_header::{HunkHeaderIncludeBlankRowAbove, HunkHeaderIncludeHunkLabel};

#[derive(Debug, PartialEq, Eq)]
pub struct GrepLine<'b> {
    pub grep_type: GrepType,
    pub path: Cow<'b, str>,
    pub line_number: Option<usize>,
    pub line_type: LineType,
    pub code: Cow<'b, str>,
    pub submatches: Option<Vec<(usize, usize)>>,
}

impl GrepLine<'_> {
    fn expand_tabs(&mut self, tab_cfg: &tabs::TabCfg) {
        let old_len = self.code.len();
        self.code = tabs::expand(&self.code, tab_cfg).into();
        let shift = self.code.len().saturating_sub(old_len);
        // HACK: it is not necessarily the case that all submatch coordinates
        // should be shifted in this way. It should be true in a common case of:
        // (a) the only tabs were at the beginning of the line, and (b) the user
        // was not searching for tabs.
        self.submatches = self.submatches.as_ref().map(|submatches| {
            submatches
                .iter()
                .map(|(a, b)| (a + shift, b + shift))
                .collect()
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineType {
    ContextHeader,
    Context,
    FileHeader,
    Match,
    Ignore,
}

struct GrepOutputConfig {
    add_navigate_marker_to_matches: bool,
    render_context_header_as_hunk_header: bool,
    pad_line_number: bool,
}

lazy_static! {
    static ref OUTPUT_CONFIG: GrepOutputConfig = make_output_config();
}

impl LineType {
    fn file_path_separator(&self) -> &str {
        // grep, rg, and git grep use ":" for matching lines
        // and "-" for non-matching lines (and `git grep -W`
        // uses "=" for a context header line).
        match self {
            LineType::Match => ":",
            LineType::Context => "-",
            LineType::ContextHeader => "=",
            LineType::Ignore | LineType::FileHeader => "",
        }
    }
}

impl StateMachine<'_> {
    // If this is a line of grep output then render it accordingly.
    pub fn handle_grep_line(&mut self) -> std::io::Result<bool> {
        self.painter.emit()?;

        let (previous_path, previous_line_type, previous_line, try_parse) = match &self.state {
            State::Grep(_, line_type, path, line_number) => {
                (Some(path.clone()), Some(line_type), line_number, true)
            }
            State::Unknown => (None, None, &None, true),
            _ => (None, None, &None, false),
        };
        if !try_parse {
            return Ok(false);
        }
        // --color-only keeps the input's text, which rg's JSON drawn as search results would
        // not be: it is left as it is.
        if self.config.color_only && self.line.starts_with('{') {
            return Ok(false);
        }

        // Try parse_raw_grep_line on raw_line, and fall back to parse_grep_line
        let raw_line = self.raw_line.clone(); // TODO: avoid clone
        let line;
        let mut grep_line = if let Some(grep_line) = parse_raw_grep_line(&raw_line) {
            grep_line
        } else {
            line = self.line.clone(); // TODO: avoid clone
            if let Some(grep_line) = parse_grep_line(&line) {
                grep_line
            } else {
                return Ok(false);
            }
        };

        if matches!(grep_line.line_type, LineType::Ignore) {
            return Ok(true);
        }
        let is_git_grep = matches!(
            &*process::calling_process(),
            process::CallingProcess::GitGrep(_)
        );
        // --color-only keeps the input's text.
        if is_git_grep && !self.config.color_only {
            if let Some(path) = unquote_git_grep_path(&grep_line.path) {
                // The code is found in the raw line by the length of the path.
                self.raw_line = self.raw_line.replacen(&*grep_line.path, &path, 1);
                grep_line.path = path.into();
            }
        }
        let first_path = previous_path.is_none();
        let new_path = first_path || previous_path.as_deref() != Some(&grep_line.path);
        let line_number_jump = previous_line < &grep_line.line_number.as_ref().map(|n| n - 1);
        // Emit a '--' section separator when output contains context lines (i.e. *grep option -A, -B, -C is in effect).
        let new_section = !new_path
            && (previous_line_type == Some(&LineType::Context)
                || grep_line.line_type == LineType::Context)
            && line_number_jump;
        if new_path {
            self.painter.set_syntax(Some(grep_line.path.as_ref()));
        }
        if new_path || new_section {
            self.painter.set_highlighter()
        }
        self.state = State::Grep(
            self.config
                .grep_output_type
                .clone()
                .unwrap_or_else(|| grep_line.grep_type.clone()),
            grep_line.line_type,
            grep_line.path.to_string(),
            grep_line.line_number,
        );
        match &self.state {
            State::Grep(GrepType::Ripgrep, _, _, _) => {
                self.emit_ripgrep_format_grep_line(grep_line, new_path, first_path, new_section)
            }
            State::Grep(GrepType::Classic, _, _, _) => {
                self.emit_classic_format_grep_line(grep_line)
            }
            _ => delta_unreachable("Impossible state while handling grep line."),
        }?;
        Ok(true)
    }

    // Emulate ripgrep output: each section of hits from the same path has a header line,
    // and sections are separated by a blank line. Set language whenever path changes.
    fn emit_ripgrep_format_grep_line(
        &mut self,
        mut grep_line: GrepLine,
        new_path: bool,
        first_path: bool,
        new_section: bool,
    ) -> std::io::Result<()> {
        if new_path {
            // Emit new path header line
            if !first_path {
                writeln!(self.painter.writer)?;
            }
            let file_osc = self.file_osc(&grep_line);
            handlers::hunk_header::write_line_of_code_with_optional_path_and_line_number(
                "",
                &[(0, 0)],
                None,
                &mut self.painter,
                &self.line,
                &grep_line.path,
                self.config.ripgrep_header_style.decoration_style,
                &self.config.grep_file_style,
                &self.config.grep_line_number_style,
                &HunkHeaderIncludeFilePath::Yes,
                &HunkHeaderIncludeLineNumber::No,
                &HunkHeaderIncludeHunkLabel::Yes,
                &HunkHeaderIncludeCodeFragment::YesNoSpace,
                "",
                self.config,
                &file_osc,
                &HunkHeaderIncludeBlankRowAbove::No,
            )?
        }
        if new_section {
            writeln!(self.painter.writer, "--")?;
        }
        let line_osc = self.line_osc(&grep_line);
        // Emit the actual grep hit line
        let code_style_sections = match (&grep_line.line_type, &grep_line.submatches) {
            (LineType::Match, Some(_)) => {
                // We expand tabs at this late stage because
                // the tabs are escaped in the JSON, so
                // expansion must come after JSON parsing.
                // (At the time of writing, we are in this
                // arm iff we are handling `ripgrep --json`
                // output.)
                grep_line.expand_tabs(&self.config.tab_cfg);
                make_style_sections(
                    &grep_line.code,
                    &grep_line.submatches.unwrap(),
                    self.config.grep_match_word_style,
                    self.config.grep_match_line_style,
                )
            }
            (LineType::Match, None) => {
                // HACK: We need tabs expanded, and we need
                // the &str passed to
                // `get_code_style_sections` to live long
                // enough. But at this point it is guaranteed
                // that this handler is going to handle this
                // line, so mutating it is acceptable.
                self.raw_line = tabs::expand(&self.raw_line, &self.config.tab_cfg);
                get_code_style_sections(
                    &self.raw_line,
                    self.config.grep_match_word_style,
                    self.config.grep_match_line_style,
                    &grep_line.path,
                    grep_line.line_number,
                )
                .unwrap_or(StyleSectionSpecifier::Style(
                    self.config.grep_match_line_style,
                ))
            }
            _ => StyleSectionSpecifier::Style(self.config.grep_context_line_style),
        };
        handlers::hunk_header::write_line_of_code_with_optional_path_and_line_number(
            &grep_line.code,
            &[(grep_line.line_number.unwrap_or(0), 0)],
            Some(code_style_sections),
            &mut self.painter,
            &self.line,
            &grep_line.path,
            crate::style::DecorationStyle::NoDecoration,
            &self.config.grep_file_style,
            &self.config.grep_line_number_style,
            &HunkHeaderIncludeFilePath::No,
            if grep_line.line_number.is_some() {
                &HunkHeaderIncludeLineNumber::Yes
            } else {
                &HunkHeaderIncludeLineNumber::No
            },
            &HunkHeaderIncludeHunkLabel::No,
            &HunkHeaderIncludeCodeFragment::YesNoSpace,
            grep_line.line_type.file_path_separator(),
            self.config,
            &line_osc,
            &HunkHeaderIncludeBlankRowAbove::No,
        )
    }

    /// The OSC 1717 record of the header row of `grep_line`'s file: an `f` record, so that a host
    /// such as delta tui knows the row's file. Empty when no host asked for records.
    fn file_osc(&self, grep_line: &GrepLine) -> String {
        self.painter
            .diff_line_metadata
            .as_ref()
            .map_or(String::new(), |md| md.osc_for_file_header(&grep_line.path))
    }

    /// The OSC 1717 record of `grep_line`'s row: a `c` record with its line, or, for a line with
    /// no line number, its file's `f` record. Empty when no host asked for records.
    fn line_osc(&self, grep_line: &GrepLine) -> String {
        match (&self.painter.diff_line_metadata, grep_line.line_number) {
            (Some(md), Some(line)) => md.osc_for_cat_line(line, &grep_line.path),
            _ => self.file_osc(grep_line),
        }
    }

    fn emit_classic_format_grep_line(&mut self, grep_line: GrepLine) -> std::io::Result<()> {
        match (
            &grep_line.line_type,
            OUTPUT_CONFIG.render_context_header_as_hunk_header,
        ) {
            // Emit context header line (`git grep -W`)
            (LineType::ContextHeader, true) => {
                let line_osc = self.line_osc(&grep_line);
                handlers::hunk_header::write_line_of_code_with_optional_path_and_line_number(
                    &grep_line.code,
                    &[(grep_line.line_number.unwrap_or(0), 0)],
                    None,
                    &mut self.painter,
                    &self.line,
                    &grep_line.path,
                    self.config.classic_grep_header_style.decoration_style,
                    &self.config.classic_grep_header_file_style,
                    &self.config.grep_line_number_style,
                    &self.config.hunk_header_style_include_file_path,
                    &self.config.hunk_header_style_include_line_number,
                    &HunkHeaderIncludeHunkLabel::Yes,
                    &HunkHeaderIncludeCodeFragment::Yes,
                    grep_line.line_type.file_path_separator(),
                    self.config,
                    &line_osc,
                    &HunkHeaderIncludeBlankRowAbove::No,
                )?
            }
            _ => {
                let line_osc = self.line_osc(&grep_line);
                write!(self.painter.writer, "{line_osc}")?;
                if self.config.navigate {
                    write!(
                        self.painter.writer,
                        "{}",
                        match (
                            &grep_line.line_type,
                            OUTPUT_CONFIG.add_navigate_marker_to_matches
                        ) {
                            (LineType::Match, true) => "• ",
                            (_, true) => "  ",
                            _ => "",
                        }
                    )?
                }
                self._emit_classic_format_file_and_line_number(&grep_line)?;
                self._emit_classic_format_code(grep_line)?;
            }
        }
        Ok(())
    }

    fn _emit_classic_format_file_and_line_number(
        &mut self,
        grep_line: &GrepLine,
    ) -> std::io::Result<()> {
        let separator = if self.config.grep_separator_symbol == "keep" {
            grep_line.line_type.file_path_separator()
        } else {
            // But ":" results in a "file/path:number:"
            // construct that terminal emulators are more likely
            // to recognize and render as a clickable link. If
            // navigate is enabled then there is already a good
            // visual indicator of match lines (in addition to
            // the grep-match-style highlighting) and so we use
            // ":" for matches and non-matches alike.
            &self.config.grep_separator_symbol
        };
        write!(
            self.painter.writer,
            "{}",
            paint::paint_file_path_with_line_number(
                grep_line.line_number,
                &grep_line.path,
                OUTPUT_CONFIG.pad_line_number,
                separator,
                true,
                Some(self.config.grep_file_style),
                Some(self.config.grep_line_number_style),
                self.config
            )
        )?;
        Ok(())
    }

    fn _emit_classic_format_code(&mut self, mut grep_line: GrepLine) -> std::io::Result<()> {
        let code_style_sections = match (&grep_line.line_type, &grep_line.submatches) {
            (LineType::Match, Some(_)) => {
                // We expand tabs at this late stage because
                // the tabs are escaped in the JSON, so
                // expansion must come after JSON parsing.
                // (At the time of writing, we are in this
                // arm iff we are handling `ripgrep --json`
                // output.)
                grep_line.expand_tabs(&self.config.tab_cfg);
                make_style_sections(
                    &grep_line.code,
                    &grep_line.submatches.unwrap(),
                    self.config.grep_match_word_style,
                    self.config.grep_match_line_style,
                )
            }
            (LineType::Match, None) => {
                // HACK: We need tabs expanded, and we need
                // the &str passed to
                // `get_code_style_sections` to live long
                // enough. But at the point it is guaranteed
                // that this handler is going to handle this
                // line, so mutating it is acceptable.
                self.raw_line = tabs::expand(&self.raw_line, &self.config.tab_cfg);
                get_code_style_sections(
                    &self.raw_line,
                    self.config.grep_match_word_style,
                    self.config.grep_match_line_style,
                    &grep_line.path,
                    grep_line.line_number,
                )
                .unwrap_or(StyleSectionSpecifier::Style(
                    self.config.grep_match_line_style,
                ))
            }
            _ => StyleSectionSpecifier::Style(self.config.grep_context_line_style),
        };
        self.painter.syntax_highlight_and_paint_line(
            &format!("{}\n", grep_line.code),
            code_style_sections,
            self.state.clone(),
            BgShouldFill::default(),
        );
        Ok(())
    }
}

fn make_style_sections<'a>(
    line: &'a str,
    submatches: &[(usize, usize)],
    match_style: Style,
    non_match_style: Style,
) -> StyleSectionSpecifier<'a> {
    let mut sections = Vec::new();
    let mut curr = 0;
    for &(start, end) in submatches {
        // ripgrep's offsets are byte offsets, which can fall inside a multibyte character: for
        // example `rg --json ""` reports an empty match at every byte. So skip empty matches and
        // widen the others to character boundaries.
        if start == end {
            continue;
        }
        let start = line.floor_char_boundary(start).max(curr);
        let end = line.ceil_char_boundary(end);
        if start >= end {
            continue;
        }
        if start > curr {
            sections.push((non_match_style, &line[curr..start]))
        };
        sections.push((match_style, &line[start..end]));
        curr = end;
    }
    if curr < line.len() {
        sections.push((non_match_style, &line[curr..]))
    }
    StyleSectionSpecifier::StyleSections(sections)
}

// Return style sections describing colors received from git.
fn get_code_style_sections<'b>(
    raw_line: &'b str,
    match_style: Style,
    non_match_style: Style,
    path: &str,
    line_number: Option<usize>,
) -> Option<StyleSectionSpecifier<'b>> {
    if let Some(prefix_end) = ansi::ansi_preserving_index(
        raw_line,
        match line_number {
            Some(n) => format!("{path}:{n}:").len() - 1,
            None => path.len(),
        },
    ) {
        let match_style_sections = ansi::parse_style_sections(&raw_line[(prefix_end + 1)..])
            .iter()
            .map(|(ansi_term_style, s)| {
                if ansi_term_style.is_bold
                    && ansi_term_style.foreground == Some(ansi_term::Colour::Red)
                {
                    (match_style, *s)
                } else {
                    (non_match_style, *s)
                }
            })
            .collect();
        Some(StyleSectionSpecifier::StyleSections(match_style_sections))
    } else {
        None
    }
}

fn make_output_config() -> GrepOutputConfig {
    match &*process::calling_process() {
        process::CallingProcess::GitGrep(command_line)
            if command_line.short_options.contains("-W")
                || command_line.has_long_option("--function-context") =>
        {
            // --function-context is in effect: i.e. the entire function is
            // being displayed. In that case we don't render the first line as a
            // header, since the second line is the true next line, and it will
            // be more readable to have these displayed normally. We do add the
            // navigate marker, since match lines will be surrounded by (many)
            // non-match lines. And, since we are printing (many) successive lines
            // of code, we pad line numbers <100 in order to maintain code
            // alignment up to line 9999.
            GrepOutputConfig {
                render_context_header_as_hunk_header: false,
                add_navigate_marker_to_matches: true,
                pad_line_number: true,
            }
        }
        process::CallingProcess::GitGrep(command_line)
            if command_line.short_options.contains("-p")
                || command_line.has_long_option("--show-function") =>
        {
            // --show-function is in effect, i.e. the function header is being
            // displayed, along with matches within the function. Therefore we
            // render the first line as a header, but we do not add the navigate
            // marker, since all non-header lines are matches.
            GrepOutputConfig {
                render_context_header_as_hunk_header: true,
                add_navigate_marker_to_matches: false,
                pad_line_number: true,
            }
        }
        _ => GrepOutputConfig {
            render_context_header_as_hunk_header: true,
            add_navigate_marker_to_matches: false,
            pad_line_number: true,
        },
    }
}

enum GrepLineRegex {
    WithColor,
    WithFileExtensionAndLineNumber,
    WithFileExtension,
    WithFileExtensionNoSpaces,
    WithoutSeparatorCharacters,
}

lazy_static! {
    static ref GREP_LINE_REGEX_ASSUMING_COLOR: Regex =
        make_grep_line_regex(GrepLineRegex::WithColor);
}

lazy_static! {
    static ref GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION_AND_LINE_NUMBER: Regex =
        make_grep_line_regex(GrepLineRegex::WithFileExtensionAndLineNumber);
}

lazy_static! {
    static ref GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION_NO_SPACES: Regex =
        make_grep_line_regex(GrepLineRegex::WithFileExtensionNoSpaces);
}

lazy_static! {
    static ref GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION: Regex =
        make_grep_line_regex(GrepLineRegex::WithFileExtension);
}

lazy_static! {
    static ref GREP_LINE_REGEX_ASSUMING_NO_INTERNAL_SEPARATOR_CHARS: Regex =
        make_grep_line_regex(GrepLineRegex::WithoutSeparatorCharacters);
}

// See tests for example grep lines
fn make_grep_line_regex(regex_variant: GrepLineRegex) -> Regex {
    // Grep tools such as `git grep` and `rg` emit lines like the following,
    // where "xxx" represents arbitrary code. Note that there are 3 possible
    // "separator characters": ':', '-', '='.

    // The format is ambiguous, but we attempt to parse it.

    // src/co-7-fig.rs:xxx
    // src/co-7-fig.rs:7:xxx
    // src/co-7-fig.rs-xxx
    // src/co-7-fig.rs-7-xxx
    // src/co-7-fig.rs=xxx
    // src/co-7-fig.rs=7=xxx

    // Makefile:xxx
    // Makefile:7:xxx
    // Makefile-xxx
    // Makefile-7-xxx

    // Make-7-file:xxx
    // Make-7-file:7:xxx
    // Make-7-file-xxx
    // Make-7-file-7-xxx

    let file_path = match regex_variant {
        GrepLineRegex::WithColor => {
            r"
            \x1b\[35m               # starts with ANSI color sequence
        (                        # 1. file name
            [^\x1b]*                # anything
        )
            \x1b\[m                 # ends with ANSI color reset
        "
        }
        GrepLineRegex::WithFileExtensionAndLineNumber | GrepLineRegex::WithFileExtension => {
            r"
        (                        # 1. file name (colons not allowed)
            [^:|\ ]                 # try to be strict about what a file path can start with
            [^:]*                   # anything
            [^\ ]\.[^.\ :=-]{1,10}  # extension
        )
        "
        }
        GrepLineRegex::WithFileExtensionNoSpaces => {
            r"
        (                        # 1. file name (colons not allowed)
            [^:|\ ]+                # try to be strict about what a file path can start with
            [^\ ]\.[^.\ :=-]{1,6}   # extension
        )
        "
        }
        GrepLineRegex::WithoutSeparatorCharacters => {
            r"
        (                        # 1. file name (colons not allowed)
            [^:|\ =-]               # try to be strict about what a file path can start with
            [^:=-]*                 # anything except separators
            [^:\ ]                  # a file name cannot end with whitespace
        )
        "
        }
    };

    let separator = match regex_variant {
        GrepLineRegex::WithColor => {
            r#"
            \x1b\[36m        # starts with ANSI color sequence for separator
    (?:
        (
            :                # 2. match marker
            \x1b\[m          # ANSI color reset
            (?:              # optional: line number followed by second match marker
                \x1b\[32m        # ANSI color sequence for line number
                ([0-9]+)         # 3. line number
                \x1b\[m          # ANSI color reset
                \x1b\[36m        # ANSI color sequence for separator
                :                # second match marker
                \x1b\[m          # ANSI color reset
            )?
        )
        |
        (
            -                # 4. nomatch marker
            \x1b\[m          # ANSI color reset
            (?:              # optional: line number followed by second nomatch marker
                \x1b\[32m        # ANSI color sequence for line number
                ([0-9]+)         # 5. line number
                \x1b\[m          # ANSI color reset
                \x1b\[36m        # ANSI color sequence for separator
                -                # second nomatch marker
                \x1b\[m          # ANSI color reset
            )?
        )
        |
        (
            =                # 6. context header marker
            \x1b\[m          # ANSI color reset
            (?:              # optional: line number followed by second context header marker
                \x1b\[32m        # ANSI color sequence for line number
                ([0-9]+)         # 7. line number
                \x1b\[m          # ANSI color reset
                \x1b\[36m        # ANSI color sequence for separator
                =                # second context header marker
                \x1b\[m          # ANSI color reset
            )?
        )
    )
            "#
        }
        GrepLineRegex::WithFileExtensionAndLineNumber => {
            r#"
    (?:
        (
            :                # 2. match marker
            ([0-9]+):        # 3. line number followed by second match marker
        )
        |
        (
            -                # 4. nomatch marker
            ([0-9]+)-        # 5. line number followed by second nomatch marker
        )
        |
        (
            =                # 6. context header marker
            ([0-9]+)=        # 7. line number followed by second header marker
        )
    )
            "#
        }
        _ => {
            r#"
    (?:
        (
            :                # 2. match marker
            (?:([0-9]+):)?   # 3. optional: line number followed by second match marker
        )
        |
        (
            -                # 4. nomatch marker
            (?:([0-9]+)-)?   # 5. optional: line number followed by second nomatch marker
        )
        |
        (
            =                # 6. context header marker
            (?:([0-9]+)=)?   # 7. optional: line number followed by second header marker
        )
    )
        "#
        }
    };

    Regex::new(&format!(
        "(?x)
^
{file_path}
{separator}
(.*)                         # 8. code (i.e. line contents)
$
",
    ))
    .unwrap()
}

pub fn parse_grep_line(line: &str) -> Option<GrepLine<'_>> {
    if line.starts_with('{') {
        ripgrep_json::parse_line(line)
    } else {
        match &*process::calling_process() {
            // `-h`/`--no-filename` suppresses the path entirely, so every
            // line is raw file content with no path/separator structure.
            // The heuristic regexes below have no reliable signal to work
            // from in that case, and will misparse content that happens to
            // contain a run of the separator characters (':', '-', '=') --
            // e.g. `foo=equals` in a file named `foo` looks identical to a
            // `path=code` grep line. Skip heuristic parsing entirely.
            process::CallingProcess::GitGrep(command_line)
                if command_line.short_options.contains("-h")
                    || command_line.has_long_option("--no-filename") =>
            {
                None
            }
            // With these options git grep prints the file name alone on its
            // own line, so there is no path/separator structure to parse.
            process::CallingProcess::GitGrep(command_line)
                if ["-l", "-L"]
                    .iter()
                    .any(|o| command_line.short_options.contains(*o))
                    || [
                        "--name-only",
                        "--files-with-matches",
                        "--files-without-match",
                        "--heading",
                    ]
                    .iter()
                    .any(|o| command_line.has_long_option(o)) =>
            {
                None
            }
            // Without context options git grep emits only match lines, whose
            // separator is ':'. So the path is everything before the first
            // ':', and may contain '-' and '='. With -n, the path is
            // everything before the first ':<line number>:' instead, since
            // when a revision is searched the path starts with the revision
            // and a ':'. Without -n that case can't be told apart from a
            // line whose contents contain a ':'.
            process::CallingProcess::GitGrep(command_line)
                if !git_grep_emits_context_lines(command_line) =>
            {
                if command_line.short_options.contains("-n")
                    || command_line.has_long_option("--line-number")
                {
                    _parse_git_grep_match_line(&GIT_GREP_NUMBERED_MATCH_LINE_REGEX, line)
                } else {
                    _parse_git_grep_match_line(&GIT_GREP_MATCH_LINE_REGEX, line)
                }
            }
            // `-L` is not included since it means `--follow` to rg.
            process::CallingProcess::OtherGrep(command_line)
                if command_line.short_options.contains("-l")
                    || ["--files-with-matches", "--files-without-match"]
                        .iter()
                        .any(|o| command_line.has_long_option(o)) =>
            {
                None
            }
            process::CallingProcess::GitGrep(_) | process::CallingProcess::OtherGrep(_) => [
                &*GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION_AND_LINE_NUMBER,
                &*GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION_NO_SPACES,
                &*GREP_LINE_REGEX_ASSUMING_FILE_EXTENSION,
                &*GREP_LINE_REGEX_ASSUMING_NO_INTERNAL_SEPARATOR_CHARS,
            ]
            .iter()
            .find_map(|regex| _parse_grep_line(regex, line)),
            _ => None,
        }
    }
}

/// git quotes names containing special characters, e.g. `"\303\274.rs"` for `ü.rs`. When a revision
/// is searched, it comes before the quotes: `HEAD:"\303\274.rs"`. A quote that is part of a name is
/// always escaped, so the first one starts the name.
fn unquote_git_grep_path(path: &str) -> Option<String> {
    let start = path.find('"')?;
    let (revision, name) = path.split_at(start);
    if !(revision.is_empty() || revision.ends_with(':')) {
        return None;
    }
    Some(format!("{revision}{}", remove_surrounding_quotes(name)))
}

fn git_grep_emits_context_lines(command_line: &process::CommandLine) -> bool {
    // `-<n>` is short for `-C <n>`.
    command_line.short_options.iter().any(|o| {
        ["-A", "-B", "-C", "-W", "-p"].contains(&o.as_str())
            || o[1..].chars().all(|c| c.is_ascii_digit())
    }) || [
        "--after-context",
        "--before-context",
        "--context",
        "--function-context",
        "--show-function",
    ]
    .iter()
    .any(|o| command_line.has_long_option(o))
}

lazy_static! {
    static ref GIT_GREP_MATCH_LINE_REGEX: Regex = Regex::new(
        r"(?x)
^
(                        # 1. file name (colons not allowed)
    [^:|\ ]                # try to be strict about what a file path can start with
    (?:[^:]*[^:\ ])?       # a file name cannot end with whitespace
)
:                        # match marker
(?:([0-9]+):)?           # 2. optional: line number followed by second match marker
(.*)                     # 3. code (i.e. line contents)
$
"
    )
    .unwrap();
}

lazy_static! {
    static ref GIT_GREP_NUMBERED_MATCH_LINE_REGEX: Regex = Regex::new(
        r"(?x)
^
(                        # 1. file name, possibly preceded by a revision and ':'
    [^:|\ ]                # try to be strict about what a file path can start with
    (?:.*?[^\ ])?          # a file name cannot end with whitespace
)
:                        # match marker
([0-9]+)                 # 2. line number
:                        # second match marker
(.*)                     # 3. code (i.e. line contents)
$
"
    )
    .unwrap();
}

fn _parse_git_grep_match_line<'b>(regex: &Regex, line: &'b str) -> Option<GrepLine<'b>> {
    let caps = regex.captures(line)?;
    Some(GrepLine {
        grep_type: GrepType::Classic,
        path: caps.get(1).unwrap().as_str().into(),
        line_number: caps.get(2).and_then(|m| m.as_str().parse().ok()),
        line_type: LineType::Match,
        code: caps.get(3).unwrap().as_str().into(),
        submatches: None,
    })
}

pub fn parse_raw_grep_line(raw_line: &str) -> Option<GrepLine<'_>> {
    // Early exit if we don't have an escape sequence
    if !raw_line.starts_with('\x1b') {
        return None;
    }
    if !matches!(
        &*process::calling_process(),
        process::CallingProcess::GitGrep(_) | process::CallingProcess::OtherGrep(_)
    ) {
        return None;
    }
    _parse_grep_line(&GREP_LINE_REGEX_ASSUMING_COLOR, raw_line).map(|mut grep_line| {
        grep_line.code = ansi::strip_ansi_codes(&grep_line.code).into();
        grep_line
    })
}

pub fn _parse_grep_line<'b>(regex: &Regex, line: &'b str) -> Option<GrepLine<'b>> {
    let caps = regex.captures(line)?;
    let file = caps.get(1).unwrap().as_str().into();
    let (line_type, line_number) = &[
        (2, LineType::Match),
        (4, LineType::Context),
        (6, LineType::ContextHeader),
    ]
    .iter()
    .find_map(|(i, line_type)| {
        if caps.get(*i).is_some() {
            let line_number: Option<usize> = caps.get(i + 1).and_then(|m| m.as_str().parse().ok());
            Some((*line_type, line_number))
        } else {
            None
        }
    })
    .unwrap(); // The regex matches so one of the three alternatives must have matched
    let code = caps.get(8).unwrap().as_str().into();

    Some(GrepLine {
        grep_type: GrepType::Classic,
        path: file,
        line_number: *line_number,
        line_type: *line_type,
        code,
        submatches: None,
    })
}

#[cfg(test)]
mod tests {
    use crate::handlers::grep::{
        parse_grep_line, parse_raw_grep_line, GrepLine, GrepType, LineType,
    };
    use crate::utils::process::tests::FakeParentArgs;

    #[test]
    fn test_parse_grep_match() {
        let fake_parent_grep_command = "git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("src/co-7-fig.rs:xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/co-7-fig.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "xxx".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/config.rs:use crate::minusplus::MinusPlus;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "use crate::minusplus::MinusPlus;".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "src/config.rs:    pub line_numbers_style_minusplus: MinusPlus<Style>,"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "    pub line_numbers_style_minusplus: MinusPlus<Style>,".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/con-fig.rs:use crate::minusplus::MinusPlus;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/con-fig.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "use crate::minusplus::MinusPlus;".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "src/con-fig.rs:    pub line_numbers_style_minusplus: MinusPlus<Style>,"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/con-fig.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "    pub line_numbers_style_minusplus: MinusPlus<Style>,".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "src/de lta.rs:pub fn delta<I>(lines: ByteLines<I>, writer: &mut dyn Write, config: &Config) -> std::io::Result<()>"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                                path: "src/de lta.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "pub fn delta<I>(lines: ByteLines<I>, writer: &mut dyn Write, config: &Config) -> std::io::Result<()>".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "src/de lta.rs:    pub fn new(writer: &'a mut dyn Write, config: &'a Config) -> Self {"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                                path: "src/de lta.rs".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "    pub fn new(writer: &'a mut dyn Write, config: &'a Config) -> Self {".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_n_match() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("src/co-7-fig.rs:7:xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/co-7-fig.rs".into(),
                line_number: Some(7),
                line_type: LineType::Match,
                code: "xxx".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/config.rs:21:use crate::minusplus::MinusPlus;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: Some(21),
                line_type: LineType::Match,
                code: "use crate::minusplus::MinusPlus;".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "src/config.rs:95:    pub line_numbers_style_minusplus: MinusPlus<Style>,"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: Some(95),
                line_type: LineType::Match,
                code: "    pub line_numbers_style_minusplus: MinusPlus<Style>,".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("Makefile:10:test: unit-test end-to-end-test"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "Makefile".into(),
                line_number: Some(10),
                line_type: LineType::Match,
                code: "test: unit-test end-to-end-test".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(
                "Makefile:16:    ./tests/test_raw_output_matches_git_on_full_repo_history"
            ),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "Makefile".into(),
                line_number: Some(16),
                line_type: LineType::Match,
                code: "    ./tests/test_raw_output_matches_git_on_full_repo_history".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_n_match_file_name_with_dashes_and_no_extension() {
        // git grep -n
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("etc/examples/119-within-line-edits:4:repo=$(mktemp -d)"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "etc/examples/119-within-line-edits".into(),
                line_number: Some(4),
                line_type: LineType::Match,
                code: "repo=$(mktemp -d)".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_match_file_name_with_dashes_and_no_extension() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("foo-bar:content"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "foo-bar".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "content".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_n_match_in_revision() {
        // git grep -n needle HEAD: the path is preceded by the revision and a colon.
        let fake_parent_grep_command = "/usr/local/bin/git --doesnt-matter grep -n needle HEAD";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("HEAD:src/foo-bar.rs:3:let x = a:4:b;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "HEAD:src/foo-bar.rs".into(),
                line_number: Some(3),
                line_type: LineType::Match,
                code: "let x = a:4:b;".into(),
                submatches: None,
            })
        );
        assert_eq!(
            parse_grep_line("src/foo-bar.rs:3:let x = a:4:b;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/foo-bar.rs".into(),
                line_number: Some(3),
                line_type: LineType::Match,
                code: "let x = a:4:b;".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_binary_file_message_not_misparsed_as_path() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(parse_grep_line("Binary file foo-bar matches"), None);
    }

    #[test]
    fn test_parse_grep_file_names_only_not_misparsed_as_path() {
        // git grep -l / -L / --name-only etc: every line is a file name.
        for option in [
            "-l",
            "-L",
            "--name-only",
            "--files-with-matches",
            "--files-without-match",
        ] {
            let fake_parent_grep_command =
                format!("/usr/local/bin/git --doesnt-matter grep {option} nor_this -- nor_this");
            let _args = FakeParentArgs::for_scope(&fake_parent_grep_command);

            assert_eq!(parse_grep_line("dev-account/policy.tf"), None);
            assert_eq!(parse_grep_line("2025-10-15.html"), None);
        }
    }

    #[test]
    fn test_parse_grep_rg_file_names_only_not_misparsed_as_path() {
        // rg -l etc: every line is a file name, even with --json.
        for option in ["-l", "--files-with-matches", "--files-without-match"] {
            let fake_parent_grep_command = format!("/usr/local/bin/rg --json {option} pattern");
            let _args = FakeParentArgs::for_scope(&fake_parent_grep_command);

            assert_eq!(parse_grep_line("test-3"), None);
            assert_eq!(parse_grep_line("src/co-7-fig.rs"), None);
        }
    }

    #[test]
    fn test_parse_grep_heading_file_name_not_misparsed_as_path() {
        // git grep --heading: the file name is on its own line.
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --heading nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("first/longer-path-which-triggers-truncate/example.txt"),
            None
        );
    }

    #[test]
    fn test_parse_grep_n_match_directory_name_with_dashes() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("etc/META-INF/foo.properties:4:value=hi-there"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "etc/META-INF/foo.properties".into(),
                line_number: Some(4),
                line_type: LineType::Match,
                code: "value=hi-there".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_color() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        let e = "\x1B";
        assert_eq!(
            parse_raw_grep_line(&format!(
                r#"{e}[35msrc/zlib-ng/configure{e}[m{e}[36m:{e}[m    -a*=* | -{e}[1;32m-arch{e}[ms=*) ARCHS=$(echo $1 | sed 's/.*=//'); shift ;;"#
            )),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/zlib-ng/configure".into(),
                line_number: None,
                line_type: LineType::Match,
                code: r#"    -a*=* | --archs=*) ARCHS=$(echo $1 | sed 's/.*=//'); shift ;;"#.into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_raw_grep_line(&format!(
                r#"{e}[35msrc/zlib-ng/configure{e}[m{e}[36m:{e}[m{e}[32m214{e}[m{e}[36m:{e}[m    -a*=* | -{e}[1;32m-arch{e}[ms=*) ARCHS=$(echo $1 | sed 's/.*=//'); shift ;;"#
            )),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/zlib-ng/configure".into(),
                line_number: Some(214),
                line_type: LineType::Match,
                code: r#"    -a*=* | --archs=*) ARCHS=$(echo $1 | sed 's/.*=//'); shift ;;"#.into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_no_match() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep -C 3 --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("src/co-7-fig.rs-xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/co-7-fig.rs".into(),
                line_number: None,
                line_type: LineType::Context,
                code: "xxx".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/config.rs-    pub available_terminal_width: usize,"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: None,
                line_type: LineType::Context,
                code: "    pub available_terminal_width: usize,".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/con-fig.rs-use crate::minusplus::MinusPlus;"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/con-fig.rs".into(),
                line_number: None,
                line_type: LineType::Context,
                code: "use crate::minusplus::MinusPlus;".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("de-lta.rs-            if self.source == Source::Unknown {"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "de-lta.rs".into(),
                line_number: None,
                line_type: LineType::Context,
                code: "            if self.source == Source::Unknown {".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(r#"aaa/bbb.scala-              s"xxx.yyy.zzz: $ccc ddd""#),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "aaa/bbb.scala".into(),
                line_number: None,
                line_type: LineType::Context,
                code: r#"              s"xxx.yyy.zzz: $ccc ddd""#.into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(r#"aaa/bbb.scala-  val atRegex = Regex.compile("(@.*)|(-shdw@.*)""#),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "aaa/bbb.scala".into(),
                line_number: None,
                line_type: LineType::Context,
                code: r#"  val atRegex = Regex.compile("(@.*)|(-shdw@.*)""#.into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_n_no_match() {
        // git grep -n
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep -n -C 3 --nor-this nor_this -- nor_this";

        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);
        assert_eq!(
            parse_grep_line("src/co-7-fig.rs-7-xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/co-7-fig.rs".into(),
                line_number: Some(7),
                line_type: LineType::Context,
                code: "xxx".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line("src/config.rs-58-    pub available_terminal_width: usize,"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: Some(58),
                line_type: LineType::Context,
                code: "    pub available_terminal_width: usize,".into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(r#"foo.rs-12-  .x-"#),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "foo.rs".into(),
                line_number: Some(12),
                line_type: LineType::Context,
                code: r#"  .x-"#.into(),
                submatches: None,
            })
        );

        assert_eq!(
            parse_grep_line(r#"foo.rs-12-.x-"#),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "foo.rs".into(),
                line_number: Some(12),
                line_type: LineType::Context,
                code: r#".x-"#.into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_match_no_extension() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("Makefile:xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "Makefile".into(),
                line_number: None,
                line_type: LineType::Match,
                code: "xxx".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_n_match_no_extension() {
        // git grep -n
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);
        assert_eq!(
            parse_grep_line("Makefile:7:xxx"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "Makefile".into(),
                line_number: Some(7),
                line_type: LineType::Match,
                code: "xxx".into(),
                submatches: None,
            })
        );
    }

    #[test]
    #[allow(non_snake_case)]
    fn test_parse_grep_W_context_header() {
        // git grep -W
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep -W --nor-this nor_this -- nor_this";

        let _args = FakeParentArgs::once(fake_parent_grep_command);
        assert_eq!(
            parse_grep_line("src/config.rs=pub struct Config {"), // match
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: None,
                line_type: LineType::ContextHeader,
                code: "pub struct Config {".into(),
                submatches: None,
            })
        );
    }

    #[test]
    #[allow(non_snake_case)]
    fn test_parse_grep_W_n_context_header() {
        // git grep -n -W
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep -n -W --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(
            parse_grep_line("src/config.rs=57=pub struct Config {"),
            Some(GrepLine {
                grep_type: GrepType::Classic,
                path: "src/config.rs".into(),
                line_number: Some(57),
                line_type: LineType::ContextHeader,
                code: "pub struct Config {".into(),
                submatches: None,
            })
        );
    }

    #[test]
    fn test_parse_grep_h_no_filename_not_misparsed_as_path() {
        // git grep -h: no filename is printed, so a content line that
        // happens to contain a separator character (e.g. "foo=equals")
        // must not be misparsed as a `path=code` grep line.
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep -h --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        assert_eq!(parse_grep_line("foo=equals"), None);
    }

    #[test]
    fn test_parse_grep_not_grep_output() {
        let fake_parent_grep_command =
            "/usr/local/bin/git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        let not_grep_output = "|       expose it in delta's color output styled with grep:";
        assert_eq!(parse_grep_line(not_grep_output), None);
    }

    #[test]
    fn test_parse_grep_parent_command_is_not_grep_1() {
        let fake_parent_grep_command =
            "/usr/local/bin/notgrep --doesnt-matter --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::once(fake_parent_grep_command);

        let apparently_grep_output = "src/co-7-fig.rs:xxx";
        assert_eq!(parse_grep_line(apparently_grep_output), None);
    }

    #[test]
    fn test_parse_grep_parent_command_is_not_grep_2() {
        // No fake parent grep command
        let apparently_grep_output = "src/co-7-fig.rs:xxx";
        assert_eq!(parse_grep_line(apparently_grep_output), None);
    }

    #[test]
    fn test_get_code_style_sections() {
        use crate::ansi::strip_ansi_codes;
        use crate::handlers::grep::get_code_style_sections;
        use crate::paint::StyleSectionSpecifier;
        use crate::style::Style;

        let fake_parent_grep_command = "git --doesnt-matter grep --nor-this nor_this -- nor_this";
        let _args = FakeParentArgs::for_scope(fake_parent_grep_command);

        let miss = Style::new();
        let hit = Style {
            is_emph: true,
            ..miss
        };

        let escape = "\x1B";
        let working_example = format!("foo/bar/baz.yaml{escape}[36m:{escape}[m1090{escape}[36m:{escape}[m  - {escape}[1;31mkind: Service{escape}[mAccount");
        let stripped = strip_ansi_codes(&working_example);
        let grep = parse_grep_line(&stripped).unwrap();

        assert_eq!(
            get_code_style_sections(&working_example, hit, miss, &grep.path, grep.line_number),
            Some(StyleSectionSpecifier::StyleSections(vec![
                (miss, "  - "),
                (hit, "kind: Service"),
                (miss, "Account")
            ]))
        );

        let broken_example = format!("foo/bar/baz.yaml{escape}[36m:{escape}[m2{escape}[36m:{escape}[m{escape}[1;31mkind: Service{escape}[m");
        let broken_stripped = strip_ansi_codes(&broken_example);
        let broken_grep = parse_grep_line(&broken_stripped).unwrap();

        assert_eq!(
            get_code_style_sections(
                &broken_example,
                hit,
                miss,
                &broken_grep.path,
                broken_grep.line_number
            ),
            Some(StyleSectionSpecifier::StyleSections(vec![(
                hit,
                "kind: Service"
            )]))
        );

        let plus_example = format!("etc/examples/189-merge-conflict.2.diff{escape}[36m:{escape}[m10{escape}[36m:{escape}[m{escape}[32m +        let (style, non_emph_style) = {escape}[1;31mmatch{escape}[m state {{{escape}[m");
        let plus_stripped = strip_ansi_codes(&plus_example);
        let plus_grep = parse_grep_line(&plus_stripped).unwrap();

        assert_eq!(
            get_code_style_sections(
                &plus_example,
                hit,
                miss,
                &plus_grep.path,
                plus_grep.line_number
            ),
            Some(StyleSectionSpecifier::StyleSections(vec![
                (miss, " +        let (style, non_emph_style) = "),
                (hit, "match"),
                (miss, " state {")
            ]))
        );
    }

    /// A quoted path is drawn as the same path is without quotes, which git prints with
    /// `core.quotePath = false`.
    #[test]
    fn test_git_grep_quoted_path() {
        let run = |args: &str, delta_args: &[&str], line: &str| {
            let _args = FakeParentArgs::for_scope(args);
            let config = crate::tests::integration_test_utils::make_config_from_args(delta_args);
            crate::tests::integration_test_utils::run_delta(line, &config)
        };
        let color = "\u{1b}[35mPATH\u{1b}[m\u{1b}[36m:\u{1b}[m";
        let color_n =
            "\u{1b}[35mPATH\u{1b}[m\u{1b}[36m-\u{1b}[m\u{1b}[32m7\u{1b}[m\u{1b}[36m-\u{1b}[m";
        let code = "let s = \"\\303\"; \u{1b}[1;31mneedle\u{1b}[m \"";
        for (args, prefix) in [
            ("git grep needle", color),
            ("git grep -n -C1 needle", color_n),
            ("git grep needle", "PATH:"),
            ("git grep -n needle", "PATH:7:"),
            ("git grep -n -C1 needle", "PATH-7-"),
            ("git grep -n -W needle", "PATH=7="),
        ] {
            for (quoted, path) in [
                (r#""d\303\274r/a b.rs""#, "dür/a b.rs"),
                (r#"HEAD:"\303\274.rs""#, "HEAD:ü.rs"),
                (r#"HEAD:src:"\303\274.rs""#, "HEAD:src:ü.rs"),
            ] {
                let is_colored = prefix.starts_with('\u{1b}');
                // Other uncolored lines are ambiguous when a revision comes before the path.
                if path.starts_with("HEAD:") && !is_colored && prefix != "PATH:7:" {
                    continue;
                }
                let code = if is_colored { code } else { "let needle = 1;" };
                for delta_args in [vec![], vec!["--grep-output-type", "ripgrep"]] {
                    let line = |path| prefix.replace("PATH", path) + code;
                    let expected = run(args, &delta_args, &line(path));
                    assert_eq!(run(args, &delta_args, &line(quoted)), expected);
                }
            }
        }
    }

    #[test]
    fn test_unquote_git_grep_path() {
        let unquote = super::unquote_git_grep_path;
        assert_eq!(unquote(r#""a\"b\\c.rs""#).unwrap(), r#"a"b\c.rs"#);
        // A name with a control character stays escaped.
        assert_eq!(unquote(r#""a\033b.rs""#).unwrap(), r"a\033b.rs");
        assert_eq!(unquote("a b.rs"), None);
        assert_eq!(unquote(r#"a"b".rs"#), None);
    }

    /// An OSC 1717 record, as (type, new line, file).
    type Record = Option<(String, String, String)>;

    /// Each row's OSC 1717 record, and its text without styles.
    fn records(output: &str) -> Vec<(Record, String)> {
        let record =
            regex::Regex::new("^\x1b\\]1717;1;([a-zA-Z]);([0-9]*);[0-9]*;([^\x1b]*)\x1b\\\\")
                .unwrap();
        output
            .lines()
            .map(|row| {
                let found = record
                    .captures(row)
                    .map(|caps| (caps[1].to_owned(), caps[2].to_owned(), caps[3].to_owned()));
                let text = record.replace(row, "");
                let text = crate::ansi::strip_ansi_codes(&text);
                (found, text)
            })
            .collect()
    }

    fn record(type_: &str, line: &str, file: &str) -> Record {
        Some((type_.to_owned(), line.to_owned(), file.to_owned()))
    }

    /// A host such as delta tui finds the file and line of each row of grep output delta draws
    /// in the row's OSC 1717 record: `f` for a file's header row, `c` with the line for a line.
    #[test]
    fn rows_drawn_from_rg_json_carry_their_file_and_line() {
        let data = r#"{"type":"begin","data":{"path":{"text":"src/test.c"}}}
{"type":"context","data":{"path":{"text":"src/test.c"},"lines":{"text":"// i ABC\n"},"line_number":1,"absolute_offset":0,"submatches":[]}}
{"type":"match","data":{"path":{"text":"src/test.c"},"lines":{"text":"int f() { return 4; }\n"},"line_number":2,"absolute_offset":9,"submatches":[{"match":{"text":"int"},"start":0,"end":3}]}}
{"type":"end","data":{"path":{"text":"src/test.c"},"binary_offset":null,"stats":{"elapsed":{"secs":0,"nanos":1,"human":"0s"},"searches":1,"searches_with_match":1,"bytes_searched":71,"bytes_printed":670,"matched_lines":1,"matches":1}}}
"#;
        let config = crate::tests::integration_test_utils::make_config_from_args(&[]);
        let output =
            crate::tests::integration_test_utils::run_delta_with_diff_line_metadata(data, &config);

        let rows = records(&output);
        assert_eq!(rows[0].0, record("f", "", "src/test.c"), "{:?}", rows);
        assert_eq!(rows[1].0, record("c", "1", "src/test.c"), "{:?}", rows);
        assert_eq!(rows[2].0, record("c", "2", "src/test.c"), "{:?}", rows);
        assert!(rows[2].1.contains("int f()"), "{:?}", rows);
    }

    #[test]
    fn rows_drawn_from_git_grep_n_carry_their_file_and_line() {
        let _args = FakeParentArgs::for_scope("git grep -n fn");
        let data = "src/a.rs:12:fn foo() {}\nsrc/b.rs:3:fn bar() {}\n";
        let config = crate::tests::integration_test_utils::make_config_from_args(&[]);
        let output =
            crate::tests::integration_test_utils::run_delta_with_diff_line_metadata(data, &config);

        let rows: Vec<_> = records(&output)
            .into_iter()
            .filter(|(_, text)| text.contains("fn "))
            .collect();
        assert_eq!(rows[0].0, record("c", "12", "src/a.rs"), "{:?}", rows);
        assert_eq!(rows[1].0, record("c", "3", "src/b.rs"), "{:?}", rows);
    }

    #[test]
    fn rows_drawn_from_rg_n_as_classic_grep_carry_their_file_and_line() {
        let _args = FakeParentArgs::for_scope("rg -n hello");
        let data = "a.txt:3:hello there\n";
        let config = crate::tests::integration_test_utils::make_config_from_args(&[
            "--grep-output-type",
            "classic",
        ]);
        let output =
            crate::tests::integration_test_utils::run_delta_with_diff_line_metadata(data, &config);

        let rows = records(&output);
        assert_eq!(rows[0].0, record("c", "3", "a.txt"), "{:?}", rows);
        assert!(rows[0].1.contains("hello there"), "{:?}", rows);
    }

    /// Without a host asking for records, grep output is drawn as before.
    #[test]
    fn grep_rows_carry_no_records_without_a_host() {
        let _args = FakeParentArgs::for_scope("git grep -n fn");
        let data = "src/a.rs:12:fn foo() {}\n";
        let config = crate::tests::integration_test_utils::make_config_from_args(&[]);
        let output = crate::tests::integration_test_utils::run_delta(data, &config);

        assert!(!output.contains("\x1b]1717"), "{:?}", output);
    }
}
