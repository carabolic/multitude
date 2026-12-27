use std::ops::Range;

use crate::{Error, Key, MAX_ROWS, hypergeometric};

/// Rows per leaf. Part of the semantics: changing it changes the data.
const LEAF: u64 = 256;

/// Assigns exact numbers of rows to weighted classes and answers questions about running totals.
///
/// The main use is fan-out: if a row's weight is its number of children, then
/// [`offset`](Self::offset) is the ID of its first child, [`locate`](Self::locate) finds the
/// parent of any child, and child IDs are dense. The same works for any integer amount.
///
/// The row range is halved recursively. How the classes divide between the two halves is
/// drawn from a multivariate hypergeometric distribution keyed by the node, so every worker
/// derives the same splits on its own. If no totals are needed, prefer the cheaper
/// [`Quota`](crate::Quota).
#[derive(Debug, Clone)]
pub struct QuotaTree {
    splits: Key,
    shuffles: Key,
    rows: u64,
    total: u64,
    weights: Box<[u64]>,
    /// Precomputed nodes of one level, in row order. Never empty; affects speed only.
    index: Vec<Node>,
}

#[derive(Debug, Clone)]
struct Node {
    /// Position in heap numbering (root 1, children 2n and 2n + 1); identifies the random draw.
    id: u64,
    leaves: Range<u64>,
    /// Weighted total of all rows before this node.
    offset: u64,
    /// Rows per class within this node.
    counts: Box<[u64]>,
}

/// One row as seen by [`QuotaTree::scan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Row number.
    pub row: u64,
    /// Index of the row's class.
    pub class: usize,
    /// The weight of that class.
    pub weight: u64,
    /// Sum of the weights of all earlier rows.
    pub offset: u64,
}

impl QuotaTree {
    /// Each class is a `(weight, rows)` pair: exactly `rows` rows have weight `weight`.
    ///
    /// For example `[(1, 500), (3, 500)]` describes 1000 parents, half with one child and
    /// half with three.
    pub fn new(key: Key, classes: &[(u64, u64)]) -> Result<Self, Error> {
        let mut rows = 0u64;
        let mut total = 0u64;
        for &(weight, count) in classes {
            rows = rows.checked_add(count).ok_or(Error::TooManyRows)?;
            let sum = weight.checked_mul(count).and_then(|w| total.checked_add(w));
            total = sum.ok_or(Error::TotalOverflow)?;
        }
        if rows > MAX_ROWS {
            return Err(Error::TooManyRows);
        }
        let root = Node {
            id: 1,
            leaves: 0..rows.div_ceil(LEAF).max(1),
            offset: 0,
            counts: classes.iter().map(|c| c.1).collect(),
        };
        Ok(QuotaTree {
            splits: key.child("split"),
            shuffles: key.child("shuffle"),
            rows,
            total,
            weights: classes.iter().map(|c| c.0).collect(),
            index: vec![root],
        })
    }

    /// Precomputes upper levels of the tree, up to `max_nodes` nodes, to speed up random access.
    ///
    /// Results do not change. Each node takes about `64 + 8 * classes` bytes.
    #[must_use]
    pub fn with_index(mut self, max_nodes: usize) -> Self {
        while self.index.len() * 2 <= max_nodes && self.index.iter().any(|n| !n.is_leaf()) {
            let mut next = Vec::with_capacity(self.index.len() * 2);
            for node in std::mem::take(&mut self.index) {
                if node.is_leaf() {
                    next.push(node);
                } else {
                    next.extend(self.split(&node));
                }
            }
            self.index = next;
        }
        self
    }

    /// Number of rows.
    pub fn rows(&self) -> u64 {
        self.rows
    }

    /// Sum of all weights, known without generating anything.
    pub fn total(&self) -> u64 {
        self.total
    }

    /// Class, weight and running total of one row.
    ///
    /// # Panics
    /// If `row` is not below [`rows`](Self::rows).
    pub fn entry(&self, row: u64) -> Entry {
        assert!(row < self.rows, "row {row} out of range 0..{}", self.rows);
        self.scan(row..row + 1).next().expect("row is in range")
    }

    /// Sum of the weights of all rows before `row`; for a fan-out, the ID of its first child.
    ///
    /// Also accepts `row == rows()`, giving the total.
    ///
    /// # Panics
    /// If `row` is larger than [`rows`](Self::rows).
    pub fn offset(&self, row: u64) -> u64 {
        if row == self.rows {
            self.total
        } else {
            self.entry(row).offset
        }
    }

    /// The row whose span of the running total contains `position`, and the place within it.
    ///
    /// For a fan-out: the parent of child `position`, and which of its children it is.
    ///
    /// # Panics
    /// If `position` is not below [`total`](Self::total).
    pub fn locate(&self, position: u64) -> (u64, u64) {
        assert!(
            position < self.total,
            "position {position} out of range 0..{}",
            self.total
        );
        // The last node starting at or before the position; empty ones before it are skipped.
        let at = self.index.partition_point(|n| n.offset <= position) - 1;
        let leaf = self.descend(&self.index[at], |right| right.offset <= position);
        let mut classes = Vec::new();
        self.classes(&leaf, &mut classes);
        let mut offset = leaf.offset;
        for (i, &class) in classes.iter().enumerate() {
            let weight = self.weights[class as usize];
            if position - offset < weight {
                return (leaf.leaves.start * LEAF + i as u64, position - offset);
            }
            offset += weight;
        }
        unreachable!("position lies within the leaf")
    }

    /// Iterates over a range of rows, much faster than repeated [`entry`](Self::entry) calls.
    ///
    /// # Panics
    /// If the range ends after [`rows`](Self::rows).
    pub fn scan(&self, rows: Range<u64>) -> Scan<'_> {
        assert!(
            rows.end <= self.rows,
            "rows {rows:?} out of range 0..{}",
            self.rows
        );
        let mut scan = Scan {
            tree: self,
            rows,
            next_node: 0,
            pending: Vec::new(),
            classes: Vec::new(),
            at: 0,
            offset: 0,
        };
        if !scan.rows.is_empty() {
            let leaf = scan.rows.start / LEAF;
            let start = self.index.partition_point(|n| n.leaves.end <= leaf);
            scan.next_node = start;
            scan.load_leaf(leaf);
            let skipped = (scan.rows.start % LEAF) as usize;
            for &class in &scan.classes[..skipped] {
                scan.offset += self.weights[class as usize];
            }
            scan.at = skipped;
        }
        scan
    }

    fn descend(&self, from: &Node, go_right: impl Fn(&Node) -> bool) -> Node {
        let mut node = from.clone();
        while !node.is_leaf() {
            let [left, right] = self.split(&node);
            node = if go_right(&right) { right } else { left };
        }
        node
    }

    fn split(&self, node: &Node) -> [Node; 2] {
        let middle = node.leaves.start.midpoint(node.leaves.end);
        // Only the very last leaf can be partly filled, and it is never on the left.
        let mut open = (middle - node.leaves.start) * LEAF;
        let mut others: u64 = node.counts.iter().sum();
        let mut stream = self.splits.stream(node.id);
        let mut left_weight = 0;
        let mut right = node.counts.clone();
        let left: Box<[u64]> = node
            .counts
            .iter()
            .enumerate()
            .map(|(class, &count)| {
                others -= count;
                let taken = hypergeometric::sample(count, others, open, &mut stream);
                open -= taken;
                right[class] -= taken;
                left_weight += taken * self.weights[class];
                taken
            })
            .collect();
        let start = node.leaves.start;
        let end = node.leaves.end;
        [
            Node {
                id: node.id * 2,
                leaves: start..middle,
                offset: node.offset,
                counts: left,
            },
            Node {
                id: node.id * 2 + 1,
                leaves: middle..end,
                offset: node.offset + left_weight,
                counts: right,
            },
        ]
    }

    /// The class of every row in a leaf, in row order.
    fn classes(&self, leaf: &Node, out: &mut Vec<u32>) {
        out.clear();
        for (class, &count) in leaf.counts.iter().enumerate() {
            out.extend(std::iter::repeat_n(class as u32, count as usize));
        }
        let mut stream = self.shuffles.stream(leaf.leaves.start);
        for i in (1..out.len()).rev() {
            out.swap(i, stream.below(i as u64 + 1) as usize);
        }
    }
}

impl Node {
    fn is_leaf(&self) -> bool {
        self.leaves.end - self.leaves.start == 1
    }
}

/// Iterator returned by [`QuotaTree::scan`].
#[derive(Debug, Clone)]
pub struct Scan<'a> {
    tree: &'a QuotaTree,
    rows: Range<u64>,
    next_node: usize,
    /// Nodes still to visit, the nearest last.
    pending: Vec<Node>,
    classes: Vec<u32>,
    at: usize,
    offset: u64,
}

impl Scan<'_> {
    /// Moves to the given leaf, which must not be behind the current position.
    fn load_leaf(&mut self, leaf: u64) {
        loop {
            let node = self.pending.pop().unwrap_or_else(|| {
                self.next_node += 1;
                self.tree.index[self.next_node - 1].clone()
            });
            if node.leaves.end <= leaf {
                continue;
            }
            if node.is_leaf() {
                self.tree.classes(&node, &mut self.classes);
                self.offset = node.offset;
                self.at = 0;
                return;
            }
            let [left, right] = self.tree.split(&node);
            self.pending.push(right);
            self.pending.push(left);
        }
    }
}

impl Iterator for Scan<'_> {
    type Item = Entry;

    #[inline]
    fn next(&mut self) -> Option<Entry> {
        let row = self.rows.next()?;
        if self.at == self.classes.len() {
            self.load_leaf(row / LEAF);
        }
        let class = self.classes[self.at] as usize;
        let weight = self.tree.weights[class];
        let entry = Entry {
            row,
            class,
            weight,
            offset: self.offset,
        };
        self.at += 1;
        self.offset += weight;
        Some(entry)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.rows.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(classes: &[(u64, u64)]) -> QuotaTree {
        QuotaTree::new(Key::root(11), classes).unwrap()
    }

    #[test]
    fn scan_is_consistent_with_quotas_and_lookups() {
        for classes in [
            &[(1, 1)][..],
            &[(0, 300), (2, 5)],
            &[(0, 5000), (1, 3), (7, 5000), (3, 0)],
            &[(5, 256)],
            &[(5, 257), (0, 511)],
            &[(1, 700), (1, 700), (1_000_000, 1)],
        ] {
            let tree = tree(classes);
            let mut counts = vec![0; classes.len()];
            let mut offset = 0;
            for (row, entry) in tree.scan(0..tree.rows()).enumerate() {
                assert_eq!((entry.row, entry.offset), (row as u64, offset));
                assert_eq!(entry.weight, classes[entry.class].0);
                assert_eq!(tree.entry(entry.row), entry);
                if entry.weight > 0 {
                    let last = entry.weight - 1;
                    assert_eq!(tree.locate(offset), (entry.row, 0));
                    assert_eq!(tree.locate(offset + last), (entry.row, last));
                }
                counts[entry.class] += 1;
                offset += entry.weight;
            }
            assert_eq!(counts, classes.iter().map(|c| c.1).collect::<Vec<_>>());
            assert_eq!(
                (offset, tree.offset(tree.rows())),
                (tree.total(), tree.total())
            );
        }
    }

    #[test]
    fn index_changes_nothing_but_speed() {
        let plain = tree(&[(0, 40_000), (3, 30_001), (9, 20_000)]);
        for nodes in [0, 1, 2, 100, 1 << 20] {
            let indexed = plain.clone().with_index(nodes);
            assert!(indexed.index.len() <= nodes.max(1));
            assert!(
                plain
                    .scan(0..plain.rows())
                    .eq(indexed.scan(0..plain.rows()))
            );
            for p in (0..plain.total()).step_by(997) {
                assert_eq!(plain.locate(p), indexed.locate(p));
            }
            for row in (0..plain.rows()).step_by(997) {
                assert_eq!(plain.entry(row), indexed.entry(row));
            }
        }
    }

    #[test]
    fn empty_trees_and_ranges() {
        let empty = tree(&[]).with_index(10);
        assert_eq!((empty.rows(), empty.total(), empty.offset(0)), (0, 0, 0));
        assert_eq!(empty.scan(0..0).count(), 0);
        let some = tree(&[(1, 1000)]);
        assert_eq!(some.scan(1000..1000).count(), 0);
        assert_eq!(some.scan(256..512).count(), 256);
    }

    #[test]
    fn works_at_the_size_limit() {
        let tree = tree(&[(1, MAX_ROWS / 2), (4, MAX_ROWS / 2)]);
        for position in [0, tree.total() / 3, tree.total() - 1] {
            let (row, within) = tree.locate(position);
            assert_eq!(tree.offset(row) + within, position);
        }
        assert_eq!(tree.locate(tree.total() - 1).0, MAX_ROWS - 1);
    }

    #[test]
    fn rejects_overflow() {
        let new = |c: &[(u64, u64)]| QuotaTree::new(Key::root(0), c).unwrap_err();
        assert_eq!(new(&[(1, MAX_ROWS), (1, 1)]), Error::TooManyRows);
        assert_eq!(new(&[(u64::MAX, 2)]), Error::TotalOverflow);
    }

    #[test]
    fn small_arrangements_are_equally_likely() {
        // Three distinct rows have six orders, each expected 5000 times; sd is 65.
        let mut counts = std::collections::HashMap::new();
        for seed in 0..30_000 {
            let tree = QuotaTree::new(Key::root(seed), &[(1, 1), (2, 1), (3, 1)]).unwrap();
            let order: Vec<_> = tree.scan(0..3).map(|e| e.weight).collect();
            *counts.entry(order).or_insert(0i32) += 1;
        }
        assert_eq!(counts.len(), 6);
        assert!(
            counts.values().all(|c| (c - 5000).abs() < 300),
            "{counts:?}"
        );
    }

    /// Every arrangement of the classes must be equally likely, also across leaf borders.
    #[test]
    fn placement_is_unbiased() {
        let trials = 20_000;
        let (mut first, mut border) = (0.0, 0.0);
        for seed in 0..trials {
            let tree = QuotaTree::new(Key::root(seed), &[(0, 600), (1, 200)]).unwrap();
            first += tree.entry(0).weight as f64;
            border += (tree.entry(255).weight * tree.entry(256).weight) as f64;
        }
        let n = trials as f64;
        let (p, q) = (0.25, 0.25 * 199.0 / 799.0);
        assert!(
            (first / n - p).abs() < 4.0 * (p * (1.0 - p) / n).sqrt(),
            "{}",
            first / n
        );
        assert!(
            (border / n - q).abs() < 4.0 * (q * (1.0 - q) / n).sqrt(),
            "{}",
            border / n
        );
    }
}
