//! NudeNet v3 YOLOv8 ONNX output decoder and Danbooru rating mapper (`Phase D`).

use crate::labels::{RatingScore, TagResult, rating_severity};

/// Default YOLOv8 detection confidence threshold matching upstream NudeNet v3.
pub const NUDENET_DEFAULT_CONF_THRESHOLD: f32 = 0.25;
/// Default YOLOv8 NMS IoU suppression threshold matching upstream NudeNet v3.
pub const NUDENET_DEFAULT_IOU_THRESHOLD: f32 = 0.45;

/// Canonical 18 NudeNet v3 (`notAI-tech/NudeNet` `v3`) detection classes in model channel order.
pub const NUDENET_V3_LABELS: [&str; 18] = [
    "FEMALE_GENITALIA_COVERED",
    "FACE_FEMALE",
    "BUTTOCKS_EXPOSED",
    "FEMALE_BREAST_EXPOSED",
    "FEMALE_GENITALIA_EXPOSED",
    "MALE_BREAST_EXPOSED",
    "ANUS_EXPOSED",
    "FEET_EXPOSED",
    "BELLY_COVERED",
    "FEET_COVERED",
    "ARMPITS_COVERED",
    "ARMPITS_EXPOSED",
    "FACE_MALE",
    "BELLY_EXPOSED",
    "MALE_GENITALIA_EXPOSED",
    "ANUS_COVERED",
    "FEMALE_BREAST_COVERED",
    "BUTTOCKS_COVERED",
];

#[derive(Debug, Clone, PartialEq)]
pub struct NudeNetDetection {
    pub label: &'static str,
    pub class_id: usize,
    pub score: f32,
    pub box_xywh: [f32; 4],
}

/// Map a NudeNet v3 class label to its Danbooru rating level (`"explicit"`,
/// `"questionable"`, `"sensitive"`, or `"general"`).
#[must_use]
pub fn nudenet_class_to_rating(label: &str) -> &'static str {
    match label {
        "FEMALE_GENITALIA_EXPOSED"
        | "MALE_GENITALIA_EXPOSED"
        | "ANUS_EXPOSED"
        | "FEMALE_BREAST_EXPOSED" => "explicit",
        "BUTTOCKS_EXPOSED" | "FEMALE_GENITALIA_COVERED" | "ANUS_COVERED" => "questionable",
        "FEMALE_BREAST_COVERED"
        | "BUTTOCKS_COVERED"
        | "BELLY_EXPOSED"
        | "MALE_BREAST_EXPOSED"
        | "ARMPITS_EXPOSED" => "sensitive",
        _ => "general",
    }
}

/// Extract NMS-filtered YOLOv8 detections from a NudeNet v3 output tensor (`[1, 22, N]` or `[1, N, 22]`).
#[must_use]
pub fn extract_nudenet_detections(
    data: &[f32],
    shape: &[i64],
    conf_threshold: f32,
    iou_threshold: f32,
) -> Vec<NudeNetDetection> {
    const NUM_COORDS: usize = 4;
    const NUM_CLASSES: usize = NUDENET_V3_LABELS.len();
    const TOTAL_FIELDS: usize = NUM_COORDS + NUM_CLASSES;

    let (channels_first, num_boxes) = match shape {
        [1, c, n] if *c as usize == TOTAL_FIELDS && *n > 0 => (true, *n as usize),
        [1, n, c] if *c as usize == TOTAL_FIELDS && *n > 0 => (false, *n as usize),
        [c, n] if *c as usize == TOTAL_FIELDS && *n > 0 => (true, *n as usize),
        [n, c] if *c as usize == TOTAL_FIELDS && *n > 0 => (false, *n as usize),
        _ => {
            if !data.len().is_multiple_of(TOTAL_FIELDS) || data.is_empty() {
                return Vec::new();
            }
            (true, data.len() / TOTAL_FIELDS)
        }
    };

    if data.len() < num_boxes.saturating_mul(TOTAL_FIELDS) {
        return Vec::new();
    }

    let read_val = |box_idx: usize, field_idx: usize| -> f32 {
        if channels_first {
            data[field_idx * num_boxes + box_idx]
        } else {
            data[box_idx * TOTAL_FIELDS + field_idx]
        }
    };

    let thresh = conf_threshold.clamp(0.05, 0.99);
    let mut candidates = Vec::new();
    for i in 0..num_boxes {
        let mut best_class = 0usize;
        let mut best_score = f32::MIN;
        for c in 0..NUM_CLASSES {
            let s = read_val(i, NUM_COORDS + c);
            if s > best_score {
                best_score = s;
                best_class = c;
            }
        }
        if best_score < thresh {
            continue;
        }
        let cx = read_val(i, 0);
        let cy = read_val(i, 1);
        let w = read_val(i, 2).max(0.0);
        let h = read_val(i, 3).max(0.0);
        candidates.push(NudeNetDetection {
            label: NUDENET_V3_LABELS[best_class],
            class_id: best_class,
            score: best_score,
            box_xywh: [cx - w * 0.5, cy - h * 0.5, w, h],
        });
    }

    nms(candidates, iou_threshold.clamp(0.05, 0.95))
}

/// Convert a NudeNet v3 YOLOv8 output tensor into a [`TagResult`] whose `rating` reflects
/// the most explicit NMS-filtered detection (`Explicit > Questionable > Sensitive > General`).
#[must_use]
pub fn decode_nudenet_yolov8(
    model_id: &str,
    data: &[f32],
    shape: &[i64],
    conf_threshold: f32,
    iou_threshold: f32,
) -> TagResult {
    let detections = extract_nudenet_detections(data, shape, conf_threshold, iou_threshold);
    let mut best_tier: Option<(&'static str, f32)> = None;
    for det in &detections {
        let tier = nudenet_class_to_rating(det.label);
        let sev = rating_severity(tier);
        let replace = match best_tier {
            None => true,
            Some((cur_tier, cur_score)) => {
                let cur_sev = rating_severity(cur_tier);
                sev > cur_sev || (sev == cur_sev && det.score > cur_score)
            }
        };
        if replace {
            best_tier = Some((tier, det.score));
        }
    }

    let (rating_name, rating_score) = best_tier.unwrap_or(("general", 0.85));
    TagResult {
        model_id: model_id.to_string(),
        rating: Some(RatingScore {
            name: rating_name.to_string(),
            score: rating_score,
            model_id: Some(model_id.to_string()),
        }),
        tags: Vec::new(),
    }
}

fn nms(mut candidates: Vec<NudeNetDetection>, iou_threshold: f32) -> Vec<NudeNetDetection> {
    candidates.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut kept: Vec<NudeNetDetection> = Vec::with_capacity(candidates.len());
    for cand in candidates {
        if kept
            .iter()
            .any(|prev| box_iou(prev.box_xywh, cand.box_xywh) > iou_threshold)
        {
            continue;
        }
        kept.push(cand);
    }
    kept
}

fn box_iou(a: [f32; 4], b: [f32; 4]) -> f32 {
    let ax2 = a[0] + a[2];
    let ay2 = a[1] + a[3];
    let bx2 = b[0] + b[2];
    let by2 = b[1] + b[3];

    let ix1 = a[0].max(b[0]);
    let iy1 = a[1].max(b[1]);
    let ix2 = ax2.min(bx2);
    let iy2 = ay2.min(by2);

    let iw = (ix2 - ix1).max(0.0);
    let ih = (iy2 - iy1).max(0.0);
    let inter = iw * ih;
    if inter <= 0.0 {
        return 0.0;
    }
    let union = (a[2] * a[3]) + (b[2] * b[3]) - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_channels_first(detections: &[(usize, f32, [f32; 4])], num_boxes: usize) -> Vec<f32> {
        let mut data = vec![0.0f32; 22 * num_boxes];
        for (idx, &(cls, score, [cx, cy, w, h])) in detections.iter().enumerate() {
            data[idx] = cx;
            data[num_boxes + idx] = cy;
            data[2 * num_boxes + idx] = w;
            data[3 * num_boxes + idx] = h;
            data[(4 + cls) * num_boxes + idx] = score;
        }
        data
    }

    #[test]
    fn decodes_explicit_questionable_sensitive_and_general_ratings_with_nms() {
        // Explicit (class 3 = FEMALE_BREAST_EXPOSED) beats Questionable (class 2 = BUTTOCKS_EXPOSED).
        let explicit_tensor = build_channels_first(
            &[
                (2, 0.88, [100.0, 100.0, 60.0, 60.0]),
                (3, 0.62, [50.0, 50.0, 40.0, 40.0]),
            ],
            8,
        );
        let res = decode_nudenet_yolov8(
            "nudenet-v3-320n",
            &explicit_tensor,
            &[1, 22, 8],
            NUDENET_DEFAULT_CONF_THRESHOLD,
            NUDENET_DEFAULT_IOU_THRESHOLD,
        );
        let rating = res.rating.unwrap();
        assert_eq!(rating.name, "explicit");
        assert!((rating.score - 0.62).abs() < 1e-6);
        assert!(res.tags.is_empty());

        // Covered genitalia (class 0) maps to questionable.
        let quest_tensor = build_channels_first(&[(0, 0.71, [80.0, 80.0, 30.0, 30.0])], 4);
        let res_q =
            decode_nudenet_yolov8("nudenet-v3-320n", &quest_tensor, &[1, 22, 4], 0.25, 0.45);
        assert_eq!(res_q.rating.unwrap().name, "questionable");

        // Exposed belly (class 13) maps to sensitive.
        let sens_tensor = build_channels_first(&[(13, 0.66, [80.0, 80.0, 40.0, 40.0])], 4);
        let res_s = decode_nudenet_yolov8("nudenet-v3-320n", &sens_tensor, &[1, 22, 4], 0.25, 0.45);
        assert_eq!(res_s.rating.unwrap().name, "sensitive");

        // Face only (class 1) maps cleanly to general.
        let gen_tensor = build_channels_first(&[(1, 0.91, [64.0, 64.0, 32.0, 32.0])], 4);
        let res_g = decode_nudenet_yolov8("nudenet-v3-320n", &gen_tensor, &[1, 22, 4], 0.25, 0.45);
        assert_eq!(res_g.rating.unwrap().name, "general");

        // Overlapping duplicate boxes for same location are suppressed by NMS.
        let dup_tensor = build_channels_first(
            &[
                (16, 0.90, [100.0, 100.0, 50.0, 50.0]),
                (16, 0.75, [101.0, 101.0, 50.0, 50.0]),
            ],
            4,
        );
        let dets = extract_nudenet_detections(&dup_tensor, &[1, 22, 4], 0.25, 0.45);
        assert_eq!(dets.len(), 1);
        assert!((dets[0].score - 0.90).abs() < 1e-6);
    }

    #[test]
    fn supports_rows_first_layout() {
        let mut data = vec![0.0f32; 2 * 22];
        // Row 0: cx=40, cy=40, w=20, h=20, class 4 (FEMALE_GENITALIA_EXPOSED) = 0.82
        data[0] = 40.0;
        data[1] = 40.0;
        data[2] = 20.0;
        data[3] = 20.0;
        data[4 + 4] = 0.82;
        let res = decode_nudenet_yolov8("nudenet-v3-640m", &data, &[1, 2, 22], 0.25, 0.45);
        assert_eq!(res.rating.unwrap().name, "explicit");
    }
}
