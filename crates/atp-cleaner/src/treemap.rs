//! Disk treemap.
//!
//! Turns a `ScanSummary` into a hierarchy whose rectangle areas are
//! proportional to the bytes it found, so the dashboard can show *where* the
//! reclaimable space actually lives instead of a flat list of sizes.
//!
//! The layout is the squarified treemap algorithm (Bruls, Huizing & van Wijk,
//! 2000): rectangles are kept as square as possible, which is what makes a
//! treemap readable. It is a pure function of the values and the container, so
//! it is tested without touching the filesystem.

use crate::scanner::{CategoryScanResult, RuleScanResult, ScanSummary};
use serde::{Deserialize, Serialize};

/// A rectangle in normalized 0..1 space, relative to its parent.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const FULL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
    const ZERO: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 0.0,
        h: 0.0,
    };

    fn area(&self) -> f64 {
        self.w * self.h
    }

    /// True when `other` sits inside this rect, within a rounding tolerance.
    pub fn contains(&self, other: &Rect) -> bool {
        const EPS: f64 = 1e-9;
        other.x >= self.x - EPS
            && other.y >= self.y - EPS
            && other.x + other.w <= self.x + self.w + EPS
            && other.y + other.h <= self.y + self.h + EPS
    }
}

/// What level of the hierarchy a node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreemapKind {
    Root,
    Category,
    Rule,
    Path,
}

/// One rectangle in the treemap.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TreemapNode {
    pub id: String,
    pub label: String,
    pub kind: TreemapKind,
    pub bytes: u64,
    /// Fraction of the parent's bytes, 0..1.
    pub share: f64,
    pub rect: Rect,
    pub children: Vec<TreemapNode>,
}

/// The maximum number of leaf paths shown per rule, so a single huge cache
/// cannot flood the render with thousands of rectangles.
const MAX_PATHS_PER_RULE: usize = 12;

/// Builds the treemap for a scan result.
///
/// Categories and rules with nothing to contribute are omitted: an empty
/// rectangle carries no information and pushes the real content smaller.
pub fn build_treemap(summary: &ScanSummary) -> TreemapNode {
    let total = summary.total_reclaimable_bytes;

    let mut categories: Vec<&CategoryScanResult> = summary
        .categories
        .iter()
        .filter(|c| c.reclaimable_bytes > 0)
        .collect();
    // Largest first, so the biggest area gets the most square placement.
    categories.sort_by(|a, b| b.reclaimable_bytes.cmp(&a.reclaimable_bytes));

    let mut children = Vec::new();
    if total > 0 {
        let values: Vec<(usize, u64)> = categories
            .iter()
            .enumerate()
            .map(|(i, c)| (i, c.reclaimable_bytes))
            .collect();
        let rects = squarify(&values, Rect::FULL, total);

        for ((cat, rect), _) in categories.iter().zip(rects.iter()).zip(0..) {
            children.push(TreemapNode {
                id: cat.category_id.clone(),
                label: cat.display_name.clone(),
                kind: TreemapKind::Category,
                bytes: cat.reclaimable_bytes,
                share: cat.reclaimable_bytes as f64 / total as f64,
                rect: *rect,
                children: rule_nodes(cat, *rect),
            });
        }
    }

    TreemapNode {
        id: "root".into(),
        label: "Reclaimable space".into(),
        kind: TreemapKind::Root,
        bytes: total,
        share: 1.0,
        rect: Rect::FULL,
        children,
    }
}

/// Lays the rules of a category out inside the category's own rectangle, then
/// hangs the sample paths off each rule.
fn rule_nodes(cat: &CategoryScanResult, container: Rect) -> Vec<TreemapNode> {
    let cat_bytes = cat.reclaimable_bytes;
    let mut rules: Vec<&RuleScanResult> = cat
        .rules
        .iter()
        .filter(|r| r.reclaimable_bytes > 0)
        .collect();
    rules.sort_by(|a, b| b.reclaimable_bytes.cmp(&a.reclaimable_bytes));

    if rules.is_empty() || cat_bytes == 0 {
        return Vec::new();
    }

    let values: Vec<(usize, u64)> = rules
        .iter()
        .enumerate()
        .map(|(i, r)| (i, r.reclaimable_bytes))
        .collect();
    let rects = squarify(&values, container, cat_bytes);

    rules
        .into_iter()
        .zip(rects)
        .map(|(rule, rect)| TreemapNode {
            id: rule.rule_id.clone(),
            label: rule.name.clone(),
            kind: TreemapKind::Rule,
            bytes: rule.reclaimable_bytes,
            share: rule.reclaimable_bytes as f64 / cat_bytes as f64,
            rect,
            children: leaf_paths(rule),
        })
        .collect()
}

/// The few sample paths of a rule, for texture. Their byte figure is zero
/// because a sample is not the whole rule.
fn leaf_paths(rule: &RuleScanResult) -> Vec<TreemapNode> {
    rule.sample_paths
        .iter()
        .take(MAX_PATHS_PER_RULE)
        .enumerate()
        .map(|(i, path)| TreemapNode {
            id: format!("{}#{i}", rule.rule_id),
            label: path.display().to_string(),
            kind: TreemapKind::Path,
            bytes: 0,
            share: 0.0,
            rect: Rect::FULL,
            children: Vec::new(),
        })
        .collect()
}

/// Lays `values` out inside `container`, largest first, keeping rects square.
///
/// Returns one rect per input, in the input's order. The rects tile the
/// container exactly, never overlap, and have areas proportional to their
/// values. A degenerate input (empty, or a zero total) returns zero rects,
/// because a degenerate container has no meaningful layout.
pub fn squarify(values: &[(usize, u64)], container: Rect, total: u64) -> Vec<Rect> {
    let n = values.len();
    if n == 0 || total == 0 || container.area() <= 0.0 {
        return vec![Rect::ZERO; n];
    }

    // Sort by descending size; the algorithm is defined over that order.
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| values[b].1.cmp(&values[a].1));

    let scale = container.area() / total as f64;
    let area_of = |i: usize| values[i].1 as f64 * scale;

    let mut result = vec![Rect::ZERO; n];
    let mut free = container;
    let mut row: Vec<usize> = Vec::new();
    let mut pos = 0usize;

    while pos < order.len() {
        let candidate = order[pos];
        let trial: Vec<f64> = row.iter().map(|&i| area_of(i)).collect();
        let mut with_next = trial.clone();
        with_next.push(area_of(candidate));

        // Keep adding while the row gets squarer; the moment it would worsen,
        // lay the row out and start the next one.
        if row.is_empty() || row_ratio(&with_next, free) <= row_ratio(&trial, free) {
            row.push(candidate);
            pos += 1;
        } else {
            lay_row(&row, &mut free, &area_of, &mut result);
            row.clear();
        }
    }
    if !row.is_empty() {
        lay_row(&row, &mut free, &area_of, &mut result);
    }

    result
}

/// The worst aspect ratio a row would produce if laid along the free space's
/// short side.
fn row_ratio(areas: &[f64], free: Rect) -> f64 {
    let sum: f64 = areas.iter().sum();
    let side = free.w.min(free.h);
    if sum <= 0.0 || side <= 0.0 {
        return f64::MAX;
    }
    let thickness = sum / side;
    areas
        .iter()
        .map(|&a| {
            let along = a / thickness;
            (along.max(thickness) / along.min(thickness)).max(1.0)
        })
        .fold(1.0f64, f64::max)
}

/// Lays a row out along the short side of the free space and consumes it.
fn lay_row(row: &[usize], free: &mut Rect, area_of: &impl Fn(usize) -> f64, result: &mut [Rect]) {
    let row_area: f64 = row.iter().map(|&i| area_of(i)).sum();
    if row_area <= 0.0 {
        return;
    }

    if free.w <= free.h {
        // Width is the short side: items slice across it, the row costs height.
        let thickness = (row_area / free.w).min(free.h);
        let mut x = free.x;
        for &i in row {
            let w = (area_of(i) / thickness.max(f64::EPSILON)).min(free.x + free.w - x);
            result[i] = Rect {
                x,
                y: free.y,
                w,
                h: thickness,
            };
            x += w;
        }
        free.y += thickness;
        free.h -= thickness;
    } else {
        // Height is the short side: items stack down it, the row costs width.
        let thickness = (row_area / free.h).min(free.w);
        let mut y = free.y;
        for &i in row {
            let h = (area_of(i) / thickness.max(f64::EPSILON)).min(free.y + free.h - y);
            result[i] = Rect {
                x: free.x,
                y,
                w: thickness,
                h,
            };
            y += h;
        }
        free.x += thickness;
        free.w -= thickness;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn container() -> Rect {
        Rect::FULL
    }

    fn covered(rects: &[Rect]) -> f64 {
        rects.iter().map(|r| r.area()).sum()
    }

    #[test]
    fn test_empty_input_yields_no_rects() {
        assert!(squarify(&[], container(), 100).is_empty());
    }

    #[test]
    fn test_zero_total_yields_zero_rects() {
        let values = vec![(0usize, 0u64), (1, 0)];
        let rects = squarify(&values, container(), 0);
        assert_eq!(covered(&rects), 0.0);
    }

    #[test]
    fn test_areas_are_proportional_to_values() {
        let values = vec![(0usize, 300u64), (1, 100), (2, 100)];
        let rects = squarify(&values, container(), 500);
        for (rect, want) in rects.iter().zip([0.6f64, 0.2, 0.2]) {
            assert!(
                (rect.area() - want).abs() < 1e-6,
                "area {} wanted {want}",
                rect.area()
            );
        }
    }

    #[test]
    fn test_rects_tile_the_container_exactly() {
        let values = vec![(0usize, 5u64), (1, 3), (2, 2), (3, 1)];
        let rects = squarify(&values, container(), 11);
        assert!((covered(&rects) - 1.0).abs() < 1e-6);
        for r in &rects {
            assert!(container().contains(r), "rect escaped: {r:?}");
        }
    }

    #[test]
    fn test_rects_do_not_overlap() {
        let values = vec![(0usize, 10u64), (1, 7), (2, 4), (3, 3), (4, 1)];
        let rects = squarify(&values, container(), 25);
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let (a, b) = (rects[i], rects[j]);
                let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(
                    ox.max(0.0) * oy.max(0.0) < 1e-9,
                    "rects {i} and {j} overlap"
                );
            }
        }
    }

    #[test]
    fn test_single_value_fills_the_container() {
        let rects = squarify(&[(0usize, 42u64)], container(), 42);
        assert!((rects[0].area() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn test_many_small_values_stay_square() {
        // The point of squarify: several values keep a low aspect ratio, where
        // a naive left-to-right strip would reach 8:1.
        let values: Vec<(usize, u64)> = (0..8).map(|i| (i, 100)).collect();
        let rects = squarify(&values, container(), 800);

        let worst = rects
            .iter()
            .map(|r| (r.w.max(r.h) / r.w.min(r.h)).max(1.0))
            .fold(0.0f64, f64::max);
        assert!(worst < 4.0, "squarify produced an aspect ratio of {worst}");
    }

    #[test]
    fn test_two_unequal_values_split_by_area() {
        let rects = squarify(&[(0usize, 75u64), (1, 25)], container(), 100);
        assert!((rects[0].area() - 0.75).abs() < 1e-6);
        assert!((rects[1].area() - 0.25).abs() < 1e-6);
    }

    #[test]
    fn test_works_in_a_non_unit_container() {
        let c = Rect {
            x: 0.25,
            y: 0.1,
            w: 0.5,
            h: 0.4,
        };
        let rects = squarify(&[(0usize, 1u64), (1, 3)], c, 4);
        for r in &rects {
            assert!(c.contains(r), "rect escaped: {r:?}");
        }
        assert!((covered(&rects) - c.area()).abs() < 1e-6);
    }

    #[test]
    fn test_result_index_matches_input_order() {
        let values = vec![(0usize, 100u64), (1, 300), (2, 100)];
        let rects = squarify(&values, container(), 500);
        assert!(rects[1].area() > rects[0].area());
        assert!((rects[0].area() - rects[2].area()).abs() < 1e-9);
    }

    #[test]
    fn test_skewed_values_stay_readable() {
        // One dominant area plus a long tail, the real shape of a scan: the
        // big one should take most of the square and the tail must not become
        // unreadable slivers.
        let mut values: Vec<(usize, u64)> = vec![(0, 5000)];
        values.extend((1..=9).map(|i| (i, 40)));
        let total: u64 = values.iter().map(|v| v.1).sum();
        let rects = squarify(&values, container(), total);

        assert!((rects[0].area() - 5000.0 / total as f64).abs() < 1e-6);
        let worst = rects
            .iter()
            .map(|r| (r.w.max(r.h) / r.w.min(r.h)).max(1.0))
            .fold(0.0f64, f64::max);
        assert!(worst < 6.0, "the tail became unreadable: {worst}");
    }
}
