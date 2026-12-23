use std::cmp::Ordering;
use std::collections::HashMap;

use regex::Regex;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::align;
use crate::minusplus::MinusPlus;

struct TokenizedLine<'a> {
    tokens: Vec<&'a str>,
    ids: Vec<u32>,
    ascii_printable: bool,
    trim_width: u32,
    nonws_width_sum: u32,
    nonws_sorted_ids: Vec<u32>,
}

fn tokenize_and_intern<'a>(
    line: &'a str,
    regex: &Regex,
    interner: &mut HashMap<&'a str, u32>,
    token_widths: &mut Vec<u32>,
) -> TokenizedLine<'a> {
    let tokens = tokenize(line, regex);
    let ascii_printable = line
        .bytes()
        .all(|b| (0x20..=0x7e).contains(&b) || matches!(b, b'\t' | b'\n' | b'\r'));
    let trim_width = if ascii_printable {
        line.trim()
            .bytes()
            .filter(|&b| (0x20..=0x7e).contains(&b))
            .count() as u32
    } else {
        0
    };

    let mut ids = Vec::with_capacity(tokens.len());
    let mut nonws_sorted_ids = if ascii_printable {
        Vec::with_capacity(tokens.len())
    } else {
        Vec::new()
    };
    let mut nonws_width_sum = 0u32;

    for &tok in &tokens {
        let id = *interner.entry(tok).or_insert_with(|| {
            let next_id = token_widths.len() as u32;
            let w = if !tok.is_empty() && tok.bytes().all(|b| (0x21..=0x7e).contains(&b)) {
                tok.len() as u32
            } else {
                0
            };
            token_widths.push(w);
            next_id
        });
        ids.push(id);
        if ascii_printable {
            let w = token_widths[id as usize];
            if w > 0 {
                nonws_sorted_ids.push(id);
                nonws_width_sum += w;
            }
        }
    }
    nonws_sorted_ids.sort_unstable();

    TokenizedLine {
        tokens,
        ids,
        ascii_printable,
        trim_width,
        nonws_width_sum,
        nonws_sorted_ids,
    }
}

/// Returns true only when it is mathematically impossible for `a` and `b` to
/// have edit distance `<= threshold`.
#[inline]
fn exceeds_distance_lower_bound(
    a: &TokenizedLine<'_>,
    b: &TokenizedLine<'_>,
    token_widths: &[u32],
    threshold: f64,
) -> bool {
    if !a.ascii_printable || !b.ascii_printable || threshold >= 1.0 {
        return false;
    }
    let max_denom = a.trim_width + b.trim_width;
    if max_denom == 0 {
        return false;
    }
    let mut shared_w = 0u32;
    let (mut ia, mut ib) = (0, 0);
    let a_ids = &a.nonws_sorted_ids;
    let b_ids = &b.nonws_sorted_ids;
    while ia < a_ids.len() && ib < b_ids.len() {
        match a_ids[ia].cmp(&b_ids[ib]) {
            Ordering::Equal => {
                shared_w += token_widths[a_ids[ia] as usize];
                ia += 1;
                ib += 1;
            }
            Ordering::Less => ia += 1,
            Ordering::Greater => ib += 1,
        }
    }
    let min_unmatched = (a.nonws_width_sum - shared_w) + (b.nonws_width_sum - shared_w);
    (min_unmatched as f64) > threshold * (max_denom as f64) + 1e-9
}

/// Infer the edit operations responsible for the differences between a collection of old and new
/// lines. A "line" is a string. An annotated line is a Vec of (op, &str) pairs, where the &str
/// slices are slices of the line, and their concatenation equals the line. Return the input minus
/// and plus lines, in annotated form.
///
/// Also return a specification of the inferred alignment of minus and plus lines: a paired minus
/// and plus line is represented in this alignment specification as
/// (Some(minus_line_index),Some(plus_line_index)), whereas an unpaired minus line is
/// (Some(minus_line_index), None).
///
/// `noop_deletions[i]` is the appropriate deletion operation tag to be used for `minus_lines[i]`;
/// `noop_deletions` is guaranteed to be the same length as `minus_lines`. The equivalent statements
/// hold for `plus_insertions` and `plus_lines`.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
pub fn infer_edits<'a, EditOperation>(
    minus_lines: Vec<&'a str>,
    plus_lines: Vec<&'a str>,
    noop_deletions: Vec<EditOperation>,
    deletion: EditOperation,
    noop_insertions: Vec<EditOperation>,
    insertion: EditOperation,
    tokenization_regex: &Regex,
    max_line_distance: f64,
    max_line_distance_for_naively_paired_lines: f64,
) -> (
    Vec<Vec<(EditOperation, &'a str)>>,  // annotated minus lines
    Vec<Vec<(EditOperation, &'a str)>>,  // annotated plus lines
    Vec<(Option<usize>, Option<usize>)>, // line alignment
)
where
    EditOperation: Copy + PartialEq + std::fmt::Debug,
{
    let mut annotated_minus_lines =
        Vec::<Vec<(EditOperation, &str)>>::with_capacity(minus_lines.len());
    let mut annotated_plus_lines =
        Vec::<Vec<(EditOperation, &str)>>::with_capacity(plus_lines.len());
    let mut line_alignment =
        Vec::<(Option<usize>, Option<usize>)>::with_capacity(minus_lines.len() + plus_lines.len());

    let mut plus_index = 0; // plus lines emitted so far
    let threshold = if minus_lines.len() == plus_lines.len() {
        max_line_distance.max(max_line_distance_for_naively_paired_lines)
    } else {
        max_line_distance
    };

    let mut interner: HashMap<&'a str, u32> = HashMap::new();
    let mut token_widths: Vec<u32> = Vec::new();
    let mut tokenized_plus: Vec<Option<TokenizedLine<'a>>> =
        (0..plus_lines.len()).map(|_| None).collect();
    let mut workspace = align::AlignWorkspace::new();

    'minus_lines_loop: for (minus_index, minus_line) in minus_lines.iter().enumerate() {
        if plus_index >= plus_lines.len() {
            annotated_minus_lines.push(vec![(noop_deletions[minus_index], minus_line)]);
            line_alignment.push((Some(minus_index), None));
            continue;
        }
        let minus_tok = tokenize_and_intern(
            minus_line,
            tokenization_regex,
            &mut interner,
            &mut token_widths,
        );
        let mut considered = 0; // plus lines considered so far as match for minus_line
        for (rel_idx, plus_line) in plus_lines[plus_index..].iter().enumerate() {
            let abs_plus_idx = plus_index + rel_idx;
            let plus_tok = tokenized_plus[abs_plus_idx].get_or_insert_with(|| {
                tokenize_and_intern(
                    plus_line,
                    tokenization_regex,
                    &mut interner,
                    &mut token_widths,
                )
            });

            if exceeds_distance_lower_bound(&minus_tok, plus_tok, &token_widths, threshold) {
                considered += 1;
                continue;
            }

            let coalesced_ops = workspace.coalesced_operations_bounded(
                &minus_tok.ids,
                &plus_tok.ids,
                minus_tok.ids[0],
                align::MAX_TABLE_CELLS,
            );
            let (annotated_minus_line, annotated_plus_line, distance) = annotate(
                coalesced_ops,
                &minus_tok.tokens,
                &plus_tok.tokens,
                noop_deletions[minus_index],
                deletion,
                noop_insertions[plus_index],
                insertion,
                minus_line,
                plus_line,
            );
            if distance <= threshold {
                // minus_line and plus_line are inferred to be a homologous pair.

                // Emit as unpaired the plus lines already considered and rejected
                for plus_line in &plus_lines[plus_index..(plus_index + considered)] {
                    annotated_plus_lines.push(vec![(noop_insertions[plus_index], plus_line)]);
                    line_alignment.push((None, Some(plus_index)));
                    plus_index += 1;
                }
                annotated_minus_lines.push(annotated_minus_line);
                annotated_plus_lines.push(annotated_plus_line);
                line_alignment.push((Some(minus_index), Some(plus_index)));
                plus_index += 1;

                // Greedy: move on to the next minus line.
                continue 'minus_lines_loop;
            } else {
                considered += 1;
            }
        }
        // No homolog was found for minus i; emit as unpaired.
        annotated_minus_lines.push(vec![(noop_deletions[minus_index], minus_line)]);
        line_alignment.push((Some(minus_index), None));
    }
    // Emit any remaining plus lines
    for plus_line in &plus_lines[plus_index..] {
        if let Some(content) = get_contents_before_trailing_whitespace(plus_line) {
            annotated_plus_lines.push(vec![
                (noop_insertions[plus_index], content),
                (noop_insertions[plus_index], &plus_line[content.len()..]),
            ]);
        } else {
            annotated_plus_lines.push(vec![(noop_insertions[plus_index], plus_line)]);
        }
        line_alignment.push((None, Some(plus_index)));
        plus_index += 1;
    }

    if let Some(reflowed) = realign_rewrapped_lines(
        &minus_lines,
        &plus_lines,
        &noop_deletions,
        deletion,
        &noop_insertions,
        insertion,
        tokenization_regex,
        max_line_distance,
        &annotated_minus_lines,
        &annotated_plus_lines,
    ) {
        return reflowed;
    }

    (annotated_minus_lines, annotated_plus_lines, line_alignment)
}

// Return `None` if there is no trailing whitespace.
// Return `Some(content)` where content is trimmed if there was some trailing whitespace
fn get_contents_before_trailing_whitespace(line: &str) -> Option<&str> {
    let content = line.trim_end();
    // if line has a trailing newline, do not consider it as a 'trailing whitespace'
    if !content.is_empty() && content != line.trim_end_matches('\n') {
        Some(content)
    } else {
        None
    }
}

// Return boolean arrays indicating whether each line has a homolog (is "paired").
pub fn make_lines_have_homolog(
    line_alignment: &[(Option<usize>, Option<usize>)],
) -> MinusPlus<Vec<bool>> {
    MinusPlus::new(
        line_alignment
            .iter()
            .filter(|(m, _)| m.is_some())
            .map(|(_, p)| p.is_some())
            .collect(),
        line_alignment
            .iter()
            .filter(|(_, p)| p.is_some())
            .map(|(m, _)| m.is_some())
            .collect(),
    )
}

#[inline]
fn push_graphemes<'a>(tokens: &mut Vec<&'a str>, seg: &'a str) {
    if seg.is_ascii() && !seg.as_bytes().contains(&b'\r') {
        for i in 0..seg.len() {
            tokens.push(&seg[i..i + 1]);
        }
    } else {
        for t in seg.graphemes(true) {
            tokens.push(t);
        }
    }
}

/// Split line into tokens for alignment. The alignment algorithm aligns sequences of substrings;
/// not individual characters.
fn tokenize<'a>(line: &'a str, regex: &Regex) -> Vec<&'a str> {
    // Starting with "", see comment in Alignment::new(). Historical note: Replacing the '+/-'
    // prefix with a space implicitly generated this.
    let mut tokens = Vec::with_capacity(line.len().min(64) + 2);
    tokens.push("");
    let mut offset = 0;
    for m in regex.find_iter(line) {
        if offset == 0 && m.start() > 0 {
            tokens.push("");
        }
        // Align separating text as multiple single-character tokens.
        push_graphemes(&mut tokens, &line[offset..m.start()]);
        tokens.push(&line[m.start()..m.end()]);
        offset = m.end();
    }
    if offset < line.len() {
        if offset == 0 {
            tokens.push("");
        }
        push_graphemes(&mut tokens, &line[offset..line.len()]);
    }
    tokens
}

/// Use alignment to "annotate" minus and plus lines. An "annotated" line is a sequence of
/// (a: Annotation, s: &str) pairs, where the &strs reference the memory
/// of the original line and their concatenation equals the line.
// This function doesn't return "coalesced" annotations: i.e. they're often are runs of consecutive
// occurrences of the same operation. Since it is returning &strs pointing into the memory of the
// original line, it's not possible to coalesce them in this function.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn annotate<'a, Annotation>(
    coalesced_ops: &[(align::Operation, usize)],
    x_tokens: &[&'a str],
    y_tokens: &[&'a str],
    noop_deletion: Annotation,
    deletion: Annotation,
    noop_insertion: Annotation,
    insertion: Annotation,
    minus_line: &'a str,
    plus_line: &'a str,
) -> (Vec<(Annotation, &'a str)>, Vec<(Annotation, &'a str)>, f64)
where
    Annotation: Copy + PartialEq + std::fmt::Debug,
{
    let mut annotated_minus_line = Vec::new();
    let mut annotated_plus_line = Vec::new();

    let (mut x_offset, mut y_offset) = (0, 0);
    let (mut minus_line_offset, mut plus_line_offset) = (0, 0);
    let (mut d_numer, mut d_denom) = (0, 0);

    // Note that the inputs to align::Alignment are not the original strings themselves, but
    // sequences of substrings derived from the tokenization process. We have just applied
    // run_length_encoding to "coalesce" runs of the same edit operation into a single
    // operation. We now need to form a &str, pointing into the memory of the original line,
    // identifying a "section" which is the concatenation of the substrings involved in this
    // coalesced operation. That's what the following closures do. Note that they must be called
    // once only since they advance offset pointers.
    let get_section = |n: usize,
                       line_offset: &mut usize,
                       substrings_offset: &mut usize,
                       substrings: &[&str],
                       line: &'a str| {
        let section_length = substrings[*substrings_offset..*substrings_offset + n]
            .iter()
            .fold(0, |n, s| n + s.len());
        let old_offset = *line_offset;
        *line_offset += section_length;
        *substrings_offset += n;
        &line[old_offset..*line_offset]
    };
    let mut minus_section = |n: usize, offset: &mut usize| {
        get_section(n, &mut minus_line_offset, offset, x_tokens, minus_line)
    };
    let mut plus_section = |n: usize, offset: &mut usize| {
        get_section(n, &mut plus_line_offset, offset, y_tokens, plus_line)
    };
    let distance_contribution = |section: &str| UnicodeWidthStr::width(section.trim());

    let (mut minus_op_prev, mut plus_op_prev) = (noop_deletion, noop_insertion);
    for &(op, n) in coalesced_ops {
        match op {
            align::Operation::Deletion => {
                let minus_section = minus_section(n, &mut x_offset);
                let n_d = distance_contribution(minus_section);
                d_denom += n_d;
                d_numer += n_d;
                annotated_minus_line.push((deletion, minus_section));
                minus_op_prev = deletion;
            }
            align::Operation::NoOp => {
                let minus_section = minus_section(n, &mut x_offset);
                let n_d = distance_contribution(minus_section);
                d_denom += 2 * n_d;
                let is_space = minus_section.trim().is_empty();
                let coalesce_space_with_previous = is_space
                    && ((minus_op_prev == deletion
                        && plus_op_prev == insertion
                        && (x_offset < x_tokens.len() - 1 || y_offset < y_tokens.len() - 1))
                        || (minus_op_prev == noop_deletion && plus_op_prev == noop_insertion));
                annotated_minus_line.push((
                    if coalesce_space_with_previous {
                        minus_op_prev
                    } else {
                        noop_deletion
                    },
                    minus_section,
                ));
                let op = if coalesce_space_with_previous {
                    plus_op_prev
                } else {
                    noop_insertion
                };
                let plus_section = plus_section(n, &mut y_offset);
                if let Some(non_whitespace) = get_contents_before_trailing_whitespace(plus_section)
                {
                    annotated_plus_line.push((op, non_whitespace));
                    annotated_plus_line.push((op, &plus_section[non_whitespace.len()..]));
                } else {
                    annotated_plus_line.push((op, plus_section));
                }
                minus_op_prev = noop_deletion;
                plus_op_prev = noop_insertion;
            }
            align::Operation::Insertion => {
                let plus_section = plus_section(n, &mut y_offset);
                let n_d = distance_contribution(plus_section);
                d_denom += n_d;
                d_numer += n_d;
                annotated_plus_line.push((insertion, plus_section));
                plus_op_prev = insertion;
            }
        }
    }
    (
        annotated_minus_line,
        annotated_plus_line,
        compute_distance(d_numer as f64, d_denom as f64),
    )
}

fn compute_distance(d_numer: f64, d_denom: f64) -> f64 {
    if d_denom > 0.0 {
        d_numer / d_denom
    } else {
        0.0
    }
}

struct SectionRun {
    operation: align::Operation,
    start: usize,
    end: usize,
}

/// Line pairing emphasizes words that only moved across a rewrap, and it paints a
/// rewritten line flat when that pair is farther apart than `max_line_distance`.
/// When the block is still one homologous text, align it as a single word sequence
/// and project the edits back onto the original lines.
#[allow(clippy::too_many_arguments)]
fn realign_rewrapped_lines<'a, EditOperation>(
    minus_lines: &[&'a str],
    plus_lines: &[&'a str],
    noop_deletions: &[EditOperation],
    deletion: EditOperation,
    noop_insertions: &[EditOperation],
    insertion: EditOperation,
    tokenization_regex: &Regex,
    max_line_distance: f64,
    paired_minus: &[Vec<(EditOperation, &'a str)>],
    paired_plus: &[Vec<(EditOperation, &'a str)>],
) -> Option<(
    Vec<Vec<(EditOperation, &'a str)>>,
    Vec<Vec<(EditOperation, &'a str)>>,
    Vec<(Option<usize>, Option<usize>)>,
)>
where
    EditOperation: Copy + PartialEq,
{
    if minus_lines.is_empty() || plus_lines.is_empty() || minus_lines.len() + plus_lines.len() < 3 {
        return None;
    }
    if !flat_lines_share_prefix(
        minus_lines,
        paired_minus,
        plus_lines,
        paired_plus,
        deletion,
        insertion,
        tokenization_regex,
    ) {
        return None;
    }

    let (joined_minus, minus_spans) = join_lines(minus_lines);
    let (joined_plus, plus_spans) = join_lines(plus_lines);
    let x = normalize_line_breaks(&tokenize(&joined_minus, tokenization_regex));
    let y = normalize_line_breaks(&tokenize(&joined_plus, tokenization_regex));
    if (x.len() + 1).saturating_mul(y.len() + 1) > align::MAX_TABLE_CELLS {
        return None;
    }
    let operations = align::coalesced_operations(&x, &y, align::MAX_TABLE_CELLS);
    if alignment_distance(&operations, &x, &y) > max_line_distance {
        return None;
    }
    let (mut minus_runs, mut plus_runs) =
        project_operations(&operations, &x, &y, &minus_spans, &plus_spans)?;
    let annotated_minus = runs_to_annotations(
        minus_lines,
        &mut minus_runs,
        align::Operation::Deletion,
        deletion,
        noop_deletions,
    )?;
    let annotated_plus = runs_to_annotations(
        plus_lines,
        &mut plus_runs,
        align::Operation::Insertion,
        insertion,
        noop_insertions,
    )?;
    Some((
        annotated_minus,
        annotated_plus,
        zip_line_alignment(minus_lines.len(), plus_lines.len()),
    ))
}

fn flat_lines_share_prefix<EditOperation>(
    lines: &[&str],
    annotated: &[Vec<(EditOperation, &str)>],
    other_lines: &[&str],
    other_annotated: &[Vec<(EditOperation, &str)>],
    deletion: EditOperation,
    insertion: EditOperation,
    tokenization_regex: &Regex,
) -> bool
where
    EditOperation: Copy + PartialEq,
{
    lines.iter().zip(annotated).any(|(line, sections)| {
        if !is_flat(sections, deletion, insertion) {
            return false;
        }
        let words = word_vec(line, tokenization_regex);
        if words.len() < 2 {
            return false;
        }
        let prefix = &words[..2];
        other_lines
            .iter()
            .zip(other_annotated)
            .any(|(other, other_sections)| {
                if !is_flat(other_sections, deletion, insertion) {
                    return false;
                }
                let other_words = word_vec(other, tokenization_regex);
                other_words.len() >= 2 && other_words[..2] == *prefix
            })
    })
}

fn is_flat<EditOperation>(
    sections: &[(EditOperation, &str)],
    deletion: EditOperation,
    insertion: EditOperation,
) -> bool
where
    EditOperation: Copy + PartialEq,
{
    sections
        .iter()
        .all(|(op, _)| *op != deletion && *op != insertion)
}

fn word_vec<'a>(line: &'a str, tokenization_regex: &Regex) -> Vec<&'a str> {
    tokenization_regex
        .find_iter(line)
        .map(|m| m.as_str())
        .collect()
}

/// Join lines the way a rewrap does: a trailing newline already is the break, otherwise
/// a space stands in for the line break. Spans are byte ranges of each line in `joined`.
fn join_lines(lines: &[&str]) -> (String, Vec<(usize, usize)>) {
    let mut joined = String::new();
    let mut spans = Vec::with_capacity(lines.len());
    for (i, line) in lines.iter().enumerate() {
        if i > 0 && !lines[i - 1].ends_with('\n') {
            joined.push(' ');
        }
        let start = joined.len();
        joined.push_str(line);
        spans.push((start, joined.len()));
    }
    (joined, spans)
}

fn normalize_line_breaks<'a>(tokens: &[&'a str]) -> Vec<&'a str> {
    tokens
        .iter()
        .map(|token| if *token == "\n" { " " } else { *token })
        .collect()
}

fn alignment_distance(operations: &[(align::Operation, usize)], x: &[&str], y: &[&str]) -> f64 {
    let mut x_i = 0;
    let mut y_i = 0;
    let mut numer = 0usize;
    let mut denom = 0usize;
    for (op, n) in operations {
        match op {
            align::Operation::Deletion => {
                let width = section_width(&x[x_i..x_i + n]);
                numer += width;
                denom += width;
                x_i += n;
            }
            align::Operation::Insertion => {
                let width = section_width(&y[y_i..y_i + n]);
                numer += width;
                denom += width;
                y_i += n;
            }
            align::Operation::NoOp => {
                let width = section_width(&x[x_i..x_i + n]);
                denom += 2 * width;
                x_i += n;
                y_i += n;
            }
        }
    }
    compute_distance(numer as f64, denom as f64)
}

fn section_width(tokens: &[&str]) -> usize {
    let text: String = tokens.iter().copied().collect();
    UnicodeWidthStr::width(text.trim())
}

fn project_operations(
    operations: &[(align::Operation, usize)],
    x: &[&str],
    y: &[&str],
    minus_spans: &[(usize, usize)],
    plus_spans: &[(usize, usize)],
) -> Option<(Vec<Vec<SectionRun>>, Vec<Vec<SectionRun>>)> {
    let x_offsets = token_offsets(x);
    let y_offsets = token_offsets(y);
    let mut minus_runs = std::iter::repeat_with(Vec::new)
        .take(minus_spans.len())
        .collect::<Vec<_>>();
    let mut plus_runs = std::iter::repeat_with(Vec::new)
        .take(plus_spans.len())
        .collect::<Vec<_>>();
    let mut x_i = 0;
    let mut y_i = 0;
    for (op, n) in operations {
        match op {
            align::Operation::Deletion => {
                push_tokens(&mut minus_runs, x, &x_offsets, x_i, *n, minus_spans, *op)?;
                x_i += n;
            }
            align::Operation::Insertion => {
                push_tokens(&mut plus_runs, y, &y_offsets, y_i, *n, plus_spans, *op)?;
                y_i += n;
            }
            align::Operation::NoOp => {
                push_tokens(&mut minus_runs, x, &x_offsets, x_i, *n, minus_spans, *op)?;
                push_tokens(&mut plus_runs, y, &y_offsets, y_i, *n, plus_spans, *op)?;
                x_i += n;
                y_i += n;
            }
        }
    }
    Some((minus_runs, plus_runs))
}

fn token_offsets(tokens: &[&str]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(tokens.len());
    let mut byte = 0;
    for token in tokens {
        offsets.push(byte);
        byte += token.len();
    }
    offsets
}

fn push_tokens(
    runs: &mut [Vec<SectionRun>],
    tokens: &[&str],
    offsets: &[usize],
    start: usize,
    n: usize,
    spans: &[(usize, usize)],
    operation: align::Operation,
) -> Option<()> {
    if start + n > tokens.len() {
        return None;
    }
    for index in start..start + n {
        let token = tokens[index];
        if token.is_empty() {
            continue;
        }
        let offset = offsets[index];
        let span = spans.iter().position(|(span_start, span_end)| {
            offset >= *span_start && offset + token.len() <= *span_end
        })?;
        let (span_start, _) = spans[span];
        push_run(
            &mut runs[span],
            operation,
            offset - span_start,
            offset - span_start + token.len(),
        );
    }
    Some(())
}

fn push_run(runs: &mut Vec<SectionRun>, operation: align::Operation, start: usize, end: usize) {
    if start == end {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.operation == operation && last.end == start {
            last.end = end;
            return;
        }
    }
    runs.push(SectionRun {
        operation,
        start,
        end,
    });
}

fn runs_to_annotations<'a, EditOperation>(
    lines: &[&'a str],
    runs: &mut [Vec<SectionRun>],
    edit_operation: align::Operation,
    edit: EditOperation,
    noops: &[EditOperation],
) -> Option<Vec<Vec<(EditOperation, &'a str)>>>
where
    EditOperation: Copy,
{
    if lines.len() != runs.len() || lines.len() != noops.len() {
        return None;
    }
    let mut annotated = Vec::with_capacity(lines.len());
    for (line_index, line) in lines.iter().enumerate() {
        if !runs_cover(&runs[line_index], line.len()) {
            return None;
        }
        coalesce_whitespace_between_edits(&mut runs[line_index], line, edit_operation);
        let line_runs = &runs[line_index];
        if line_runs.is_empty() {
            annotated.push(vec![(noops[line_index], *line)]);
            continue;
        }
        let mut sections = Vec::with_capacity(line_runs.len());
        for run in line_runs {
            let op = match run.operation {
                align::Operation::NoOp => noops[line_index],
                operation if operation == edit_operation => edit,
                align::Operation::Deletion | align::Operation::Insertion => return None,
            };
            sections.push((op, &line[run.start..run.end]));
        }
        annotated.push(sections);
    }
    Some(annotated)
}

fn coalesce_whitespace_between_edits(
    runs: &mut Vec<SectionRun>,
    line: &str,
    edit_operation: align::Operation,
) {
    let mut index = 1;
    while index + 1 < runs.len() {
        let whitespace = runs[index].operation == align::Operation::NoOp
            && line[runs[index].start..runs[index].end].trim().is_empty();
        let between_edits = runs[index - 1].operation == edit_operation
            && runs[index + 1].operation == edit_operation;
        if whitespace && between_edits {
            runs[index].operation = edit_operation;
        }
        index += 1;
    }
    let mut merged: Vec<SectionRun> = Vec::with_capacity(runs.len());
    for run in runs.drain(..) {
        if let Some(last) = merged.last_mut() {
            if last.operation == run.operation && last.end == run.start {
                last.end = run.end;
                continue;
            }
        }
        merged.push(run);
    }
    *runs = merged;
}

fn runs_cover(runs: &[SectionRun], line_len: usize) -> bool {
    if line_len == 0 {
        return runs.is_empty();
    }
    let mut pos = 0;
    for run in runs {
        if run.start != pos {
            return false;
        }
        pos = run.end;
    }
    pos == line_len
}

fn zip_line_alignment(minus_len: usize, plus_len: usize) -> Vec<(Option<usize>, Option<usize>)> {
    let mut alignment = Vec::with_capacity(minus_len.max(plus_len));
    let paired = minus_len.min(plus_len);
    for i in 0..paired {
        alignment.push((Some(i), Some(i)));
    }
    if minus_len > plus_len {
        for i in paired..minus_len {
            alignment.push((Some(i), None));
        }
    } else {
        for i in paired..plus_len {
            alignment.push((None, Some(i)));
        }
    }
    alignment
}

#[cfg(test)]
mod tests {
    use super::*;
    use itertools::Itertools;
    use lazy_static::lazy_static;
    use unicode_segmentation::UnicodeSegmentation;

    lazy_static! {
        static ref DEFAULT_TOKENIZATION_REGEXP: Regex = Regex::new(r#"\w+"#).unwrap();
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum EditOperation {
        MinusNoop,
        PlusNoop,
        Deletion,
        Insertion,
    }

    type Annotation<'a> = (EditOperation, &'a str);
    type AnnotatedLine<'a> = Vec<Annotation<'a>>;
    type AnnotatedLines<'a> = Vec<AnnotatedLine<'a>>;
    type Edits<'a> = (AnnotatedLines<'a>, AnnotatedLines<'a>);

    use EditOperation::*;

    #[test]
    fn test_tokenize_0() {
        assert_tokenize("", &[]);
        assert_tokenize(";", &["", ";"]);
        assert_tokenize(";;", &["", ";", ";"]);
        assert_tokenize(";;a", &["", ";", ";", "a"]);
        assert_tokenize(";;ab", &["", ";", ";", "ab"]);
        assert_tokenize(";;ab;", &["", ";", ";", "ab", ";"]);
        assert_tokenize(";;ab;;", &["", ";", ";", "ab", ";", ";"]);
    }

    #[test]
    fn test_tokenize_1() {
        assert_tokenize("aaa bbb", &["aaa", " ", "bbb"])
    }

    #[test]
    fn test_tokenize_2() {
        assert_tokenize(
            "fn coalesce_edits<'a, EditOperation>(",
            &[
                "fn",
                " ",
                "coalesce_edits",
                "<",
                "'",
                "a",
                ",",
                " ",
                "EditOperation",
                ">",
                "(",
            ],
        );
    }

    #[test]
    fn test_tokenize_3() {
        assert_tokenize(
            "fn coalesce_edits<'a, 'b, EditOperation>(",
            &[
                "fn",
                " ",
                "coalesce_edits",
                "<",
                "'",
                "a",
                ",",
                " ",
                "'",
                "b",
                ",",
                " ",
                "EditOperation",
                ">",
                "(",
            ],
        );
    }

    #[test]
    fn test_tokenize_4() {
        assert_tokenize(
            "annotated_plus_lines.push(vec![(noop_insertion, plus_line)]);",
            &[
                "annotated_plus_lines",
                ".",
                "push",
                "(",
                "vec",
                "!",
                "[",
                "(",
                "noop_insertion",
                ",",
                " ",
                "plus_line",
                ")",
                "]",
                ")",
                ";",
            ],
        );
    }

    #[test]
    fn test_tokenize_5() {
        assert_tokenize(
            "         let col = Color::from_str(s).unwrap_or_else(|_| die());",
            &[
                "",
                " ",
                " ",
                " ",
                " ",
                " ",
                " ",
                " ",
                " ",
                " ",
                "let",
                " ",
                "col",
                " ",
                "=",
                " ",
                "Color",
                ":",
                ":",
                "from_str",
                "(",
                "s",
                ")",
                ".",
                "unwrap_or_else",
                "(",
                "|",
                "_",
                "|",
                " ",
                "die",
                "(",
                ")",
                ")",
                ";",
            ],
        )
    }

    #[test]
    fn test_tokenize_6() {
        assert_tokenize(
            "         (minus_file, plus_file) => format!(\"renamed: {} ⟶  {}\", minus_file, plus_file),",
            &["",
              " ",
              " ",
              " ",
              " ",
              " ",
              " ",
              " ",
              " ",
              " ",
              "(",
              "minus_file",
              ",",
              " ",
              "plus_file",
              ")",
              " ",
              "=",
              ">",
              " ",
              "format",
              "!",
              "(",
              "\"",
              "renamed",
              ":",
              " ",
              "{",
              "}",
              " ",
              "⟶",
              " ",
              " ",
              "{",
              "}",
              "\"",
              ",",
              " ",
              "minus_file",
              ",",
              " ",
              "plus_file",
              ")",
              ","])
    }

    fn assert_tokenize(text: &str, expected_tokens: &[&str]) {
        let actual_tokens = tokenize(text, &DEFAULT_TOKENIZATION_REGEXP);
        assert_eq!(text, expected_tokens.iter().join(""));
        // tokenize() guarantees that the first element of the token stream is "".
        // See comment in Alignment::new()
        assert_eq!(actual_tokens[0], "");
        assert_eq!(&actual_tokens[1..], expected_tokens);
    }

    #[test]
    fn test_infer_edits_1() {
        assert_paired_edits(
            vec!["aaa"],
            vec!["aba"],
            (
                vec![vec![(MinusNoop, ""), (Deletion, "aaa")]],
                vec![vec![(PlusNoop, ""), (Insertion, "aba")]],
            ),
        )
    }

    #[test]
    fn test_infer_edits_1_2() {
        assert_paired_edits(
            vec!["aaa ccc"],
            vec!["aba ccc"],
            (
                vec![vec![
                    (MinusNoop, ""),
                    (Deletion, "aaa"),
                    (MinusNoop, " ccc"),
                ]],
                vec![vec![(PlusNoop, ""), (Insertion, "aba"), (PlusNoop, " ccc")]],
            ),
        )
    }

    #[test]
    fn test_infer_edits_2() {
        assert_paired_edits(
            vec!["áaa"],
            vec!["ááb"],
            (
                vec![vec![(MinusNoop, ""), (Deletion, "áaa")]],
                vec![vec![(PlusNoop, ""), (Insertion, "ááb")]],
            ),
        )
    }

    #[test]
    fn test_infer_edits_3() {
        assert_paired_edits(
            vec!["d.iteritems()"],
            vec!["d.items()"],
            (
                vec![vec![
                    (MinusNoop, "d."),
                    (Deletion, "iteritems"),
                    (MinusNoop, "()"),
                ]],
                vec![vec![
                    (PlusNoop, "d."),
                    (Insertion, "items"),
                    (PlusNoop, "()"),
                ]],
            ),
        )
    }

    #[test]
    fn test_infer_edits_4() {
        assert_edits(
            vec!["á a a á a a á a a", "á á b á á b á á b"],
            vec!["á á b á á c á á b"],
            (
                vec![
                    vec![(MinusNoop, "á a a á a a á a a")],
                    vec![
                        (MinusNoop, "á á b á á "),
                        (Deletion, "b"),
                        (MinusNoop, " á á b"),
                    ],
                ],
                vec![vec![
                    (PlusNoop, "á á b á á"),
                    (PlusNoop, " "),
                    (Insertion, "c"),
                    (PlusNoop, " á á b"),
                ]],
            ),
            0.66,
        )
    }

    #[test]
    fn test_infer_edits_5() {
        assert_edits(
            vec!["aaaa a aaa", "bbbb b bbb", "cccc c ccc"],
            vec!["bbbb ! bbb", "dddd d ddd", "cccc ! ccc"],
            (
                vec![
                    vec![(MinusNoop, "aaaa a aaa")],
                    vec![(MinusNoop, "bbbb "), (Deletion, "b"), (MinusNoop, " bbb")],
                    vec![(MinusNoop, "cccc "), (Deletion, "c"), (MinusNoop, " ccc")],
                ],
                vec![
                    vec![
                        (PlusNoop, "bbbb"),
                        (PlusNoop, " "),
                        (Insertion, "!"),
                        (PlusNoop, " bbb"),
                    ],
                    vec![(PlusNoop, "dddd d ddd")],
                    vec![
                        (PlusNoop, "cccc"),
                        (PlusNoop, " "),
                        (Insertion, "!"),
                        (PlusNoop, " ccc"),
                    ],
                ],
            ),
            0.66,
        )
    }

    #[test]
    fn test_infer_edits_6() {
        assert_no_edits(
            vec![
                "             let mut i = 0;",
                "             for ((_, c0), (_, c1)) in s0.zip(s1) {",
                "                 if c0 != c1 {",
                "                     break;",
                "                 } else {",
                "                     i += c0.len();",
                "                 }",
                "             }",
                "             i",
            ],
            vec![
                "             s0.zip(s1)",
                "                 .take_while(|((_, c0), (_, c1))| c0 == c1) // TODO: Don't consume one-past-the-end!",
                "                 .fold(0, |offset, ((_, c0), (_, _))| offset + c0.len())"
            ], 0.5)
    }

    #[test]
    fn test_infer_edits_7() {
        assert_edits(
            vec!["fn coalesce_edits<'a, EditOperation>("],
            vec!["fn coalesce_edits<'a, 'b, EditOperation>("],
            (
                vec![vec![
                    (MinusNoop, "fn coalesce_edits<'a, "),
                    (MinusNoop, "EditOperation>("),
                ]],
                vec![vec![
                    (PlusNoop, "fn coalesce_edits<'a,"),
                    (PlusNoop, " "),
                    (Insertion, "'b, "),
                    (PlusNoop, "EditOperation>("),
                ]],
            ),
            0.66,
        )
    }

    #[test]
    fn test_infer_edits_8() {
        assert_edits(
            vec!["for _ in range(0, options[\"count\"]):"],
            vec!["for _ in range(0, int(options[\"count\"])):"],
            (
                vec![vec![
                    (MinusNoop, "for _ in range(0, "),
                    (MinusNoop, "options[\"count\"])"),
                    (MinusNoop, ":"),
                ]],
                vec![vec![
                    (PlusNoop, "for _ in range(0,"),
                    (PlusNoop, " "),
                    (Insertion, "int("),
                    (PlusNoop, "options[\"count\"])"),
                    (Insertion, ")"),
                    (PlusNoop, ":"),
                ]],
            ),
            0.3,
        )
    }

    #[test]
    fn test_infer_edits_9() {
        assert_edits(
            vec!["a a"],
            vec!["a b a"],
            (
                vec![vec![(MinusNoop, "a "), (MinusNoop, "a")]],
                vec![vec![
                    (PlusNoop, "a"),
                    (PlusNoop, " "),
                    (Insertion, "b "),
                    (PlusNoop, "a"),
                ]],
            ),
            1.0,
        );
        assert_edits(
            vec!["a a"],
            vec!["a b b a"],
            (
                vec![vec![(MinusNoop, "a "), (MinusNoop, "a")]],
                vec![vec![
                    (PlusNoop, "a"),
                    (PlusNoop, " "),
                    (Insertion, "b b "),
                    (PlusNoop, "a"),
                ]],
            ),
            1.0,
        );
    }

    #[test]
    fn test_infer_edits_10() {
        assert_edits(
            vec!["so it is safe to read the commit number from any one of them."],
            vec!["so it is safe to read build info from any one of them."],
            (
                // TODO: Coalesce runs of the same operation.
                vec![vec![
                    (MinusNoop, "so it is safe to read "),
                    (Deletion, "the commit"),
                    (Deletion, " "),
                    (Deletion, "number"),
                    (MinusNoop, " from any one of them."),
                ]],
                vec![vec![
                    (PlusNoop, "so it is safe to read"),
                    (PlusNoop, " "),
                    (Insertion, "build"),
                    (Insertion, " "),
                    (Insertion, "info"),
                    (PlusNoop, " from any one of them."),
                ]],
            ),
            1.0,
        );
    }

    #[test]
    fn test_infer_edits_11() {
        assert_edits(
            vec!["                 self.table[index] ="],
            vec!["                 self.table[index] = candidates"],
            (
                vec![vec![(MinusNoop, "                 self.table[index] =")]],
                vec![vec![
                    (PlusNoop, "                 self.table[index] ="),
                    (Insertion, " candidates"),
                ]],
            ),
            1.0,
        );
    }

    #[test]
    fn test_infer_edits_12() {
        assert_edits(
            vec!["                     (xxxxxxxxx, \"build info\"),"],
            vec!["                     (xxxxxxxxx, \"build\"),"],
            (
                vec![vec![
                    (MinusNoop, "                     (xxxxxxxxx, \"build"),
                    (Deletion, " info"),
                    (MinusNoop, "\"),"),
                ]],
                vec![vec![
                    (PlusNoop, "                     (xxxxxxxxx, \"build"),
                    (PlusNoop, "\"),"),
                ]],
            ),
            1.0,
        );
    }

    #[test]
    fn test_infer_edits_13() {
        assert_paired_edits(
            vec!["'b '", "[element,]"],
            vec!["' b'", "[element],"],
            (
                vec![
                    vec![
                        (MinusNoop, "'"),
                        (Deletion, "b"),
                        (MinusNoop, " "),
                        (MinusNoop, "'"),
                    ],
                    vec![(MinusNoop, "[element"), (Deletion, ","), (MinusNoop, "]")],
                ],
                vec![
                    vec![
                        (PlusNoop, "'"),
                        (PlusNoop, " "),
                        (Insertion, "b"),
                        (PlusNoop, "'"),
                    ],
                    vec![(PlusNoop, "[element"), (PlusNoop, "]"), (Insertion, ",")],
                ],
            ),
        );
    }

    #[test]
    fn test_infer_edits_14() {
        assert_edits(
            vec!["a b c d ", "p "],
            vec!["x y c z ", "q r"],
            (
                vec![
                    vec![
                        (MinusNoop, ""),
                        (Deletion, "a"),
                        (Deletion, " "),
                        (Deletion, "b"),
                        (MinusNoop, " c "),
                        (Deletion, "d"),
                        (MinusNoop, " "),
                    ],
                    vec![(MinusNoop, ""), (Deletion, "p"), (Deletion, " ")],
                ],
                vec![
                    vec![
                        (PlusNoop, ""),
                        (Insertion, "x"),
                        (Insertion, " "),
                        (Insertion, "y"),
                        (PlusNoop, " c"),
                        (PlusNoop, " "),
                        (Insertion, "z"),
                        (PlusNoop, " "),
                    ],
                    vec![
                        (PlusNoop, ""),
                        (Insertion, "q"),
                        (Insertion, " "),
                        (Insertion, "r"),
                    ],
                ],
            ),
            1.0,
        );
    }

    #[test]
    fn test_infer_edits_15() {
        assert_paired_edits(
            vec![r#"printf "%s\n" s y y | git add -p &&"#],
            vec!["test_write_lines s y y | git add -p &&"],
            (
                vec![vec![
                    (MinusNoop, ""),
                    (Deletion, r#"printf "%s\n""#),
                    (MinusNoop, " s y y | git add -p &&"),
                ]],
                vec![vec![
                    (PlusNoop, ""),
                    (Insertion, "test_write_lines"),
                    (PlusNoop, " s y y | git add -p &&"),
                ]],
            ),
        );
    }

    #[test]
    fn test_rewrapped_line_emphasizes_changed_words_only() {
        let minus_lines = vec![
            "public reports. Its only runtime dependency is its own PostgreSQL. Node 24, npm\n",
            "workspaces, CommonJS, TypeScript with `strict`, `noUncheckedIndexedAccess`, and\n",
            "`exactOptionalPropertyTypes`.\n",
        ];
        let plus_lines = vec![
            "public reports. Runtime dependencies and egress preconditions are in\n",
            "`deploy/dev/README.md`. Node 24, npm workspaces, CommonJS, TypeScript with\n",
            "`strict`, `noUncheckedIndexedAccess`, and `exactOptionalPropertyTypes`.\n",
        ];
        let (minus_annotated, plus_annotated, _) = infer_edits(
            minus_lines.clone(),
            plus_lines.clone(),
            vec![MinusNoop; minus_lines.len()],
            Deletion,
            vec![PlusNoop; plus_lines.len()],
            Insertion,
            &DEFAULT_TOKENIZATION_REGEXP,
            0.6,
            0.0,
        );
        assert_eq!(
            op_for_word(&minus_annotated, "PostgreSQL"),
            Some(Deletion),
            "rewritten middle should be emphasized, got {minus_annotated:?}"
        );
        assert_eq!(
            op_for_word(&plus_annotated, "deploy"),
            Some(Insertion),
            "added wording should be emphasized, got {plus_annotated:?}"
        );
        for word in [
            "public",
            "strict",
            "noUncheckedIndexedAccess",
            "Node",
            "npm",
        ] {
            assert_eq!(
                op_for_word(&minus_annotated, word),
                Some(MinusNoop),
                "{word} moved or stayed, so it must not be a deletion: {minus_annotated:?}"
            );
            assert_eq!(
                op_for_word(&plus_annotated, word),
                Some(PlusNoop),
                "{word} moved or stayed, so it must not be an insertion: {plus_annotated:?}"
            );
        }
        assert!(
            minus_annotated[0]
                .iter()
                .any(|(op, text)| *op == MinusNoop && text.contains("public")),
            "unchanged prefix must stay on the rewritten line: {:?}",
            minus_annotated
        );
    }

    fn op_for_word<'a>(
        annotated: &[Vec<(EditOperation, &'a str)>],
        word: &str,
    ) -> Option<EditOperation> {
        for line in annotated {
            for (op, text) in line {
                for found in DEFAULT_TOKENIZATION_REGEXP.find_iter(text) {
                    if found.as_str() == word {
                        return Some(*op);
                    }
                }
            }
        }
        None
    }

    #[test]
    fn test_infer_edits_16() {
        assert_edits(
            vec!["a a a a a a b b b"],
            vec!["c a a a a a a c c"],
            (
                vec![vec![
                    (MinusNoop, ""),
                    (MinusNoop, "a a a a a a "),
                    (Deletion, "b b"),
                    (Deletion, " "),
                    (Deletion, "b"),
                ]],
                vec![vec![
                    (PlusNoop, ""),
                    (Insertion, "c "),
                    (PlusNoop, "a a a a a a"),
                    (PlusNoop, " "),
                    (Insertion, "c"),
                    (Insertion, " "),
                    (Insertion, "c"),
                ]],
            ),
            1.0,
        );
    }

    fn assert_edits(
        minus_lines: Vec<&str>,
        plus_lines: Vec<&str>,
        expected_edits: Edits,
        max_line_distance: f64,
    ) {
        let (minus_lines, noop_deletions): (Vec<&str>, Vec<EditOperation>) =
            minus_lines.into_iter().map(|s| (s, MinusNoop)).unzip();
        let (plus_lines, noop_insertions): (Vec<&str>, Vec<EditOperation>) =
            plus_lines.into_iter().map(|s| (s, PlusNoop)).unzip();
        let actual_edits = infer_edits(
            minus_lines,
            plus_lines,
            noop_deletions,
            Deletion,
            noop_insertions,
            Insertion,
            &DEFAULT_TOKENIZATION_REGEXP,
            max_line_distance,
            0.0,
        );
        // compare_annotated_lines(actual_edits, expected_edits);
        // TODO: test line alignment
        assert_eq!((actual_edits.0, actual_edits.1), expected_edits);
    }

    // Assert that no edits are inferred for the supplied minus and plus lines.
    fn assert_no_edits(minus_lines: Vec<&str>, plus_lines: Vec<&str>, max_line_distance: f64) {
        let expected_edits = (
            minus_lines.iter().map(|s| vec![(MinusNoop, *s)]).collect(),
            plus_lines.iter().map(|s| vec![(PlusNoop, *s)]).collect(),
        );
        assert_edits(minus_lines, plus_lines, expected_edits, max_line_distance)
    }

    // Assertions for a single pair of lines, considered as a homologous pair. We set
    // max_line_distance = 1.0 in order that the pair will be inferred to be homologous.
    fn assert_paired_edits(minus_lines: Vec<&str>, plus_lines: Vec<&str>, expected_edits: Edits) {
        assert_consistent_pairs(&expected_edits);
        assert_edits(minus_lines, plus_lines, expected_edits, 1.0);
    }

    fn assert_consistent_pairs(edits: &Edits) {
        let (minus_annotated_lines, plus_annotated_lines) = edits;

        for (minus_annotated_line, plus_annotated_line) in
            minus_annotated_lines.iter().zip(plus_annotated_lines)
        {
            let (minus_total, minus_delta) = summarize_annotated_line(minus_annotated_line);
            let (plus_total, plus_delta) = summarize_annotated_line(plus_annotated_line);
            assert_eq!(
                minus_total - minus_delta,
                plus_total - plus_delta,
                "\nInconsistent edits:\n \
                 {:?}\n \
                 \tminus_total - minus_delta = {} - {} = {}\n \
                 {:?}\n \
                 \tplus_total  - plus_delta  = {} - {} = {}\n",
                minus_annotated_line,
                minus_total,
                minus_delta,
                minus_total - minus_delta,
                plus_annotated_line,
                plus_total,
                plus_delta,
                plus_total - plus_delta
            );
        }
    }

    fn summarize_annotated_line(sections: &AnnotatedLine) -> (usize, usize) {
        let mut total = 0;
        let mut delta = 0;
        for (edit, s) in sections {
            let length = s.graphemes(true).count();
            total += length;
            if is_edit(edit) {
                delta += length;
            }
        }
        (total, delta)
    }

    // For debugging test failures:

    #[allow(dead_code)]
    fn compare_annotated_lines(actual: Edits, expected: Edits) {
        let (minus, plus) = actual;
        println!("\n\nactual minus:");
        print_annotated_lines(minus);
        println!("\nactual plus:");
        print_annotated_lines(plus);

        let (minus, plus) = expected;
        println!("\n\nexpected minus:");
        print_annotated_lines(minus);
        println!("\nexpected plus:");
        print_annotated_lines(plus);
    }

    #[allow(dead_code)]
    fn print_annotated_lines(annotated_lines: AnnotatedLines) {
        for annotated_line in annotated_lines {
            print_annotated_line(annotated_line);
        }
    }

    #[allow(dead_code)]
    fn print_annotated_line(annotated_line: AnnotatedLine) {
        for (edit, s) in annotated_line {
            print!("({} {}), ", fmt_edit(edit), s.trim_end());
        }
        println!();
    }

    #[allow(dead_code)]
    fn fmt_edit(edit: EditOperation) -> &'static str {
        match edit {
            MinusNoop => "MinusNoop",
            Deletion => "Deletion",
            PlusNoop => "PlusNoop",
            Insertion => "Insertion",
        }
    }

    fn is_edit(edit: &EditOperation) -> bool {
        *edit == Deletion || *edit == Insertion
    }

    #[test]
    fn test_exceeds_distance_lower_bound_never_prunes_valid_pair() {
        let lines = [
            "",
            " ",
            "\t\t",
            "\n",
            "\r\n",
            "a",
            "b",
            "a b c",
            "a b d",
            "a   b   c",
            "  a b c  \n",
            "\ta\tb\tc\t\r\n",
            "foo bar foo bar",
            "bar foo",
            "let x = foo(bar, baz);",
            "let y = foo(bar, qux);",
            "fn alpha() -> usize { 1 }",
            "struct Beta { field: String }",
            "a\x00b",
            "a\x0bb",
            "a\x7fb",
            "バー foo",
            "ビ foo",
        ];
        let regexes = [
            Regex::new(r"\w+").unwrap(),
            // Tokenization regex that can include whitespace inside a matched token
            Regex::new(r"\w+\s+").unwrap(),
            // Tokenization regex that matches individual characters
            Regex::new(r".").unwrap(),
        ];
        let thresholds = [-0.1, 0.0, 0.01, 0.25, 0.5, 0.6, 0.75, 0.99, 1.0, 1.5];

        for regex in &regexes {
            let mut interner = HashMap::new();
            let mut token_widths = Vec::new();
            let tokenized: Vec<TokenizedLine<'_>> = lines
                .iter()
                .map(|line| tokenize_and_intern(line, regex, &mut interner, &mut token_widths))
                .collect();
            let mut ws = align::AlignWorkspace::new();

            for (i, a) in tokenized.iter().enumerate() {
                for (j, b) in tokenized.iter().enumerate() {
                    let ops = ws.coalesced_operations_bounded(
                        &a.ids,
                        &b.ids,
                        a.ids[0],
                        align::MAX_TABLE_CELLS,
                    );
                    let (_, _, actual_distance) = annotate(
                        ops, &a.tokens, &b.tokens, MinusNoop, Deletion, PlusNoop, Insertion,
                        lines[i], lines[j],
                    );

                    for &threshold in &thresholds {
                        if exceeds_distance_lower_bound(a, b, &token_widths, threshold) {
                            assert!(
                                actual_distance > threshold,
                                "lower bound falsely pruned pair ({:?}, {:?}) at threshold {} (actual distance {}, regex {:?})",
                                lines[i],
                                lines[j],
                                threshold,
                                actual_distance,
                                regex.as_str()
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn test_exceeds_distance_lower_bound_prunes_disjoint_and_skips_non_ascii() {
        let regex = Regex::new(r"\w+").unwrap();
        let mut interner = HashMap::new();
        let mut token_widths = Vec::new();
        let a = tokenize_and_intern("alpha beta gamma", &regex, &mut interner, &mut token_widths);
        let b = tokenize_and_intern(
            "delta epsilon zeta",
            &regex,
            &mut interner,
            &mut token_widths,
        );
        let c = tokenize_and_intern("バー gamma", &regex, &mut interner, &mut token_widths);

        assert!(exceeds_distance_lower_bound(&a, &b, &token_widths, 0.6));
        assert!(!exceeds_distance_lower_bound(&a, &b, &token_widths, 1.0));
        assert!(!exceeds_distance_lower_bound(&a, &c, &token_widths, 0.1));
    }

    #[test]
    fn test_push_graphemes_matches_unicode_segmentation() {
        let cases = [
            "",
            "abc 123 !@#",
            "a\nb\tc",
            "a\r\nb\rc\n",
            "e\u{0301}バー",
            "👨‍👩‍👧‍👦ascii\r\n",
        ];
        for s in cases {
            let mut got = Vec::new();
            push_graphemes(&mut got, s);
            let expected: Vec<&str> = s.graphemes(true).collect();
            assert_eq!(got, expected, "push_graphemes({s:?})");
        }
    }
}
