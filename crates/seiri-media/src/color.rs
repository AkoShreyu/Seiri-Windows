//! Dominant-color buckets. Thresholds match Legacy `Seiri.Core.ColorBucket`.

/// Average the image into one of the Legacy color names.
///
/// `pixels` is packed RGBA, row-major. A short or empty buffer is `gray`.
#[must_use]
pub fn color_bucket_rgba(pixels: &[u8], width: u32, height: u32) -> &'static str {
    let count = width as usize * height as usize;
    if width == 0 || height == 0 || pixels.len() < count.saturating_mul(4) {
        return "gray";
    }
    let step = (count / 1024).max(1);
    let mut red: u64 = 0;
    let mut green: u64 = 0;
    let mut blue: u64 = 0;
    let mut seen: u64 = 0;
    let mut index = 0;
    while index < count {
        let offset = index * 4;
        red += u64::from(pixels[offset]);
        green += u64::from(pixels[offset + 1]);
        blue += u64::from(pixels[offset + 2]);
        seen += 1;
        index += step;
    }
    if seen == 0 {
        return "gray";
    }
    bucket_from_average(
        red as f64 / (255.0 * seen as f64),
        green as f64 / (255.0 * seen as f64),
        blue as f64 / (255.0 * seen as f64),
    )
}

fn bucket_from_average(red: f64, green: f64, blue: f64) -> &'static str {
    let max = red.max(green).max(blue);
    let min = red.min(green).min(blue);
    let delta = max - min;
    let saturation = if max <= 0.0 { 0.0 } else { delta / max };
    let mut hue = 0.0;
    if delta > 0.0 {
        hue = if (max - red).abs() < f64::EPSILON {
            60.0 * (((green - blue) / delta) % 6.0)
        } else if (max - green).abs() < f64::EPSILON {
            60.0 * (((blue - red) / delta) + 2.0)
        } else {
            60.0 * (((red - green) / delta) + 4.0)
        };
    }
    if hue < 0.0 {
        hue += 360.0;
    }
    if max < 0.12 {
        return "black";
    }
    if saturation < 0.12 {
        return if max > 0.85 { "white" } else { "gray" };
    }
    if !(15.0..345.0).contains(&hue) {
        return if saturation < 0.45 && max < 0.55 {
            "brown"
        } else {
            "red"
        };
    }
    if hue < 45.0 {
        "orange"
    } else if hue < 70.0 {
        "yellow"
    } else if hue < 160.0 {
        "green"
    } else if hue < 200.0 {
        "cyan"
    } else if hue < 255.0 {
        "blue"
    } else if hue < 290.0 {
        "purple"
    } else {
        "pink"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> &'static str {
        color_bucket_rgba(&[r, g, b, 255], 1, 1)
    }

    #[test]
    fn classifies_the_legacy_buckets() {
        assert_eq!(solid(255, 0, 0), "red");
        assert_eq!(solid(255, 128, 0), "orange");
        assert_eq!(solid(255, 255, 0), "yellow");
        assert_eq!(solid(0, 255, 0), "green");
        assert_eq!(solid(0, 255, 255), "cyan");
        assert_eq!(solid(0, 0, 255), "blue");
        assert_eq!(solid(128, 0, 255), "purple");
        assert_eq!(solid(255, 0, 128), "pink");
        assert_eq!(solid(100, 75, 70), "brown");
        assert_eq!(solid(128, 128, 128), "gray");
        assert_eq!(solid(10, 10, 10), "black");
        assert_eq!(solid(250, 250, 250), "white");
        assert_eq!(color_bucket_rgba(&[], 0, 0), "gray");
    }
}
