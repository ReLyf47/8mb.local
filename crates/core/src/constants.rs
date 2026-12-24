use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};

// ---------------------------------------------------------------------------
// Canonical FFmpeg encoder token strings
// ---------------------------------------------------------------------------

// NVIDIA NVENC
pub const H264_NVENC: &str = "h264_nvenc";
pub const HEVC_NVENC: &str = "hevc_nvenc";
pub const AV1_NVENC: &str = "av1_nvenc";

// Intel Quick Sync (on Linux, initialized through the VAAPI render node)
pub const H264_QSV: &str = "h264_qsv";
pub const HEVC_QSV: &str = "hevc_qsv";
pub const AV1_QSV: &str = "av1_qsv";

// Linux VAAPI (Intel and AMD)
pub const H264_VAAPI: &str = "h264_vaapi";
pub const HEVC_VAAPI: &str = "hevc_vaapi";
pub const AV1_VAAPI: &str = "av1_vaapi";

// Windows AMD AMF
pub const H264_AMF: &str = "h264_amf";
pub const HEVC_AMF: &str = "hevc_amf";
pub const AV1_AMF: &str = "av1_amf";

// Windows Media Foundation
pub const H264_MF: &str = "h264_mf";
pub const HEVC_MF: &str = "hevc_mf";
pub const AV1_MF: &str = "av1_mf";

// macOS VideoToolbox
pub const H264_VIDEOTOOLBOX: &str = "h264_videotoolbox";
pub const HEVC_VIDEOTOOLBOX: &str = "hevc_videotoolbox";

// CPU / software encoders
pub const LIBX264: &str = "libx264";
pub const LIBX265: &str = "libx265";
pub const SVT_AV1: &str = "libsvtav1";
pub const LIBAOM_AV1: &str = "libaom-av1";

pub const H264_PRIORITY: &[&str] = &[
    H264_NVENC,
    H264_QSV,
    H264_AMF,
    H264_MF,
    H264_VIDEOTOOLBOX,
    H264_VAAPI,
    LIBX264,
];

pub const HEVC_PRIORITY: &[&str] = &[
    HEVC_NVENC,
    HEVC_QSV,
    HEVC_AMF,
    HEVC_MF,
    HEVC_VIDEOTOOLBOX,
    HEVC_VAAPI,
    LIBX265,
];

pub const AV1_PRIORITY: &[&str] = &[AV1_NVENC, AV1_QSV, AV1_AMF, AV1_MF, AV1_VAAPI, SVT_AV1];

pub const HW_ENCODERS: &[&str] = &[
    H264_NVENC,
    HEVC_NVENC,
    AV1_NVENC,
    H264_QSV,
    HEVC_QSV,
    AV1_QSV,
    H264_VAAPI,
    HEVC_VAAPI,
    AV1_VAAPI,
    H264_AMF,
    HEVC_AMF,
    AV1_AMF,
    H264_MF,
    HEVC_MF,
    AV1_MF,
    H264_VIDEOTOOLBOX,
    HEVC_VIDEOTOOLBOX,
];

pub const CPU_ENCODERS: &[&str] = &[LIBX264, LIBX265, SVT_AV1];
pub const QSV_ENCODERS: &[&str] = &[H264_QSV, HEVC_QSV, AV1_QSV];
pub const VAAPI_ENCODERS: &[&str] = &[H264_VAAPI, HEVC_VAAPI, AV1_VAAPI];
pub const AMF_ENCODERS: &[&str] = &[H264_AMF, HEVC_AMF, AV1_AMF];
pub const MF_ENCODERS: &[&str] = &[H264_MF, HEVC_MF, AV1_MF];
pub const VIDEOTOOLBOX_ENCODERS: &[&str] = &[H264_VIDEOTOOLBOX, HEVC_VIDEOTOOLBOX];

pub const DEFAULT_AUDIO_BITRATE_KBPS: u32 = 128;
pub const MAX_RETRY_COUNT: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecFamily {
    H264,
    Hevc,
    Av1,
}

impl CodecFamily {
    pub fn from_codec_str(value: &str) -> Self {
        let lower = value.trim().to_ascii_lowercase();
        if lower.contains("av1") {
            Self::Av1
        } else if lower.contains("hevc") || lower.contains("265") {
            Self::Hevc
        } else {
            Self::H264
        }
    }

    pub fn priority(self) -> &'static [&'static str] {
        match self {
            Self::H264 => H264_PRIORITY,
            Self::Hevc => HEVC_PRIORITY,
            Self::Av1 => AV1_PRIORITY,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecGroup {
    Nvidia,
    Intel,
    Amd,
    Windows,
    Apple,
    Vaapi,
    Cpu,
}

impl CodecGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Nvidia => "NVIDIA NVENC",
            Self::Intel => "Intel Quick Sync",
            Self::Amd => "AMD AMF",
            Self::Windows => "Windows Media Foundation",
            Self::Apple => "Apple VideoToolbox",
            Self::Vaapi => "Linux VAAPI",
            Self::Cpu => "CPU / Software",
        }
    }

    pub fn from_encoder(encoder: &str) -> Self {
        let e = encoder.trim().to_ascii_lowercase();
        if e.ends_with("_nvenc") || e.contains("nvidia") || e.contains("cuda") {
            Self::Nvidia
        } else if e.ends_with("_qsv") || e.contains("qsv") {
            Self::Intel
        } else if e.ends_with("_amf") || e == "amd" {
            Self::Amd
        } else if e.ends_with("_mf") || e.contains("media_foundation") {
            Self::Windows
        } else if e.contains("videotoolbox") || e.contains("apple") {
            Self::Apple
        } else if e.ends_with("_vaapi") || e.contains("vaapi") {
            Self::Vaapi
        } else {
            Self::Cpu
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CodecDefinition {
    pub id: &'static str,
    pub visibility_key: &'static str,
    pub label: &'static str,
    pub group: CodecGroup,
    pub family: CodecFamily,
}

pub const CODEC_DEFINITIONS: &[CodecDefinition] = &[
    CodecDefinition {
        id: AV1_NVENC,
        visibility_key: "av1_nvenc",
        label: "AV1 (NVIDIA NVENC)",
        group: CodecGroup::Nvidia,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: HEVC_NVENC,
        visibility_key: "hevc_nvenc",
        label: "HEVC (H.265, NVIDIA NVENC)",
        group: CodecGroup::Nvidia,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_NVENC,
        visibility_key: "h264_nvenc",
        label: "H.264 (NVIDIA NVENC)",
        group: CodecGroup::Nvidia,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: AV1_QSV,
        visibility_key: "av1_qsv",
        label: "AV1 (Intel Quick Sync)",
        group: CodecGroup::Intel,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: HEVC_QSV,
        visibility_key: "hevc_qsv",
        label: "HEVC (H.265, Intel Quick Sync)",
        group: CodecGroup::Intel,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_QSV,
        visibility_key: "h264_qsv",
        label: "H.264 (Intel Quick Sync)",
        group: CodecGroup::Intel,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: AV1_VAAPI,
        visibility_key: "av1_vaapi",
        label: "AV1 (VAAPI)",
        group: CodecGroup::Vaapi,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: HEVC_VAAPI,
        visibility_key: "hevc_vaapi",
        label: "HEVC (H.265, VAAPI)",
        group: CodecGroup::Vaapi,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_VAAPI,
        visibility_key: "h264_vaapi",
        label: "H.264 (VAAPI)",
        group: CodecGroup::Vaapi,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: AV1_AMF,
        visibility_key: "av1_amf",
        label: "AV1 (AMD AMF)",
        group: CodecGroup::Amd,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: HEVC_AMF,
        visibility_key: "hevc_amf",
        label: "HEVC (H.265, AMD AMF)",
        group: CodecGroup::Amd,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_AMF,
        visibility_key: "h264_amf",
        label: "H.264 (AMD AMF)",
        group: CodecGroup::Amd,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: AV1_MF,
        visibility_key: "av1_mf",
        label: "AV1 (Windows MF)",
        group: CodecGroup::Windows,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: HEVC_MF,
        visibility_key: "hevc_mf",
        label: "HEVC (Windows MF)",
        group: CodecGroup::Windows,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_MF,
        visibility_key: "h264_mf",
        label: "H.264 (Windows MF)",
        group: CodecGroup::Windows,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: HEVC_VIDEOTOOLBOX,
        visibility_key: "hevc_videotoolbox",
        label: "HEVC (Apple VideoToolbox)",
        group: CodecGroup::Apple,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: H264_VIDEOTOOLBOX,
        visibility_key: "h264_videotoolbox",
        label: "H.264 (Apple VideoToolbox)",
        group: CodecGroup::Apple,
        family: CodecFamily::H264,
    },
    CodecDefinition {
        id: SVT_AV1,
        visibility_key: "libsvtav1",
        label: "AV1 (SVT-AV1, CPU)",
        group: CodecGroup::Cpu,
        family: CodecFamily::Av1,
    },
    CodecDefinition {
        id: LIBX265,
        visibility_key: "libx265",
        label: "HEVC (H.265, CPU)",
        group: CodecGroup::Cpu,
        family: CodecFamily::Hevc,
    },
    CodecDefinition {
        id: LIBX264,
        visibility_key: "libx264",
        label: "H.264 (CPU)",
        group: CodecGroup::Cpu,
        family: CodecFamily::H264,
    },
];

pub fn codec_definition(id: &str) -> Option<&'static CodecDefinition> {
    CODEC_DEFINITIONS.iter().find(|c| c.id == id)
}

pub fn is_hw_encoder(encoder: &str) -> bool {
    HW_ENCODERS.contains(&encoder)
}

pub fn is_cpu_encoder(encoder: &str) -> bool {
    CPU_ENCODERS.contains(&encoder)
}

pub fn is_qsv_encoder(encoder: &str) -> bool {
    QSV_ENCODERS.contains(&encoder)
}

pub fn is_vaapi_encoder(encoder: &str) -> bool {
    VAAPI_ENCODERS.contains(&encoder)
}

pub fn is_amf_encoder(encoder: &str) -> bool {
    AMF_ENCODERS.contains(&encoder)
}

pub fn is_mf_encoder(encoder: &str) -> bool {
    MF_ENCODERS.contains(&encoder)
}

pub fn is_videotoolbox_encoder(encoder: &str) -> bool {
    VIDEOTOOLBOX_ENCODERS.contains(&encoder)
}

pub fn encoder_display_label(encoder: &str) -> &'static str {
    let lower = encoder.trim().to_ascii_lowercase();
    if lower.ends_with("_qsv") {
        "Intel Quick Sync"
    } else if lower.ends_with("_vaapi") {
        "VAAPI hardware"
    } else if lower.ends_with("_nvenc") {
        "NVIDIA NVENC"
    } else if lower.ends_with("_amf") {
        "AMD AMF"
    } else if lower.ends_with("_mf") {
        "Windows Media Foundation"
    } else if lower.ends_with("_videotoolbox") {
        "Apple VideoToolbox"
    } else if lower.starts_with("lib") {
        "CPU/software"
    } else {
        "software"
    }
}

pub fn codec_friendly_name(encoder: &str) -> String {
    if let Some(def) = codec_definition(encoder) {
        return def.label.to_string();
    }
    encoder.to_string()
}

/// Choose the approved CPU fallback for a hardware encoder.
///
/// AV1 falls back strictly to SVT-AV1 (`libsvtav1`); `libaom-av1` is never
/// selected automatically.
pub fn cpu_fallback_for(
    encoder: &str,
    available_cpu_encoders: Option<&HashSet<String>>,
) -> CoreResult<(&'static str, Vec<String>)> {
    let fb = match encoder {
        H264_NVENC | H264_QSV | H264_VAAPI | H264_AMF | H264_MF | H264_VIDEOTOOLBOX => LIBX264,
        HEVC_NVENC | HEVC_QSV | HEVC_VAAPI | HEVC_AMF | HEVC_MF | HEVC_VIDEOTOOLBOX => LIBX265,
        AV1_NVENC | AV1_QSV | AV1_VAAPI | AV1_AMF | AV1_MF => SVT_AV1,
        other => {
            if other.contains("h264") {
                LIBX264
            } else if other.contains("hevc") || other.contains("265") {
                LIBX265
            } else if other.contains("av1") {
                SVT_AV1
            } else {
                LIBX264
            }
        }
    };

    if let Some(avail) = available_cpu_encoders
        && !avail.contains(fb)
        && fb == SVT_AV1
    {
        return Err(CoreError::Encode(
            "SVT-AV1 is required for the CPU AV1 fallback, but this FFmpeg build does not expose libsvtav1".into(),
        ));
    }

    let flags = if fb == LIBX264 {
        vec![
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-profile:v".into(),
            "high".into(),
        ]
    } else {
        vec!["-pix_fmt".into(), "yuv420p".into()]
    };
    Ok((fb, flags))
}

// ---------------------------------------------------------------------------
// FFmpeg / ffprobe input security restrictions (ported from v144.0.1)
// ---------------------------------------------------------------------------

pub const FFMPEG_PROTOCOL_WHITELIST: &str = "file";

pub const FFMPEG_ALLOWED_DEMUXERS: &[&str] = &[
    // Video and multi-track containers
    "mov",
    "mp4",
    "m4a",
    "3gp",
    "3g2",
    "mj2",
    "matroska",
    "webm",
    "avi",
    "asf",
    "asf_o",
    "mpeg",
    "mpegts",
    "flv",
    "mxf",
    "ogg",
    "rm",
    "gif",
    "apng",
    "dv",
    "nut",
    "ivf",
    "wtv",
    "gxf",
    // Audio-only containers and bitstreams
    "wav",
    "w64",
    "flac",
    "mp3",
    "aac",
    "aiff",
    "caf",
    "ac3",
    "eac3",
    "dts",
    "amr",
    "ape",
    "wv",
    "tta",
    "au",
    // Self-contained raw elementary video streams
    "h264",
    "hevc",
    "m4v",
    "mpegvideo",
    "mjpeg",
    "yuv4mpegpipe",
];

pub fn ffmpeg_format_whitelist() -> String {
    FFMPEG_ALLOWED_DEMUXERS.join(",")
}

pub fn ffmpeg_input_security_args() -> Vec<String> {
    vec![
        "-protocol_whitelist".to_string(),
        FFMPEG_PROTOCOL_WHITELIST.to_string(),
        "-format_whitelist".to_string(),
        ffmpeg_format_whitelist(),
    ]
}

pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "flv", "mpeg", "mpg", "ts", "m2ts", "3gp",
    "3g2", "mts", "mxf", "ogv", "vob", "f4v", "asf", "rm", "rmvb",
];

pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| VIDEO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_whitelist_excludes_manifest_demuxers() {
        let wl = ffmpeg_format_whitelist();
        for forbidden in [
            "hls",
            "concat",
            "dash",
            "imf",
            "sdp",
            "image2",
            "webm_dash_manifest",
            "vobsub",
        ] {
            assert!(
                !FFMPEG_ALLOWED_DEMUXERS.contains(&forbidden),
                "forbidden demuxer {forbidden} must not be allowed"
            );
            assert!(!wl.split(',').any(|x| x == forbidden));
        }
        assert_eq!(FFMPEG_PROTOCOL_WHITELIST, "file");
        let args = ffmpeg_input_security_args();
        assert_eq!(args[0], "-protocol_whitelist");
        assert_eq!(args[1], "file");
        assert_eq!(args[2], "-format_whitelist");
        assert!(args[3].contains("matroska"));
    }

    #[test]
    fn cpu_fallback_av1_uses_svt_never_libaom() {
        let (enc, _) = cpu_fallback_for(AV1_NVENC, None).unwrap();
        assert_eq!(enc, SVT_AV1);
        let avail: HashSet<String> = [LIBX264.into(), LIBX265.into()].into_iter().collect();
        assert!(cpu_fallback_for(AV1_VAAPI, Some(&avail)).is_err());
    }
}
