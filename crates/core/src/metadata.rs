use std::collections::HashMap;

use crate::probe::MediaInfo;

pub const COLOR_METADATA_OPTIONS: &[&str] = &[
    "-color_range",
    "-colorspace",
    "-color_primaries",
    "-color_trc",
];

const PLACEHOLDERS: &[&str] = &[
    "",
    "unknown",
    "unknown/unknown",
    "reserved",
    "unspecified",
    "undefined",
    "n/a",
    "none",
    "null",
];

const ALLOWED_RANGES: &[&str] = &["tv", "pc"];
const ALLOWED_SPACES: &[&str] = &[
    "bt709",
    "fcc",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "ycgco",
    "bt2020nc",
    "bt2020c",
    "smpte2085",
    "chroma-derived-nc",
    "chroma-derived-c",
    "ictcp",
];
const ALLOWED_PRIMARIES: &[&str] = &[
    "bt709",
    "bt470m",
    "bt470bg",
    "smpte170m",
    "smpte240m",
    "film",
    "bt2020",
    "smpte428",
    "smpte431",
    "smpte432",
    "jedec-p22",
    "ebu3213",
];
const ALLOWED_TRANSFERS: &[&str] = &[
    "bt709",
    "gamma22",
    "gamma28",
    "smpte170m",
    "smpte240m",
    "linear",
    "log",
    "log_sqrt",
    "iec61966-2-4",
    "bt1361e",
    "iec61966-2-1",
    "bt2020-10",
    "bt2020-12",
    "smpte2084",
    "smpte428",
    "arib-std-b67",
];

pub fn normalize_color_metadata_value(field: &str, raw: Option<&str>) -> Option<&'static str> {
    let raw_str = raw?;
    let val = raw_str.trim().to_ascii_lowercase();
    if PLACEHOLDERS.contains(&val.as_str()) {
        return None;
    }

    let (aliased, allowlist): (&str, &[&'static str]) = match field {
        "video_color_range" => (
            match val.as_str() {
                "limited" | "mpeg" => "tv",
                "full" | "jpeg" => "pc",
                other => other,
            },
            ALLOWED_RANGES,
        ),
        "video_color_space" => (
            match val.as_str() {
                "bt2020-ncl" | "bt2020-nclc" => "bt2020nc",
                "bt2020-cl" => "bt2020c",
                "smpte-170m" => "smpte170m",
                other => other,
            },
            ALLOWED_SPACES,
        ),
        "video_color_primaries" => (
            match val.as_str() {
                "bt.709" => "bt709",
                "bt.2020" => "bt2020",
                "smpte-170m" => "smpte170m",
                other => other,
            },
            ALLOWED_PRIMARIES,
        ),
        "video_color_transfer" => (
            match val.as_str() {
                "bt.709" => "bt709",
                "bt.2020-10" => "bt2020-10",
                "bt.2020-12" => "bt2020-12",
                "smpte-st-2084" => "smpte2084",
                "arib_std_b67" => "arib-std-b67",
                other => other,
            },
            ALLOWED_TRANSFERS,
        ),
        _ => return None,
    };

    allowlist.iter().copied().find(|&item| item == aliased)
}

pub fn normalize_color_metadata(info: &MediaInfo) -> HashMap<&'static str, &'static str> {
    let mut out = HashMap::new();
    let pairs = [
        ("video_color_range", info.video_color_range.as_deref()),
        ("video_color_space", info.video_color_space.as_deref()),
        (
            "video_color_primaries",
            info.video_color_primaries.as_deref(),
        ),
        ("video_color_transfer", info.video_color_transfer.as_deref()),
    ];
    for (field, raw) in pairs {
        if let Some(norm) = normalize_color_metadata_value(field, raw) {
            out.insert(field, norm);
        }
    }
    out
}

pub fn is_hdr_metadata(info: &MediaInfo) -> bool {
    matches!(
        normalize_color_metadata_value(
            "video_color_transfer",
            info.video_color_transfer.as_deref()
        ),
        Some("smpte2084" | "arib-std-b67")
    )
}

pub fn source_color_metadata_args(info: &MediaInfo, preserve_hdr: bool) -> Vec<String> {
    let normalized = normalize_color_metadata(info);
    if !preserve_hdr
        && matches!(
            normalized.get("video_color_transfer").copied(),
            Some("smpte2084" | "arib-std-b67")
        )
    {
        return vec![
            "-color_range".into(),
            normalized
                .get("video_color_range")
                .copied()
                .unwrap_or("tv")
                .into(),
            "-colorspace".into(),
            "bt709".into(),
            "-color_primaries".into(),
            "bt709".into(),
            "-color_trc".into(),
            "bt709".into(),
        ];
    }

    let mut args = Vec::new();
    let order = [
        ("-color_range", "video_color_range"),
        ("-colorspace", "video_color_space"),
        ("-color_primaries", "video_color_primaries"),
        ("-color_trc", "video_color_transfer"),
    ];
    for (flag, field) in order {
        if let Some(val) = normalized.get(field) {
            args.push(flag.into());
            args.push((*val).into());
        }
    }
    args
}

pub fn remove_option_pairs(command: &[String], options: &[&str]) -> Vec<String> {
    let mut updated = Vec::with_capacity(command.len());
    let mut i = 0;
    while i < command.len() {
        if options.contains(&command[i].as_str()) && i + 1 < command.len() {
            i += 2;
            continue;
        }
        updated.push(command[i].clone());
        i += 1;
    }
    updated
}

pub fn ffmpeg_rejected_color_metadata(stderr_lines: &[String]) -> bool {
    let joined = stderr_lines.join("\n").to_ascii_lowercase();
    let has_color = COLOR_METADATA_OPTIONS
        .iter()
        .any(|opt| joined.contains(opt.trim_start_matches('-')));
    let has_rejection = [
        "unable to parse",
        "error setting option",
        "invalid argument",
        "invalid value",
        "undefined constant",
        "cannot set",
    ]
    .iter()
    .any(|tok| joined.contains(tok));
    has_color && has_rejection
}

pub fn source_is_10bit(info: &MediaInfo) -> bool {
    if let Some(pf) = info.video_pix_fmt.as_deref() {
        let lower = pf.to_ascii_lowercase();
        if ["10", "12", "14", "p010", "p012", "p016"]
            .iter()
            .any(|tok| lower.contains(tok))
        {
            return true;
        }
    }
    info.video_bits_per_raw_sample.unwrap_or(0) >= 10
}

pub fn hardware_input_pixel_format(encoder: &str, info: &MediaInfo) -> &'static str {
    let lower = encoder.to_ascii_lowercase();
    if source_is_10bit(info) && matches!(lower.as_str(), "hevc_qsv" | "hevc_vaapi") {
        "p010le"
    } else {
        "nv12"
    }
}

pub fn hardware_profile_flags(encoder: &str, pixel_format: &str) -> Vec<String> {
    let lower = encoder.to_ascii_lowercase();
    if pixel_format == "p010le" && matches!(lower.as_str(), "hevc_qsv" | "hevc_vaapi") {
        vec!["-profile:v".into(), "main10".into()]
    } else {
        Vec::new()
    }
}

pub fn qsv_hardware_decode_supported(
    source_codec: Option<&str>,
    encoder: &str,
    rotation_degrees: i32,
) -> bool {
    if cfg!(windows) || rotation_degrees.rem_euclid(360) != 0 {
        return false;
    }
    let codec = source_codec.unwrap_or("").to_ascii_lowercase();
    let enc = encoder.to_ascii_lowercase();
    matches!(codec.as_str(), "h264" | "hevc") && matches!(enc.as_str(), "h264_qsv" | "hevc_qsv")
}

pub fn qsv_input_filter(pixel_format: &str) -> String {
    if cfg!(windows) {
        format!("format={pixel_format}")
    } else {
        format!("format={pixel_format},hwupload=extra_hw_frames=64")
    }
}

pub fn qsv_vpp_filter(
    pixel_format: &str,
    width: Option<u32>,
    height: Option<u32>,
    frame_rate: Option<f64>,
) -> String {
    let mut opts = Vec::new();
    if let (Some(w), Some(h)) = (width, height) {
        opts.push(format!("w={w}"));
        opts.push(format!("h={h}"));
    }
    if let Some(fps) = frame_rate
        && fps > 0.0
    {
        opts.push(format!("framerate={fps}"));
    }
    opts.push(format!("format={pixel_format}"));
    format!("vpp_qsv={}", opts.join(":"))
}

pub fn vaapi_input_filter(pixel_format: &str) -> String {
    format!("format={pixel_format}|vaapi,hwupload")
}

pub fn normalize_rotation_degrees(raw: &str) -> Option<i32> {
    let x: f64 = raw.trim().parse().ok()?;
    if !x.is_finite() || x.abs() > 3600.0 {
        return None;
    }
    let nearest = (x / 90.0).round() * 90.0;
    if (x - nearest).abs() > 0.01 {
        return None;
    }
    Some((nearest as i32).rem_euclid(360))
}

pub fn coded_to_display_dimensions(
    coded_w: Option<u32>,
    coded_h: Option<u32>,
    rotation_deg: i32,
) -> (Option<u32>, Option<u32>) {
    match (coded_w, coded_h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => {
            if rotation_deg.rem_euclid(180) == 90 {
                (Some(h), Some(w))
            } else {
                (Some(w), Some(h))
            }
        }
        _ => (coded_w, coded_h),
    }
}

pub fn infer_rotation_from_display_aspect_ratio(
    coded_w: Option<u32>,
    coded_h: Option<u32>,
    dar: Option<&str>,
    sar: Option<&str>,
) -> i32 {
    if let Some(s) = sar {
        let norm: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if !norm.is_empty() && norm != "1:1" && norm != "0:1" {
            return 0;
        }
    }
    let (Some(w), Some(h), Some(d)) = (coded_w, coded_h, dar) else {
        return 0;
    };
    let clean: String = d.chars().filter(|c| !c.is_whitespace()).collect();
    let Some((a_str, b_str)) = clean.split_once(':') else {
        return 0;
    };
    let (Ok(da), Ok(db)) = (a_str.parse::<f64>(), b_str.parse::<f64>()) else {
        return 0;
    };
    if da <= 0.0 || db <= 0.0 {
        return 0;
    }
    let coded_landscape = w >= h;
    let coded_portrait = h > w;
    let dar_portrait = db > da;
    let dar_landscape = da > db;
    if (coded_landscape && dar_portrait) || (coded_portrait && dar_landscape) {
        90
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_metadata_rejects_unknown_and_converts_hdr_to_sdr() {
        let info = MediaInfo {
            video_color_range: Some("limited".into()),
            video_color_space: Some("bt2020-ncl".into()),
            video_color_primaries: Some("bt.2020".into()),
            video_color_transfer: Some("smpte2084".into()),
            ..Default::default()
        };

        assert!(is_hdr_metadata(&info));
        let sdr_args = source_color_metadata_args(&info, false);
        assert_eq!(
            sdr_args,
            vec![
                "-color_range",
                "tv",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709"
            ]
        );

        let bad = MediaInfo {
            video_color_space: Some("unknown".into()),
            video_color_transfer: Some("totally_bogus".into()),
            video_color_primaries: Some("bt709".into()),
            ..Default::default()
        };
        assert_eq!(
            source_color_metadata_args(&bad, true),
            vec!["-color_primaries", "bt709"]
        );
    }

    #[test]
    fn rotation_and_dar_inference() {
        assert_eq!(normalize_rotation_degrees("-90"), Some(270));
        assert_eq!(normalize_rotation_degrees("90.001"), Some(90));
        assert_eq!(normalize_rotation_degrees("45"), None);
        assert_eq!(
            coded_to_display_dimensions(Some(1920), Some(1080), 90),
            (Some(1080), Some(1920))
        );
        assert_eq!(
            infer_rotation_from_display_aspect_ratio(
                Some(1920),
                Some(1080),
                Some("9:16"),
                Some("1:1")
            ),
            90
        );
        // Anamorphic SAR must not rotate
        assert_eq!(
            infer_rotation_from_display_aspect_ratio(
                Some(1440),
                Some(1080),
                Some("9:16"),
                Some("4:3")
            ),
            0
        );
    }
}
