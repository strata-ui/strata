//! Virtualized lists (spec 11.9): the size of every row, measured or estimated, as a Fenwick
//! tree, so the offset of a row, the total size and the row at an offset cost O(log n) for
//! lists of millions of rows.

/// Most rows a virtual list keeps sizes for: 4 million rows cost 48 MB.
pub const MAX_ROWS: u32 = 1 << 22;

/// Row sizes of one virtual list.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    /// Fenwick tree over the row sizes (1-based).
    tree: Vec<f64>,
    /// Measured size per row; NaN while only estimated.
    measured: Vec<f32>,
    /// The size of rows not measured yet.
    estimate: f32,
}

impl Rows {
    /// Rows for `count` entries of `estimate` px each.
    pub fn new(count: u32, estimate: f32) -> Self {
        let count = count.min(MAX_ROWS) as usize;
        let estimate = if estimate.is_finite() {
            estimate.max(0.0)
        } else {
            0.0
        };
        let mut tree = vec![0.0; count + 1];
        // O(n) construction: each node passes its sum to its parent
        for i in 1..=count {
            tree[i] += f64::from(estimate);
            let parent = i + (i & i.wrapping_neg());
            if parent <= count {
                tree[parent] += tree[i];
            }
        }
        Self {
            tree,
            measured: vec![f32::NAN; count],
            estimate,
        }
    }

    /// Number of rows.
    pub fn len(&self) -> usize {
        self.measured.len()
    }

    /// Whether there are no rows.
    pub fn is_empty(&self) -> bool {
        self.measured.is_empty()
    }

    /// The estimate the rows were made with.
    pub fn estimate(&self) -> f32 {
        self.estimate
    }

    /// The current size of a row.
    pub fn size(&self, row: usize) -> f32 {
        match self.measured.get(row) {
            Some(m) if !m.is_nan() => *m,
            _ => self.estimate,
        }
    }

    /// Records the measured size of a row; returns how much it changed.
    pub fn measure(&mut self, row: usize, size: f32) -> f32 {
        if row >= self.len() || !size.is_finite() {
            return 0.0;
        }
        let size = size.max(0.0);
        let delta = size - self.size(row);
        self.measured[row] = size;
        if delta != 0.0 {
            let mut i = row + 1;
            while i < self.tree.len() {
                self.tree[i] += f64::from(delta);
                i += i & i.wrapping_neg();
            }
        }
        delta
    }

    /// The offset of a row: the sum of the sizes of all rows before it, exact in f64; callers
    /// subtract the scroll position before going to f32.
    pub fn offset(&self, row: usize) -> f64 {
        let mut i = row.min(self.len());
        let mut sum = 0.0f64;
        while i > 0 {
            sum += self.tree[i];
            i -= i & i.wrapping_neg();
        }
        sum
    }

    /// The total size of all rows.
    pub fn total(&self) -> f64 {
        self.offset(self.len())
    }

    /// Appends a row of `size` px in O(log n): its tree node sums the range it covers.
    fn push(&mut self, size: f32) {
        let i = self.tree.len().max(1);
        if self.tree.is_empty() {
            self.tree.push(0.0);
        }
        let low = i - (i & i.wrapping_neg());
        let mut sum = f64::from(size);
        let mut j = i - 1;
        while j > low {
            sum += self.tree[j];
            j -= j & j.wrapping_neg();
        }
        self.tree.push(sum);
        self.measured.push(f32::NAN);
    }

    /// Makes the rows fit `count` and `estimate` (spec 11.9): a smaller count starts over, a
    /// larger one appends estimated rows, a new estimate keeps the measured rows.
    pub fn fit(&mut self, count: u32, estimate: f32) {
        let count = count.min(MAX_ROWS) as usize;
        let estimate = if estimate.is_finite() {
            estimate.max(0.0)
        } else {
            0.0
        };
        if count < self.len() {
            *self = Self::new(u32::try_from(count).unwrap_or(0), estimate);
            return;
        }
        if estimate.to_bits() != self.estimate.to_bits() {
            let measured = std::mem::take(&mut self.measured);
            *self = Self::new(u32::try_from(measured.len()).unwrap_or(0), estimate);
            for (row, m) in measured.into_iter().enumerate() {
                if !m.is_nan() {
                    self.measure(row, m);
                }
            }
        }
        while self.len() < count {
            self.push(estimate);
        }
    }

    /// The row at `offset`: the first row whose end lies past it (binary lifting).
    pub fn row_at(&self, offset: f64) -> usize {
        let n = self.len();
        if n == 0 {
            return 0;
        }
        let target = offset.max(0.0);
        let mut pos = 0usize;
        let mut rest = target;
        let mut step = n.next_power_of_two();
        while step > 0 {
            let next = pos + step;
            if next <= n && self.tree[next] <= rest {
                pos = next;
                rest -= self.tree[next];
            }
            step >>= 1;
        }
        pos.min(n - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_follow_estimates_and_measurements() {
        let mut rows = Rows::new(1_000_000, 32.0);
        assert_eq!(rows.len(), 1_000_000);
        assert_eq!(rows.offset(10).to_bits(), 320f64.to_bits());
        assert_eq!(rows.total().to_bits(), 32_000_000f64.to_bits());
        assert_eq!(rows.row_at(0.0), 0);
        assert_eq!(rows.row_at(31.9), 0);
        assert_eq!(rows.row_at(32.0), 1);
        assert_eq!(rows.row_at(1e12), 999_999);
        assert_eq!(rows.measure(3, 50.0).to_bits(), 18f32.to_bits());
        assert_eq!(rows.offset(4).to_bits(), 146f64.to_bits());
        assert_eq!(rows.row_at(100.0), 3);
        assert_eq!(rows.row_at(146.0), 4);
        assert_eq!(rows.size(3).to_bits(), 50f32.to_bits());
        assert_eq!(rows.size(4).to_bits(), 32f32.to_bits());
    }

    #[test]
    fn growing_and_a_new_estimate_keep_measurements() {
        let mut rows = Rows::new(5, 10.0);
        rows.measure(2, 30.0);
        // growth appends in place: the same sums as a tree built at once
        rows.fit(13, 10.0);
        let mut fresh = Rows::new(13, 10.0);
        fresh.measure(2, 30.0);
        for row in 0..=13 {
            assert_eq!(
                rows.offset(row).to_bits(),
                fresh.offset(row).to_bits(),
                "row {row}"
            );
        }
        // a new estimate changes the unmeasured rows only
        rows.fit(13, 20.0);
        assert_eq!(rows.size(2).to_bits(), 30f32.to_bits());
        assert_eq!(rows.total().to_bits(), (12.0f64 * 20.0 + 30.0).to_bits());
        // a smaller count starts over
        rows.fit(4, 20.0);
        assert_eq!(rows.size(2).to_bits(), 20f32.to_bits());
    }

    #[test]
    fn limits_hold() {
        let rows = Rows::new(u32::MAX, f32::NAN);
        assert_eq!(rows.len(), MAX_ROWS as usize);
        assert_eq!(rows.total().to_bits(), 0f64.to_bits());
        let empty = Rows::new(0, 32.0);
        assert!(empty.is_empty());
        assert_eq!(empty.row_at(10.0), 0);
    }
}
