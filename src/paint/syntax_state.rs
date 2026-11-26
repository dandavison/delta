use std::ops::Range;

use lazy_static::lazy_static;
use syntect::easy::ScopeRangeIterator;
use syntect::highlighting::{
    HighlightIterator, HighlightState, Highlighter, Style as SyntectStyle,
};
use syntect::parsing::{ParseState, Scope, ScopeStack, ScopeStackOp, SyntaxReference};

use super::{LineSections, Painter};
use crate::ansi;
use crate::config::Config;
use crate::delta::State;
use crate::minusplus::{Minus, MinusPlusIndex, Plus};

/// Syntax parsing state for each side of a hunk.
///
/// Minus and plus lines continue from different states: a string or comment opened by a removed
/// line doesn't affect the added lines that follow it. Context lines advance both sides.
pub struct SyntaxState<'p> {
    highlighter: Option<Highlighter<'p>>,
    position: Position,
}

/// Where parsing is up to, which can be saved to paint several pairs of sides from the same point.
#[derive(Clone)]
pub struct Position {
    plus: SideState,
    // `None` while both sides are in the same state, so that context lines need only be parsed
    // once.
    minus: Option<SideState>,
}

#[derive(Clone)]
struct SideState {
    parser: ParseState,
    scopes: ScopeStack,
    // Built from `scopes` when needed, and dropped when lines are parsed without highlighting.
    highlight: Option<HighlightState>,
}

/// What kind of prose a line holds, so that only lines of the same kind form a paragraph.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProseKind {
    /// A comment, identified by its innermost comment scope.
    Comment(Scope),
    /// Text in a document format such as Markdown.
    Text,
}

/// A line consisting of prose, apart from comment markers and surrounding whitespace.
pub struct ProseLine {
    pub kind: ProseKind,
    pub body: Range<usize>,
    // Whether the line starts a new paragraph, as a list item does.
    pub starts_paragraph: bool,
}

impl<'p> SyntaxState<'p> {
    /// Start parsing from the beginning, highlighting if given a highlighter.
    pub fn new(syntax: &SyntaxReference, highlighter: Option<Highlighter<'p>>) -> Self {
        Self {
            highlighter,
            position: Position::new(syntax),
        }
    }

    /// Start parsing from the beginning of a hunk, keeping the highlighter.
    pub fn reset(&mut self, syntax: &SyntaxReference) {
        self.position = Position::new(syntax);
    }

    pub fn save(&self) -> Position {
        self.position.clone()
    }

    pub fn restore(&mut self, saved: &Position) {
        self.position.clone_from(saved);
    }

    /// Syntax-highlight lines that aren't part of a diff, such as grep results or a hunk header's
    /// code fragment.
    pub fn highlight_lines<'a>(
        &mut self,
        lines: &'a [(String, State)],
        config: &Config,
    ) -> Vec<LineSections<'a, SyntectStyle>> {
        if self.highlighter.is_none() || !any_highlighted(lines, config) {
            return lines
                .iter()
                .map(|(line, _)| unstyled(line, config))
                .collect();
        }
        lines
            .iter()
            .map(|(line, state)| self.context_line(line, state, config))
            .collect()
    }

    /// Parse consecutive minus or plus lines, finding which are prose if `find_prose`.
    pub fn side_lines<'a>(
        &mut self,
        side: MinusPlusIndex,
        lines: &'a [(String, State)],
        find_prose: bool,
        config: &Config,
    ) -> (Vec<LineSections<'a, SyntectStyle>>, Vec<Option<ProseLine>>) {
        let highlighter = self
            .highlighter
            .as_ref()
            .filter(|_| any_highlighted(lines, config));
        if lines.is_empty() || !should_parse(highlighter, config) {
            return lines
                .iter()
                .map(|(line, _)| (unstyled(line, config), None))
                .unzip();
        }
        let Position { plus, minus } = &mut self.position;
        // The highlight state is rebuilt from the scopes if the minus side gets highlighted.
        let minus = minus.get_or_insert_with(|| SideState {
            parser: plus.parser.clone(),
            scopes: plus.scopes.clone(),
            highlight: None,
        });
        let state = match side {
            Minus => minus,
            Plus => plus,
        };
        lines
            .iter()
            .map(|(line, _)| state.parse_line(line, highlighter, find_prose, config))
            .unzip()
    }

    /// Parse a context line, which both sides share.
    pub fn context_line<'a>(
        &mut self,
        line: &'a str,
        state: &State,
        config: &Config,
    ) -> LineSections<'a, SyntectStyle> {
        let highlighter = self
            .highlighter
            .as_ref()
            .filter(|_| Painter::should_compute_syntax_highlighting(state, config));
        if !should_parse(highlighter, config) {
            return unstyled(line, config);
        }
        let Position { plus, minus } = &mut self.position;
        let (sections, _) = plus.parse_line(line, highlighter, false, config);
        if let Some(side) = minus {
            // Only the plus side is painted.
            side.parse_line(line, None, false, config);
            // Sides that reach the same state stay in step without parsing lines twice.
            if side.parser == plus.parser && side.scopes == plus.scopes {
                *minus = None;
            }
        }
        sections
    }
}

impl Position {
    fn new(syntax: &SyntaxReference) -> Self {
        Self {
            plus: SideState {
                parser: ParseState::new(syntax),
                scopes: ScopeStack::new(),
                highlight: None,
            },
            minus: None,
        }
    }
}

impl SideState {
    /// Parse a line, highlighting it if given a highlighter.
    fn parse_line<'a>(
        &mut self,
        line: &'a str,
        highlighter: Option<&Highlighter>,
        find_prose: bool,
        config: &Config,
    ) -> (LineSections<'a, SyntectStyle>, Option<ProseLine>) {
        // Fast but simple length comparison. Overcounts non-printable ansi characters or wider
        // UTF-8, but `truncate_str_short` corrects that.
        let (with_syntax, plain) =
            if line.len() < config.max_syntax_length || config.max_syntax_length == 0 {
                (line, "")
            } else {
                // Re-split to get references into `line` with correct lifetimes.
                // SAFETY: slicing the string is safe because `truncate_str_short` always returns a
                // prefix of the input and only cuts at grapheme borders.
                //
                // Note: only parsing part of a line may result in wrong highlighting until the
                // state is reset in the next hunk. Also, as lines are no longer newline
                // terminated they might not be highlighted correctly.
                line.split_at(ansi::truncate_str_short(line, config.max_syntax_length).len())
            };
        let Self {
            parser,
            scopes,
            highlight,
        } = self;
        let Ok(ops) = parser.parse_line(with_syntax, &config.syntax_set) else {
            return (unstyled(line, config), None);
        };
        let mut sections = match highlighter {
            Some(highlighter) => {
                // Highlighting starts from the scopes before this line.
                let state = highlight
                    .get_or_insert_with(|| HighlightState::new(highlighter, scopes.clone()));
                HighlightIterator::new(state, &ops, with_syntax, highlighter).collect()
            }
            None => {
                *highlight = None;
                Vec::new()
            }
        };
        let prose = prose_line(scopes, &ops, with_syntax, find_prose && plain.is_empty());
        if sections.is_empty() {
            return (unstyled(line, config), prose);
        }
        if !plain.is_empty() {
            sections.push((config.null_syntect_style, plain));
        }
        (sections, prose)
    }
}

// Skipping lines leaves the state behind, which only matters for finding prose.
fn should_parse(highlighter: Option<&Highlighter>, config: &Config) -> bool {
    config.prose_reflow || highlighter.is_some()
}

fn any_highlighted(lines: &[(String, State)], config: &Config) -> bool {
    lines
        .iter()
        .any(|(_, state)| Painter::should_compute_syntax_highlighting(state, config))
}

fn unstyled<'a>(line: &'a str, config: &Config) -> LineSections<'a, SyntectStyle> {
    vec![(config.null_syntect_style, line)]
}

lazy_static! {
    static ref COMMENT: Scope = Scope::new("comment").unwrap();
    static ref BLOCK_COMMENT: Scope = Scope::new("comment.block").unwrap();
    static ref TEXT: Scope = Scope::new("text").unwrap();
    static ref COMMENT_MARKER: Scope = Scope::new("punctuation.definition.comment").unwrap();
    static ref LIST_MARKER: Scope = Scope::new("punctuation.definition.list_item").unwrap();
    // Parts of text documents that aren't prose.
    static ref NOT_TEXT: Vec<Scope> = [
        "source",
        "meta.tag",
        "meta.code-fence",
        "markup.raw.block",
        "markup.raw.code-fence",
        "markup.heading",
    ]
    .iter()
    .map(|scope| Scope::new(scope).unwrap())
    .collect();
}

/// Apply a line's parse to `scopes`, and if `find_prose`, find whether the line is prose: either
/// only comment, or text in a document format such as Markdown.
fn prose_line(
    scopes: &mut ScopeStack,
    ops: &[(usize, ScopeStackOp)],
    line: &str,
    find_prose: bool,
) -> Option<ProseLine> {
    let mut is_prose = find_prose;
    let mut kind = None;
    let mut body: Option<Range<usize>> = None;
    let mut starts_paragraph = false;
    for (range, op) in ScopeRangeIterator::new(ops, line) {
        // Keep applying the parse after the line is found not to be prose. An invalid op leaves
        // the stack as it was, like the highlighter's.
        if scopes.apply(op).is_err() {
            is_prose = false;
        }
        let text = &line[range.clone()];
        if !is_prose || text.trim().is_empty() {
            continue;
        }
        let Some((region_kind, marker)) = classify_region(scopes.as_slice()) else {
            is_prose = false;
            continue;
        };
        if *kind.get_or_insert(region_kind) != region_kind {
            is_prose = false;
        } else if !marker {
            let start = range.start + text.len() - text.trim_start().len();
            let end = range.start + text.trim_end().len();
            body = Some(body.map_or(start, |body| body.start)..end);
        } else if region_kind == ProseKind::Text {
            // A list item.
            starts_paragraph = true;
        }
    }
    let (kind, mut body) = (kind.filter(|_| is_prose)?, body?);
    // The leading `*` that decorates the lines of a block comment isn't always a marker scope.
    if matches!(kind, ProseKind::Comment(scope) if BLOCK_COMMENT.is_prefix_of(scope)) {
        if let Some(rest) = line[body.clone()].strip_prefix('*') {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                body.start = body.end - rest.trim_start().len();
            }
        }
    }
    (!body.is_empty()).then_some(ProseLine {
        kind,
        body,
        starts_paragraph,
    })
}

/// The kind of prose a region of text with the given scopes is, if any, and whether it is a
/// marker that delimits the prose rather than being part of it.
fn classify_region(stack: &[Scope]) -> Option<(ProseKind, bool)> {
    let has = |scope: &Scope| stack.iter().any(|s| scope.is_prefix_of(*s));
    if let Some(&comment) = stack.iter().rev().find(|s| COMMENT.is_prefix_of(**s)) {
        Some((ProseKind::Comment(comment), has(&COMMENT_MARKER)))
    } else if stack.first().is_some_and(|root| TEXT.is_prefix_of(*root))
        && !NOT_TEXT.iter().any(has)
    {
        Some((ProseKind::Text, has(&LIST_MARKER)))
    } else {
        None
    }
}
