//! Normalize against the selected window's client area, matching Windows touch.
pub fn display(value: u16) -> String {
    // A step of 0.001 percent is smaller than one unit at 16-bit precision.
    let value = format!("{:.3}", f64::from(value) * 100.0 / 65535.0);
    value
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_string()
}

pub fn parse(value: &str) -> Option<u16> {
    let value = value.trim();
    let text = value.strip_suffix('%').unwrap_or(value).trim_end();
    if !text
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b','))
    {
        return None;
    }
    let percent = text.replace(',', ".").parse::<f64>().ok()?;
    (0.0..=100.0)
        .contains(&percent)
        .then(|| (percent * 65535.0 / 100.0).round() as u16)
}

pub fn fit(w: i32, h: i32, viewport: (i32, i32, i32, i32)) -> Option<(i32, i32, i32, i32)> {
    let (left, top, width, height) = viewport;
    if w < 2 || h < 2 || width < 2 || height < 2 {
        return None;
    }
    let scale = (width as f64 / w as f64).min(height as f64 / h as f64);
    let (bw, bh) = (
        (scale * w as f64).round() as i32,
        (scale * h as f64).round() as i32,
    );
    if bw < 2 || bh < 2 {
        return None;
    }
    Some((left + (width - bw) / 2, top + (height - bh) / 2, bw, bh))
}

pub fn location(px: i32, origin: i32, length: i32) -> Option<u16> {
    let offset = px.checked_sub(origin)?;
    if length < 2 || !(0..length).contains(&offset) {
        return None;
    }
    Some((offset as f64 * 65535.0 / (length - 1) as f64).round() as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentage_round_trip_preserves_every_coordinate() {
        for x in 0..=u16::MAX {
            assert_eq!(parse(&display(x)), Some(x));
        }
        assert_eq!(parse("50,0 %"), Some(32768));
        for bad in ["", "NaN", "-0.0001", "100.01", "1e2", "1,2.3", "20%%"] {
            assert_eq!(parse(bad), None)
        }
    }

    #[test]
    fn letterbox_is_not_a_target() {
        assert_eq!(
            fit(1920, 1080, (10, 10, 320, 200)),
            Some((10, 20, 320, 180))
        );
        assert_eq!(fit(1080, 1920, (0, 0, 320, 160)), Some((115, 0, 90, 160)));
        assert_eq!(fit(0, 0, (0, 0, 320, 160)), None);
        assert_eq!(location(19, 20, 180), None);
        assert_eq!(location(20, 20, 180), Some(0));
        assert_eq!(location(199, 20, 180), Some(65535));
        assert_eq!(location(200, 20, 180), None);
    }
}
