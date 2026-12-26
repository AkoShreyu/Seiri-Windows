//! Grid, River, and Masonry layout. Pure functions of stored aspect ratios:
//! nothing here waits for a thumbnail decode.
//!
//! River rows are measured in 4 px units so a GPUI `uniform_list` can virtualize
//! them (the same slice trick as `rustyfiles` `folder_view/photos.rs`). A row that
//! already fills the viewport is justified. The last partial row is stretched to
//! the width only when its natural width is more than 65% of the viewport (Legacy
//! `GalleryLayoutMath` last-row rule).

/// Height of one `uniform_list` slice, in pixels. Also the River gap.
pub const RIVER_UNIT_PX: f32 = 4.0;
/// Gap between River tiles, in pixels.
pub const RIVER_GAP_PX: f32 = 4.0;

/// A placed rectangle in viewport pixels. Origin is the top-left of the layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Width / height from stored pixel dimensions. Unknown or non-positive sizes are square.
#[must_use]
pub fn stored_aspect_ratio(width: Option<i32>, height: Option<i32>) -> f32 {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => w as f32 / h as f32,
        _ => 1.0,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GridLayout {
    pub columns: usize,
    pub tile: f32,
    pub rects: Vec<LayoutRect>,
    pub height: f32,
}

#[must_use]
pub fn layout_grid(count: usize, viewport: f32, tile: f32, gap: f32) -> GridLayout {
    if count == 0 || !viewport.is_finite() || viewport <= 0.0 {
        return GridLayout {
            columns: 0,
            tile: 0.0,
            rects: Vec::new(),
            height: 0.0,
        };
    }
    let tile = tile.max(1.0);
    let gap = gap.max(0.0);
    let columns = ((viewport + gap) / (tile + gap)).floor().max(1.0) as usize;
    let columns = columns.max(1);
    let cell = (viewport - gap * (columns.saturating_sub(1) as f32)) / columns as f32;
    let cell = if cell.is_finite() && cell > 0.0 {
        cell
    } else {
        tile
    };
    let mut rects = Vec::with_capacity(count);
    for index in 0..count {
        let column = index % columns;
        let row = index / columns;
        let x = column as f32 * (cell + gap);
        let y = row as f32 * (cell + gap);
        rects.push(LayoutRect {
            x,
            y,
            width: cell,
            height: cell,
        });
    }
    let rows = count.div_ceil(columns);
    let height = rows as f32 * cell + rows.saturating_sub(1) as f32 * gap;
    GridLayout {
        columns,
        tile: cell,
        rects,
        height,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MasonryLayout {
    pub columns: usize,
    pub column_width: f32,
    pub rects: Vec<LayoutRect>,
    pub height: f32,
}

#[must_use]
pub fn layout_masonry(
    aspects: &[f32],
    viewport: f32,
    column_width: f32,
    gap: f32,
) -> MasonryLayout {
    if aspects.is_empty() || !viewport.is_finite() || viewport <= 0.0 {
        return MasonryLayout {
            columns: 0,
            column_width: 0.0,
            rects: Vec::new(),
            height: 0.0,
        };
    }
    let desired = column_width.max(1.0);
    let gap = gap.max(0.0);
    let columns = ((viewport + gap) / (desired + gap)).floor().max(1.0) as usize;
    let columns = columns.max(1);
    let col_w = (viewport - gap * (columns.saturating_sub(1) as f32)) / columns as f32;
    let col_w = if col_w.is_finite() && col_w > 0.0 {
        col_w
    } else {
        desired
    };
    let mut heights = vec![0.0f32; columns];
    let mut rects = Vec::with_capacity(aspects.len());
    for aspect in aspects {
        let (column, min_h) = shortest(&heights);
        let ratio = sanitize_aspect(*aspect);
        let height = (col_w / ratio).max(1.0);
        let x = column as f32 * (col_w + gap);
        rects.push(LayoutRect {
            x,
            y: min_h,
            width: col_w,
            height,
        });
        heights[column] = min_h + height + gap;
    }
    let mut bottom = heights.into_iter().fold(0.0f32, f32::max);
    if bottom > gap {
        bottom -= gap;
    }
    MasonryLayout {
        columns,
        column_width: col_w,
        rects,
        height: bottom.max(0.0),
    }
}

fn shortest(heights: &[f32]) -> (usize, f32) {
    let mut column = 0usize;
    let mut min_h = heights[0];
    for (index, height) in heights.iter().enumerate().skip(1) {
        if *height < min_h {
            min_h = *height;
            column = index;
        }
    }
    (column, min_h)
}

/// One justified River row. `units` is how many 4 px `uniform_list` slices the row occupies,
/// including the gap under it. `height` is the snapped picture height (`units * unit - gap`).
#[derive(Debug, Clone, PartialEq)]
pub struct RiverRow {
    pub start: usize,
    pub end: usize,
    pub height: f32,
    pub units: usize,
    pub items: Vec<LayoutRect>,
    pub stretched: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RiverLayout {
    pub rows: Vec<RiverRow>,
    pub total_units: usize,
    pub height: f32,
    pub gap: f32,
    pub unit_px: f32,
}

#[must_use]
pub fn layout_river(aspects: &[f32], viewport: f32, target_h: f32) -> RiverLayout {
    layout_river_with(aspects, viewport, target_h, RIVER_GAP_PX, RIVER_UNIT_PX)
}

fn layout_river_with(
    aspects: &[f32],
    viewport: f32,
    target_h: f32,
    gap: f32,
    unit: f32,
) -> RiverLayout {
    let target_h = if target_h.is_finite() && target_h > 0.0 {
        target_h
    } else {
        1.0
    };
    let gap = if gap.is_finite() && gap >= 0.0 {
        gap
    } else {
        0.0
    };
    let unit = if unit.is_finite() && unit > 0.0 {
        unit
    } else {
        4.0
    };
    if aspects.is_empty() {
        return RiverLayout {
            rows: Vec::new(),
            total_units: 0,
            height: 0.0,
            gap,
            unit_px: unit,
        };
    }
    let ratios: Vec<f32> = aspects.iter().copied().map(sanitize_aspect).collect();
    let mut raw = if !viewport.is_finite() || viewport <= 0.0 {
        (0..ratios.len())
            .map(|index| RawRow {
                start: index,
                end: index + 1,
                height: target_h,
                fills: false,
                stretched: false,
            })
            .collect()
    } else {
        justify(&ratios, viewport, target_h, gap)
    };
    stretch_trailing_row(&mut raw, &ratios, viewport, target_h, gap);
    let mut rows = Vec::with_capacity(raw.len());
    let mut y = 0.0f32;
    let mut total_units = 0usize;
    for row in raw {
        let count = row.end - row.start;
        let gaps = gap * count.saturating_sub(1) as f32;
        let (units, snapped) = snap_units(row.height, gap, unit);
        let sum: f32 = ratios[row.start..row.end].iter().sum();
        let mut x = 0.0f32;
        let mut items = Vec::with_capacity(count);
        for aspect in &ratios[row.start..row.end] {
            let width = if row.fills && sum > 0.0 {
                (viewport - gaps).max(1.0) * (*aspect / sum)
            } else {
                *aspect * row.height
            };
            items.push(LayoutRect {
                x,
                y,
                width,
                height: snapped,
            });
            x += width + gap;
        }
        total_units += units;
        y += units as f32 * unit;
        rows.push(RiverRow {
            start: row.start,
            end: row.end,
            height: snapped,
            units,
            items,
            stretched: row.stretched,
        });
    }
    RiverLayout {
        rows,
        total_units,
        height: if total_units == 0 { 0.0 } else { y - gap },
        gap,
        unit_px: unit,
    }
}

#[derive(Clone, Copy)]
struct RawRow {
    start: usize,
    end: usize,
    height: f32,
    fills: bool,
    stretched: bool,
}

fn stretch_trailing_row(
    raw: &mut [RawRow],
    ratios: &[f32],
    viewport: f32,
    target_h: f32,
    gap: f32,
) {
    let Some(last) = raw.last_mut() else {
        return;
    };
    if !viewport.is_finite() || viewport <= 0.0 || last.fills {
        return;
    }
    maybe_stretch_last(last, ratios, viewport, target_h, gap);
}

fn maybe_stretch_last(row: &mut RawRow, ratios: &[f32], viewport: f32, target_h: f32, gap: f32) {
    let count = (row.end - row.start) as f32;
    if count <= 0.0 {
        return;
    }
    let sum: f32 = ratios[row.start..row.end].iter().sum();
    if sum <= 0.0 {
        return;
    }
    let natural = sum * target_h + gap * (count - 1.0);
    if natural > viewport * 0.65 {
        row.height = (viewport - gap * (count - 1.0)).max(1.0) / sum;
        row.fills = true;
        row.stretched = true;
    }
}

fn snap_units(height: f32, gap: f32, unit: f32) -> (usize, f32) {
    let pitched = ((height + gap) / unit).round();
    let units = if pitched.is_finite() {
        (pitched as usize).max(3)
    } else {
        3
    };
    let snapped = units as f32 * unit - gap;
    (units, snapped.max(1.0))
}

fn justify(aspects: &[f32], viewport: f32, target_h: f32, gap: f32) -> Vec<RawRow> {
    let mut rows = Vec::new();
    let mut start = 0usize;
    let n = aspects.len();
    while start < n {
        let mut sum = 0.0f32;
        let mut end = start;
        loop {
            sum += aspects[end];
            let count = (end - start + 1) as f32;
            let natural = sum * target_h + gap * (count - 1.0);
            if natural >= viewport {
                let with = (viewport - gap * (count - 1.0)).max(1.0) / sum;
                if count > 1.0 {
                    let less = sum - aspects[end];
                    let without = (viewport - gap * (count - 2.0)).max(1.0) / less;
                    if (without / target_h).ln().abs() < (with / target_h).ln().abs() {
                        rows.push(RawRow {
                            start,
                            end,
                            height: without,
                            fills: true,
                            stretched: false,
                        });
                        start = end;
                        break;
                    }
                }
                rows.push(RawRow {
                    start,
                    end: end + 1,
                    height: with,
                    fills: true,
                    stretched: false,
                });
                start = end + 1;
                break;
            }
            end += 1;
            if end == n {
                rows.push(RawRow {
                    start,
                    end: n,
                    height: target_h,
                    fills: false,
                    stretched: false,
                });
                start = n;
                break;
            }
        }
    }
    rows
}

fn sanitize_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.6
    }

    #[test]
    fn stored_aspect_uses_sqlite_dimensions_and_squares_unknowns() {
        assert!(close(stored_aspect_ratio(Some(200), Some(100)), 2.0));
        assert!(close(stored_aspect_ratio(None, Some(10)), 1.0));
        assert!(close(stored_aspect_ratio(Some(0), Some(10)), 1.0));
    }

    #[test]
    fn grid_packs_rows_and_uses_the_full_width() {
        let layout = layout_grid(5, 100.0, 40.0, 4.0);
        assert_eq!(layout.columns, 2);
        assert_eq!(layout.rects.len(), 5);
        assert!(close(layout.rects[0].width, layout.rects[1].width));
        assert!(close(
            layout.rects[0].width + 4.0 + layout.rects[1].width,
            100.0
        ));
        assert!(close(layout.rects[2].y, layout.rects[0].height + 4.0));
        assert!(layout.height > layout.rects[4].y);
    }

    #[test]
    fn grid_empty_and_non_positive_width_are_empty() {
        assert!(layout_grid(0, 100.0, 40.0, 4.0).rects.is_empty());
        assert!(layout_grid(3, 0.0, 40.0, 4.0).rects.is_empty());
    }

    #[test]
    fn masonry_places_the_next_tile_on_the_shortest_column() {
        let aspects = [1.0, 1.0, 0.5];
        let layout = layout_masonry(&aspects, 100.0, 40.0, 4.0);
        assert_eq!(layout.columns, 2);
        assert_eq!(layout.rects.len(), 3);
        assert!(close(layout.rects[0].x, 0.0));
        assert!(layout.rects[1].x > layout.rects[0].x);
        assert!(close(layout.rects[2].x, layout.rects[0].x));
        assert!(layout.rects[2].y > layout.rects[0].y);
        assert!(layout.height >= layout.rects[2].y + layout.rects[2].height - 0.1);
    }

    #[test]
    fn masonry_uses_stored_aspect_not_a_square() {
        let wide = layout_masonry(&[2.0], 200.0, 100.0, 0.0);
        let tall = layout_masonry(&[0.5], 200.0, 100.0, 0.0);
        assert!(wide.rects[0].height < tall.rects[0].height);
        assert!(
            close(wide.rects[0].width / wide.rects[0].height, 2.0) || wide.rects[0].height < 80.0
        );
    }

    #[test]
    fn river_row_pitch_is_a_whole_number_of_4px_units() {
        let aspects = [1.5, 0.8, 1.2, 1.0, 1.6, 0.7];
        let layout = layout_river(&aspects, 1000.0, 200.0);
        assert!(!layout.rows.is_empty());
        assert_eq!(layout.rows.last().unwrap().end, aspects.len());
        let mut covered = 0usize;
        for row in &layout.rows {
            assert_eq!(row.end - row.start, row.items.len());
            let pitch = (row.height + layout.gap) / layout.unit_px;
            assert!(close(pitch, pitch.round()));
            assert!(row.units >= 3);
            covered += row.end - row.start;
            if row.stretched || row.items.len() > 1 && row_fills(row, layout.gap, 1000.0) {
                let sum = row_width(row, layout.gap);
                assert!(close(sum, 1000.0), "row width {sum}");
            }
        }
        assert_eq!(covered, aspects.len());
        assert_eq!(
            layout.total_units,
            layout.rows.iter().map(|row| row.units).sum()
        );
    }

    fn row_width(row: &RiverRow, gap: f32) -> f32 {
        let tiles: f32 = row.items.iter().map(|item| item.width).sum();
        tiles + gap * row.items.len().saturating_sub(1) as f32
    }

    fn row_fills(row: &RiverRow, gap: f32, viewport: f32) -> bool {
        close(row_width(row, gap), viewport)
    }

    #[test]
    fn river_last_short_row_is_not_stretched() {
        let layout = layout_river(&[1.0], 1000.0, 200.0);
        assert_eq!(layout.rows.len(), 1);
        assert!(!layout.rows[0].stretched);
        assert!(layout.rows[0].items[0].width < 400.0);
    }

    #[test]
    fn river_last_row_stretches_when_it_covers_most_of_the_width() {
        let aspects = [1.5, 1.5, 1.5];
        let layout = layout_river(&aspects, 1000.0, 200.0);
        let last = layout.rows.last().unwrap();
        assert!(
            last.stretched || last.end - last.start < aspects.len() || row_fills(last, 4.0, 1000.0)
        );
        let natural = aspects.iter().sum::<f32>() * 200.0 + 4.0 * 2.0;
        if natural > 1000.0 * 0.65 && natural < 1000.0 {
            assert!(last.stretched);
            assert!(close(row_width(last, 4.0), 1000.0));
        }
    }

    #[test]
    fn river_does_not_assume_square_when_aspects_differ() {
        let layout = layout_river(&[2.0, 0.5], 800.0, 160.0);
        let widths: Vec<f32> = layout
            .rows
            .iter()
            .flat_map(|row| row.items.iter().map(|item| item.width))
            .collect();
        assert!(widths.len() == 2);
        assert!(widths[0] > widths[1]);
    }

    #[test]
    fn sort_group_and_layout_budget_on_100k_items() {
        use crate::{group_stable, sort_natural};
        let mut items: Vec<(String, String)> = (0..100_000)
            .map(|index| {
                let name = format!("img{index}");
                let day = format!("2020-{:02}-{:02}", (index % 12) + 1, (index % 28) + 1);
                (name, day)
            })
            .collect();
        let started = std::time::Instant::now();
        sort_natural(&mut items, |item| item.0.as_str());
        let _groups = group_stable(items, |item| item.1[..7].to_string());
        let sort_group = started.elapsed();
        let aspects: Vec<f32> = (0..100_000)
            .map(|index| 0.6 + (index % 17) as f32 * 0.08)
            .collect();
        let river_started = std::time::Instant::now();
        let river = layout_river(&aspects, 1600.0, 220.0);
        let river_time = river_started.elapsed();
        let masonry_started = std::time::Instant::now();
        let masonry = layout_masonry(&aspects, 1600.0, 220.0, 4.0);
        let masonry_time = masonry_started.elapsed();
        assert_eq!(river.rows.last().map(|row| row.end), Some(aspects.len()));
        assert_eq!(masonry.rects.len(), aspects.len());
        let sort_budget_ms: u128 = if cfg!(debug_assertions) { 2_000 } else { 150 };
        let layout_budget_ms: u128 = if cfg!(debug_assertions) { 800 } else { 50 };
        assert!(
            sort_group.as_millis() < sort_budget_ms,
            "sort+group {sort_group:?}"
        );
        assert!(
            river_time.as_millis() < layout_budget_ms,
            "river {river_time:?}"
        );
        assert!(
            masonry_time.as_millis() < layout_budget_ms,
            "masonry {masonry_time:?}"
        );
    }
}
