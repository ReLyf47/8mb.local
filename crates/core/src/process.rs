use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::process::Stdio;
use std::process::{Child, Command};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn resolve_binary_with(name: &str, env_override: Option<&str>, exe_dir: Option<&Path>) -> PathBuf {
    if let Some(val) = env_override {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }

    if let Some(dir) = exe_dir {
        #[cfg(windows)]
        let file_name = if name.to_ascii_lowercase().ends_with(".exe") {
            name.to_string()
        } else {
            format!("{name}.exe")
        };
        #[cfg(not(windows))]
        let file_name = name.to_string();

        #[cfg(windows)]
        let candidates = [
            dir.join(&file_name),
            dir.join("bin").join(&file_name),
            dir.join("ffmpeg").join("bin").join(&file_name),
        ];
        #[cfg(not(windows))]
        let candidates = [dir.join(&file_name), dir.join("bin").join(&file_name)];

        for candidate in candidates {
            if candidate.is_file() {
                return candidate;
            }
        }
    }

    #[cfg(windows)]
    if name == "nvidia-smi" {
        for candidate in [
            r"C:\Windows\System32\nvidia-smi.exe",
            r"C:\Program Files\NVIDIA Corporation\NVSMI\nvidia-smi.exe",
        ] {
            let p = Path::new(candidate);
            if p.is_file() {
                return p.to_path_buf();
            }
        }
    }

    PathBuf::from(name)
}

/// Resolve an external tool binary (`ffmpeg`, `ffprobe`, `nvidia-smi`),
/// checking optional environment overrides and side-by-side app directories before `PATH`.
pub fn resolve_binary(name: &str) -> PathBuf {
    let env_key = match name {
        "ffmpeg" => Some("EIGHTMB_FFMPEG"),
        "ffprobe" => Some("EIGHTMB_FFPROBE"),
        _ => None,
    };
    let env_override = env_key.and_then(|k| std::env::var(k).ok());
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    resolve_binary_with(name, env_override.as_deref(), exe_dir.as_deref())
}

pub fn ffmpeg_bin() -> PathBuf {
    resolve_binary("ffmpeg")
}

pub fn ffprobe_bin() -> PathBuf {
    resolve_binary("ffprobe")
}

/// Configure a synchronous `Command` for headless background execution (hides console window on Windows).
pub fn configure_std_command(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Configure a synchronous `Command` in an isolated process group on Unix and windowless on Windows.
pub fn configure_std_process_group(cmd: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        configure_std_command(cmd);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
    }
}

/// Configure an async Tokio `Command` for headless background execution (hides console window on Windows).
pub fn configure_tokio_command(cmd: &mut tokio::process::Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

/// Configure an async Tokio `Command` in an isolated process group on Unix and windowless on Windows.
pub fn configure_tokio_process_group(cmd: &mut tokio::process::Command) {
    #[cfg(unix)]
    {
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        configure_tokio_command(cmd);
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = cmd;
    }
}

/// Terminate a synchronous subprocess and any descendants.
pub fn kill_std_child_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    #[cfg(windows)]
    {
        let pid = child.id();
        if pid > 0 {
            let mut kill_cmd = Command::new("taskkill");
            kill_cmd
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            configure_std_command(&mut kill_cmd);
            let _ = kill_cmd.status();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Terminate an async Tokio subprocess and any descendants.
pub async fn kill_tokio_child_tree(child: &mut tokio::process::Child) {
    #[cfg(unix)]
    if let Some(pid) = child.id()
        && pid > 0
    {
        unsafe {
            libc::kill(-(pid as libc::pid_t), libc::SIGKILL);
        }
    }
    #[cfg(windows)]
    if let Some(pid) = child.id()
        && pid > 0
    {
        let mut kill_cmd = tokio::process::Command::new("taskkill");
        kill_cmd
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        configure_tokio_command(&mut kill_cmd);
        let _ = kill_cmd.status().await;
    }
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_binary_falls_back_to_program_name() {
        let missing_dir =
            std::env::temp_dir().join(format!("8mb_no_bin_{}", uuid::Uuid::new_v4().simple()));
        let resolved = resolve_binary_with("ffmpeg", None, Some(&missing_dir));
        assert_eq!(resolved, PathBuf::from("ffmpeg"));
    }

    #[test]
    fn resolve_binary_prefers_env_override() {
        let custom = "/opt/custom-ffmpeg/ffmpeg";
        let resolved = resolve_binary_with("ffmpeg", Some("  /opt/custom-ffmpeg/ffmpeg  "), None);
        assert_eq!(resolved, PathBuf::from(custom));
    }

    #[test]
    fn resolve_binary_finds_sibling_binary() {
        let tmp = std::env::temp_dir().join(format!("8mb_sib_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp).unwrap();
        let bin_name = if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        };
        let target = tmp.join(bin_name);
        std::fs::write(&target, b"").unwrap();
        let resolved = resolve_binary_with("ffprobe", None, Some(&tmp));
        assert_eq!(resolved, target);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
