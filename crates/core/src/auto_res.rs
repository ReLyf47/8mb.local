fn codec_bpp_multiplier(codec: Option<&str>) -> f64 {
    let val = codec.unwrap_or("h264").to_ascii_lowercase();
    if val.contains("av1") {
        0.58
    } else if val.contains("hevc") || val.contains("265") {
        0.72
    } else {
        1.0
    }
}

/// Choose a target resolution constraint given original display dimensions,
/// target video bitrate, and optional FPS/codec efficiency.
///
/// Returns `(max_width, max_height)` for FFmpeg scaling, or `(None, None)`
/// when keeping the original resolution is best.
pub fn choose_auto_resolution(
    orig_width: Option<u32>,
    orig_height: Option<u32>,
    target_video_kbps: f64,
    min_height: u32,
    explicit_target_height: Option<u32>,
    fps: Option<f64>,
    codec: Option<&str>,
) -> (Option<u32>, Option<u32>) {
    let (Some(ow), Some(oh)) = (orig_width, orig_height) else {
        return (None, None);
    };
    if ow == 0 || oh == 0 {
        return (None, None);
    }

    let is_portrait = oh > ow;
    let short_edge = ow.min(oh);
    let min_short = min_height.max(2);

    if let Some(explicit) = explicit_target_height {
        let target = explicit.max(min_short);
        if target >= short_edge {
            return (None, None);
        }
        return if is_portrait {
            (Some(target), None)
        } else {
            (None, Some(target))
        };
    }

    if target_video_kbps <= 0.0 {
        if short_edge <= min_short {
            return (None, None);
        }
        return if is_portrait {
            (Some(min_short), None)
        } else {
            (None, Some(min_short))
        };
    }

    let ladder: [u32; 7] = [2160, 1440, 1080, 720, 480, 360, 240];
    let eff_fps = match fps {
        Some(f) if f.is_finite() && f > 0.0 => f.clamp(15.0, 120.0),
        _ => 30.0,
    };
    let fps_scale = (eff_fps / 30.0).sqrt();
    let codec_mult = codec_bpp_multiplier(codec);

    let min_ok = 550.0 * fps_scale * codec_mult;
    let min_fallback = 350.0 * fps_scale * codec_mult;
    let extreme_floor = 220.0 * fps_scale * codec_mult;

    let dims_for_short = |s: u32| -> (f64, f64) {
        let scale = (s as f64 / short_edge as f64).min(1.0);
        (ow as f64 * scale, oh as f64 * scale)
    };
    let mp_for_short = |s: u32| -> f64 {
        let (w, h) = dims_for_short(s);
        (w * h) / 1_000_000.0
    };
    let density_for_short = |s: u32| -> f64 {
        let mp = mp_for_short(s);
        if mp > 0.0 {
            target_video_kbps / mp
        } else {
            0.0
        }
    };
    let bpp_for_short = |s: u32| -> f64 {
        let (w, h) = dims_for_short(s);
        let denom = w * h * eff_fps;
        if denom > 0.0 {
            (target_video_kbps * 1000.0) / denom
        } else {
            0.0
        }
    };

    let orig_density = density_for_short(short_edge);
    if orig_density >= (min_ok * 1.15) || bpp_for_short(short_edge) >= (0.045 * codec_mult) {
        return (None, None);
    }

    let orig_idx = ladder
        .iter()
        .position(|&s| s <= short_edge)
        .unwrap_or(ladder.len() - 1);

    let allowed_drop = if orig_density >= min_ok {
        1
    } else if orig_density >= min_fallback {
        2
    } else {
        ladder.len()
    };

    let mut chosen_short = None;
    for &s in &ladder {
        if s <= short_edge && density_for_short(s) >= min_ok {
            chosen_short = Some(s);
            break;
        }
    }
    if chosen_short.is_none() {
        for &s in &ladder {
            if s <= short_edge && density_for_short(s) >= min_fallback {
                chosen_short = Some(s);
                break;
            }
        }
    }
    let chosen = chosen_short.unwrap_or(min_short);

    let rec_idx = ladder.iter().position(|&s| s == chosen).unwrap_or(orig_idx);
    let max_drop_idx = (orig_idx + allowed_drop).min(ladder.len() - 1);
    let limited_idx = rec_idx.min(max_drop_idx);
    let mut limited_short = ladder[limited_idx].max(min_short);

    if short_edge >= 1440 && limited_short < 1080 && density_for_short(1080) >= min_fallback {
        limited_short = 1080;
    }
    if short_edge >= 720 && limited_short < 720 && density_for_short(720) >= extreme_floor {
        limited_short = 720;
    }

    if limited_short >= short_edge {
        return (None, None);
    }

    if is_portrait {
        (Some(limited_short), None)
    } else {
        (None, Some(limited_short))
    }
}

pub fn scaled_even_dimensions(
    source_width: Option<u32>,
    source_height: Option<u32>,
    max_width: Option<u32>,
    max_height: Option<u32>,
) -> Option<(u32, u32)> {
    let w = source_width? as f64;
    let h = source_height? as f64;
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let mut scale: f64 = 1.0;
    if let Some(mw) = max_width
        && mw > 0
    {
        scale = scale.min(mw as f64 / w);
    }
    if let Some(mh) = max_height
        && mh > 0
    {
        scale = scale.min(mh as f64 / h);
    }
    if scale >= 1.0 {
        return None;
    }
    let scaled_w = (((w * scale) / 2.0).floor() as u32 * 2).max(2);
    let scaled_h = (((h * scale) / 2.0).floor() as u32 * 2).max(2);
    Some((scaled_w, scaled_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_1080p_scales_on_short_edge() {
        let (mw, mh) = choose_auto_resolution(
            Some(1080),
            Some(1920),
            500.0,
            240,
            Some(720),
            Some(30.0),
            Some("h264_nvenc"),
        );
        assert_eq!((mw, mh), (Some(720), None));
    }

    #[test]
    fn keeps_original_when_density_is_high() {
        let res = choose_auto_resolution(
            Some(1920),
            Some(1080),
            5000.0,
            240,
            None,
            Some(30.0),
            Some("av1_nvenc"),
        );
        assert_eq!(res, (None, None));
    }

    #[test]
    fn downscales_starved_4k_source() {
        let res = choose_auto_resolution(
            Some(3840),
            Some(2160),
            450.0,
            240,
            None,
            Some(60.0),
            Some("h264_nvenc"),
        );
        assert!(res.1.is_some() && res.1.unwrap() < 2160);
    }
}
