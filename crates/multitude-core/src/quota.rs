use crate::{Error, Key, Permutation};

/// Assigns rows to categories such that every category gets an exact number of rows.
///
/// Rows are in random order, yet both directions are direct lookups: the category of a row,
/// and the j-th row of a category. The latter makes conditional references cheap,
/// for example "a random customer from the EU".
#[derive(Debug, Clone)]
pub struct Quota {
    /// `starts[c]..starts[c + 1]` are the ranks belonging to category `c`.
    starts: Box<[u64]>,
    order: Permutation,
}

impl Quota {
    /// `counts[c]` is the number of rows in category `c`. Counts may be zero.
    pub fn new(key: Key, counts: &[u64]) -> Result<Self, Error> {
        let mut starts = Vec::with_capacity(counts.len() + 1);
        let mut total = 0u64;
        starts.push(0);
        for &count in counts {
            total = total.checked_add(count).ok_or(Error::TooManyRows)?;
            starts.push(total);
        }
        Ok(Quota {
            starts: starts.into(),
            order: Permutation::new(key, total)?,
        })
    }

    /// Total number of rows.
    pub fn rows(&self) -> u64 {
        self.order.len()
    }

    /// Number of categories.
    pub fn categories(&self) -> usize {
        self.starts.len() - 1
    }

    /// Number of rows in a category.
    pub fn count(&self, category: usize) -> u64 {
        self.starts[category + 1] - self.starts[category]
    }

    /// The category of a row.
    ///
    /// # Panics
    /// If `row` is not below [`rows`](Self::rows).
    #[inline]
    pub fn category(&self, row: u64) -> usize {
        let rank = self.order.apply(row);
        self.starts.partition_point(|&start| start <= rank) - 1
    }

    /// The `index`-th row of a category, in random but fixed order.
    ///
    /// # Panics
    /// If `index` is not below [`count(category)`](Self::count).
    #[inline]
    pub fn select(&self, category: usize, index: u64) -> u64 {
        assert!(
            index < self.count(category),
            "category {category} has no row {index}"
        );
        self.order.invert(self.starts[category] + index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_exact_and_select_enumerates_each_category() {
        let counts = [0, 7, 3000, 0, 1, 12_000, 0];
        let quota = Quota::new(Key::root(1), &counts).unwrap();
        let mut seen = vec![0; counts.len()];
        (0..quota.rows()).for_each(|row| seen[quota.category(row)] += 1);
        assert_eq!(seen, counts);
        for (category, &count) in counts.iter().enumerate() {
            let mut rows: Vec<_> = (0..count).map(|i| quota.select(category, i)).collect();
            assert!(rows.iter().all(|&row| quota.category(row) == category));
            rows.sort_unstable();
            rows.dedup();
            assert_eq!(rows.len() as u64, count);
        }
    }

    #[test]
    fn rejects_overflow_and_accepts_empty() {
        assert_eq!(
            Quota::new(Key::root(1), &[u64::MAX, 1]).unwrap_err(),
            Error::TooManyRows
        );
        assert_eq!(Quota::new(Key::root(1), &[]).unwrap().rows(), 0);
    }
}
