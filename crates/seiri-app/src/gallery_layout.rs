//! Virtualized 4 px `uniform_list` layout engine shared across River, Grid, and
//! Masonry gallery views (`M4-T02`, `M4-T03`).
//!
//! All three modes produce exact canvas coordinates in 4 px vertical slice units
//! using stored SQLite dimensions so thumbnails never cause layout reflow, and
//! switching between River ↔ Grid ↔ Masonry preserves both scroll anchor and
//! selection.

use std::collections::{HashMap, HashSet};

use seiri_core::{
    BadgeCorner, GalleryLayoutMode, GallerySettings, Group, MediaItem, RIVER_GAP_PX, RIVER_UNIT_PX,
    layout_grid, layout_masonry, layout_river, stored_aspect_ratio,
};

pub const UNIT_PX: f32 = RIVER_UNIT_PX;
pub const GAP_PX: f32 = RIVER_GAP_PX;
pub const GALLERY_PAD_X: f32 = 12.0;
pub const HEADER_UNITS: usize = 9; // 36 px
const TOP_PAD_UNITS: usize = 2; // 8 px
const BOTTOM_PAD_UNITS: usize = 10; // 40 px
const MASONRY_BAND_PX: f32 = 256.0;

#[derive(Debug, Clone)]
pub struct PlacedTile {
    pub item_index: usize,
    pub item_id: i64,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone)]
pub enum GallerySlice {
    Spacer {
        first_unit: usize,
        units: usize,
    },
    Header {
        group_key: String,
        count: usize,
        collapsed: bool,
        first_unit: usize,
        units: usize,
    },
    Row {
        first_unit: usize,
        units: usize,
        height: f32,
        items: Vec<PlacedTile>,
    },
    MasonryGroup {
        first_unit: usize,
        units: usize,
        origin_y: f32,
        tiles: Vec<PlacedTile>,
        bands: Vec<Vec<usize>>,
    },
}

impl GallerySlice {
    #[must_use]
    pub const fn first_unit(&self) -> usize {
        match self {
            Self::Spacer { first_unit, .. }
            | Self::Header { first_unit, .. }
            | Self::Row { first_unit, .. }
            | Self::MasonryGroup { first_unit, .. } => *first_unit,
        }
    }

    #[must_use]
    pub const fn units(&self) -> usize {
        match self {
            Self::Spacer { units, .. }
            | Self::Header { units, .. }
            | Self::Row { units, .. }
            | Self::MasonryGroup { units, .. } => *units,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct GalleryLayout {
    pub mode: GalleryLayoutMode,
    pub viewport_w: f32,
    pub thumb_px: f32,
    pub slices: Vec<GallerySlice>,
    pub total_units: usize,
    pub ordered_ids: Vec<i64>,
    pub placements: Vec<PlacedTile>,
    id_to_pos: HashMap<i64, usize>,
    id_to_placement: HashMap<i64, usize>,
    item_first_unit: HashMap<i64, usize>,
}

impl GalleryLayout {
    #[must_use]
    pub fn build(
        groups: &[Group<MediaItem>],
        collapsed_groups: &HashSet<String>,
        mode: GalleryLayoutMode,
        viewport_w: f32,
        thumb_px: f32,
    ) -> Self {
        let content_w = (viewport_w - GALLERY_PAD_X * 2.0).max(160.0);
        let target_px = thumb_px.clamp(80.0, 420.0);
        let mut slices = Vec::new();
        let mut total_units = 0usize;
        let mut ordered_ids = Vec::new();
        let mut placements = Vec::new();
        let mut id_to_pos = HashMap::new();
        let mut id_to_placement = HashMap::new();
        let mut item_first_unit = HashMap::new();

        slices.push(GallerySlice::Spacer {
            first_unit: 0,
            units: TOP_PAD_UNITS,
        });
        total_units += TOP_PAD_UNITS;

        let mut global_idx = 0usize;
        for group in groups {
            let has_header = !group.key.is_empty();
            let collapsed = has_header && collapsed_groups.contains(&group.key);
            if has_header {
                slices.push(GallerySlice::Header {
                    group_key: group.key.clone(),
                    count: group.items.len(),
                    collapsed,
                    first_unit: total_units,
                    units: HEADER_UNITS,
                });
                total_units += HEADER_UNITS;
            }
            if collapsed {
                global_idx += group.items.len();
                continue;
            }

            let group_items = &group.items;
            if group_items.is_empty() {
                continue;
            }

            match mode {
                GalleryLayoutMode::River => {
                    let aspects: Vec<f32> = group_items
                        .iter()
                        .map(|it| stored_aspect_ratio(it.width, it.height))
                        .collect();
                    let river = layout_river(&aspects, content_w, target_px);
                    for row in river.rows {
                        let first_unit = total_units;
                        let row_y = first_unit as f32 * UNIT_PX;
                        let mut tiles = Vec::with_capacity(row.items.len());
                        for (offset, rect) in row.items.iter().enumerate() {
                            let local_ix = row.start + offset;
                            let item = &group_items[local_ix];
                            let tile = PlacedTile {
                                item_index: global_idx + local_ix,
                                item_id: item.id,
                                x: GALLERY_PAD_X + rect.x,
                                y: row_y,
                                width: rect.width,
                                height: row.height,
                            };
                            register_tile(
                                &tile,
                                first_unit,
                                &mut ordered_ids,
                                &mut placements,
                                &mut id_to_pos,
                                &mut id_to_placement,
                                &mut item_first_unit,
                            );
                            tiles.push(tile);
                        }
                        slices.push(GallerySlice::Row {
                            first_unit,
                            units: row.units,
                            height: row.height,
                            items: tiles,
                        });
                        total_units += row.units;
                    }
                }
                GalleryLayoutMode::Grid => {
                    let grid = layout_grid(group_items.len(), content_w, target_px, GAP_PX);
                    let cols = grid.columns.max(1);
                    let tile_h = grid.tile;
                    let row_units = (((tile_h + GAP_PX) / UNIT_PX).round() as usize).max(4);
                    for chunk in group_items.chunks(cols).enumerate() {
                        let (row_ix, row_items) = chunk;
                        let first_unit = total_units;
                        let row_y = first_unit as f32 * UNIT_PX;
                        let mut tiles = Vec::with_capacity(row_items.len());
                        for (col_ix, item) in row_items.iter().enumerate() {
                            let local_ix = row_ix * cols + col_ix;
                            let rect = grid.rects[local_ix];
                            let tile = PlacedTile {
                                item_index: global_idx + local_ix,
                                item_id: item.id,
                                x: GALLERY_PAD_X + rect.x,
                                y: row_y,
                                width: rect.width,
                                height: tile_h,
                            };
                            register_tile(
                                &tile,
                                first_unit,
                                &mut ordered_ids,
                                &mut placements,
                                &mut id_to_pos,
                                &mut id_to_placement,
                                &mut item_first_unit,
                            );
                            tiles.push(tile);
                        }
                        slices.push(GallerySlice::Row {
                            first_unit,
                            units: row_units,
                            height: tile_h,
                            items: tiles,
                        });
                        total_units += row_units;
                    }
                }
                GalleryLayoutMode::Masonry => {
                    let aspects: Vec<f32> = group_items
                        .iter()
                        .map(|it| stored_aspect_ratio(it.width, it.height))
                        .collect();
                    let masonry = layout_masonry(&aspects, content_w, target_px, GAP_PX);
                    let first_unit = total_units;
                    let origin_y = first_unit as f32 * UNIT_PX;
                    let total_h = masonry.height + GAP_PX;
                    let group_units = ((total_h / UNIT_PX).ceil() as usize).max(4);
                    let band_count =
                        ((group_units as f32 * UNIT_PX) / MASONRY_BAND_PX).ceil() as usize;
                    let mut bands = vec![Vec::new(); band_count.max(1)];
                    let mut group_tiles = Vec::with_capacity(group_items.len());
                    for (local_ix, (item, rect)) in
                        group_items.iter().zip(masonry.rects.iter()).enumerate()
                    {
                        let tile_unit = first_unit + (rect.y / UNIT_PX).floor() as usize;
                        let tile = PlacedTile {
                            item_index: global_idx + local_ix,
                            item_id: item.id,
                            x: GALLERY_PAD_X + rect.x,
                            y: origin_y + rect.y,
                            width: rect.width,
                            height: rect.height,
                        };
                        register_tile(
                            &tile,
                            tile_unit,
                            &mut ordered_ids,
                            &mut placements,
                            &mut id_to_pos,
                            &mut id_to_placement,
                            &mut item_first_unit,
                        );
                        let max_band = bands.len() - 1;
                        let b0 = (rect.y / MASONRY_BAND_PX).floor() as usize;
                        let b1 = ((rect.y + rect.height) / MASONRY_BAND_PX).floor() as usize;
                        let local_tile_ix = group_tiles.len();
                        for band in &mut bands[b0.min(max_band)..=b1.min(max_band)] {
                            band.push(local_tile_ix);
                        }
                        group_tiles.push(tile);
                    }
                    slices.push(GallerySlice::MasonryGroup {
                        first_unit,
                        units: group_units,
                        origin_y,
                        tiles: group_tiles,
                        bands,
                    });
                    total_units += group_units;
                }
            }
            global_idx += group.items.len();
        }

        slices.push(GallerySlice::Spacer {
            first_unit: total_units,
            units: BOTTOM_PAD_UNITS,
        });
        total_units += BOTTOM_PAD_UNITS;

        Self {
            mode,
            viewport_w,
            thumb_px: target_px,
            slices,
            total_units,
            ordered_ids,
            placements,
            id_to_pos,
            id_to_placement,
            item_first_unit,
        }
    }

    #[must_use]
    pub fn slice_at(&self, unit: usize) -> usize {
        if self.slices.is_empty() {
            return 0;
        }
        self.slices
            .partition_point(|s| s.first_unit() + s.units() <= unit)
            .min(self.slices.len().saturating_sub(1))
    }

    #[must_use]
    pub fn unit_for_item(&self, item_id: i64) -> Option<usize> {
        self.item_first_unit.get(&item_id).copied()
    }

    #[must_use]
    pub fn anchor_item_near_unit(&self, top_unit: usize) -> Option<i64> {
        if self.slices.is_empty() {
            return None;
        }
        let target_y = top_unit as f32 * UNIT_PX;
        let start_slice = self.slice_at(top_unit);
        for slice in &self.slices[start_slice..] {
            match slice {
                GallerySlice::Spacer { .. } | GallerySlice::Header { .. } => {}
                GallerySlice::Row { items, .. } => {
                    if let Some(first) = items.first() {
                        return Some(first.item_id);
                    }
                }
                GallerySlice::MasonryGroup { tiles, .. } => {
                    if let Some(hit) = tiles.iter().find(|t| t.y + t.height >= target_y) {
                        return Some(hit.item_id);
                    }
                }
            }
        }
        self.ordered_ids.first().copied()
    }

    /// Collect masonry tiles whose Y interval intersects `[y0_px, y1_px]`.
    #[must_use]
    pub fn visible_masonry_indices<'a>(
        origin_y: f32,
        tiles: &'a [PlacedTile],
        bands: &'a [Vec<usize>],
        y0_px: f32,
        y1_px: f32,
    ) -> Vec<usize> {
        if bands.is_empty() || tiles.is_empty() {
            return Vec::new();
        }
        let rel0 = (y0_px - origin_y).max(0.0);
        let rel1 = (y1_px - origin_y).max(0.0);
        let b0 = (rel0 / MASONRY_BAND_PX).floor() as usize;
        let b1 = (rel1 / MASONRY_BAND_PX).floor() as usize;
        let max_b = bands.len() - 1;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for band in &bands[b0.min(max_b)..=b1.min(max_b)] {
            for &ix in band {
                let t = &tiles[ix];
                if t.y + t.height >= y0_px && t.y <= y1_px && seen.insert(ix) {
                    out.push(ix);
                }
            }
        }
        out
    }

    #[must_use]
    pub fn range_selection(&self, anchor_id: i64, target_id: i64) -> Vec<i64> {
        let Some(&a) = self.id_to_pos.get(&anchor_id) else {
            return vec![target_id];
        };
        let Some(&b) = self.id_to_pos.get(&target_id) else {
            return vec![target_id];
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.ordered_ids[lo..=hi].to_vec()
    }

    #[must_use]
    pub fn spatial_move(&self, current_id: Option<i64>, dx: i32, dy: i32) -> Option<i64> {
        let Some(cur_id) = current_id else {
            return self.ordered_ids.first().copied();
        };
        if dx != 0 {
            let pos = self.id_to_pos.get(&cur_id).copied()?;
            let next = if dx < 0 {
                pos.saturating_sub(1)
            } else {
                (pos + 1).min(self.ordered_ids.len().saturating_sub(1))
            };
            return self.ordered_ids.get(next).copied();
        }
        if dy == 0 {
            return Some(cur_id);
        }
        let cur_idx = *self.id_to_placement.get(&cur_id)?;
        let cur = &self.placements[cur_idx];
        let cur_cx = cur.x + cur.width * 0.5;
        let cur_cy = cur.y + cur.height * 0.5;
        let mut best: Option<(f32, f32, i64)> = None;
        for cand in &self.placements {
            let cy = cand.y + cand.height * 0.5;
            let delta_y = if dy > 0 { cy - cur_cy } else { cur_cy - cy };
            if delta_y <= cur.height * 0.35 {
                continue;
            }
            let cx = cand.x + cand.width * 0.5;
            let dist_x = (cx - cur_cx).abs();
            // Prefer nearest row/tier first, then horizontal alignment.
            let better = match best {
                None => true,
                Some((best_dy, best_dx, _)) => {
                    if delta_y + 12.0 < best_dy {
                        true
                    } else if (delta_y - best_dy).abs() <= 12.0 {
                        dist_x < best_dx
                    } else {
                        false
                    }
                }
            };
            if better {
                best = Some((delta_y, dist_x, cand.item_id));
            }
        }
        best.map(|b| b.2).or(Some(cur_id))
    }

    #[must_use]
    pub fn hit_marquee(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<i64> {
        let min_x = x0.min(x1);
        let max_x = x0.max(x1);
        let min_y = y0.min(y1);
        let max_y = y0.max(y1);
        if self.slices.is_empty() {
            return Vec::new();
        }
        let u0 = (min_y.max(0.0) / UNIT_PX).floor() as usize;
        let u1 = (max_y.max(0.0) / UNIT_PX).ceil() as usize;
        let s0 = self.slice_at(u0);
        let s1 = self.slice_at(u1.min(self.total_units.saturating_sub(1)));
        let mut hits = Vec::new();
        for slice in &self.slices[s0..=s1] {
            match slice {
                GallerySlice::Spacer { .. } | GallerySlice::Header { .. } => {}
                GallerySlice::Row { items, .. } => {
                    for tile in items {
                        if tile_intersects(tile, min_x, min_y, max_x, max_y) {
                            hits.push(tile.item_id);
                        }
                    }
                }
                GallerySlice::MasonryGroup {
                    origin_y,
                    tiles,
                    bands,
                    ..
                } => {
                    for ix in Self::visible_masonry_indices(*origin_y, tiles, bands, min_y, max_y) {
                        let tile = &tiles[ix];
                        if tile_intersects(tile, min_x, min_y, max_x, max_y) {
                            hits.push(tile.item_id);
                        }
                    }
                }
            }
        }
        hits
    }
}

fn tile_intersects(tile: &PlacedTile, min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> bool {
    tile.x <= max_x
        && tile.x + tile.width >= min_x
        && tile.y <= max_y
        && tile.y + tile.height >= min_y
}

fn register_tile(
    tile: &PlacedTile,
    first_unit: usize,
    ordered_ids: &mut Vec<i64>,
    placements: &mut Vec<PlacedTile>,
    id_to_pos: &mut HashMap<i64, usize>,
    id_to_placement: &mut HashMap<i64, usize>,
    item_first_unit: &mut HashMap<i64, usize>,
) {
    let pos = ordered_ids.len();
    ordered_ids.push(tile.item_id);
    id_to_pos.insert(tile.item_id, pos);
    id_to_placement.insert(tile.item_id, placements.len());
    placements.push(tile.clone());
    item_first_unit.insert(tile.item_id, first_unit);
}

/// Format video duration cleanly as `m:ss` or `h:mm:ss`.
#[must_use]
pub fn format_duration(duration_ms: i64) -> String {
    let total_secs = (duration_ms.max(0) / 1000) as u64;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

/// Overlay pill or button rendered in a tile corner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TileBadge {
    SelectionTick { selected: bool },
    FavoriteHeart,
    TagCount(i64),
    FormatBadge(String),
    VideoDuration(String),
    OpenLightbox,
}

/// Non-overlapping corner groups for a single gallery tile.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TileCornerOverlays {
    pub top_left: Vec<TileBadge>,
    pub top_right: Vec<TileBadge>,
    pub bottom_left: Vec<TileBadge>,
    pub bottom_right: Vec<TileBadge>,
}

impl TileCornerOverlays {
    pub fn push(&mut self, corner: BadgeCorner, badge: TileBadge) {
        match corner {
            BadgeCorner::TopLeft => self.top_left.push(badge),
            BadgeCorner::TopRight => self.top_right.push(badge),
            BadgeCorner::BottomLeft => self.bottom_left.push(badge),
            BadgeCorner::BottomRight => self.bottom_right.push(badge),
        }
    }

    #[must_use]
    pub fn by_corner(&self) -> [(BadgeCorner, &[TileBadge]); 4] {
        [
            (BadgeCorner::TopLeft, &self.top_left),
            (BadgeCorner::TopRight, &self.top_right),
            (BadgeCorner::BottomLeft, &self.bottom_left),
            (BadgeCorner::BottomRight, &self.bottom_right),
        ]
    }
}

/// Group enabled overlays (selection tick, favorite heart, tag count, format badge,
/// video duration, open-in-lightbox) into the four tile corners so badges sharing
/// a corner stack cleanly side-by-side.
#[must_use]
pub fn collect_corner_overlays(
    gallery: &GallerySettings,
    selected: bool,
    is_favorite: bool,
    tag_count: i64,
    format_label: Option<&str>,
    duration_label: Option<&str>,
) -> TileCornerOverlays {
    let mut out = TileCornerOverlays::default();
    if gallery.selection_style.shows_tick() {
        out.push(
            gallery.selection_corner,
            TileBadge::SelectionTick { selected },
        );
    }
    if gallery.show_favorite_heart && is_favorite {
        out.push(gallery.favorite_corner, TileBadge::FavoriteHeart);
    }
    if gallery.show_tag_count && tag_count > 0 {
        out.push(gallery.tag_count_corner, TileBadge::TagCount(tag_count));
    }
    if gallery.show_format_badge
        && let Some(fmt) = format_label
        && !fmt.trim().is_empty()
    {
        out.push(
            gallery.format_badge_corner,
            TileBadge::FormatBadge(fmt.trim().to_string()),
        );
    }
    if gallery.show_duration_badge
        && let Some(dur) = duration_label
    {
        out.push(
            gallery.duration_badge_corner,
            TileBadge::VideoDuration(dur.to_string()),
        );
    }
    if gallery.show_lightbox_button {
        out.push(gallery.lightbox_button_corner, TileBadge::OpenLightbox);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use seiri_core::MediaKind;
    use std::time::Instant;

    fn synthetic_item(id: i64, width: i32, height: i32) -> MediaItem {
        MediaItem {
            id,
            folder_id: Some(1),
            rel_path: format!("{id}.jpg"),
            file_name: format!("{id}.jpg"),
            ext: "jpg".into(),
            kind: MediaKind::Image,
            byte_size: 4096,
            width: Some(width),
            height: Some(height),
            duration_ms: None,
            content_hash: None,
            mtime_utc: "2026-12-27T00:00:00Z".into(),
            taken_at: None,
            added_at: "2026-12-27T00:00:00Z".into(),
            is_favorite: id % 10 == 0,
            is_missing: false,
            sidecar_rel: None,
            sidecar_mtime: None,
            tag_count: 0,
            tagged_at: None,
            thumb_rel: None,
            rating: None,
            tag_error: None,
            color_bucket: None,
        }
    }

    #[test]
    fn river_grid_masonry_build_25k_items_quickly_and_preserve_anchor() {
        let items: Vec<MediaItem> = (1..=25_000i64)
            .map(|i| {
                let (w, h) = match i % 4 {
                    0 => (1920, 1080),
                    1 => (1080, 1920),
                    2 => (1200, 1200),
                    _ => (1600, 1200),
                };
                synthetic_item(i, w, h)
            })
            .collect();
        let groups = vec![Group {
            key: "2026-12".to_string(),
            items,
        }];
        let collapsed = HashSet::new();

        let started = Instant::now();
        let river =
            GalleryLayout::build(&groups, &collapsed, GalleryLayoutMode::River, 1100.0, 180.0);
        let grid =
            GalleryLayout::build(&groups, &collapsed, GalleryLayoutMode::Grid, 1100.0, 180.0);
        let masonry = GalleryLayout::build(
            &groups,
            &collapsed,
            GalleryLayoutMode::Masonry,
            1100.0,
            180.0,
        );
        assert!(
            started.elapsed().as_millis() < 500,
            "25k River+Grid+Masonry build took {:?}",
            started.elapsed()
        );
        assert_eq!(river.ordered_ids.len(), 25_000);
        assert_eq!(grid.ordered_ids.len(), 25_000);
        assert_eq!(masonry.ordered_ids.len(), 25_000);

        let anchor = 12_345i64;
        assert!(river.unit_for_item(anchor).is_some());
        assert!(grid.unit_for_item(anchor).is_some());
        assert!(masonry.unit_for_item(anchor).is_some());
    }

    #[test]
    fn collapsing_group_hides_items_and_keeps_header_slice() {
        let groups = vec![
            Group {
                key: "Group A".into(),
                items: vec![synthetic_item(1, 800, 600), synthetic_item(2, 800, 600)],
            },
            Group {
                key: "Group B".into(),
                items: vec![synthetic_item(3, 800, 600)],
            },
        ];
        let mut collapsed = HashSet::new();
        collapsed.insert("Group A".to_string());
        let layout =
            GalleryLayout::build(&groups, &collapsed, GalleryLayoutMode::River, 800.0, 180.0);
        assert_eq!(layout.ordered_ids, vec![3]);
        assert!(layout.slices.iter().any(|s| matches!(
            s,
            GallerySlice::Header { group_key, collapsed: true, count: 2, .. } if group_key == "Group A"
        )));
    }

    #[test]
    fn marquee_spatial_navigation_and_duration_formatting() {
        let groups = vec![Group {
            key: String::new(),
            items: (1..=6i64).map(|i| synthetic_item(i, 1000, 1000)).collect(),
        }];
        let layout = GalleryLayout::build(
            &groups,
            &HashSet::new(),
            GalleryLayoutMode::Grid,
            640.0,
            180.0,
        );
        let first = &layout.placements[0];
        let hits = layout.hit_marquee(first.x + 1.0, first.y + 1.0, first.x + 20.0, first.y + 20.0);
        assert_eq!(hits, vec![1]);
        assert_eq!(layout.spatial_move(Some(1), 1, 0), Some(2));
        assert_eq!(layout.spatial_move(Some(1), 0, 1), Some(4));
        assert_eq!(layout.range_selection(2, 4), vec![2, 3, 4]);
        assert_eq!(format_duration(95_000), "1:35");
        assert_eq!(format_duration(3_665_000), "1:01:05");
    }

    #[test]
    fn collect_corner_overlays_stacks_shared_corners_cleanly() {
        let mut g = GallerySettings::default();
        let default_ov = collect_corner_overlays(&g, true, true, 12, Some("MP4"), Some("0:32"));
        assert_eq!(
            default_ov.top_left,
            vec![TileBadge::SelectionTick { selected: true }]
        );
        assert_eq!(default_ov.top_right, vec![TileBadge::FavoriteHeart]);
        assert_eq!(
            default_ov.bottom_left,
            vec![
                TileBadge::TagCount(12),
                TileBadge::FormatBadge("MP4".to_string())
            ]
        );
        assert_eq!(
            default_ov.bottom_right,
            vec![
                TileBadge::VideoDuration("0:32".to_string()),
                TileBadge::OpenLightbox
            ]
        );

        // Moving all overlays to BottomRight stacks them cleanly in one corner without dropping any.
        g.selection_corner = BadgeCorner::BottomRight;
        g.favorite_corner = BadgeCorner::BottomRight;
        g.tag_count_corner = BadgeCorner::BottomRight;
        g.format_badge_corner = BadgeCorner::BottomRight;
        g.duration_badge_corner = BadgeCorner::BottomRight;
        g.lightbox_button_corner = BadgeCorner::BottomRight;
        let stacked = collect_corner_overlays(&g, false, true, 5, Some("PNG"), Some("0:10"));
        assert!(stacked.top_left.is_empty());
        assert!(stacked.top_right.is_empty());
        assert!(stacked.bottom_left.is_empty());
        assert_eq!(
            stacked.bottom_right,
            vec![
                TileBadge::SelectionTick { selected: false },
                TileBadge::FavoriteHeart,
                TileBadge::TagCount(5),
                TileBadge::FormatBadge("PNG".to_string()),
                TileBadge::VideoDuration("0:10".to_string()),
                TileBadge::OpenLightbox,
            ]
        );

        // Disabling options omits their badges cleanly.
        g.selection_style = seiri_core::SelectionIndicatorStyle::Outline;
        g.show_favorite_heart = false;
        g.show_tag_count = false;
        g.show_format_badge = false;
        g.show_duration_badge = false;
        g.show_lightbox_button = false;
        let minimal = collect_corner_overlays(&g, true, true, 14, Some("JPG"), Some("0:10"));
        assert!(minimal.by_corner().iter().all(|(_, list)| list.is_empty()));
    }
}
