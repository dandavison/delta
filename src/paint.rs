use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Write;

use ansi_term::ANSIString;
use itertools::Itertools;
use lazy_static::lazy_static;
use regex::Regex;
use syntect::highlighting::{
    HighlightIterator, HighlightState, Highlighter, Style as SyntectStyle, Theme,
};
use syntect::parsing::{ParseState, ScopeStack, SyntaxReference, SyntaxSet};

/// Wrapper around `syntect`'s highlighter that constructs the compiled
/// `Highlighter` (and sorted theme scope rules) once and reuses it across
/// hunk/file resets instead of re-sorting the theme on every `set_highlighter`.
pub struct ReusableHighlightLines<'a> {
    highlighter: Highlighter<'a>,
    parse_state: ParseState,
    highlight_state: HighlightState,
    /// State of the removed (old) side while it differs from the added (new) side, e.g.
    /// when a removed line closes a multiline string that an added line leaves open.
    /// `None` while both sides are in the same state.
    minus_state: Option<(ParseState, HighlightState)>,
}

impl<'a> ReusableHighlightLines<'a> {
    pub fn new(syntax: &SyntaxReference, theme: &'a Theme) -> Self {
        let highlighter = Highlighter::new(theme);
        let highlight_state = HighlightState::new(&highlighter, ScopeStack::new());
        Self {
            highlighter,
            parse_state: ParseState::new(syntax),
            highlight_state,
            minus_state: None,
        }
    }

    pub fn reset(&mut self, syntax: &SyntaxReference) {
        self.parse_state = ParseState::new(syntax);
        self.highlight_state = HighlightState::new(&self.highlighter, ScopeStack::new());
        self.minus_state = None;
    }

    /// Snapshot the current state for the removed side of a subhunk, unless a divergent
    /// removed-side state is already being kept.
    pub fn begin_subhunk(&mut self) {
        if self.minus_state.is_none() {
            self.minus_state = Some((self.parse_state.clone(), self.highlight_state.clone()));
        }
    }

    /// Drop the separate removed-side state once both sides are in the same state again.
    pub fn reconcile_sides(&mut self) {
        if let Some((parse_state, highlight_state)) = &self.minus_state {
            if parse_state == &self.parse_state && highlight_state == &self.highlight_state {
                self.minus_state = None;
            }
        }
    }

    /// Highlight a line that belongs to both sides (a context line). The returned styles
    /// use the new-side state; the removed-side state is advanced too if it is kept.
    pub fn highlight_line<'b>(
        &mut self,
        line: &'b str,
        syntax_set: &SyntaxSet,
    ) -> Result<Vec<(SyntectStyle, &'b str)>, syntect::Error> {
        if let Some((parse_state, highlight_state)) = self.minus_state.as_mut() {
            if let Ok(ops) = parse_state.parse_line(line, syntax_set) {
                let iter = HighlightIterator::new(highlight_state, &ops, line, &self.highlighter);
                let _: Vec<_> = iter.collect();
            }
        }
        let sections = highlight_with_state(
            &self.highlighter,
            &mut self.parse_state,
            &mut self.highlight_state,
            line,
            syntax_set,
        )?;
        self.reconcile_sides();
        Ok(sections)
    }

    /// Highlight a removed line using the removed side's state.
    pub fn highlight_minus_line<'b>(
        &mut self,
        line: &'b str,
        syntax_set: &SyntaxSet,
    ) -> Result<Vec<(SyntectStyle, &'b str)>, syntect::Error> {
        let (parse_state, highlight_state) = self
            .minus_state
            .as_mut()
            .expect("begin_subhunk must be called before highlighting removed lines");
        highlight_with_state(
            &self.highlighter,
            parse_state,
            highlight_state,
            line,
            syntax_set,
        )
    }

    /// Highlight an added line using the new side's state, leaving the removed side alone.
    pub fn highlight_plus_line<'b>(
        &mut self,
        line: &'b str,
        syntax_set: &SyntaxSet,
    ) -> Result<Vec<(SyntectStyle, &'b str)>, syntect::Error> {
        highlight_with_state(
            &self.highlighter,
            &mut self.parse_state,
            &mut self.highlight_state,
            line,
            syntax_set,
        )
    }
}

fn highlight_with_state<'a, 'b>(
    highlighter: &Highlighter<'a>,
    parse_state: &mut ParseState,
    highlight_state: &mut HighlightState,
    line: &'b str,
    syntax_set: &SyntaxSet,
) -> Result<Vec<(SyntectStyle, &'b str)>, syntect::Error> {
    let ops = parse_state.parse_line(line, syntax_set)?;
    let iter = HighlightIterator::new(highlight_state, &ops, line, highlighter);
    Ok(iter.collect())
}

use crate::cli;
use crate::config::{self, delta_unreachable, Config};
use crate::delta::{DiffType, InMergeConflict, MergeParents, State};
use crate::features::diff_line_metadata::DiffLineMetadata;
use crate::features::hyperlinks;
use crate::features::line_numbers::{self, LineNumbersData};
use crate::features::side_by_side::ansifill;
use crate::features::side_by_side::{self, PanelSide};
use crate::handlers::merge_conflict;
use crate::minusplus::*;
use crate::paint::superimpose_style_sections::superimpose_style_sections;
use crate::style::Style;
use crate::{ansi, style};
use crate::{edits, utils, utils::tabs};

pub type LineSections<'a, S> = Vec<(S, &'a str)>;

pub struct Painter<'p> {
    pub minus_lines: Vec<(String, State)>,
    pub plus_lines: Vec<(String, State)>,
    // A "\ No newline at end of file" line that followed `minus_lines`. It is emitted after
    // `minus_lines` are painted, so that they are painted together with the plus lines that
    // follow it.
    pub minus_no_newline_marker: Option<String>,
    pub subhunk_line_endings: SubhunkLineEndings,
    pub writer: &'p mut dyn Write,
    pub syntax: &'p SyntaxReference,
    pub highlighter: Option<ReusableHighlightLines<'p>>,
    pub config: &'p config::Config,
    // Whether the lines being painted are laid out side-by-side. Starts out as
    // config.side_by_side, but can be changed between hunks.
    pub side_by_side: bool,
    pub output_buffer: String,
    // If config.line_numbers is true, then the following is always Some().
    // In side-by-side mode it is always Some (but possibly an empty one), even
    // if config.line_numbers is false. See `UseFullPanelWidth` as well.
    pub line_numbers_data: Option<line_numbers::LineNumbersData<'p>>,
    // Emits per-line diff metadata as an OSC sequence for a host application;
    // Some only when the host negotiated emission via the OSC1717 env var.
    pub diff_line_metadata: Option<DiffLineMetadata>,
    pub merge_conflict_lines: merge_conflict::MergeConflictLines,
    pub merge_conflict_commit_names: merge_conflict::MergeConflictCommitNames,
    // The OSC 1717 records of the lines in `merge_conflict_lines`, when emitted.
    pub merge_conflict_records: merge_conflict::MergeConflictRecords,
}

// How the background of a line is filled up to the end
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BgFillMethod {
    // Fill the background with ANSI spaces if possible,
    // but might fallback to Spaces (e.g. in the left side-by-side panel),
    // also see `UseFullPanelWidth`
    TryAnsiSequence,
    Spaces,
}

// If the background of a line extends to the end, and if configured to do so, how.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum BgShouldFill {
    With(BgFillMethod),
    No,
}

impl Default for BgShouldFill {
    fn default() -> Self {
        BgShouldFill::With(BgFillMethod::TryAnsiSequence)
    }
}

#[derive(PartialEq, Debug)]
pub enum StyleSectionSpecifier<'l> {
    Style(Style),
    StyleSections(LineSections<'l, Style>),
}

lazy_static! {
    // Fallback shebang rules not yet in bat's bundled syntaxes.bin (bat 0.26.1).
    static ref EXTRA_FIRST_LINE_SYNTAXES: Vec<(Regex, &'static str)> = vec![
        // `#!/usr/bin/env -S uv run --script` and `#!/path/to/uv run ...`
        (Regex::new(r"^#!\s*/.*\buv\s+run\b").unwrap(), "py"),
    ];
}

fn find_syntax_by_extra_first_line<'a>(
    syntax_set: &'a SyntaxSet,
    line: &str,
) -> Option<&'a SyntaxReference> {
    EXTRA_FIRST_LINE_SYNTAXES
        .iter()
        .find(|(re, _)| re.is_match(line))
        .and_then(|(_, ext)| syntax_set.find_syntax_by_extension(ext))
}

impl<'p> Painter<'p> {
    pub fn new(writer: &'p mut dyn Write, config: &'p config::Config) -> Self {
        let default_syntax =
            Self::get_syntax(&config.syntax_set, None, None, &config.default_language);
        let panel_width_fix = ansifill::UseFullPanelWidth::new(config);

        let line_numbers_data = if config.line_numbers {
            let mut data = line_numbers::LineNumbersData::from_format_strings(
                &config.line_numbers_format,
                panel_width_fix,
            );
            if config.side_by_side && config.side_by_side_scope == cli::SideBySideScope::Hunk {
                data.set_unified_format(&config.unified_line_numbers_format);
            }
            Some(data)
        } else if config.side_by_side {
            // If line numbers are disabled in side-by-side then the data is still used
            // for width calculation and to pad odd width to even, see `UseFullPanelWidth`
            // for details.
            Some(line_numbers::LineNumbersData::empty_for_sbs(
                panel_width_fix,
            ))
        } else {
            None
        };
        Self {
            minus_lines: Vec::new(),
            plus_lines: Vec::new(),
            minus_no_newline_marker: None,
            subhunk_line_endings: SubhunkLineEndings::default(),
            output_buffer: String::new(),
            syntax: default_syntax,
            highlighter: None,
            writer,
            config,
            side_by_side: config.side_by_side,
            line_numbers_data,
            diff_line_metadata: DiffLineMetadata::from_env(),
            merge_conflict_lines: merge_conflict::MergeConflictLines::new(),
            merge_conflict_commit_names: merge_conflict::MergeConflictCommitNames::new(),
            merge_conflict_records: merge_conflict::MergeConflictRecords::new(),
        }
    }

    pub fn set_syntax(&mut self, filename: Option<&str>) {
        self.set_syntax_with_first_line(filename, None);
    }

    pub fn set_syntax_with_first_line(&mut self, filename: Option<&str>, first_line: Option<&str>) {
        self.syntax = Painter::get_syntax(
            &self.config.syntax_set,
            filename,
            first_line,
            &self.config.default_language,
        );
    }

    fn get_syntax<'a>(
        syntax_set: &'a SyntaxSet,
        filename: Option<&str>,
        first_line: Option<&str>,
        fallback: &str,
    ) -> &'a SyntaxReference {
        if let Some(filename) = filename {
            let path = std::path::Path::new(filename);
            let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let extension = path.extension().and_then(|x| x.to_str()).unwrap_or("");

            // Like syntect's `find_syntax_for_file`, without inspecting the file content, plus:
            // If the file has NO extension then look up the whole filename as a
            // syntax definition (if it is longer than 4 bytes).
            // This means file formats like Makefile/Dockerfile/Rakefile etc. will get highlighted,
            // but 1-4 short filenames will not -- even if they, as a whole, match an extension:
            // 'rs' will not get highlighted, while 'x.rs' will.
            if !extension.is_empty() || file_name.len() > 4 {
                if let Some(syntax) = syntax_set
                    .find_syntax_by_extension(file_name)
                    .or_else(|| syntax_set.find_syntax_by_extension(extension))
                {
                    return syntax;
                }
            }
        }

        if let Some(first_line) = first_line {
            let line = first_line
                .strip_prefix('\u{feff}')
                .unwrap_or(first_line)
                .trim_end_matches(['\r', '\n']);
            if let Some(syntax) = syntax_set
                .find_syntax_by_first_line(line)
                .or_else(|| find_syntax_by_extra_first_line(syntax_set, line))
            {
                return syntax;
            }
        }

        // Nothing found, try the user provided fallback, or the internal fallback.
        if let Some(syntax) = syntax_set.find_syntax_for_file(fallback).unwrap_or(None) {
            syntax
        } else {
            syntax_set
                .find_syntax_by_extension(config::SYNTAX_FALLBACK_LANG)
                .unwrap_or_else(|| {
                    delta_unreachable("Failed to find any language syntax definitions.")
                })
        }
    }

    pub fn set_highlighter(&mut self) {
        if let Some(ref syntax_theme) = self.config.syntax_theme {
            match self.highlighter {
                Some(ref mut highlighter) => highlighter.reset(self.syntax),
                None => {
                    self.highlighter = Some(ReusableHighlightLines::new(self.syntax, syntax_theme));
                }
            }
        }
    }

    /// Paint the buffered lines of a subhunk that has ended.
    pub fn paint_buffered_minus_and_plus_lines(&mut self) {
        self.paint_buffered_lines(true);
        self.subhunk_line_endings = SubhunkLineEndings::default();
    }

    /// Paint the buffered lines of a subhunk that continues after them, to empty the buffers.
    pub fn paint_full_line_buffers(&mut self) {
        self.paint_buffered_lines(false);
        self.subhunk_line_endings.partly_painted = true;
    }

    fn paint_buffered_lines(&mut self, subhunk_ends: bool) {
        if self.minus_lines.is_empty() && self.plus_lines.is_empty() {
            return;
        }
        self.show_line_endings(subhunk_ends);
        paint_minus_and_plus_lines(
            MinusPlus::new(&self.minus_lines, &self.plus_lines),
            &mut self.line_numbers_data,
            &mut self.diff_line_metadata.as_mut(),
            &mut self.highlighter,
            &mut self.output_buffer,
            self.side_by_side,
            self.minus_no_newline_marker.take().as_deref(),
            self.config,
        );
        self.minus_lines.clear();
        self.plus_lines.clear();
    }

    /// The buffered lines end in "\r\n" or "\n". With --raw, keep the line endings as they are.
    /// Otherwise remove the CRs, and show where the line endings of removed lines differ from
    /// those of added lines: when the whole subhunk is in the buffers, by showing '␍' on each line
    /// whose line ending differs from that of the line it is paired with, and otherwise by one note
    /// line before the first painted added lines (side-by-side, before the row that contains them).
    ///
    /// The note does not say which lines have which line ending, and it describes the added lines
    /// painted so far: it is wrong if later added lines have a line ending that earlier ones did
    /// not. With --color-only, which must emit one line per input line, there is no note, so a
    /// subhunk longer than the buffers does not show line endings. A removed or added line that is
    /// not paired with another line shows no '␍'.
    fn show_line_endings(&mut self, subhunk_ends: bool) {
        if self.config.raw {
            return;
        }
        let endings = &mut self.subhunk_line_endings;
        endings.minus.add(&self.minus_lines);
        endings.plus.add(&self.plus_lines);
        // A subhunk of a file with both line endings can have both on each side without any
        // line ending having changed.
        let differ = endings.minus != endings.plus;
        let whole_subhunk = subhunk_ends && !endings.partly_painted;
        if differ
            && !whole_subhunk
            && !endings.noted
            && endings.minus.any()
            && !self.plus_lines.is_empty()
            && !self.config.color_only
        {
            let note = format!(
                "\\ Line endings: {} → {}\n",
                endings.minus.describe(),
                endings.plus.describe()
            );
            endings.noted = true;
            // Side-by-side, removed and added lines are painted in the same rows.
            if self.side_by_side {
                self.output_buffer.push_str(&note);
            } else {
                let marker = self.minus_no_newline_marker.take().unwrap_or_default();
                self.minus_no_newline_marker = Some(marker + &note);
            }
        }
        let strip_crs = |lines: &mut [(String, State)]| -> Vec<bool> {
            lines
                .iter_mut()
                .map(|(line, _)| {
                    let ends_with_cr = line.ends_with("\r\n");
                    if ends_with_cr {
                        line.remove(line.len() - 2);
                    }
                    ends_with_cr
                })
                .collect()
        };
        let minus_ends_with_cr = strip_crs(&mut self.minus_lines);
        let plus_ends_with_cr = strip_crs(&mut self.plus_lines);
        if !(endings.are_mixed() && whole_subhunk) {
            return;
        }
        // Pair the lines as they will be painted, without their CRs, and show '␍' where the lines
        // of a pair differ. This pairs the lines a second time, but only in a subhunk that has
        // both line endings.
        let minus = self.minus_lines.clone();
        let plus = self.plus_lines.clone();
        let (_, line_alignment) =
            get_diff_style_sections(&MinusPlus::new(&minus, &plus), self.config);
        for (minus_index, plus_index) in line_alignment {
            let (Some(m), Some(p)) = (minus_index, plus_index) else {
                continue;
            };
            let line = match (minus_ends_with_cr[m], plus_ends_with_cr[p]) {
                (true, false) => &mut self.minus_lines[m].0,
                (false, true) => &mut self.plus_lines[p].0,
                _ => continue,
            };
            line.insert(line.len() - 1, '␍');
        }
    }

    pub fn paint_zero_line(&mut self, line: &str, state: State, emit_prefix: bool) {
        let lines = &[(line.to_string(), state.clone())];
        let syntax_style_sections =
            get_syntax_style_sections_for_lines(lines, self.highlighter.as_mut(), self.config);
        let mut diff_style_sections = vec![vec![(self.config.zero_style, lines[0].0.as_str())]]; // TODO: compute style from state
        Painter::update_diff_style_sections(
            lines,
            &mut diff_style_sections,
            None,
            None,
            &[false],
            self.config,
        );
        if self.side_by_side {
            let prefix = emit_prefix
                .then(|| painted_prefix(state.clone(), self.config))
                .flatten();
            // `lines[0].0` so the line has the '\n' already added (as in the +- case)
            side_by_side::paint_zero_lines_side_by_side(
                &lines[0].0,
                syntax_style_sections,
                diff_style_sections,
                &mut self.output_buffer,
                self.config,
                &mut self.line_numbers_data.as_mut(),
                &mut self.diff_line_metadata.as_mut(),
                &state,
                prefix,
                BgShouldFill::With(BgFillMethod::Spaces),
            );
        } else {
            Painter::paint_lines_inner(
                lines,
                &syntax_style_sections,
                diff_style_sections.as_slice(),
                &[false],
                &mut self.output_buffer,
                self.config,
                &mut unified_line_numbers_data(&mut self.line_numbers_data, self.config),
                &mut self.diff_line_metadata.as_mut(),
                None,
                BgShouldFill::default(),
                emit_prefix,
            );
        }
    }

    /// Superimpose background styles and foreground syntax
    /// highlighting styles, and write colored lines to output buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_lines<'a>(
        lines: &'a [(String, State)],
        syntax_style_sections: &[LineSections<'a, SyntectStyle>],
        diff_style_sections: &[LineSections<'a, Style>],
        lines_have_homolog: &[bool],
        output_buffer: &mut String,
        config: &config::Config,
        line_numbers_data: &mut Option<&mut line_numbers::LineNumbersData>,
        diff_line_metadata: &mut Option<&mut DiffLineMetadata>,
        empty_line_style: Option<Style>, // a style with background color to highlight an empty line
        background_color_extends_to_terminal_width: BgShouldFill,
    ) {
        Painter::paint_lines_inner(
            lines,
            syntax_style_sections,
            diff_style_sections,
            lines_have_homolog,
            output_buffer,
            config,
            line_numbers_data,
            diff_line_metadata,
            empty_line_style,
            background_color_extends_to_terminal_width,
            true,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_lines_inner<'a>(
        lines: &'a [(String, State)],
        syntax_style_sections: &[LineSections<'a, SyntectStyle>],
        diff_style_sections: &[LineSections<'a, Style>],
        lines_have_homolog: &[bool],
        output_buffer: &mut String,
        config: &config::Config,
        line_numbers_data: &mut Option<&mut line_numbers::LineNumbersData>,
        diff_line_metadata: &mut Option<&mut DiffLineMetadata>,
        empty_line_style: Option<Style>,
        background_color_extends_to_terminal_width: BgShouldFill,
        emit_prefix: bool,
    ) {
        // There's some unfortunate hackery going on here for two reasons:
        //
        // 1. The prefix needs to be injected into the output stream.
        //
        // 2. We must ensure that we fill rightwards with the appropriate
        //    non-emph background color. In that case we don't use the last
        //    style of the line, because this might be emph.
        for ((((_, state), syntax_sections), diff_sections), &line_has_homolog) in lines
            .iter()
            .zip_eq(syntax_style_sections)
            .zip_eq(diff_style_sections)
            .zip_eq(lines_have_homolog)
        {
            let (mut line, line_is_empty) = Painter::paint_line(
                syntax_sections,
                diff_sections,
                state,
                line_numbers_data,
                None,
                emit_prefix
                    .then(|| painted_prefix(state.clone(), config))
                    .flatten(),
                config,
            );
            let (bg_fill_mode, fill_style) =
                Painter::get_should_right_fill_background_color_and_fill_style(
                    diff_sections,
                    Some(line_has_homolog),
                    state,
                    background_color_extends_to_terminal_width,
                    config,
                );

            if let Some(BgFillMethod::TryAnsiSequence) = bg_fill_mode {
                Painter::right_fill_background_color(&mut line, fill_style);
            } else if let Some(BgFillMethod::Spaces) = bg_fill_mode {
                let text_width = ansi::measure_text_width(&line);
                line.push_str(
                    #[allow(clippy::unnecessary_to_owned)]
                    &fill_style
                        .paint(" ".repeat(config.available_terminal_width - text_width))
                        .to_string(),
                );
            } else if line_is_empty {
                if let Some(empty_line_style) = empty_line_style {
                    Painter::mark_empty_line(
                        &empty_line_style,
                        &mut line,
                        if config.line_numbers { Some(" ") } else { None },
                    );
                }
            };

            // Prepend the per-line diff metadata OSC sequence, so it precedes
            // the line's first cell (incl. any gutter) -- see the design notes.
            if let Some(metadata) = diff_line_metadata.as_mut() {
                output_buffer.push_str(&metadata.osc_for_line(state));
            }
            output_buffer.push_str(&line);
            output_buffer.push('\n');
        }
    }

    /// Write painted line to the output buffer, with syntax-highlighting and `style` superimposed.
    // Note that, if passing `style_sections` as
    // `StyleSectionSpecifier::StyleSections`, then tabs must already have been
    // expanded in the text.
    pub fn syntax_highlight_and_paint_line(
        &mut self,
        line: &str,
        style_sections: StyleSectionSpecifier,
        state: State,
        background_color_extends_to_terminal_width: BgShouldFill,
    ) {
        let lines = vec![(tabs::expand(line, &self.config.tab_cfg), state)];
        let syntax_style_sections =
            get_syntax_style_sections_for_lines(&lines, self.highlighter.as_mut(), self.config);
        let diff_style_sections = match style_sections {
            StyleSectionSpecifier::Style(style) => vec![vec![(style, lines[0].0.as_str())]],
            StyleSectionSpecifier::StyleSections(style_sections) => vec![style_sections],
        };
        Painter::paint_lines(
            &lines,
            &syntax_style_sections,
            &diff_style_sections,
            &[false],
            &mut self.output_buffer,
            self.config,
            &mut None,
            &mut None,
            None,
            background_color_extends_to_terminal_width,
        );
    }

    /// Determine whether the terminal should fill the line rightwards with a background color, and
    /// the style for doing so.
    pub fn get_should_right_fill_background_color_and_fill_style(
        diff_sections: &[(Style, &str)],
        line_has_homolog: Option<bool>,
        state: &State,
        background_color_extends_to_terminal_width: BgShouldFill,
        config: &config::Config,
    ) -> (Option<BgFillMethod>, Style) {
        let fill_style = match state {
            State::HunkMinus(_, None) | State::HunkMinusWrapped => {
                if let Some(true) = line_has_homolog {
                    config.minus_non_emph_style
                } else {
                    config.minus_style
                }
            }
            State::HunkZero(_, None) | State::HunkZeroWrapped => config.zero_style,
            State::HunkPlus(_, None) | State::HunkPlusWrapped => {
                if let Some(true) = line_has_homolog {
                    config.plus_non_emph_style
                } else {
                    config.plus_style
                }
            }
            State::HunkMinus(_, Some(_))
            | State::HunkZero(_, Some(_))
            | State::HunkPlus(_, Some(_)) => {
                // Consider the following raw line, from git colorMoved:
                // ␛[1;36m+␛[m␛[1;36mclass·X:·pass␛[m␊ The last style section returned by
                // parse_style_sections will be a default style associated with the terminal newline
                // character; we want the last "real" style. A line whose colors map-styles maps to
                // emph and non-emph styles is filled, as delta fills a line it styles itself, in its
                // non-emph style.
                let real_sections = || diff_sections.iter().rev().filter(|(_, s)| s != &"\n");
                real_sections()
                    .find(|(style, _)| !style.is_emph)
                    .or_else(|| real_sections().next())
                    .map(|(style, _)| *style)
                    .unwrap_or(config.null_style)
            }
            State::Blame(_) | State::Cat => diff_sections[0].0,
            _ => config.null_style,
        };

        match (
            fill_style.get_background_color().is_some(),
            background_color_extends_to_terminal_width,
        ) {
            (false, _) | (_, BgShouldFill::No) => (None, fill_style),
            (_, BgShouldFill::With(bgmode)) => {
                if config.background_color_extends_to_terminal_width {
                    (Some(bgmode), fill_style)
                } else {
                    (None, fill_style)
                }
            }
        }
    }

    /// Emit line with ANSI sequences that extend the background color to the terminal width.
    pub fn right_fill_background_color(line: &mut String, fill_style: Style) {
        use std::fmt::Write as _;
        // HACK: How to properly incorporate the ANSI_CSI_CLEAR_TO_EOL into ansi_strings?
        let _ = write!(line, "{}", ansi_term::ANSIStrings(&[fill_style.paint("")]));
        let reset_len = ansi::ANSI_SGR_RESET.len();
        if line.len() >= reset_len
            && line.as_bytes()[line.len() - reset_len..]
                .eq_ignore_ascii_case(ansi::ANSI_SGR_RESET.as_bytes())
        {
            line.truncate(line.len() - reset_len);
        }
        line.push_str(ansi::ANSI_CSI_CLEAR_TO_EOL);
        line.push_str(ansi::ANSI_SGR_RESET);
    }

    /// Use ANSI sequences to visually mark the current line as empty. If `marker` is None then the
    /// line is marked using terminal emulator colors only, i.e. without appending any marker text
    /// to the line. This is typically appropriate only when the `line` buffer is empty, since
    /// otherwise the ANSI_CSI_CLEAR_TO_BOL instruction would overwrite the text to the left of the
    /// current buffer position.
    pub fn mark_empty_line(empty_line_style: &Style, line: &mut String, marker: Option<&str>) {
        line.push_str(
            #[allow(clippy::unnecessary_to_owned)]
            &empty_line_style
                .paint(marker.unwrap_or(ansi::ANSI_CSI_CLEAR_TO_BOL))
                .to_string(),
        );
    }

    /// Return painted line (maybe prefixed with line numbers field) and an is_empty? boolean.
    pub fn paint_line(
        syntax_sections: &[(SyntectStyle, &str)],
        diff_sections: &[(Style, &str)],
        state: &State,
        line_numbers_data: &mut Option<&mut line_numbers::LineNumbersData>,
        side_by_side_panel: Option<PanelSide>,
        mut painted_prefix: Option<ansi_term::ANSIString>,
        config: &config::Config,
    ) -> (String, bool) {
        let mut ansi_strings = Vec::new();

        let output_line_numbers = line_numbers_data.is_some();
        if output_line_numbers {
            // Unified diff lines are printed in one go, but side-by-side lines
            // are printed in two parts, so do not increment line numbers when the
            // first (left) part is printed.
            let increment = !matches!(side_by_side_panel, Some(side_by_side::Left));
            if let Some((line_numbers, styles)) = line_numbers::linenumbers_and_styles(
                line_numbers_data.as_mut().unwrap(),
                state,
                side_by_side_panel,
                config,
                increment,
            ) {
                ansi_strings.extend(line_numbers::format_and_paint_line_numbers(
                    line_numbers_data.as_ref().unwrap(),
                    side_by_side_panel,
                    styles,
                    line_numbers,
                    config,
                ))
            }
        }
        let superimposed = superimpose_style_sections(
            syntax_sections,
            diff_sections,
            config.true_color,
            config.null_syntect_style,
        );

        let mut handled_prefix = false;
        for (section_style, text) in &superimposed {
            // If requested re-insert the +/- prefix with proper styling.
            if !handled_prefix {
                if let Some(painted_prefix) = painted_prefix.take() {
                    ansi_strings.push(painted_prefix)
                }
            }

            if !text.is_empty() {
                ansi_strings.push(section_style.paint(text.as_ref()));
            }
            handled_prefix = true;
        }

        // Only if syntax is empty (implies diff empty) can a line actually be empty.
        let is_empty = syntax_sections.is_empty();
        (ansi_term::ANSIStrings(&ansi_strings).to_string(), is_empty)
    }

    /// Write output buffer to output stream, and clear the buffer.
    pub fn emit(&mut self) -> std::io::Result<()> {
        write!(self.writer, "{}", self.output_buffer)?;
        self.output_buffer.clear();
        Ok(())
    }

    pub fn should_compute_syntax_highlighting(state: &State, config: &config::Config) -> bool {
        if config.syntax_theme.is_none() {
            return false;
        }
        match state {
            State::HunkMinus(_, None) => {
                config.minus_style.is_syntax_highlighted
                    || config.minus_emph_style.is_syntax_highlighted
                    || config.minus_non_emph_style.is_syntax_highlighted
            }
            State::HunkZero(_, None) => config.zero_style.is_syntax_highlighted,
            State::HunkPlus(_, None) => {
                config.plus_style.is_syntax_highlighted
                    || config.plus_emph_style.is_syntax_highlighted
                    || config.plus_non_emph_style.is_syntax_highlighted
            }
            State::HunkHeader(_, _, _, _) => true,
            State::HunkMinus(_, Some(_raw_line))
            | State::HunkZero(_, Some(_raw_line))
            | State::HunkPlus(_, Some(_raw_line)) => {
                // It is possible that the captured raw line contains an ANSI
                // style that has been mapped (via map-styles) to a delta Style
                // with syntax-highlighting.
                true
            }
            State::Blame(_) => true,
            State::GitShowFile | State::Cat => true,
            State::Grep(_, _, _, _) => true,
            State::Unknown
            | State::CommitMeta
            | State::DiffHeader(_)
            | State::HunkMinusWrapped
            | State::HunkZeroWrapped
            | State::HunkPlusWrapped
            | State::MergeConflict(_, _)
            | State::SubmoduleLog
            | State::SubmoduleShort(_) => {
                panic!(
                    "should_compute_syntax_highlighting is undefined for state {:?}",
                    state
                )
            }
        }
    }

    /// There are some rules according to which we update line section styles that were computed
    /// during the initial edit inference pass. This function applies those rules. The rules are
    /// 1. If there are multiple diff styles in the line, then the line must have some
    ///    inferred edit operations and so, if there is a special non-emph style that is
    ///    distinct from the default style, then it should be used for the non-emph style
    ///    sections.
    /// 2. If the line constitutes a whitespace error, then the whitespace error style
    ///    should be applied to the added material.
    /// 3. If delta recognized the raw line as one containing ANSI colors that
    ///    are going to be preserved in the output, then replace delta's
    ///    computed diff styles with these styles from the raw line. (This is
    ///    how support for git's --color-moved is implemented.)
    fn update_diff_style_sections<'a>(
        lines: &'a [(String, State)],
        diff_style_sections: &mut Vec<LineSections<'a, Style>>,
        whitespace_error_style: Option<Style>,
        non_emph_style: Option<Style>,
        lines_have_homolog: &[bool],
        config: &config::Config,
    ) {
        for (((_, state), style_sections), line_has_homolog) in lines
            .iter()
            .zip_eq(diff_style_sections)
            .zip_eq(lines_have_homolog)
        {
            if let State::HunkMinus(_, Some(raw_line))
            | State::HunkZero(_, Some(raw_line))
            | State::HunkPlus(_, Some(raw_line)) = state
            {
                // raw_line is captured in handle_hunk_line under certain conditions. If we have
                // done so, then overwrite the style sections with styles parsed directly from the
                // raw line. Currently the only reason this is done is to handle a diff.colorMoved
                // line.
                *style_sections = parse_style_sections(raw_line, config);
                continue;
            }
            let line_has_emph_and_non_emph_sections =
                style_sections_contain_more_than_one_style(style_sections);
            let should_update_non_emph_styles = non_emph_style.is_some() && *line_has_homolog;

            // TODO: Git recognizes blank lines at end of file (blank-at-eof)
            // as a whitespace error but delta does not yet.
            // https://git-scm.com/docs/git-config#Documentation/git-config.txt-corewhitespace
            let mut is_whitespace_error = whitespace_error_style.is_some();
            for (style, s) in style_sections.iter_mut().rev() {
                if is_whitespace_error && !s.trim().is_empty() {
                    is_whitespace_error = false;
                }
                // If the line as a whole constitutes a whitespace error then highlight this
                // section if either (a) it is an emph section, or (b) the line lacks any
                // emph/non-emph distinction.

                // TODO: is this logic correct now, after introducing
                // line_has_homolog for non_emph style?
                if is_whitespace_error && (style.is_emph || !line_has_emph_and_non_emph_sections) {
                    *style = whitespace_error_style.unwrap();
                }
                // Otherwise, update the style if this is a non-emph section that needs updating.
                else if should_update_non_emph_styles && !style.is_emph {
                    *style = non_emph_style.unwrap();
                    if is_whitespace_error {
                        *style = whitespace_error_style.unwrap();
                    }
                }
            }
        }
    }
}

/// The line endings of the removed and added lines of the subhunk being painted. A subhunk longer
/// than the line buffers is painted in parts, so this is kept from one part to the next.
#[derive(Default)]
pub struct SubhunkLineEndings {
    minus: LineEndings,
    plus: LineEndings,
    partly_painted: bool,
    noted: bool,
}

impl SubhunkLineEndings {
    fn are_mixed(&self) -> bool {
        let lf = self.minus.lf || self.plus.lf;
        let crlf = self.minus.crlf || self.plus.crlf;
        lf && crlf
    }
}

#[derive(Default, PartialEq)]
struct LineEndings {
    lf: bool,
    crlf: bool,
}

impl LineEndings {
    fn add(&mut self, lines: &[(String, State)]) {
        for (line, _) in lines {
            if line.ends_with("\r\n") {
                self.crlf = true;
            } else {
                self.lf = true;
            }
        }
    }

    fn any(&self) -> bool {
        self.lf || self.crlf
    }

    fn describe(&self) -> &'static str {
        match (self.lf, self.crlf) {
            (true, false) => "LF",
            (false, true) => "CRLF",
            _ => "LF and CRLF",
        }
    }
}

/// Remove initial -/+ character, expand tabs as spaces, and terminate with newline.
// Terminating with newline character is necessary for many of the sublime syntax definitions to
// highlight correctly.
// See https://docs.rs/syntect/3.2.0/syntect/parsing/struct.SyntaxSetBuilder.html#method.add_from_folder
pub fn prepare(line: &str, prefix_length: usize, config: &config::Config) -> String {
    if !line.is_empty() {
        // The prefix contains -/+/space characters, added by git. We removes them now so they
        // are not present during syntax highlighting or wrapping. If --keep-plus-minus-markers
        // is in effect the prefix is re-inserted in Painter::paint_line.
        let mut line = tabs::remove_prefix_and_expand(prefix_length, line, &config.tab_cfg);
        line.push('\n');
        line
    } else {
        "\n".to_string()
    }
}

// Remove initial -/+ characters, expand tabs as spaces, retaining ANSI sequences. Terminate with
// newline character.
pub fn prepare_raw_line(raw_line: &str, prefix_length: usize, config: &config::Config) -> String {
    let expanded = tabs::expand(raw_line, &config.tab_cfg);
    let mut line = ansi::ansi_preserving_slice(&expanded, prefix_length);
    line.push('\n');
    line
}

/// The line numbers data for painting unified lines. Side-by-side mode always has line numbers
/// data, even with line numbers disabled (see `UseFullPanelWidth`), but with --side-by-side=hunk
/// some hunks are unified, and these must not paint it.
fn unified_line_numbers_data<'a, 'p>(
    line_numbers_data: &'a mut Option<LineNumbersData<'p>>,
    config: &config::Config,
) -> Option<&'a mut LineNumbersData<'p>> {
    line_numbers_data.as_mut().filter(|_| config.line_numbers)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_minus_and_plus_lines(
    lines: MinusPlus<&Vec<(String, State)>>,
    line_numbers_data: &mut Option<LineNumbersData>,
    diff_line_metadata: &mut Option<&mut DiffLineMetadata>,
    highlighter: &mut Option<ReusableHighlightLines>,
    output_buffer: &mut String,
    side_by_side: bool,
    minus_no_newline_marker: Option<&str>,
    config: &config::Config,
) {
    if let Some(highlighter) = highlighter.as_mut() {
        highlighter.begin_subhunk();
    }
    let syntax_style_sections = MinusPlus::new(
        get_syntax_style_sections_for_lines_on_side(
            lines[Minus],
            highlighter.as_mut(),
            config,
            HighlightSide::Minus,
        ),
        get_syntax_style_sections_for_lines_on_side(
            lines[Plus],
            highlighter.as_mut(),
            config,
            HighlightSide::Plus,
        ),
    );
    if let Some(highlighter) = highlighter.as_mut() {
        highlighter.reconcile_sides();
    }
    let (mut diff_style_sections, line_alignment) = get_diff_style_sections(&lines, config);
    let lines_have_homolog = edits::make_lines_have_homolog(&line_alignment);
    Painter::update_diff_style_sections(
        lines[Minus],
        &mut diff_style_sections[Minus],
        None,
        if config.minus_non_emph_style != config.minus_emph_style {
            Some(config.minus_non_emph_style)
        } else {
            None
        },
        &lines_have_homolog[Minus],
        config,
    );
    Painter::update_diff_style_sections(
        lines[Plus],
        &mut diff_style_sections[Plus],
        Some(config.whitespace_error_style),
        if config.plus_non_emph_style != config.plus_emph_style {
            Some(config.plus_non_emph_style)
        } else {
            None
        },
        &lines_have_homolog[Plus],
        config,
    );
    if side_by_side {
        side_by_side::paint_minus_and_plus_lines_side_by_side(
            lines,
            syntax_style_sections,
            diff_style_sections,
            lines_have_homolog,
            line_alignment,
            line_numbers_data,
            diff_line_metadata,
            output_buffer,
            config,
        );
        if let Some(marker) = minus_no_newline_marker {
            output_buffer.push_str(marker);
        }
    } else {
        // Unified diff mode:
        if !lines[Minus].is_empty() {
            Painter::paint_lines(
                lines[Minus],
                &syntax_style_sections[Minus],
                &diff_style_sections[Minus],
                &lines_have_homolog[Minus],
                output_buffer,
                config,
                &mut unified_line_numbers_data(line_numbers_data, config),
                diff_line_metadata,
                Some(config.minus_empty_line_marker_style),
                BgShouldFill::default(),
            );
        }
        if let Some(marker) = minus_no_newline_marker {
            output_buffer.push_str(marker);
        }
        if !lines[Plus].is_empty() {
            Painter::paint_lines(
                lines[Plus],
                &syntax_style_sections[Plus],
                &diff_style_sections[Plus],
                &lines_have_homolog[Plus],
                output_buffer,
                config,
                &mut unified_line_numbers_data(line_numbers_data, config),
                diff_line_metadata,
                Some(config.plus_empty_line_marker_style),
                BgShouldFill::default(),
            );
        }
    }
}

/// Which side of a diff a line belongs to, for syntax highlighting state.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HighlightSide {
    /// A line on both sides (a context line), or a single-sided view such as blame.
    Both,
    /// A removed line: uses the removed-side state.
    Minus,
    /// An added line: uses the new-side state.
    Plus,
}

fn highlight_line_on_side<'b>(
    highlighter: &mut ReusableHighlightLines,
    side: HighlightSide,
    line: &'b str,
    config: &config::Config,
) -> Vec<(SyntectStyle, &'b str)> {
    match side {
        HighlightSide::Both => highlighter.highlight_line(line, &config.syntax_set),
        HighlightSide::Minus => highlighter.highlight_minus_line(line, &config.syntax_set),
        HighlightSide::Plus => highlighter.highlight_plus_line(line, &config.syntax_set),
    }
    .unwrap()
}

pub fn get_syntax_style_sections_for_lines<'a>(
    lines: &'a [(String, State)],
    highlighter: Option<&mut ReusableHighlightLines>,
    config: &config::Config,
) -> Vec<LineSections<'a, SyntectStyle>> {
    get_syntax_style_sections_for_lines_on_side(lines, highlighter, config, HighlightSide::Both)
}

fn get_syntax_style_sections_for_lines_on_side<'a>(
    lines: &'a [(String, State)],
    highlighter: Option<&mut ReusableHighlightLines>,
    config: &config::Config,
    side: HighlightSide,
) -> Vec<LineSections<'a, SyntectStyle>> {
    let mut line_sections = Vec::new();
    match (
        highlighter,
        lines
            .iter()
            .any(|(_, state)| Painter::should_compute_syntax_highlighting(state, config)),
    ) {
        (Some(highlighter), true) => {
            for (line, _) in lines.iter() {
                // Fast but simple length comparison. Overcounts non-printable ansi
                // characters or wider UTF-8, but `truncate_str_short` in the
                // else branch corrects that.
                if line.len() < config.max_syntax_length || config.max_syntax_length == 0 {
                    line_sections.push(highlight_line_on_side(highlighter, side, line, config));
                } else {
                    let with_syntax = ansi::truncate_str_short(line, config.max_syntax_length);
                    let plain = &line[with_syntax.len()..];
                    // Note: splitting a line and only feeding one half to the highlighter may
                    // result in wrong highlighting until it is reset the next hunk.
                    //
                    // Also, as lines are no longer newline terminated they might not be
                    // highlighted correctly, and because of lifetimes inserting '\n' here is not
                    // possible, also see `prepare()`.
                    line_sections.push(highlight_line_on_side(
                        highlighter,
                        side,
                        with_syntax,
                        config,
                    ));

                    if !plain.is_empty() {
                        line_sections
                            .last_mut()
                            .unwrap()
                            .push((config.null_syntect_style, plain));
                    }
                }
            }
        }
        _ => {
            for (line, _) in lines.iter() {
                line_sections.push(vec![(config.null_syntect_style, line.as_str())])
            }
        }
    }
    line_sections
}

/// Get background styles to represent diff for minus and plus lines in buffer.
#[allow(clippy::type_complexity)]
fn get_diff_style_sections<'a>(
    lines: &MinusPlus<&'a Vec<(String, State)>>,
    config: &config::Config,
) -> (
    MinusPlus<Vec<LineSections<'a, Style>>>,
    Vec<(Option<usize>, Option<usize>)>,
) {
    let (minus_lines, minus_styles): (Vec<&str>, Vec<Style>) = lines[Minus]
        .iter()
        .map(|(s, state)| (s.as_str(), *config.get_style(state)))
        .unzip();
    let (plus_lines, plus_styles): (Vec<&str>, Vec<Style>) = lines[Plus]
        .iter()
        .map(|(s, state)| (s.as_str(), *config.get_style(state)))
        .unzip();
    let (minus_line_diff_style_sections, plus_line_diff_style_sections, line_alignment) =
        edits::infer_edits(
            minus_lines,
            plus_lines,
            minus_styles,
            config.minus_emph_style, // FIXME
            plus_styles,
            config.plus_emph_style, // FIXME
            &config.tokenization_regex,
            config.max_line_distance,
            config.max_line_distance_for_naively_paired_lines,
        );
    let diff_sections = MinusPlus::new(
        minus_line_diff_style_sections,
        plus_line_diff_style_sections,
    );
    (diff_sections, line_alignment)
}

fn painted_prefix(state: State, config: &config::Config) -> Option<ANSIString<'_>> {
    use DiffType::*;
    use State::*;
    match (state, config.keep_plus_minus_markers) {
        // For a combined diff, unless we are in a merge conflict, we do not honor
        // keep_plus_minus_markers -- i.e. we always emit the prefix -- because there is currently
        // no way to distinguish, say, a '+ ' line from a ' +' line, by styles alone. In a merge
        // conflict we do honor the setting because the way merge conflicts are displayed indicates
        // from which commit the lines derive.
        (HunkMinus(Combined(MergeParents::Prefix(prefix), InMergeConflict::No), _), _) => {
            Some(config.minus_style.paint(prefix))
        }
        (HunkZero(Combined(MergeParents::Prefix(prefix), InMergeConflict::No), _), _) => {
            Some(config.zero_style.paint(prefix))
        }
        (HunkPlus(Combined(MergeParents::Prefix(prefix), InMergeConflict::No), _), _) => {
            Some(config.plus_style.paint(prefix))
        }
        // But otherwise we honor keep_plus_minus_markers
        (HunkMinus(_, _), true) => Some(config.minus_style.paint("-".to_string())),
        (HunkZero(_, _), true) => Some(config.zero_style.paint(" ".to_string())),
        (HunkPlus(_, _), true) => Some(config.plus_style.paint("+".to_string())),
        _ => None,
    }
}

// Parse ANSI styles encountered in `raw_line` and apply `styles_map`.
pub fn parse_style_sections<'a>(
    raw_line: &'a str,
    config: &config::Config,
) -> LineSections<'a, Style> {
    let empty_map = HashMap::new();
    let styles_map = config.styles_map.as_ref().unwrap_or(&empty_map);
    ansi::parse_style_sections(raw_line)
        .iter()
        .map(|(original_style, s)| {
            match styles_map.get(&style::ansi_term_style_equality_key(*original_style)) {
                Some(mapped_style) => (*mapped_style, *s),
                None => (
                    Style {
                        ansi_term_style: *original_style,
                        ..Style::default()
                    },
                    *s,
                ),
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn paint_file_path_with_line_number(
    line_number: Option<usize>,
    file_path: &str,
    pad_line_number: bool,
    separator: &str,
    terminate_with_separator: bool,
    file_style: Option<Style>,        // None means do not include file path
    line_number_style: Option<Style>, // None means do not include line number
    config: &Config,
) -> String {
    let mut file_with_line_number = Vec::new();
    if let Some(file_style) = file_style {
        let file_path = if let Some(regex_replacement) = &config.file_regex_replacement {
            regex_replacement.execute(file_path)
        } else {
            Cow::from(file_path)
        };
        file_with_line_number.push(file_style.paint(file_path))
    };
    if let Some(line_number) = line_number {
        if let Some(line_number_style) = line_number_style {
            if !file_with_line_number.is_empty() {
                file_with_line_number.push(ansi_term::ANSIString::from(separator));
            }
            file_with_line_number.push(line_number_style.paint(format!("{line_number}")))
        }
    }
    if terminate_with_separator {
        file_with_line_number.push(ansi_term::ANSIGenericString::from(separator));
    }
    if pad_line_number {
        // If requested we pad line numbers to a width of at least
        // 3, so that we do not see any misalignment up to line
        // number 999. However, see
        // https://github.com/BurntSushi/ripgrep/issues/795 for
        // discussion about aligning grep output.
        match line_number {
            Some(n) if n < 10 => {
                file_with_line_number.push(ansi_term::ANSIGenericString::from("  "))
            }
            Some(n) if n < 100 => {
                file_with_line_number.push(ansi_term::ANSIGenericString::from(" "))
            }
            _ => {}
        }
    }
    let file_with_line_number = ansi_term::ANSIStrings(&file_with_line_number).to_string();
    match if config.hyperlinks && !file_with_line_number.is_empty() {
        utils::path::absolute_path(file_path, config)
    } else {
        None
    } {
        Some(absolute_path) => hyperlinks::format_osc8_file_hyperlink(
            absolute_path,
            line_number,
            &file_with_line_number,
            config,
        )
        .into(),
        _ => file_with_line_number,
    }
}

// edits::annotate doesn't return "coalesced" annotations (see comment there), so we can't assume
// that `sections.len() > 1 <=> (multiple styles)`.
fn style_sections_contain_more_than_one_style(sections: &[(Style, &str)]) -> bool {
    if sections.len() > 1 {
        let (first_style, _) = sections[0];
        sections.iter().any(|(style, _)| *style != first_style)
    } else {
        false
    }
}

mod superimpose_style_sections {
    use std::borrow::Cow;

    use syntect::highlighting::Style as SyntectStyle;

    use crate::style::Style;
    use crate::utils::bat::terminal::to_ansi_color;

    #[inline]
    fn make_superimposed_style(
        syntect_style: SyntectStyle,
        style: Style,
        true_color: bool,
        null_syntect_style: SyntectStyle,
    ) -> Style {
        if style.is_syntax_highlighted && syntect_style != null_syntect_style {
            Style {
                ansi_term_style: ansi_term::Style {
                    foreground: to_ansi_color(syntect_style.foreground, true_color),
                    ..style.ansi_term_style
                },
                ..style
            }
        } else {
            style
        }
    }

    // We have two different annotations of the same line:
    // `syntax_style_sections` contains foreground styles computed by syntect,
    // and `diff_style_sections` contains styles computed by delta reflecting
    // within-line edits. The delta styles may assign a foreground color, or
    // they may indicate that the foreground color comes from syntax
    // highlighting (the is_syntax_highlighting attribute on style::Style). This
    // function takes in the two input streams and outputs one stream with a
    // single style assigned to each section.
    pub fn superimpose_style_sections<'a>(
        syntax_style_sections: &[(SyntectStyle, &'a str)],
        diff_style_sections: &[(Style, &'a str)],
        true_color: bool,
        null_syntect_style: SyntectStyle,
    ) -> Vec<(Style, Cow<'a, str>)> {
        coalesce(
            superimpose(syntax_style_sections, diff_style_sections),
            true_color,
            null_syntect_style,
        )
    }

    struct SuperimposedSections<'a, 'b> {
        syntax: &'b [(SyntectStyle, &'a str)],
        diff: &'b [(Style, &'a str)],
        s_off: usize,
        d_off: usize,
    }

    impl<'a> Iterator for SuperimposedSections<'a, '_> {
        type Item = ((SyntectStyle, Style), &'a str);

        #[inline]
        fn next(&mut self) -> Option<Self::Item> {
            while let Some((_, s)) = self.syntax.first() {
                if self.s_off < s.len() {
                    break;
                }
                self.syntax = &self.syntax[1..];
                self.s_off = 0;
            }
            while let Some((_, d)) = self.diff.first() {
                if self.d_off < d.len() {
                    break;
                }
                self.diff = &self.diff[1..];
                self.d_off = 0;
            }

            let &(syntax_style, s_str) = self.syntax.first()?;
            let &(diff_style, d_str) = self.diff.first()?;
            let s_rem = &s_str[self.s_off..];
            let d_rem = &d_str[self.d_off..];
            let take = s_rem.len().min(d_rem.len());

            if s_rem.as_bytes()[..take] != d_rem.as_bytes()[..take] {
                for (c1, c2) in s_rem.chars().zip(d_rem.chars()) {
                    if c1 != c2 {
                        panic!(
                            "String mismatch encountered while superimposing style sections: '{}' vs '{}'",
                            c1, c2
                        );
                    }
                }
                unreachable!();
            }

            self.s_off += take;
            self.d_off += take;
            Some(((syntax_style, diff_style), &s_rem[..take]))
        }

        #[inline]
        fn size_hint(&self) -> (usize, Option<usize>) {
            (0, Some(self.syntax.len() + self.diff.len()))
        }
    }

    fn superimpose<'a, 'b>(
        syntax_style_sections: &'b [(SyntectStyle, &'a str)],
        diff_style_sections: &'b [(Style, &'a str)],
    ) -> SuperimposedSections<'a, 'b> {
        SuperimposedSections {
            syntax: syntax_style_sections,
            diff: diff_style_sections,
            s_off: 0,
            d_off: 0,
        }
    }

    fn coalesce<'a>(
        style_sections: impl Iterator<Item = ((SyntectStyle, Style), &'a str)>,
        true_color: bool,
        null_syntect_style: SyntectStyle,
    ) -> Vec<(Style, Cow<'a, str>)> {
        let mut coalesced: Vec<(Style, Cow<'a, str>)> =
            Vec::with_capacity(style_sections.size_hint().1.unwrap_or(0));
        let mut current: Option<((SyntectStyle, Style), Cow<'a, str>)> = None;

        for (pair, chunk) in style_sections {
            match current {
                Some((cur_pair, ref mut cur_text)) if cur_pair == pair => {
                    cur_text.to_mut().push_str(chunk);
                }
                Some((cur_pair, cur_text)) => {
                    let style = make_superimposed_style(
                        cur_pair.0,
                        cur_pair.1,
                        true_color,
                        null_syntect_style,
                    );
                    coalesced.push((style, cur_text));
                    current = Some((pair, Cow::Borrowed(chunk)));
                }
                None => {
                    current = Some((pair, Cow::Borrowed(chunk)));
                }
            }
        }

        if let Some((cur_pair, mut cur_text)) = current {
            // TODO: This is not the ideal location for the following code.
            if cur_text.ends_with('\n') {
                // Remove the terminating newline whose presence was necessary for the syntax
                // highlighter to work correctly.
                match cur_text {
                    Cow::Borrowed(s) => cur_text = Cow::Borrowed(&s[..s.len() - 1]),
                    Cow::Owned(ref mut s) => s.truncate(s.len() - 1),
                }
            }
            let style =
                make_superimposed_style(cur_pair.0, cur_pair.1, true_color, null_syntect_style);
            coalesced.push((style, cur_text));
        }

        coalesced
    }

    #[cfg(test)]
    mod tests {
        use lazy_static::lazy_static;

        use super::*;
        use ansi_term::{self, Color};
        use syntect::highlighting::Color as SyntectColor;
        use syntect::highlighting::FontStyle as SyntectFontStyle;
        use syntect::highlighting::Style as SyntectStyle;

        use crate::style::{DecorationStyle, Style};

        lazy_static! {
            static ref SYNTAX_STYLE: SyntectStyle = SyntectStyle {
                foreground: SyntectColor::BLACK,
                background: SyntectColor::BLACK,
                font_style: SyntectFontStyle::BOLD,
            };
        }
        lazy_static! {
            static ref SYNTAX_HIGHLIGHTED_STYLE: Style = Style {
                ansi_term_style: ansi_term::Style {
                    foreground: Some(Color::White),
                    background: Some(Color::White),
                    is_underline: true,
                    ..ansi_term::Style::new()
                },
                is_emph: false,
                is_omitted: false,
                is_raw: false,
                is_syntax_highlighted: true,
                decoration_style: DecorationStyle::NoDecoration,
            };
        }
        lazy_static! {
            static ref NON_SYNTAX_HIGHLIGHTED_STYLE: Style = Style {
                ansi_term_style: ansi_term::Style {
                    foreground: Some(Color::White),
                    background: Some(Color::White),
                    is_underline: true,
                    ..ansi_term::Style::new()
                },
                is_emph: false,
                is_omitted: false,
                is_raw: false,
                is_syntax_highlighted: false,
                decoration_style: DecorationStyle::NoDecoration,
            };
        }
        lazy_static! {
            static ref SUPERIMPOSED_STYLE: Style = Style {
                ansi_term_style: ansi_term::Style {
                    foreground: to_ansi_color(SyntectColor::BLACK, true),
                    background: Some(Color::White),
                    is_underline: true,
                    ..ansi_term::Style::new()
                },
                is_emph: false,
                is_omitted: false,
                is_raw: false,
                is_syntax_highlighted: true,
                decoration_style: DecorationStyle::NoDecoration,
            };
        }

        #[test]
        fn test_superimpose_style_sections_1() {
            let sections_1 = vec![(*SYNTAX_STYLE, "ab")];
            let sections_2 = vec![(*SYNTAX_HIGHLIGHTED_STYLE, "ab")];
            let superimposed = vec![(*SUPERIMPOSED_STYLE, Cow::Borrowed("ab"))];
            assert_eq!(
                superimpose_style_sections(&sections_1, &sections_2, true, SyntectStyle::default()),
                superimposed
            );
        }

        #[test]
        fn test_superimpose_style_sections_2() {
            let sections_1 = vec![(*SYNTAX_STYLE, "ab")];
            let sections_2 = vec![
                (*SYNTAX_HIGHLIGHTED_STYLE, "a"),
                (*SYNTAX_HIGHLIGHTED_STYLE, "b"),
            ];
            let superimposed = vec![(*SUPERIMPOSED_STYLE, Cow::Owned(String::from("ab")))];
            assert_eq!(
                superimpose_style_sections(&sections_1, &sections_2, true, SyntectStyle::default()),
                superimposed
            );
        }

        #[test]
        fn test_superimpose_style_sections_3() {
            let sections_1 = vec![(*SYNTAX_STYLE, "ab")];
            let sections_2 = vec![(*NON_SYNTAX_HIGHLIGHTED_STYLE, "ab")];
            let superimposed = vec![(*NON_SYNTAX_HIGHLIGHTED_STYLE, Cow::Borrowed("ab"))];
            assert_eq!(
                superimpose_style_sections(&sections_1, &sections_2, true, SyntectStyle::default()),
                superimposed
            );
        }

        #[test]
        fn test_superimpose_style_sections_strips_trailing_newline_and_handles_utf8() {
            let sections_1 = vec![(*SYNTAX_STYLE, "バー\n")];
            let sections_2 = vec![
                (*SYNTAX_HIGHLIGHTED_STYLE, "バ"),
                (*NON_SYNTAX_HIGHLIGHTED_STYLE, "ー\n"),
            ];
            assert_eq!(
                superimpose_style_sections(&sections_1, &sections_2, true, SyntectStyle::default()),
                vec![
                    (*SUPERIMPOSED_STYLE, Cow::Borrowed("バ")),
                    (*NON_SYNTAX_HIGHLIGHTED_STYLE, Cow::Borrowed("ー")),
                ]
            );
        }

        #[test]
        #[should_panic(expected = "String mismatch encountered while superimposing style sections")]
        fn test_superimpose_style_sections_mismatch_panics() {
            let sections_1 = vec![(*SYNTAX_STYLE, "ab")];
            let sections_2 = vec![(*SYNTAX_HIGHLIGHTED_STYLE, "ac")];
            superimpose_style_sections(&sections_1, &sections_2, true, SyntectStyle::default());
        }

        #[test]
        fn test_superimpose() {
            let syntax_sections = vec![(*SYNTAX_STYLE, "ab")];
            let diff_sections = vec![
                (*SYNTAX_HIGHLIGHTED_STYLE, "a"),
                (*NON_SYNTAX_HIGHLIGHTED_STYLE, "b"),
            ];
            let superimposed: Vec<_> = superimpose(&syntax_sections, &diff_sections).collect();
            assert_eq!(
                superimposed,
                vec![
                    ((*SYNTAX_STYLE, *SYNTAX_HIGHLIGHTED_STYLE), "a"),
                    ((*SYNTAX_STYLE, *NON_SYNTAX_HIGHLIGHTED_STYLE), "b"),
                ]
            );
        }

        #[test]
        fn test_reusable_highlight_lines_matches_fresh_highlight_lines_across_resets() {
            let assets = crate::utils::bat::assets::load_highlighting_assets();
            let syntax_set = assets.get_syntax_set().unwrap();
            let theme = assets.get_theme("Monokai Extended");
            let rs_syntax = syntax_set.find_syntax_by_extension("rs").unwrap();
            let md_syntax = syntax_set.find_syntax_by_extension("md").unwrap();

            let mut reusable = super::super::ReusableHighlightLines::new(rs_syntax, theme);

            // Hunk 1: Rust with an unclosed block comment to verify reset() clears parse/highlight state.
            let rs_unclosed = ["let x = 1;\n", "/* unclosed comment\n", "still comment\n"];
            let mut fresh_rs = syntect::easy::HighlightLines::new(rs_syntax, theme);
            for line in rs_unclosed {
                assert_eq!(
                    reusable.highlight_line(line, syntax_set).unwrap(),
                    fresh_rs.highlight_line(line, syntax_set).unwrap()
                );
            }

            // Hunk 2: Reset to Markdown.
            reusable.reset(md_syntax);
            let mut fresh_md = syntect::easy::HighlightLines::new(md_syntax, theme);
            for line in ["# Heading\n", "Some `inline` text\n"] {
                assert_eq!(
                    reusable.highlight_line(line, syntax_set).unwrap(),
                    fresh_md.highlight_line(line, syntax_set).unwrap()
                );
            }

            // Hunk 3: Reset back to Rust; must not be stuck inside the block comment from Hunk 1.
            reusable.reset(rs_syntax);
            let mut fresh_rs_2 = syntect::easy::HighlightLines::new(rs_syntax, theme);
            for line in ["pub fn main() {\n", "    println!(\"hi\");\n", "}\n"] {
                assert_eq!(
                    reusable.highlight_line(line, syntax_set).unwrap(),
                    fresh_rs_2.highlight_line(line, syntax_set).unwrap()
                );
            }
        }
    }
}
