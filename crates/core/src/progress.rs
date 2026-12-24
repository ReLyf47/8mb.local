pub fn parse_ffmpeg_out_time(val: &str) -> Option<f64> {
    let trimmed = val.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("N/A") {
        return None;
    }
    let parsed: f64 = trimmed.parse().ok()?;
    if !parsed.is_finite() || parsed < 0.0 {
        return None;
    }
    Some(parsed / 1_000_000.0)
}

pub fn parse_ffmpeg_speed(val: &str) -> Option<f64> {
    let s = val.trim().trim_end_matches('x').trim();
    let sp: f64 = s.parse().ok()?;
    (sp.is_finite() && sp > 0.0).then_some(sp)
}

pub fn update_speed_ewma(current: Option<f64>, new_speed: f64, alpha: f64) -> f64 {
    match current {
        Some(prev) => alpha * new_speed + (1.0 - alpha) * prev,
        None => new_speed,
    }
}

pub fn friendly_ffmpeg_error_hint(stderr_lines: &[String]) -> Option<&'static str> {
    let joined = stderr_lines.join("\n").to_ascii_lowercase();
    const HINTS: &[(&str, &str)] = &[
        (
            "no space left",
            "Disk is full — free space on the output/temp drive and retry.",
        ),
        (
            "openencodesessionex",
            "NVIDIA NVENC session limit reached — lower worker concurrency or close other GPU encoders.",
        ),
        (
            "not divisible by 2",
            "Output dimensions must be even (divisible by 2) for this codec.",
        ),
        (
            "invalid data found",
            "Input file appears corrupt or contains an unreadable stream.",
        ),
    ];
    for (needle, hint) in HINTS {
        if joined.contains(needle) {
            return Some(hint);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_na_out_time() {
        assert_eq!(parse_ffmpeg_out_time("N/A"), None);
        assert_eq!(parse_ffmpeg_out_time("2500000"), Some(2.5));
        assert_eq!(parse_ffmpeg_speed("3.45x"), Some(3.45));
    }
}
