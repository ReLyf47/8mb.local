use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eightmb_core::hw::HwInfo;
use eightmb_core::pipeline::{
    AudioCodec, CompressJobConfig, ContainerFormat, JobUpdate, NvencTune, PresetSpeed,
    ResolutionMode, TargetMode, run_compression_job,
};
use eightmb_core::preview::{extract_filmstrip, extract_frame};
use eightmb_core::probe::ffprobe_info;

fn has_ffmpeg() -> bool {
    Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn generate_test_video(dest: &Path) {
    let status = Command::new("ffmpeg")
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "testsrc=duration=4:size=1280x720:rate=30",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=4",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            &dest.to_string_lossy(),
        ])
        .status()
        .expect("ffmpeg command should execute");
    assert!(status.success(), "ffmpeg fixture generation failed");
}

#[test]
fn security_whitelist_rejects_m3u8_and_concat_inputs() {
    if !has_ffmpeg() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("8mb_sec_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp).unwrap();

    let m3u8 = tmp.join("evil.m3u8");
    std::fs::write(
        &m3u8,
        "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:5.0,\nhttp://127.0.0.1:9/secret.ts\n#EXT-X-ENDLIST\n",
    )
    .unwrap();
    assert!(
        ffprobe_info(&m3u8, true).is_err(),
        "m3u8 playlist must be rejected by format whitelist"
    );

    let concat = tmp.join("evil.txt");
    std::fs::write(&concat, "ffconcat version 1.0\nfile '/etc/passwd'\n").unwrap();
    assert!(
        ffprobe_info(&concat, true).is_err(),
        "ffconcat manifest must be rejected by format whitelist"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn real_encode_preview_and_target_size_pipeline() {
    if !has_ffmpeg() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("8mb_int_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp).unwrap();

    let input = tmp.join("sample.mp4");
    let output = tmp.join("compressed.mp4");
    generate_test_video(&input);

    let probed = ffprobe_info(&input, false).expect("probe should succeed");
    assert!(probed.has_video);
    assert!(probed.has_audio);
    assert!((probed.duration - 4.0).abs() < 0.5);
    assert_eq!(probed.effective_width(), Some(1280));
    assert_eq!(probed.effective_height(), Some(720));

    let frame = extract_frame(&input, 1.0, 320).expect("extract_frame should succeed");
    assert!(frame.width > 0 && frame.height > 0);
    assert_eq!(frame.rgba.len(), (frame.width * frame.height * 4) as usize);

    let strip = extract_filmstrip(&input, probed.duration, 4, 120);
    assert_eq!(strip.len(), 4);

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    let hw = HwInfo {
        ffmpeg_available: true,
        available_cpu_encoders: vec!["libx264".into()],
        ..Default::default()
    };

    let cfg = CompressJobConfig {
        input_path: input.clone(),
        output_path: Some(output.clone()),
        output_dir: None,
        target: TargetMode::SizeMb(1.0),
        video_codec: "libx264".into(),
        audio_codec: AudioCodec::Aac,
        audio_bitrate_kbps: 96,
        preset: PresetSpeed::P1,
        tune: NvencTune::Hq,
        container: ContainerFormat::Mp4,
        resolution: ResolutionMode::Original,
        max_output_fps: None,
        start_time: None,
        end_time: None,
        prefer_hw_decode: false,
        fast_mp4_finalize: false,
        audio_only: false,
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let emit: Arc<dyn Fn(JobUpdate) + Send + Sync> = Arc::new(|_| {});

    let stats = rt
        .block_on(run_compression_job("int1", cfg, &hw, cancel, emit))
        .expect("compression job should succeed");

    assert!(output.is_file());
    assert!(stats.final_size_bytes > 0);
    assert!(
        stats.final_size_bytes <= 1_060_000,
        "output {} bytes exceeded 1 MB target budget",
        stats.final_size_bytes
    );

    let out_probe = ffprobe_info(&output, false).expect("compressed output must probe cleanly");
    assert!(out_probe.has_video);
    assert!(out_probe.has_audio);

    let _ = std::fs::remove_dir_all(&tmp);
}
