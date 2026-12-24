use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};

use crate::constants::{
    AMF_ENCODERS, AV1_AMF, AV1_MF, AV1_NVENC, AV1_QSV, AV1_VAAPI, CPU_ENCODERS, CodecFamily,
    H264_AMF, H264_MF, H264_NVENC, H264_QSV, H264_VAAPI, H264_VIDEOTOOLBOX, HEVC_AMF, HEVC_MF,
    HEVC_NVENC, HEVC_QSV, HEVC_VAAPI, HEVC_VIDEOTOOLBOX, LIBX264, MF_ENCODERS, QSV_ENCODERS,
    SVT_AV1, VAAPI_ENCODERS, VIDEOTOOLBOX_ENCODERS, is_cpu_encoder, is_hw_encoder,
};
use crate::process::{configure_std_command, resolve_binary};

static INVENTORY_CACHE: OnceLock<RwLock<HashMap<String, String>>> = OnceLock::new();

fn inventory_cache() -> &'static RwLock<HashMap<String, String>> {
    INVENTORY_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaapiDevice {
    pub path: String,
    pub vendor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NvidiaGpuInfo {
    pub name: String,
    pub memory_total_mb: u64,
    pub memory_free_mb: u64,
    pub driver_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderTestResult {
    pub codec: String,
    pub actual_encoder: String,
    pub encode_passed: bool,
    pub encode_message: String,
    pub decode_passed: Option<bool>,
    pub decode_message: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HwInfo {
    pub hw_type: String,
    pub available_types: Vec<String>,
    pub available_encoders: BTreeMap<String, String>,
    pub available_cpu_encoders: Vec<String>,
    pub tested_encoders: BTreeMap<String, bool>,
    pub encoder_devices: BTreeMap<String, String>,
    pub vaapi_devices: Vec<VaapiDevice>,
    pub vaapi_device: Option<String>,
    pub decode_method: Option<String>,
    pub upload_method: Option<String>,
    pub encoder_test_results: BTreeMap<String, EncoderTestResult>,
    pub preferred_codec: String,
    pub probe_generation: String,
    pub probe_timestamp: u64,
    pub ffmpeg_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemCapabilities {
    pub cpu_brand: String,
    pub cpu_arch: String,
    pub cores_logical: usize,
    pub cores_physical: usize,
    pub mem_total_gb: f64,
    pub mem_available_gb: f64,
    pub os_name: String,
    pub gpus: Vec<NvidiaGpuInfo>,
    pub nvidia_driver: Option<String>,
    pub dri_devices: Vec<VaapiDevice>,
    pub ffmpeg_version: Option<String>,
}

impl SystemCapabilities {
    pub fn collect() -> Self {
        let mut sys = System::new_with_specifics(
            RefreshKind::nothing().with_memory(MemoryRefreshKind::everything()),
        )
        .unwrap_or_else(|_| {
            System::new_with_specifics(RefreshKind::nothing()).expect("sysinfo init")
        });
        sys.refresh_cpu_all();
        sys.refresh_memory();

        let cpu_brand = sys
            .cpus()
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(System::cpu_arch);
        let cores_logical = sys.cpus().len().max(
            std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(1),
        );
        let cores_physical = System::physical_core_count()
            .ok()
            .filter(|&c| c > 0)
            .unwrap_or(cores_logical);
        let gib = 1024.0 * 1024.0 * 1024.0;
        let mem_total_gb = (sys.total_memory() as f64 / gib * 100.0).round() / 100.0;
        let mem_available_gb = (sys.available_memory() as f64 / gib * 100.0).round() / 100.0;
        let gpus = nvidia_inventory();
        let nvidia_driver = gpus.iter().find_map(|g| g.driver_version.clone());
        let dri_devices = discover_vaapi_devices()
            .into_iter()
            .filter(is_vaapi_device)
            .collect();
        let ffmpeg_version = probe_ffmpeg_version();
        let os_name = System::long_os_version()
            .or_else(|_| System::name())
            .unwrap_or_else(|_| std::env::consts::OS.to_string());

        Self {
            cpu_brand,
            cpu_arch: System::cpu_arch(),
            cores_logical,
            cores_physical,
            mem_total_gb,
            mem_available_gb,
            os_name,
            gpus,
            nvidia_driver,
            dri_devices,
            ffmpeg_version,
        }
    }
}

pub fn gpu_env() -> HashMap<String, String> {
    #[cfg(not(unix))]
    {
        std::env::vars().collect()
    }
    #[cfg(unix)]
    {
        let mut env: HashMap<String, String> = std::env::vars().collect();
        env.entry("NVIDIA_VISIBLE_DEVICES".into())
            .or_insert_with(|| "all".into());
        env.entry("NVIDIA_DRIVER_CAPABILITIES".into())
            .or_insert_with(|| "compute,video,utility".into());

        let lib_candidates = [
            "/usr/local/nvidia/lib64",
            "/usr/local/nvidia/lib",
            "/usr/local/cuda/lib64",
            "/usr/local/cuda/lib",
            "/usr/lib/wsl/lib",
            "/usr/lib/aarch64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu/dri",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/x86_64-linux-gnu/dri",
            "/usr/lib/dri",
        ];
        let existing_ld = env.get("LD_LIBRARY_PATH").cloned().unwrap_or_default();
        let mut ld_parts: Vec<String> = existing_ld
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        for p in lib_candidates {
            if Path::new(p).is_dir() && !ld_parts.iter().any(|x| x == p) {
                ld_parts.push(p.into());
            }
        }
        if !ld_parts.is_empty() {
            env.insert("LD_LIBRARY_PATH".into(), ld_parts.join(":"));
        }

        let existing_va = env.get("LIBVA_DRIVERS_PATH").cloned().unwrap_or_default();
        let mut va_parts: Vec<String> = existing_va
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        for p in [
            "/usr/local/lib/dri",
            "/usr/lib/aarch64-linux-gnu/dri",
            "/usr/lib/x86_64-linux-gnu/dri",
            "/usr/lib/dri",
        ] {
            if Path::new(p).is_dir() && !va_parts.iter().any(|x| x == p) {
                va_parts.push(p.into());
            }
        }
        if !va_parts.is_empty() {
            env.insert("LIBVA_DRIVERS_PATH".into(), va_parts.join(":"));
        }

        env
    }
}

fn run_short_command(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Option<std::process::Output> {
    let mut cmd = Command::new(resolve_binary(program));
    cmd.args(args)
        .envs(gpu_env())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_std_command(&mut cmd);
    let mut child = cmd.spawn().ok()?;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let out_t = std::thread::spawn(move || {
        use std::io::Read;
        let mut buf = Vec::new();
        if let Some(mut s) = stdout_pipe {
            let _ = s.read_to_end(&mut buf);
        }
        buf
    });
    let err_t = std::thread::spawn(move || {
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
                return Some(std::process::Output {
                    status,
                    stdout: out_t.join().unwrap_or_default(),
                    stderr: err_t.join().unwrap_or_default(),
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_t.join();
                    let _ = err_t.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                let _ = child.kill();
                return None;
            }
        }
    }
}

pub fn probe_ffmpeg_version() -> Option<String> {
    let out = run_short_command("ffmpeg", &["-version"], Duration::from_secs(5))?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().next().map(|l| l.trim().to_string())
}

pub fn get_ffmpeg_inventory(flag: &str, force_refresh: bool) -> String {
    if !force_refresh
        && let Ok(cache) = inventory_cache().read()
        && let Some(val) = cache.get(flag)
    {
        return val.clone();
    }
    let text = match run_short_command("ffmpeg", &["-hide_banner", flag], Duration::from_secs(10)) {
        Some(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    };
    if !text.is_empty()
        && let Ok(mut cache) = inventory_cache().write()
    {
        cache.insert(flag.to_string(), text.clone());
    }
    text
}

pub fn clear_ffmpeg_inventory_cache() {
    if let Ok(mut cache) = inventory_cache().write() {
        cache.clear();
    }
}

pub fn nvidia_inventory() -> Vec<NvidiaGpuInfo> {
    let Some(out) = run_short_command(
        "nvidia-smi",
        &[
            "--query-gpu=name,memory.total,memory.free,driver_version",
            "--format=csv,noheader,nounits",
        ],
        Duration::from_secs(3),
    ) else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut gpus = Vec::new();
    for line in stdout.lines() {
        let parts: Vec<&str> = line.split(',').map(str::trim).collect();
        if parts.len() < 3 {
            continue;
        }
        let Ok(total_f) = parts[1].parse::<f64>() else {
            continue;
        };
        let Ok(free_f) = parts[2].parse::<f64>() else {
            continue;
        };
        gpus.push(NvidiaGpuInfo {
            name: parts[0].to_string(),
            memory_total_mb: total_f.max(0.0) as u64,
            memory_free_mb: free_f.max(0.0) as u64,
            driver_version: parts
                .get(3)
                .filter(|s| !s.is_empty())
                .map(|s| (*s).to_string()),
        });
    }
    gpus
}

fn check_nvidia() -> bool {
    if !nvidia_inventory().is_empty() {
        return true;
    }
    if let Some(listed) = run_short_command("nvidia-smi", &["-L"], Duration::from_secs(2))
        && listed.status.success()
        && !String::from_utf8_lossy(&listed.stdout).trim().is_empty()
    {
        return true;
    }
    #[cfg(target_os = "linux")]
    if let Some(hw) = run_short_command(
        "ffmpeg",
        &["-hide_banner", "-hwaccels"],
        Duration::from_secs(2),
    ) {
        let out = format!(
            "{}\n{}",
            String::from_utf8_lossy(&hw.stdout),
            String::from_utf8_lossy(&hw.stderr)
        )
        .to_ascii_lowercase();
        if out.contains("cuda")
            && ["/dev/nvidiactl", "/dev/nvidia0", "/dev/dxg"]
                .iter()
                .any(|p| Path::new(p).exists())
        {
            return true;
        }
    }
    false
}

fn device_vendor(device_path: &str) -> String {
    let node = Path::new(device_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if !node.is_empty() {
        let vendor_file = format!("/sys/class/drm/{node}/device/vendor");
        if let Ok(raw) = std::fs::read_to_string(&vendor_file) {
            let v = raw.trim().to_ascii_lowercase();
            if v == "0x8086" || v == "8086" {
                return "intel".into();
            }
            if v == "0x1002" || v == "1002" {
                return "amd".into();
            }
            if v == "0x10de" || v == "10de" {
                return "nvidia".into();
            }
        }
    }
    let driver = std::env::var("LIBVA_DRIVER_NAME")
        .unwrap_or_default()
        .to_ascii_lowercase();
    match driver.as_str() {
        "ihd" | "i965" | "intel-media" => "intel".into(),
        "radeonsi" | "mesa" => "amd".into(),
        _ => "unknown".into(),
    }
}

pub fn discover_vaapi_devices() -> Vec<VaapiDevice> {
    if cfg!(not(target_os = "linux")) {
        return Vec::new();
    }
    let mut paths = Vec::new();
    let preferred = std::env::var("VAAPI_DEVICE").unwrap_or_default();
    let preferred = preferred.trim().to_string();
    if !preferred.is_empty() && Path::new(&preferred).exists() {
        paths.push(preferred);
    }

    if let Ok(entries) = std::fs::read_dir("/dev/dri") {
        let mut nodes: Vec<(u32, String)> = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(num_str) = name.strip_prefix("renderD")
                && !num_str.is_empty()
                && num_str.chars().all(|c| c.is_ascii_digit())
                && let Ok(num) = num_str.parse::<u32>()
            {
                nodes.push((num, format!("/dev/dri/{name}")));
            }
        }
        nodes.sort_by_key(|(num, _)| *num);
        for (_, p) in nodes {
            if !paths.contains(&p) {
                paths.push(p);
            }
        }
    }

    paths
        .into_iter()
        .filter(|p| Path::new(p).exists())
        .map(|path| {
            let vendor = device_vendor(&path);
            VaapiDevice { path, vendor }
        })
        .collect()
}

pub fn is_vaapi_device(device: &VaapiDevice) -> bool {
    let v = device.vendor.to_ascii_lowercase();
    if v == "intel" || v == "amd" {
        return true;
    }
    let explicit = std::env::var("VAAPI_DEVICE").unwrap_or_default();
    !explicit.trim().is_empty() && explicit.trim() == device.path
}

fn qsv_allowed(device: &VaapiDevice) -> bool {
    device.vendor == "intel"
}

fn encoder_in_inventory(encoder_name: &str, inventory: &str) -> bool {
    inventory
        .lines()
        .any(|line| line.split_whitespace().any(|tok| tok == encoder_name))
}

fn probe_qsv(encoder_name: &str, device: &str) -> (bool, String) {
    let va_arg = format!("vaapi=va:{device}");
    let args = [
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-init_hw_device",
        &va_arg,
        "-init_hw_device",
        "qsv=hw@va",
        "-filter_hw_device",
        "hw",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=256x256:d=0.1:r=1",
        "-vf",
        "format=nv12,hwupload=extra_hw_frames=64",
        "-c:v",
        encoder_name,
        "-frames:v",
        "1",
        "-f",
        "null",
        "-",
    ];
    match run_short_command("ffmpeg", &args, Duration::from_secs(20)) {
        Some(out) if out.status.success() => (true, "Encode OK".into()),
        Some(out) => (false, summarize_probe_error(&out.stderr)),
        None => (false, "Encode probe timed out".into()),
    }
}

fn probe_windows_native_encoder(encoder_name: &str) -> (bool, String) {
    let attempts: Vec<Vec<&str>> = if is_qsv_encoder(encoder_name) {
        vec![vec!["-init_hw_device", "qsv=hw"], vec![]]
    } else {
        vec![vec![]]
    };
    let mut last_err = "Windows native probe failed".to_string();
    for init_flags in attempts {
        let mut args: Vec<&str> = vec!["-nostdin", "-y", "-hide_banner", "-loglevel", "error"];
        args.extend(init_flags);
        args.extend([
            "-f",
            "lavfi",
            "-i",
            "color=black:s=256x256:d=0.1:r=1",
            "-pix_fmt",
            "yuv420p",
            "-c:v",
            encoder_name,
        ]);
        if MF_ENCODERS.contains(&encoder_name) {
            args.extend(["-hw_encoding", "1"]);
        }
        args.extend(["-frames:v", "1", "-f", "null", "-"]);
        match run_short_command("ffmpeg", &args, Duration::from_secs(20)) {
            Some(out) if out.status.success() => return (true, "Encode OK".into()),
            Some(out) => last_err = summarize_probe_error(&out.stderr),
            None => last_err = "Encode probe timed out".into(),
        }
    }
    (false, last_err)
}

fn probe_vaapi(encoder_name: &str, device: &str) -> (bool, String) {
    let va_arg = format!("vaapi=va:{device}");
    let args = [
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-init_hw_device",
        &va_arg,
        "-filter_hw_device",
        "va",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=256x256:d=0.1:r=1",
        "-vf",
        "format=nv12|vaapi,hwupload",
        "-c:v",
        encoder_name,
        "-frames:v",
        "1",
        "-f",
        "null",
        "-",
    ];
    match run_short_command("ffmpeg", &args, Duration::from_secs(15)) {
        Some(out) if out.status.success() => (true, "Encode OK".into()),
        Some(out) => (false, summarize_probe_error(&out.stderr)),
        None => (false, "Encode probe timed out".into()),
    }
}

fn probe_nvenc(encoder_name: &str) -> (bool, String) {
    let args = [
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "nullsrc=s=256x256:d=0.1:r=1",
        "-c:v",
        encoder_name,
        "-frames:v",
        "1",
        "-f",
        "null",
        "-",
    ];
    match run_short_command("ffmpeg", &args, Duration::from_secs(12)) {
        Some(out) if out.status.success() => (true, "Encode OK".into()),
        Some(out) => (false, summarize_probe_error(&out.stderr)),
        None => (false, "NVENC probe timed out".into()),
    }
}

fn probe_cpu_encoder(encoder_name: &str, inventory: &str) -> (bool, String) {
    if !encoder_in_inventory(encoder_name, inventory) {
        return (false, "Not in ffmpeg -encoders".into());
    }
    let mut args = vec![
        "-y",
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=256x256:d=0.1:r=1",
        "-pix_fmt",
        "yuv420p",
        "-c:v",
        encoder_name,
    ];
    if encoder_name == SVT_AV1 {
        args.extend(["-preset", "12"]);
    }
    args.extend(["-frames:v", "1", "-f", "null", "-"]);
    match run_short_command("ffmpeg", &args, Duration::from_secs(10)) {
        Some(out) if out.status.success() => (true, "Encode OK".into()),
        Some(out) => (false, summarize_probe_error(&out.stderr)),
        None => (false, "CPU probe timed out".into()),
    }
}

fn probe_cuvid_decoder(codec_family: &str, decoder_name: &str, inventory: &str) -> (bool, String) {
    if !encoder_in_inventory(decoder_name, inventory) {
        return (false, "Decoder not in ffmpeg build".into());
    }
    let seed_enc = match codec_family {
        "av1" => SVT_AV1,
        "hevc" => crate::constants::LIBX265,
        _ => LIBX264,
    };
    let tmp_path = std::env::temp_dir().join(format!(
        "8mb_dec_probe_{}.mp4",
        uuid::Uuid::new_v4().simple()
    ));
    let tmp_str = tmp_path.to_string_lossy().into_owned();
    let mut seed_args = vec![
        "-hide_banner",
        "-y",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=black:s=256x256:d=0.1",
        "-c:v",
        seed_enc,
        "-frames:v",
        "3",
    ];
    if seed_enc == SVT_AV1 {
        seed_args.extend(["-preset", "12"]);
    }
    seed_args.push(&tmp_str);
    let seed_ok = run_short_command("ffmpeg", &seed_args, Duration::from_secs(10))
        .is_some_and(|o| o.status.success());
    if !seed_ok {
        let _ = std::fs::remove_file(&tmp_path);
        return (false, "Could not generate decoder test clip".into());
    }

    let dec_args = [
        "-hide_banner",
        "-loglevel",
        "error",
        "-hwaccel",
        "cuda",
        "-c:v",
        decoder_name,
        "-i",
        &tmp_str,
        "-f",
        "null",
        "-",
    ];
    let res = match run_short_command("ffmpeg", &dec_args, Duration::from_secs(10)) {
        Some(out) if out.status.success() => (true, "Decode OK".into()),
        Some(out) => (false, summarize_probe_error(&out.stderr)),
        None => (false, "Decode probe timed out".into()),
    };
    let _ = std::fs::remove_file(&tmp_path);
    res
}

fn summarize_probe_error(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lower = text.to_ascii_lowercase();
    if lower.contains("unknown encoder") {
        return "Unknown encoder".into();
    }
    if lower.contains("no nvenc capable devices found") {
        return "No NVENC device".into();
    }
    if lower.contains("no device found") {
        return "No hardware device found".into();
    }
    if lower.contains("cannot load") {
        return "Missing driver/library".into();
    }
    if lower.contains("operation not permitted") {
        return "Operation not permitted".into();
    }
    text.lines()
        .find(|l| !l.trim().is_empty())
        .map(|l| l.trim().chars().take(72).collect())
        .unwrap_or_else(|| "Probe failed".into())
}

#[derive(Clone)]
struct Candidate {
    encoder: &'static str,
    device: Option<String>,
    hw_type: String,
}

pub fn detect_hw_and_validate() -> HwInfo {
    clear_ffmpeg_inventory_cache();
    let encoder_inventory = get_ffmpeg_inventory("-encoders", true);
    let decoder_inventory = get_ffmpeg_inventory("-decoders", true);
    let ffmpeg_available = !encoder_inventory.is_empty();

    let vaapi_devices: Vec<VaapiDevice> = discover_vaapi_devices()
        .into_iter()
        .filter(is_vaapi_device)
        .collect();
    let has_nvidia = check_nvidia();

    let available_cpu_encoders: Vec<String> = CPU_ENCODERS
        .iter()
        .filter(|&&e| encoder_in_inventory(e, &encoder_inventory))
        .map(|&s| s.to_string())
        .collect();

    let mut candidates: Vec<Candidate> = Vec::new();
    if cfg!(windows) {
        if has_nvidia {
            for enc in [H264_NVENC, HEVC_NVENC, AV1_NVENC] {
                if encoder_in_inventory(enc, &encoder_inventory) {
                    candidates.push(Candidate {
                        encoder: enc,
                        device: None,
                        hw_type: "nvidia".into(),
                    });
                }
            }
        }
        for enc in [H264_QSV, HEVC_QSV, AV1_QSV] {
            if encoder_in_inventory(enc, &encoder_inventory) {
                candidates.push(Candidate {
                    encoder: enc,
                    device: None,
                    hw_type: "intel_qsv".into(),
                });
            }
        }
        for &enc in AMF_ENCODERS {
            if encoder_in_inventory(enc, &encoder_inventory) {
                candidates.push(Candidate {
                    encoder: enc,
                    device: None,
                    hw_type: "amd_amf".into(),
                });
            }
        }
        for &enc in MF_ENCODERS {
            if encoder_in_inventory(enc, &encoder_inventory) {
                candidates.push(Candidate {
                    encoder: enc,
                    device: None,
                    hw_type: "media_foundation".into(),
                });
            }
        }
    } else {
        if has_nvidia {
            for enc in [H264_NVENC, HEVC_NVENC, AV1_NVENC] {
                if encoder_in_inventory(enc, &encoder_inventory) {
                    candidates.push(Candidate {
                        encoder: enc,
                        device: None,
                        hw_type: "nvidia".into(),
                    });
                }
            }
        }
        for dev in &vaapi_devices {
            if qsv_allowed(dev) {
                for enc in [H264_QSV, HEVC_QSV, AV1_QSV] {
                    if encoder_in_inventory(enc, &encoder_inventory) {
                        candidates.push(Candidate {
                            encoder: enc,
                            device: Some(dev.path.clone()),
                            hw_type: "intel_qsv".into(),
                        });
                    }
                }
            }
            for enc in [H264_VAAPI, HEVC_VAAPI, AV1_VAAPI] {
                if encoder_in_inventory(enc, &encoder_inventory) {
                    candidates.push(Candidate {
                        encoder: enc,
                        device: Some(dev.path.clone()),
                        hw_type: format!("{}_vaapi", dev.vendor),
                    });
                }
            }
        }
    }

    // Group candidates by (hw_type, device) and probe independent stacks concurrently
    let mut grouped: BTreeMap<(String, Option<String>), Vec<Candidate>> = BTreeMap::new();
    for c in candidates {
        grouped
            .entry((c.hw_type.clone(), c.device.clone()))
            .or_default()
            .push(c);
    }

    let handles: Vec<_> = grouped
        .into_values()
        .map(|group| {
            let dec_inv = decoder_inventory.clone();
            std::thread::spawn(move || {
                let mut outcomes = Vec::new();
                for c in group {
                    let (passed, msg) = if cfg!(windows)
                        && (is_qsv_encoder(c.encoder)
                            || AMF_ENCODERS.contains(&c.encoder)
                            || MF_ENCODERS.contains(&c.encoder))
                    {
                        probe_windows_native_encoder(c.encoder)
                    } else if is_qsv_encoder(c.encoder) {
                        if let Some(ref dev) = c.device {
                            probe_qsv(c.encoder, dev)
                        } else {
                            (false, "Missing DRI device".into())
                        }
                    } else if is_vaapi_encoder(c.encoder) {
                        if let Some(ref dev) = c.device {
                            probe_vaapi(c.encoder, dev)
                        } else {
                            (false, "Missing DRI device".into())
                        }
                    } else {
                        probe_nvenc(c.encoder)
                    };

                    let (dec_ok, dec_msg) = if c.hw_type == "nvidia" && passed {
                        let (fam, dec_name) = match c.encoder {
                            H264_NVENC => ("h264", "h264_cuvid"),
                            HEVC_NVENC => ("hevc", "hevc_cuvid"),
                            _ => ("av1", "av1_cuvid"),
                        };
                        let (ok, m) = probe_cuvid_decoder(fam, dec_name, &dec_inv);
                        (Some(ok), Some(m))
                    } else {
                        (None, None)
                    };

                    outcomes.push((c, passed, msg, dec_ok, dec_msg));
                }
                outcomes
            })
        })
        .collect();

    let mut tested_encoders: BTreeMap<String, bool> = BTreeMap::new();
    let mut encoder_devices: BTreeMap<String, String> = BTreeMap::new();
    let mut encoder_types: BTreeMap<String, String> = BTreeMap::new();
    let mut encoder_test_results: BTreeMap<String, EncoderTestResult> = BTreeMap::new();

    for h in handles {
        if let Ok(group_outcomes) = h.join() {
            for (c, passed, msg, dec_ok, dec_msg) in group_outcomes {
                let prev = tested_encoders.get(c.encoder).copied().unwrap_or(false);
                if prev {
                    continue;
                }
                tested_encoders.insert(c.encoder.to_string(), passed);
                if passed {
                    if let Some(ref dev) = c.device {
                        encoder_devices.insert(c.encoder.to_string(), dev.clone());
                    }
                    encoder_types.insert(c.encoder.to_string(), c.hw_type.clone());
                }
                encoder_test_results.insert(
                    c.encoder.to_string(),
                    EncoderTestResult {
                        codec: c.encoder.to_string(),
                        actual_encoder: c.encoder.to_string(),
                        encode_passed: passed,
                        encode_message: msg,
                        decode_passed: dec_ok,
                        decode_message: dec_msg,
                    },
                );
            }
        }
    }

    // Also test CPU encoders for diagnostic visibility
    for cpu_enc in CPU_ENCODERS {
        let (ok, msg) = probe_cpu_encoder(cpu_enc, &encoder_inventory);
        encoder_test_results.insert(
            (*cpu_enc).to_string(),
            EncoderTestResult {
                codec: (*cpu_enc).to_string(),
                actual_encoder: (*cpu_enc).to_string(),
                encode_passed: ok,
                encode_message: msg,
                decode_passed: None,
                decode_message: None,
            },
        );
    }

    let mut available_encoders: BTreeMap<String, String> = BTreeMap::new();
    for (family_key, family) in [
        ("h264", CodecFamily::H264),
        ("hevc", CodecFamily::Hevc),
        ("av1", CodecFamily::Av1),
    ] {
        let mut chosen = None;
        for &enc in family.priority() {
            if is_cpu_encoder(enc) {
                if encoder_in_inventory(enc, &encoder_inventory) || !ffmpeg_available {
                    chosen = Some(enc.to_string());
                    break;
                }
            } else if tested_encoders.get(enc).copied().unwrap_or(false) {
                chosen = Some(enc.to_string());
                break;
            }
        }
        if let Some(sel) = chosen {
            available_encoders.insert(family_key.into(), sel);
        }
    }

    let mut available_types: Vec<String> = Vec::new();
    for (enc, hw_t) in &encoder_types {
        if (available_encoders.values().any(|v| v == enc)
            || tested_encoders.get(enc).copied().unwrap_or(false))
            && !available_types.contains(hw_t)
        {
            available_types.push(hw_t.clone());
        }
    }

    let selected_hw: Vec<&str> = available_encoders
        .values()
        .map(String::as_str)
        .filter(|e| is_hw_encoder(e))
        .collect();

    let mut hw_type = "cpu".to_string();
    let mut decode_method = None;
    let mut upload_method = None;
    if selected_hw.iter().any(|e| e.ends_with("_nvenc")) {
        hw_type = "nvidia".into();
        decode_method = Some("cuda".into());
        upload_method = Some("cuda".into());
    } else if selected_hw.iter().any(|e| QSV_ENCODERS.contains(e)) {
        hw_type = "intel_qsv".into();
        decode_method = if cfg!(windows) {
            Some("software".into())
        } else {
            Some("vaapi".into())
        };
        upload_method = Some("qsv".into());
    } else if selected_hw.iter().any(|e| AMF_ENCODERS.contains(e)) {
        hw_type = "amd_amf".into();
        decode_method = Some("software".into());
        upload_method = Some("amf".into());
    } else if selected_hw.iter().any(|e| MF_ENCODERS.contains(e)) {
        hw_type = "media_foundation".into();
        decode_method = Some("software".into());
        upload_method = Some("media_foundation".into());
    } else if selected_hw
        .iter()
        .any(|e| VIDEOTOOLBOX_ENCODERS.contains(e))
    {
        hw_type = "videotoolbox".into();
        decode_method = Some("software".into());
        upload_method = Some("videotoolbox".into());
    } else if selected_hw.iter().any(|e| VAAPI_ENCODERS.contains(e)) {
        let sel_dev = selected_hw
            .iter()
            .filter(|e| VAAPI_ENCODERS.contains(*e))
            .find_map(|e| encoder_devices.get(*e));
        let vendor = sel_dev
            .and_then(|p| vaapi_devices.iter().find(|d| &d.path == p))
            .map(|d| d.vendor.as_str())
            .unwrap_or("unknown");
        hw_type = match vendor {
            "amd" => "amd_vaapi".into(),
            "intel" => "intel_vaapi".into(),
            _ => "vaapi".into(),
        };
        decode_method = Some("vaapi".into());
        upload_method = Some("vaapi".into());
    }

    let vaapi_device = encoder_devices
        .values()
        .next()
        .cloned()
        .or_else(|| vaapi_devices.first().map(|d| d.path.clone()));

    let mut info = HwInfo {
        hw_type,
        available_types,
        available_encoders,
        available_cpu_encoders,
        tested_encoders,
        encoder_devices,
        vaapi_devices,
        vaapi_device,
        decode_method,
        upload_method,
        encoder_test_results,
        preferred_codec: LIBX264.into(),
        probe_generation: uuid::Uuid::new_v4().simple().to_string(),
        probe_timestamp: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
        ffmpeg_available,
    };
    info.preferred_codec = choose_best_codec(&info);
    info
}

pub fn choose_best_codec(hw_info: &HwInfo) -> String {
    let preferred_order = [
        AV1_NVENC,
        HEVC_NVENC,
        H264_NVENC,
        AV1_QSV,
        HEVC_QSV,
        H264_QSV,
        AV1_AMF,
        HEVC_AMF,
        H264_AMF,
        AV1_MF,
        HEVC_MF,
        H264_MF,
        HEVC_VIDEOTOOLBOX,
        H264_VIDEOTOOLBOX,
        AV1_VAAPI,
        HEVC_VAAPI,
        H264_VAAPI,
        SVT_AV1,
        crate::constants::LIBX265,
        LIBX264,
    ];
    for enc in preferred_order {
        if let Some(res) = hw_info.encoder_test_results.get(enc) {
            if res.encode_passed {
                return enc.to_string();
            }
        } else if let Some(&passed) = hw_info.tested_encoders.get(enc) {
            if passed {
                return enc.to_string();
            }
        } else if hw_info.available_encoders.values().any(|v| v == enc) {
            return enc.to_string();
        }
    }
    hw_info
        .available_encoders
        .get("h264")
        .cloned()
        .unwrap_or_else(|| LIBX264.into())
}

fn is_qsv_encoder(e: &str) -> bool {
    QSV_ENCODERS.contains(&e)
}

fn is_vaapi_encoder(e: &str) -> bool {
    VAAPI_ENCODERS.contains(&e)
}

fn device_for_encoder(encoder: &str, hw_info: &HwInfo) -> String {
    if let Some(dev) = hw_info.encoder_devices.get(encoder) {
        return dev.clone();
    }
    if let Some(ref dev) = hw_info.vaapi_device {
        return dev.clone();
    }
    if let Ok(explicit) = std::env::var("VAAPI_DEVICE")
        && !explicit.trim().is_empty()
    {
        return explicit.trim().to_string();
    }
    discover_vaapi_devices()
        .into_iter()
        .next()
        .map(|d| d.path)
        .unwrap_or_else(|| "/dev/dri/renderD128".into())
}

fn hardware_mapping(encoder: &str, hw_info: &HwInfo) -> (Vec<String>, Vec<String>) {
    if MF_ENCODERS.contains(&encoder) {
        return (
            vec![
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-hw_encoding".into(),
                "1".into(),
            ],
            Vec::new(),
        );
    }
    if VIDEOTOOLBOX_ENCODERS.contains(&encoder) {
        let mut flags = vec![
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-allow_sw".into(),
            "0".into(),
        ];
        if encoder.contains("h264") {
            flags.extend(["-profile:v".into(), "high".into()]);
        } else if encoder.contains("hevc") {
            flags.extend(["-profile:v".into(), "main".into()]);
        }
        return (flags, Vec::new());
    }
    if QSV_ENCODERS.contains(&encoder) {
        if cfg!(windows) {
            return (vec!["-pix_fmt".into(), "nv12".into()], Vec::new());
        }
        let device = device_for_encoder(encoder, hw_info);
        return (
            Vec::new(),
            vec![
                "-init_hw_device".into(),
                format!("vaapi=va:{device}"),
                "-init_hw_device".into(),
                "qsv=hw@va".into(),
                "-filter_hw_device".into(),
                "hw".into(),
            ],
        );
    }
    if VAAPI_ENCODERS.contains(&encoder) {
        let device = device_for_encoder(encoder, hw_info);
        return (
            Vec::new(),
            vec![
                "-init_hw_device".into(),
                format!("vaapi=va:{device}"),
                "-filter_hw_device".into(),
                "va".into(),
            ],
        );
    }
    let mut flags = vec!["-pix_fmt".into(), "yuv420p".into()];
    if encoder.contains("h264") {
        flags.extend(["-profile:v".into(), "high".into()]);
    } else if encoder.contains("hevc") {
        flags.extend(["-profile:v".into(), "main".into()]);
    }
    (flags, Vec::new())
}

fn cpu_flags(encoder: &str) -> Vec<String> {
    if encoder == LIBX264 {
        vec![
            "-pix_fmt".into(),
            "yuv420p".into(),
            "-profile:v".into(),
            "high".into(),
        ]
    } else {
        vec!["-pix_fmt".into(), "yuv420p".into()]
    }
}

pub fn map_codec_to_hw(
    requested_codec: &str,
    hw_info: &HwInfo,
) -> (String, Vec<String>, Vec<String>) {
    if is_cpu_encoder(requested_codec) {
        return (
            requested_codec.to_string(),
            cpu_flags(requested_codec),
            Vec::new(),
        );
    }
    if is_hw_encoder(requested_codec) {
        // If requested HW encoder is explicitly known to be tested-working OR we don't have a negative test result,
        // keep it here and let pipeline handle startup-test/runtime fallback cleanly, EXCEPT if it's unavailable on this platform
        let is_tested_ok = hw_info.tested_encoders.get(requested_codec).copied();
        if is_tested_ok == Some(true)
            || (is_tested_ok.is_none()
                && hw_info
                    .available_encoders
                    .values()
                    .any(|v| v == requested_codec))
        {
            let (flags, init_flags) = hardware_mapping(requested_codec, hw_info);
            return (requested_codec.to_string(), flags, init_flags);
        }
        // Check if this encoder exists in candidate mapping (e.g. NVENC on Linux when tested=false)
        let (flags, init_flags) = hardware_mapping(requested_codec, hw_info);
        return (requested_codec.to_string(), flags, init_flags);
    }

    let family = CodecFamily::from_codec_str(requested_codec);
    let key = match family {
        CodecFamily::H264 => "h264",
        CodecFamily::Hevc => "hevc",
        CodecFamily::Av1 => "av1",
    };
    let resolved = hw_info
        .available_encoders
        .get(key)
        .cloned()
        .unwrap_or_else(|| LIBX264.into());
    if is_cpu_encoder(&resolved) {
        (resolved.clone(), cpu_flags(&resolved), Vec::new())
    } else {
        let (flags, init_flags) = hardware_mapping(&resolved, hw_info);
        (resolved, flags, init_flags)
    }
}

pub fn enabled_codecs_for_ui(hw_info: &HwInfo, visibility: &BTreeMap<String, bool>) -> Vec<String> {
    let mut enabled: Vec<String> = Vec::new();
    let check_vis = |id: &str| visibility.get(id).copied().unwrap_or(true);

    // Hardware encoders that passed probe
    for enc in [
        AV1_NVENC, HEVC_NVENC, H264_NVENC, AV1_QSV, HEVC_QSV, H264_QSV, AV1_AMF, HEVC_AMF,
        H264_AMF, AV1_MF, HEVC_MF, H264_MF, AV1_VAAPI, HEVC_VAAPI, H264_VAAPI,
    ] {
        if hw_info.tested_encoders.get(enc).copied().unwrap_or(false) && check_vis(enc) {
            enabled.push(enc.into());
        }
    }

    // CPU encoders available in FFmpeg (or default fallback)
    for &enc in CPU_ENCODERS {
        let present = hw_info.available_cpu_encoders.is_empty()
            || hw_info.available_cpu_encoders.iter().any(|c| c == enc);
        if present && check_vis(enc) {
            enabled.push(enc.into());
        }
    }
    if enabled.is_empty() {
        enabled.push(LIBX264.into());
    }
    // Dedupe preserving order
    let mut seen = HashSet::new();
    enabled.retain(|x| seen.insert(x.clone()));
    enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_nvidia_and_cpu_codecs() {
        let mut hw = HwInfo::default();
        hw.available_encoders
            .insert("h264".into(), H264_NVENC.into());
        hw.tested_encoders.insert(H264_NVENC.into(), true);
        let (enc, flags, init) = map_codec_to_hw("h264", &hw);
        assert_eq!(enc, H264_NVENC);
        assert!(flags.contains(&"-pix_fmt".into()));
        assert!(init.is_empty());

        let (cpu_enc, cpu_fl, _) = map_codec_to_hw(LIBX264, &hw);
        assert_eq!(cpu_enc, LIBX264);
        assert!(cpu_fl.contains(&"high".into()));
    }

    #[test]
    fn choose_best_codec_and_ui_include_amf_and_mf() {
        let mut hw = HwInfo::default();
        hw.available_cpu_encoders.push(LIBX264.into());
        hw.tested_encoders.insert(HEVC_AMF.into(), true);
        hw.tested_encoders.insert(H264_MF.into(), true);
        hw.encoder_test_results.insert(
            HEVC_AMF.into(),
            EncoderTestResult {
                codec: HEVC_AMF.into(),
                actual_encoder: HEVC_AMF.into(),
                encode_passed: true,
                encode_message: "Encode OK".into(),
                decode_passed: None,
                decode_message: None,
            },
        );
        assert_eq!(choose_best_codec(&hw), HEVC_AMF);

        let vis = BTreeMap::new();
        let enabled = enabled_codecs_for_ui(&hw, &vis);
        assert!(enabled.contains(&HEVC_AMF.to_string()));
        assert!(enabled.contains(&H264_MF.to_string()));
        assert!(enabled.contains(&LIBX264.to_string()));
    }
}
