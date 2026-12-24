use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use clap::{Args, Parser, Subcommand};
use eightmb_core::hw::{SystemCapabilities, detect_hw_and_validate};
use eightmb_core::pipeline::{
    AudioCodec, CompressJobConfig, ContainerFormat, JobUpdate, NvencTune, PresetSpeed,
    ResolutionMode, TargetMode, resolve_output_path, run_compression_job,
};
use eightmb_core::probe::ffprobe_info;
use eightmb_core::settings::default_data_dir;
use eightmb_core::version::full_version;

#[derive(Debug, Parser)]
#[command(
    name = "8mblocal",
    about = "Native GPU-accelerated target-size video compressor",
    disable_version_flag = true
)]
pub struct Cli {
    /// Print version and exit
    #[arg(short = 'V', long = "version", global = true)]
    pub version: bool,

    /// Custom directory for settings, history, and logs
    #[arg(long = "data-dir", global = true)]
    pub data_dir: Option<PathBuf>,

    /// Optional video files to open in the GUI (1 = Compress, 2+ = Batch)
    pub files: Vec<PathBuf>,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Compress a video file to a target size or bitrate from the terminal
    Compress(Box<CompressArgs>),
    /// Inspect technical media metadata with ffprobe
    Probe {
        input: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Detect and validate available hardware encoders
    Hw {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Args)]
pub struct CompressArgs {
    /// Input media file
    pub input: PathBuf,

    /// Explicit output path (defaults to <input>_8mblocal_<id>.<ext>)
    #[arg(short = 'o', long = "output")]
    pub output: Option<PathBuf>,

    /// Target output file size in MB (default: 8.0)
    #[arg(long = "size", conflicts_with = "bitrate")]
    pub size: Option<f64>,

    /// Fixed video bitrate in kbps (instead of target file size)
    #[arg(long = "bitrate", conflicts_with = "size")]
    pub bitrate: Option<f64>,

    /// Encoder name or codec family (e.g., av1_nvenc, hevc_vaapi, h264, libx264)
    #[arg(long = "codec")]
    pub codec: Option<String>,

    /// Preset speed (p1..p7 or extraquality)
    #[arg(long = "preset", default_value = "p3")]
    pub preset: String,

    /// NVENC tune (hq, ll, ull, lossless)
    #[arg(long = "tune", default_value = "hq")]
    pub tune: String,

    /// Output container (mp4 or mkv)
    #[arg(long = "container", default_value = "mp4")]
    pub container: String,

    /// Audio codec (libopus, aac, none)
    #[arg(long = "audio", default_value = "aac")]
    pub audio: String,

    /// Audio bitrate in kbps
    #[arg(long = "audio-kbps", default_value_t = 128)]
    pub audio_kbps: u32,

    /// Enable bitrate-driven auto-resolution
    #[arg(long = "auto-res")]
    pub auto_res: bool,

    /// Minimum height floor for auto-resolution
    #[arg(long = "min-height", default_value_t = 240)]
    pub min_height: u32,

    /// Explicit target short-edge height (e.g., 720, 1080)
    #[arg(long = "height")]
    pub height: Option<u32>,

    /// Maximum output FPS cap
    #[arg(long = "fps")]
    pub fps: Option<f64>,

    /// Trim start time (seconds or HH:MM:SS)
    #[arg(long = "start")]
    pub start: Option<String>,

    /// Trim end time (seconds or HH:MM:SS)
    #[arg(long = "end")]
    pub end: Option<String>,

    /// Extract audio only (.m4a)
    #[arg(long = "audio-only")]
    pub audio_only: bool,

    /// Disable hardware decode attempt
    #[arg(long = "no-hw-decode")]
    pub no_hw_decode: bool,

    /// Use fragmented MP4 fast finalization
    #[arg(long = "fast-finalize")]
    pub fast_finalize: bool,
}

pub fn handle_subcommand(cli: &Cli) -> Option<i32> {
    if cli.version {
        println!("8mb.local v{}", full_version());
        return Some(0);
    }
    let cmd = cli.command.as_ref()?;
    let data_dir = cli.data_dir.clone().unwrap_or_else(default_data_dir);
    let _ = data_dir;

    match cmd {
        Commands::Probe { input, json } => match ffprobe_info(input, true) {
            Ok(info) => {
                if *json {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&info).unwrap_or_default()
                    );
                } else {
                    println!("File: {}", input.display());
                    println!("Duration: {:.2}s", info.duration);
                    println!(
                        "Resolution: {} (rotation {}°)",
                        info.resolution_label(),
                        info.rotation_degrees
                    );
                    println!(
                        "Video: {} ({:.0} kbps, {:.2} fps)",
                        info.video_codec.as_deref().unwrap_or("none"),
                        info.video_bitrate_kbps.unwrap_or(0.0),
                        info.video_fps.unwrap_or(0.0)
                    );
                    if info.has_audio {
                        println!(
                            "Audio: {} ({:.0} kbps, {} ch)",
                            info.audio_codec.as_deref().unwrap_or("unknown"),
                            info.audio_bitrate_kbps.unwrap_or(0.0),
                            info.audio_channels.unwrap_or(0)
                        );
                    } else {
                        println!("Audio: none");
                    }
                }
                Some(0)
            }
            Err(e) => {
                eprintln!("Error: {e}");
                Some(1)
            }
        },
        Commands::Hw { json } => {
            let caps = SystemCapabilities::collect();
            let hw = detect_hw_and_validate();
            if *json {
                let payload = serde_json::json!({
                    "system": caps,
                    "hardware": hw,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_default()
                );
            } else {
                println!("8mb.local v{} — Hardware & Encoder Report", full_version());
                println!(
                    "CPU: {} ({} physical / {} logical)",
                    caps.cpu_brand, caps.cores_physical, caps.cores_logical
                );
                println!(
                    "Memory: {:.1} / {:.1} GB free",
                    caps.mem_available_gb, caps.mem_total_gb
                );
                if let Some(ref ff) = caps.ffmpeg_version {
                    println!("FFmpeg: {ff}");
                }
                println!(
                    "Detected backend: {} (preferred: {})",
                    hw.hw_type, hw.preferred_codec
                );
                println!("\nEncoder validation tests:");
                for (name, res) in &hw.encoder_test_results {
                    let mark = if res.encode_passed { "PASS" } else { "FAIL" };
                    let dec = match res.decode_passed {
                        Some(true) => " | decode=PASS",
                        Some(false) => " | decode=FAIL",
                        None => "",
                    };
                    println!("  {name:<18} [{mark}] {}{dec}", res.encode_message);
                }
            }
            Some(0)
        }
        Commands::Compress(args) => Some(run_cli_compress(args)),
    }
}

fn run_cli_compress(args: &CompressArgs) -> i32 {
    let hw = detect_hw_and_validate();
    let codec = args
        .codec
        .clone()
        .unwrap_or_else(|| hw.preferred_codec.clone());
    let container = ContainerFormat::from_str_lossy(&args.container);
    let task_id = uuid::Uuid::new_v4().to_string();
    let output_path = args.output.clone().unwrap_or_else(|| {
        resolve_output_path(&args.input, None, &task_id, container, args.audio_only)
    });

    let target = if let Some(kbps) = args.bitrate {
        TargetMode::VideoBitrateKbps(kbps)
    } else {
        TargetMode::SizeMb(args.size.unwrap_or(8.0))
    };

    let resolution = if args.auto_res {
        ResolutionMode::Auto {
            min_height: args.min_height,
        }
    } else if let Some(h) = args.height {
        ResolutionMode::Height(h)
    } else {
        ResolutionMode::Original
    };

    let cfg = CompressJobConfig {
        input_path: args.input.clone(),
        output_path: Some(output_path.clone()),
        output_dir: None,
        target,
        video_codec: codec.clone(),
        audio_codec: AudioCodec::from_str_lossy(&args.audio),
        audio_bitrate_kbps: args.audio_kbps,
        preset: PresetSpeed::from_str_lossy(&args.preset),
        tune: NvencTune::from_str_lossy(&args.tune),
        container,
        resolution,
        max_output_fps: args.fps,
        start_time: args.start.clone(),
        end_time: args.end.clone(),
        prefer_hw_decode: !args.no_hw_decode,
        fast_mp4_finalize: args.fast_finalize,
        audio_only: args.audio_only,
    };

    println!(
        "Compressing {} -> {} (codec={}, preset={})",
        args.input.display(),
        output_path.display(),
        codec,
        args.preset
    );

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to create runtime: {e}");
            return 1;
        }
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let emit: Arc<dyn Fn(JobUpdate) + Send + Sync> = Arc::new(|upd| match upd {
        JobUpdate::Progress {
            progress,
            phase,
            eta_seconds,
            speed_x,
        } => {
            let sp = speed_x.map(|x| format!(" | {x:.2}x")).unwrap_or_default();
            let eta = eta_seconds
                .map(|s| format!(" | ETA {:.0}s", s))
                .unwrap_or_default();
            print!("\r[{progress:5.1}%] {phase}{sp}{eta}        ");
            let _ = std::io::stdout().flush();
        }
        JobUpdate::Retry { message, .. } => {
            println!("\n{message}");
        }
        JobUpdate::Log(_) | JobUpdate::Telemetry(_) => {}
    });

    let res = rt.block_on(run_compression_job(&task_id, cfg, &hw, cancel, emit));
    println!();
    match res {
        Ok(stats) => {
            let orig_mb = stats.original_size_bytes as f64 / (1024.0 * 1024.0);
            let final_mb = stats.final_size_bytes as f64 / (1024.0 * 1024.0);
            println!(
                "Done in {:.1}s: {:.2} MB -> {:.2} MB (encoder: {}, path: {})",
                stats.elapsed_s,
                orig_mb,
                final_mb,
                stats.actual_encoder,
                stats.output_path.display()
            );
            0
        }
        Err(e) => {
            eprintln!("Compression failed: {e}");
            1
        }
    }
}
