// SPDX-License-Identifier: GPL-3.0-only
// Copyright (c) 2026 appliedappliance GmbH
//! LED arrangement / topology.
//!
//! A [`Layout`] describes how the flat LED index space maps onto a physical
//! arrangement. 1D effects only care about the total count; 2D effects render
//! into a `width x height` grid and rely on [`Layout::index`] to translate
//! `(x, y)` coordinates into the linear wire order (handling serpentine
//! wiring), so they never need to know how the strip is physically routed.

/// Physical LED arrangement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// A single linear strip of `count` LEDs.
    Strip { count: usize },
    /// A 2D matrix of `width` columns by `height` rows.
    ///
    /// When `serpentine` is true, odd rows are wired right-to-left (boustrophedon
    /// wiring common in addressable LED panels); otherwise every row runs
    /// left-to-right (progressive wiring).
    Matrix {
        width: usize,
        height: usize,
        serpentine: bool,
    },
    /// A closed ring of `count` LEDs. Topologically a strip whose ends meet;
    /// the continuity is exploited by ring-aware effects.
    Ring { count: usize },
}

impl Default for Layout {
    fn default() -> Self {
        Self::Strip { count: 300 }
    }
}

impl Layout {
    /// Total number of LEDs in this layout.
    #[inline]
    pub fn led_count(&self) -> usize {
        match *self {
            Layout::Strip { count } | Layout::Ring { count } => count,
            Layout::Matrix { width, height, .. } => width * height,
        }
    }

    /// Grid width (columns). Strip and ring are treated as a single row.
    #[inline]
    pub fn width(&self) -> usize {
        match *self {
            Layout::Strip { count } | Layout::Ring { count } => count,
            Layout::Matrix { width, .. } => width,
        }
    }

    /// Grid height (rows). Strip and ring are a single row.
    #[inline]
    pub fn height(&self) -> usize {
        match *self {
            Layout::Strip { .. } | Layout::Ring { .. } => 1,
            Layout::Matrix { height, .. } => height,
        }
    }

    /// Whether this layout is a true 2D grid (height > 1).
    #[inline]
    pub fn is_2d(&self) -> bool {
        matches!(*self, Layout::Matrix { height, .. } if height > 1)
    }

    /// Map a `(x, y)` grid coordinate to its linear LED index in wire order.
    ///
    /// Coordinates outside the grid are clamped to the nearest edge so callers
    /// can index defensively without panicking. For strip/ring layouts `y` is
    /// ignored and `x` is the position along the strip.
    #[inline]
    pub fn index(&self, x: usize, y: usize) -> usize {
        match *self {
            Layout::Strip { count } | Layout::Ring { count } => x.min(count.saturating_sub(1)),
            Layout::Matrix {
                width,
                height,
                serpentine,
            } => {
                if width == 0 || height == 0 {
                    return 0;
                }
                let x = x.min(width - 1);
                let y = y.min(height - 1);
                let col = if serpentine && y % 2 == 1 {
                    // Odd rows run right-to-left.
                    width - 1 - x
                } else {
                    x
                };
                y * width + col
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_index_is_identity() {
        let l = Layout::Strip { count: 10 };
        assert_eq!(l.led_count(), 10);
        assert_eq!(l.width(), 10);
        assert_eq!(l.height(), 1);
        assert!(!l.is_2d());
        assert_eq!(l.index(0, 0), 0);
        assert_eq!(l.index(7, 0), 7);
        // y is ignored for strips
        assert_eq!(l.index(3, 5), 3);
        // out-of-range x clamps to last LED
        assert_eq!(l.index(99, 0), 9);
    }

    #[test]
    fn ring_behaves_like_strip_for_indexing() {
        let l = Layout::Ring { count: 16 };
        assert_eq!(l.led_count(), 16);
        assert_eq!(l.height(), 1);
        assert_eq!(l.index(5, 0), 5);
        assert_eq!(l.index(100, 0), 15);
    }

    #[test]
    fn matrix_progressive_wiring() {
        let l = Layout::Matrix {
            width: 4,
            height: 3,
            serpentine: false,
        };
        assert_eq!(l.led_count(), 12);
        assert_eq!(l.width(), 4);
        assert_eq!(l.height(), 3);
        assert!(l.is_2d());
        // Every row left-to-right.
        assert_eq!(l.index(0, 0), 0);
        assert_eq!(l.index(3, 0), 3);
        assert_eq!(l.index(0, 1), 4);
        assert_eq!(l.index(3, 1), 7);
        assert_eq!(l.index(2, 2), 10);
    }

    #[test]
    fn matrix_serpentine_wiring() {
        let l = Layout::Matrix {
            width: 4,
            height: 3,
            serpentine: true,
        };
        // Row 0 left-to-right.
        assert_eq!(l.index(0, 0), 0);
        assert_eq!(l.index(3, 0), 3);
        // Row 1 right-to-left: x=0 -> last in row.
        assert_eq!(l.index(0, 1), 7);
        assert_eq!(l.index(3, 1), 4);
        // Row 2 left-to-right again.
        assert_eq!(l.index(0, 2), 8);
        assert_eq!(l.index(3, 2), 11);
    }

    #[test]
    fn matrix_clamps_out_of_range() {
        let l = Layout::Matrix {
            width: 4,
            height: 3,
            serpentine: true,
        };
        // x and y clamp into the grid.
        assert_eq!(l.index(99, 99), l.index(3, 2));
    }

    #[test]
    fn degenerate_matrix_is_safe() {
        let l = Layout::Matrix {
            width: 0,
            height: 0,
            serpentine: false,
        };
        assert_eq!(l.led_count(), 0);
        assert_eq!(l.index(0, 0), 0);
    }
}
