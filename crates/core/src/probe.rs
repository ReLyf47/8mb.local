use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::constants::ffmpeg_input_security_args;
use crate::error::{CoreError, CoreResult};
use crate::hw::gpu_env;
use crate::metadata::{
    coded_to_display_dimensions, infer_rotation_from_display_aspect_ratio,
    normalize_rotation_degrees,
};
use crate::process::{configure_std_command, ffprobe_bin};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaInfo {
    pub duration: f64,
    pub file_size_bytes: u64,
    pub video_bitrate_kbps: Option<f64>,
    pub audio_bitrate_kbps: Option<f64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub audio_sample_rate: Option<u32>,
    pub video_codec: Option<String>,
    pub video_pix_fmt: Option<String>,
    pub video_profile: Option<String>,
    pub video_color_space: Option<String>,
    pub video_color_transfer: Option<String>,
    pub video_color_primaries: Option<String>,
    pub video_color_range: Option<String>,
    pub video_bits_per_raw_sample: Option<u32>,
    pub field_order: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub display_width: Option<u32>,
    pub display_height: Option<u32>,
    pub display_aspect_ratio: Option<String>,
    pub sample_aspect_ratio: Option<String>,
    pub rotation_degrees: i32,
    pub video_fps: Option<f64>,
    pub has_audio: bool,
    pub has_video: bool,
}

impl MediaInfo {
    pub fn effective_width(&self) -> Option<u32> {
        self.display_width.or(self.width)
    }

    pub fn effective_height(&self) -> Option<u32> {
        self.display_height.or(self.height)
    }

    pub fn resolution_label(&self) -> String {
        match (self.effective_width(), self.effective_height()) {
            (Some(w), Some(h)) => format!("{w}×{h}"),
            _ => "Unknown".into(),
        }
    }
}

pub fn parse_fps_fraction(raw: Option<&str>) -> Option<f64> {
    let s = raw?.trim();
    if s.is_empty() || s == "0/0" || s == "N/A" {
        return None;
    }
    if let Some((a, b)) = s.split_once('/') {
        let num: f64 = a.trim().parse().ok()?;
        let den: f64 = b.trim().parse().ok()?;
        if den == 0.0 {
            return None;
        }
        let fps = num / den;
        return (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps);
    }
    let fps: f64 = s.parse().ok()?;
    (fps.is_finite() && fps > 0.0 && fps <= 1000.0).then_some(fps)
}

fn value_as_f64(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    let parsed = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }?;
    parsed.is_finite().then_some(parsed)
}

fn value_as_str(val: Option<&Value>) -> Option<String> {
    let v = val?;
    match v {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn parse_media_dimension(val: Option<&Value>) -> Option<u32> {
    let parsed = value_as_f64(val)?;
    if parsed.fract() == 0.0 && (1.0..=32768.0).contains(&parsed) {
        Some(parsed as u32)
    } else {
        None
    }
}

fn parse_media_duration(val: Option<&Value>) -> Option<f64> {
    let parsed = value_as_f64(val)?;
    if parsed > 0.0 && parsed <= (365.0 * 24.0 * 3600.0) {
        Some(parsed)
    } else {
        None
    }
}

fn normalize_aspect_ratio(val: Option<&Value>) -> Option<String> {
    let raw = value_as_str(val)?;
    if !raw.contains(':') {
        return None;
    }
    let clean: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let (l, r) = clean.split_once(':')?;
    let a: f64 = l.parse().ok()?;
    let b: f64 = r.parse().ok()?;
    if a.is_finite() && b.is_finite() && a > 0.0 && b > 0.0 && a <= 1000.0 && b <= 1000.0 {
        Some(format!("{a}:{b}"))
    } else {
        None
    }
}

fn extract_tags(obj: Option<&Value>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Some(Value::Object(tags)) = obj {
        for (k, v) in tags {
            if let Some(s) = value_as_str(Some(v)) {
                map.insert(k.clone(), s);
            }
        }
    }
    map
}

fn parse_stream_rotation_degrees(stream: &Value, format_tags: &HashMap<String, String>) -> i32 {
    let tags = extract_tags(stream.get("tags"));
    for key in ["rotate", "rotation"] {
        if let Some(val) = tags.get(key)
            && let Some(r) = normalize_rotation_degrees(val)
        {
            return r;
        }
    }
    for (k, v) in &tags {
        let lk = k.to_ascii_lowercase();
        if lk == "rotate" || lk == "rotation" {
            if let Some(r) = normalize_rotation_degrees(v) {
                return r;
            }
        } else if lk.contains("rotate")
            && let Some(r) = normalize_rotation_degrees(v)
            && r.rem_euclid(360) != 0
        {
            return r;
        }
    }
    for key in ["rotate", "rotation"] {
        if let Some(val) = format_tags.get(key)
            && let Some(r) = normalize_rotation_degrees(val)
        {
            return r;
        }
    }
    if let Some(Value::Array(side_data)) = stream.get("side_data_list") {
        for sd in side_data {
            if let Some(rot) = value_as_str(sd.get("rotation"))
                && let Some(r) = normalize_rotation_degrees(&rot)
                && r.rem_euclid(360) != 0
            {
                return r;
            }
        }
    }
    0
}

fn run_command_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> CoreResult<std::process::Output> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_std_command(cmd);
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::Probe("ffprobe binary was not found on PATH".into())
        } else {
            CoreError::Probe(format!("Failed to launch ffprobe: {e}"))
        }
    })?;

    // Drain stdout/stderr concurrently so large JSON output cannot deadlock on pipe buffer
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let stdout_handle = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let stderr_handle = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stderr_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });

    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_handle.join().unwrap_or_default();
                let stderr = stderr_handle.join().unwrap_or_default();
                return Ok(std::process::Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(CoreError::Probe(
                        "ffprobe timed out while analyzing the input".into(),
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                return Err(CoreError::Probe(format!("Error waiting for ffprobe: {e}")));
            }
        }
    }
}

pub fn ffprobe_info(input_path: &Path, allow_audio_only: bool) -> CoreResult<MediaInfo> {
    if !input_path.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "Input file does not exist: {}",
            input_path.display()
        )));
    }
    let file_size_bytes = std::fs::metadata(input_path).map(|m| m.len()).unwrap_or(0);
    let path_str = input_path.to_string_lossy().to_string();
    let sec_args = ffmpeg_input_security_args();

    let ffprobe_program = ffprobe_bin();
    let mut cmd = Command::new(&ffprobe_program);
    cmd.args(["-v", "error"]);
    cmd.args(&sec_args);
    cmd.args([
        "-probesize",
        "100M",
        "-analyzeduration",
        "20M",
        "-show_format",
        "-show_streams",
        "-of",
        "json",
        &path_str,
    ]);
    cmd.envs(gpu_env());

    let output = run_command_with_timeout(&mut cmd, Duration::from_secs(45))?;
    let data: Value = if output.status.success() {
        serde_json::from_slice(&output.stdout)
            .map_err(|e| CoreError::Probe(format!("ffprobe returned invalid JSON: {e}")))?
    } else {
        let mut cmd_fb = Command::new(&ffprobe_program);
        cmd_fb.args(["-v", "error"]);
        cmd_fb.args(&sec_args);
        cmd_fb.args([
            "-show_entries",
            "format=duration:stream=index,codec_type,codec_name,bit_rate,width,height",
            "-of",
            "json",
            &path_str,
        ]);
        cmd_fb.envs(gpu_env());
        let fb_out = run_command_with_timeout(&mut cmd_fb, Duration::from_secs(30))?;
        if !fb_out.status.success() {
            let err_msg = String::from_utf8_lossy(&fb_out.stderr).trim().to_string();
            let primary_err = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(CoreError::Probe(if !primary_err.is_empty() {
                primary_err
            } else if !err_msg.is_empty() {
                err_msg
            } else {
                "ffprobe failed to inspect media file".into()
            }));
        }
        serde_json::from_slice(&fb_out.stdout)
            .map_err(|e| CoreError::Probe(format!("ffprobe returned invalid JSON: {e}")))?
    };

    let obj = data
        .as_object()
        .ok_or_else(|| CoreError::Probe("ffprobe returned an unexpected JSON shape".into()))?;
    let format = obj.get("format");
    let duration = parse_media_duration(format.and_then(|f| f.get("duration")))
        .ok_or_else(|| CoreError::Probe("Input has no usable media duration".into()))?;
    let format_tags = extract_tags(format.and_then(|f| f.get("tags")));

    let mut info = MediaInfo {
        duration,
        file_size_bytes,
        ..Default::default()
    };

    let mut video_seen = false;
    let mut audio_seen = false;
    if let Some(Value::Array(streams)) = obj.get("streams") {
        for s in streams {
            let Some(stype) = value_as_str(s.get("codec_type")) else {
                continue;
            };
            if stype == "video" {
                let disp = s.get("disposition");
                let attached = value_as_f64(disp.and_then(|d| d.get("attached_pic"))) == Some(1.0);
                let thumb = value_as_f64(disp.and_then(|d| d.get("timed_thumbnails"))) == Some(1.0);
                if attached || thumb || video_seen {
                    continue;
                }
                video_seen = true;
                info.has_video = true;
                if let Some(br) = value_as_f64(s.get("bit_rate"))
                    && br >= 0.0
                {
                    info.video_bitrate_kbps = Some(br / 1000.0);
                }
                info.video_codec = value_as_str(s.get("codec_name"));
                info.video_pix_fmt = value_as_str(s.get("pix_fmt"));
                info.video_profile = value_as_str(s.get("profile"));
                info.video_color_space = value_as_str(s.get("color_space"));
                info.video_color_transfer = value_as_str(s.get("color_transfer"));
                info.video_color_primaries = value_as_str(s.get("color_primaries"));
                info.video_color_range = value_as_str(s.get("color_range"));
                info.field_order = value_as_str(s.get("field_order"));
                if let Some(bits) = value_as_f64(s.get("bits_per_raw_sample"))
                    && bits.fract() == 0.0
                    && (1.0..=64.0).contains(&bits)
                {
                    info.video_bits_per_raw_sample = Some(bits as u32);
                }
                info.width = parse_media_dimension(s.get("width"));
                info.height = parse_media_dimension(s.get("height"));
                info.rotation_degrees = parse_stream_rotation_degrees(s, &format_tags);
                info.display_aspect_ratio = normalize_aspect_ratio(s.get("display_aspect_ratio"));
                info.sample_aspect_ratio = normalize_aspect_ratio(s.get("sample_aspect_ratio"));
                info.video_fps = parse_fps_fraction(
                    value_as_str(s.get("avg_frame_rate")).as_deref(),
                )
                .or_else(|| parse_fps_fraction(value_as_str(s.get("r_frame_rate")).as_deref()));
            } else if stype == "audio" && !audio_seen {
                audio_seen = true;
                info.has_audio = true;
                info.audio_codec = value_as_str(s.get("codec_name"));
                if let Some(ch) = value_as_f64(s.get("channels"))
                    && ch.fract() == 0.0
                    && (1.0..=64.0).contains(&ch)
                {
                    info.audio_channels = Some(ch as u32);
                }
                if let Some(sr) = value_as_f64(s.get("sample_rate"))
                    && sr > 0.0
                {
                    info.audio_sample_rate = Some(sr as u32);
                }
                if let Some(br) = value_as_f64(s.get("bit_rate"))
                    && br >= 0.0
                {
                    info.audio_bitrate_kbps = Some(br / 1000.0);
                }
            }
        }
    }

    if info.rotation_degrees == 0 {
        let inferred = infer_rotation_from_display_aspect_ratio(
            info.width,
            info.height,
            info.display_aspect_ratio.as_deref(),
            info.sample_aspect_ratio.as_deref(),
        );
        if inferred != 0 {
            info.rotation_degrees = inferred;
        }
    }
    if !info.has_video && !(allow_audio_only && info.has_audio) {
        return Err(CoreError::Probe("Input has no usable video stream".into()));
    }

    let (disp_w, disp_h) =
        coded_to_display_dimensions(info.width, info.height, info.rotation_degrees);
    info.display_width = disp_w;
    info.display_height = disp_h;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fps_fractions_safely() {
        assert_eq!(parse_fps_fraction(Some("60/1")), Some(60.0));
        assert!((parse_fps_fraction(Some("30000/1001")).unwrap() - 29.97).abs() < 0.01);
        assert_eq!(parse_fps_fraction(Some("0/0")), None);
        assert_eq!(parse_fps_fraction(Some("N/A")), None);
        assert_eq!(parse_fps_fraction(Some("5000/1")), None);
    }
}
