use std::cmp::max;
use std::collections::VecDeque;

const DELETION_COST: u32 = 2;
const INSERTION_COST: u32 = 2;
// extra cost for starting a new group of changed tokens
const INITIAL_MISMATCH_PENALTY: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    NoOp,
    Deletion,
    Insertion,
}

use Operation::*;

/// Needleman-Wunsch / Wagner-Fischer table for computation of edit distance and associated
/// alignment. A cell's parent is not stored, as its operation determines it (see
/// `Alignment::parent`): there is a cell for every pair of tokens, so its size matters.
#[derive(Clone, Debug)]
struct Cell {
    operation: Operation,
    cost: u32,
}

#[derive(Debug)]
pub struct Alignment<'a> {
    pub x: Vec<&'a str>,
    pub y: Vec<&'a str>,
    table: Vec<Cell>,
    dim: [usize; 2],
}

impl<'a> Alignment<'a> {
    /// Fill table for Levenshtein distance / alignment computation
    pub fn new(x: Vec<&'a str>, y: Vec<&'a str>) -> Self {
        // TODO: Something downstream of the alignment algorithm requires that the first token in
        // both x and y is "", so this is explicitly inserted in `tokenize()`.
        let dim = [y.len() + 1, x.len() + 1];
        let table = vec![
            Cell {
                operation: NoOp,
                cost: 0
            };
            dim[0] * dim[1]
        ];
        let mut alignment = Self { x, y, table, dim };
        alignment.fill();
        alignment
    }

    /// Fill table for Levenshtein distance / alignment computation
    pub fn fill(&mut self) {
        // x is written along the top of the table; y is written down the left side of the
        // table. Also, we insert a 0 in cell (0, 0) of the table, so x and y are shifted by one
        // position. Therefore, the element corresponding to (x[i], y[j]) is in column (i + 1) and
        // row (j + 1); the index of this element is given by index(i, j).
        for i in 1..self.dim[1] {
            self.table[i] = Cell {
                operation: Deletion,
                cost: i as u32 * DELETION_COST + INITIAL_MISMATCH_PENALTY,
            };
        }
        for j in 1..self.dim[0] {
            self.table[j * self.dim[1]] = Cell {
                operation: Insertion,
                cost: j as u32 * INSERTION_COST + INITIAL_MISMATCH_PENALTY,
            };
        }

        for (i, x_i) in self.x.iter().enumerate() {
            for (j, y_j) in self.y.iter().enumerate() {
                let (left, diag, up) =
                    (self.index(i, j + 1), self.index(i, j), self.index(i + 1, j));
                // The order of the candidates matters if two of them have the
                // same cost as in that case we choose the first one. Consider
                // insertions and deletions before matches in order to group
                // changes together. Insertions are preferred to deletions in
                // order to highlight moved tokens as a deletion followed by an
                // insertion (as the edit sequence is read backwards we need to
                // choose the insertion first)
                let candidates = [
                    Cell {
                        operation: Insertion,
                        cost: self.mismatch_cost(up, INSERTION_COST),
                    },
                    Cell {
                        operation: Deletion,
                        cost: self.mismatch_cost(left, DELETION_COST),
                    },
                    Cell {
                        operation: NoOp,
                        cost: if x_i == y_j {
                            self.table[diag].cost
                        } else {
                            u32::MAX
                        },
                    },
                ];
                let index = self.index(i + 1, j + 1);
                self.table[index] = candidates
                    .iter()
                    .min_by_key(|cell| cell.cost)
                    .unwrap()
                    .clone();
            }
        }
    }

    fn mismatch_cost(&self, parent: usize, basic_cost: u32) -> u32 {
        self.table[parent].cost
            + basic_cost
            + if self.table[parent].operation == NoOp {
                INITIAL_MISMATCH_PENALTY
            } else {
                0
            }
    }

    /// Read edit operations from the table.
    pub fn operations(&self) -> Vec<Operation> {
        let mut ops = VecDeque::with_capacity(max(self.x.len(), self.y.len()));
        let mut index = self.index(self.x.len(), self.y.len());
        loop {
            ops.push_front(self.table[index].operation);
            match self.parent(index) {
                Some(parent) if parent != 0 => index = parent,
                _ => break,
            }
        }
        Vec::from(ops)
    }

    /// The cell that the alignment reaches the cell at `index` from, as its operation says, or
    /// `None` for a cell in the first row or column, where the alignment starts.
    fn parent(&self, index: usize) -> Option<usize> {
        if index.is_multiple_of(self.dim[1]) || index < self.dim[1] {
            return None;
        }
        Some(match self.table[index].operation {
            Insertion => index - self.dim[1],
            Deletion => index - 1,
            NoOp => index - self.dim[1] - 1,
        })
    }

    pub fn coalesced_operations(&self) -> Vec<(Operation, usize)> {
        run_length_encode(self.operations())
    }

    // Row-major storage of 2D array.
    fn index(&self, i: usize, j: usize) -> usize {
        j * self.dim[1] + i
    }
}

/// The largest alignment table that is built in full. It is the size for two lines of the
/// default `--max-line-length`, 3000 characters, at one token per character, with some margin, so
/// that with default settings every pair of lines is aligned exactly.
pub const MAX_TABLE_CELLS: usize = 3100 * 3100;

/// The edit operations aligning `x` with `y`, coalesced, from a table of at most `max_cells`
/// cells. The table's size is the product of the lengths of `x` and `y`, so long lines are not
/// aligned in full.
pub fn coalesced_operations(x: &[&str], y: &[&str], max_cells: usize) -> Vec<(Operation, usize)> {
    if table_fits(x, y, max_cells) {
        Alignment::new(x.to_vec(), y.to_vec()).coalesced_operations()
    } else {
        coalesced_operations_between_common_ends(x, y, max_cells)
    }
}

/// The edit operations aligning `x` with `y`, coalesced, from aligning only the tokens between
/// those the two have in common at the start and end. If those are still too many for a table of
/// `max_cells` cells, they are all marked as changed, as diff-highlight does.
fn coalesced_operations_between_common_ends(
    x: &[&str],
    y: &[&str],
    max_cells: usize,
) -> Vec<(Operation, usize)> {
    let prefix = x.iter().zip(y).take_while(|(a, b)| a == b).count();
    let suffix = x[prefix..]
        .iter()
        .rev()
        .zip(y[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    // The middles are aligned after a matching "", as whole lines are (see `tokenize()`), and the
    // operation for it is dropped.
    let x_middle = [&[""], &x[prefix..x.len() - suffix]].concat();
    let y_middle = [&[""], &y[prefix..y.len() - suffix]].concat();
    let mut operations = vec![NoOp; prefix];
    if table_fits(&x_middle, &y_middle, max_cells) {
        operations.extend(&Alignment::new(x_middle, y_middle).operations()[1..]);
    } else {
        operations.extend(vec![Deletion; x_middle.len() - 1]);
        operations.extend(vec![Insertion; y_middle.len() - 1]);
    }
    operations.extend(vec![NoOp; suffix]);
    run_length_encode(operations)
}

/// Whether the alignment table for `x` and `y` has at most `max_cells` cells.
fn table_fits(x: &[&str], y: &[&str], max_cells: usize) -> bool {
    (x.len() + 1).saturating_mul(y.len() + 1) <= max_cells
}

fn run_length_encode<T>(sequence: Vec<T>) -> Vec<(T, usize)>
where
    T: Copy,
    T: PartialEq,
{
    let mut encoded = Vec::with_capacity(sequence.len());

    if sequence.is_empty() {
        return encoded;
    }

    let end = sequence.len();
    let (mut i, mut j) = (0, 1);
    let mut curr = &sequence[i];
    loop {
        if j == end || sequence[j] != *curr {
            encoded.push((*curr, j - i));
            if j == end {
                return encoded;
            } else {
                curr = &sequence[j];
                i = j;
            }
        }
        j += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use unicode_segmentation::UnicodeSegmentation;

    /// The table has a cell for every pair of tokens in two lines, so the cell's size multiplies
    /// the memory that long lines take.
    #[test]
    fn test_alignment_table_cell_is_8_bytes() {
        assert_eq!(std::mem::size_of::<Cell>(), 8);
    }

    #[test]
    fn test_coalesced_operations_within_budget_are_the_exact_alignment() {
        let x = vec!["", "a", "p", "q", "r", "z"];
        let y = vec!["", "a", "s", "q", "t", "z"];
        assert_eq!(
            coalesced_operations(&x, &y, 7 * 7),
            Alignment::new(x, y).coalesced_operations()
        );
    }

    #[test]
    fn test_coalesced_operations_over_budget_align_what_differs_exactly() {
        let x = vec!["", "a", "b", "c", "d", "e", "f", "g"];
        let y = vec!["", "a", "b", "c", "X", "e", "f", "g"];
        assert_eq!(
            coalesced_operations(&x, &y, 3 * 3),
            Alignment::new(x, y).coalesced_operations()
        );
    }

    #[test]
    fn test_coalesced_operations_over_budget_mark_what_differs_as_one_change() {
        let x = vec!["", "a", "p", "q", "r", "z"];
        let y = vec!["", "a", "s", "q", "t", "z"];
        assert_eq!(
            coalesced_operations(&x, &y, 3 * 3),
            vec![(NoOp, 2), (Deletion, 3), (Insertion, 3), (NoOp, 1)]
        );
    }

    #[test]
    fn test_run_length_encode() {
        assert_eq!(run_length_encode::<usize>(vec![]), vec![]);
        assert_eq!(run_length_encode(vec![0]), vec![(0, 1)]);
        assert_eq!(run_length_encode(vec!["0", "0"]), vec![("0", 2)]);
        assert_eq!(
            run_length_encode(vec![0, 0, 1, 2, 2, 2, 3, 4, 4, 4]),
            vec![(0, 2), (1, 1), (2, 3), (3, 1), (4, 3)]
        );
    }

    #[test]
    fn test_0() {
        TestCase {
            before: "aaa",
            after: "aba",
            distance: 5,
            parts: (2, 4),
            operations: vec![NoOp, Deletion, Insertion, NoOp],
        }
        .run();
    }

    #[test]
    fn test_0_nonascii() {
        TestCase {
            before: "ááb",
            after: "áaa",
            distance: 9,
            parts: (4, 5),
            operations: vec![NoOp, Deletion, Deletion, Insertion, Insertion],
        }
        .run();
    }

    #[test]
    fn test_1() {
        TestCase {
            before: "kitten",
            after: "sitting",
            distance: 13,
            parts: (5, 9),
            operations: vec![
                Deletion,  // K -
                Insertion, // - S
                NoOp,      // I I
                NoOp,      // T T
                NoOp,      // T T
                Deletion,  // E -
                Insertion, // - I
                NoOp,      // N N
                Insertion, // - G
            ],
        }
        .run();
    }

    #[test]
    fn test_2() {
        TestCase {
            before: "saturday",
            after: "sunday",
            distance: 10,
            parts: (4, 9),
            operations: vec![
                NoOp,      // S S
                Deletion,  // A -
                Deletion,  // T -
                NoOp,      // U U
                Deletion,  // R -
                Insertion, // - N
                NoOp,      // D D
                NoOp,      // A A
                NoOp,      // Y Y
            ],
        }
        .run();
    }

    #[test]
    fn test_3() {
        TestCase {
            // Prefer [Deletion NoOp Insertion] over [Insertion NoOp Deletion]
            before: "ab",
            after: "ba",
            distance: 6,
            parts: (2, 3),
            operations: vec![
                Deletion,  // a -
                NoOp,      // b b
                Insertion, // - a
            ],
        }
        .run();
    }

    #[test]
    fn test_4() {
        // Deletions are grouped together.
        TestCase {
            before: "AABB",
            after: "AB",
            distance: 5,
            parts: (2, 4),
            operations: vec![
                NoOp,     // A A
                Deletion, // A -
                Deletion, // B -
                NoOp,     // B B
            ],
        }
        .run();
    }

    #[test]
    fn test_5() {
        // Insertions are grouped together.
        TestCase {
            before: "AB",
            after: "AABB",
            distance: 5,
            parts: (2, 4),
            operations: vec![
                NoOp,      // A A
                Insertion, // - A
                Insertion, // - B
                NoOp,      // B B
            ],
        }
        .run();
    }

    #[test]
    fn test_6() {
        // Insertion and Deletion are grouped together.
        TestCase {
            before: "AAABBB",
            after: "ACB",
            distance: 11,
            parts: (5, 7),
            operations: vec![
                NoOp,      // A A
                Deletion,  // A -
                Deletion,  // A -
                Deletion,  // B -
                Deletion,  // B -
                Insertion, // - C
                NoOp,      // B B
            ],
        }
        .run();
    }

    struct TestCase<'a> {
        before: &'a str,
        after: &'a str,
        distance: usize,
        parts: (usize, usize),
        operations: Vec<Operation>,
    }

    impl<'a> TestCase<'a> {
        pub fn run(&self) {
            self.assert_string_distance_parts();
            assert_eq!(operations(self.before, self.after), self.operations);
        }

        fn assert_string_distance_parts(&self) {
            self.assert_string_levenshtein_distance();
            assert_eq!(string_distance_parts(self.before, self.after), self.parts);
            assert_eq!(string_distance_parts(self.after, self.before), self.parts);
        }

        fn assert_string_levenshtein_distance(&self) {
            assert_eq!(
                string_levenshtein_distance(self.before, self.after),
                self.distance
            );
            assert_eq!(
                string_levenshtein_distance(self.after, self.before),
                self.distance
            );
        }
    }

    fn string_distance_parts(x: &str, y: &str) -> (usize, usize) {
        let (x, y) = (
            x.graphemes(true).collect::<Vec<&str>>(),
            y.graphemes(true).collect::<Vec<&str>>(),
        );
        Alignment::new(x, y).distance_parts()
    }

    fn string_levenshtein_distance(x: &str, y: &str) -> usize {
        let (x, y) = (
            x.graphemes(true).collect::<Vec<&str>>(),
            y.graphemes(true).collect::<Vec<&str>>(),
        );
        Alignment::new(x, y).levenshtein_distance()
    }

    fn operations<'a>(x: &'a str, y: &'a str) -> Vec<Operation> {
        let (x, y) = (
            x.graphemes(true).collect::<Vec<&str>>(),
            y.graphemes(true).collect::<Vec<&str>>(),
        );
        Alignment::new(x, y).operations()
    }

    impl<'a> Alignment<'a> {
        pub fn distance_parts(&self) -> (usize, usize) {
            let (mut numer, mut denom) = (0, 0);
            for op in self.operations() {
                if op != NoOp {
                    numer += 1;
                }
                denom += 1;
            }
            (numer, denom)
        }

        /// Compute levenshtein distance from the filled table.
        pub fn levenshtein_distance(&self) -> usize {
            self.table[self.index(self.x.len(), self.y.len())].cost as usize
        }

        #[allow(dead_code)]
        fn format_cell(&self, index: usize) -> String {
            let cell = &self.table[index];
            let parent = &self.table[self.parent(index).unwrap_or(0)];
            let op = match cell.operation {
                Deletion => "-",
                Insertion => "+",
                NoOp => ".",
            };
            format!("{}{}{}", parent.cost, op, cell.cost)
        }

        #[allow(dead_code)]
        fn print(&self) {
            println!("x: {:?}", self.x);
            println!("y: {:?}", self.y);
            println!();
            print!("      ");
            for j in 0..self.dim[1] {
                print!("{}     ", if j > 0 { self.x[j - 1] } else { " " })
            }
            println!();

            for i in 0..self.dim[0] {
                for j in 0..self.dim[1] {
                    if j == 0 {
                        print!("{}     ", if i > 0 { self.y[i - 1] } else { " " })
                    }
                    print!("{}   ", self.format_cell(self.index(j, i)));
                }
                println!();
            }
            println!();
        }
    }
}
