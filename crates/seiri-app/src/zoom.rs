//! Pure zoom and pan geometry for the M5-T04 DirectLook-style Lightbox,
//! adapted from `rustyfiles/crates/rf-app/src/look/viewers/zoom.rs` (MIT).

pub const MIN_ZOOM: f32 = 0.08;
pub const MAX_ZOOM: f32 = 8.0;
const STEP_FACTOR: f32 = 1.12;

/// Step zoom cleanly by `notches`, snapping onto `fit` and `1.0` when crossed.
#[must_use]
pub fn step_zoom(zoom: f32, fit: f32, notches: f32) -> f32 {
    let up = notches > 0.0;
    let next = zoom * STEP_FACTOR.powf(notches);
    let (lo, hi) = if up { (zoom, next) } else { (next, zoom) };
    let mut snaps = [fit, 1.0];
    snaps.sort_by(|a, b| if up { a.total_cmp(b) } else { b.total_cmp(a) });
    let target = snaps
        .into_iter()
        .find(|s| *s > lo + 1e-6 && *s < hi - 1e-6)
        .unwrap_or(next);
    target.clamp(MIN_ZOOM.min(fit), MAX_ZOOM)
}

/// Fit an image `(w, h)` inside viewport `(vw, vh)`, allowing downscale only (capped at 1.0).
#[must_use]
pub fn fit_zoom(image: (f32, f32), area: (f32, f32)) -> f32 {
    (area.0 / image.0.max(1.0))
        .min(area.1 / image.1.max(1.0))
        .clamp(0.01, 1.0)
}

/// Recompute pan offset so the point under `cursor` stays anchored across zoom changes.
#[must_use]
pub fn zoom_offset(offset: (f32, f32), cursor: (f32, f32), old: f32, new: f32) -> (f32, f32) {
    let k = new / old.max(1e-4);
    (
        cursor.0 - (cursor.0 - offset.0) * k,
        cursor.1 - (cursor.1 - offset.1) * k,
    )
}

/// Center axes smaller than the viewport and clamp larger axes inside viewport bounds.
#[must_use]
pub fn clamp_offset(offset: (f32, f32), shown: (f32, f32), area: (f32, f32)) -> (f32, f32) {
    let axis = |o: f32, s: f32, a: f32| {
        if s <= a {
            ((a - s) * 0.5).round()
        } else {
            o.clamp(a - s, 0.0)
        }
    };
    (
        axis(offset.0, shown.0, area.0),
        axis(offset.1, shown.1, area.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_zoom_snaps_to_fit_and_actual_size() {
        assert_eq!(step_zoom(0.95, 0.5, 1.0), 1.0);
        assert_eq!(step_zoom(1.05, 0.5, -1.0), 1.0);
        assert_eq!(step_zoom(0.48, 0.5, 1.0), 0.5);
    }

    #[test]
    fn zoom_keeps_cursor_anchor_and_centers_small_images() {
        assert_eq!(fit_zoom((200.0, 100.0), (800.0, 600.0)), 1.0);
        assert!((fit_zoom((4000.0, 2000.0), (800.0, 600.0)) - 0.2).abs() < 1e-6);
        assert_eq!(
            zoom_offset((0.0, 0.0), (100.0, 100.0), 1.0, 2.0),
            (-100.0, -100.0)
        );
        assert_eq!(
            clamp_offset((5.0, 5.0), (200.0, 100.0), (800.0, 600.0)),
            (300.0, 250.0)
        );
        assert_eq!(
            clamp_offset((50.0, -5000.0), (1600.0, 1200.0), (800.0, 600.0)),
            (0.0, -600.0)
        );
    }
}
