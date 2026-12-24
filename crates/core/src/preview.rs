use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use image::ImageReader;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::constants::ffmpeg_input_security_args;
use crate::error::{CoreError, CoreResult};
use crate::hw::gpu_env;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub timestamp_s: f64,
}

fn kill_child_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        if pid > 0 {
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

pub fn extract_frame(path: &Path, timestamp_s: f64, max_width: u32) -> CoreResult<PreviewFrame> {
    if !path.is_file() {
        return Err(CoreError::InvalidInput(format!(
            "File does not exist: {}",
            path.display()
        )));
    }
    let ts = if timestamp_s.is_finite() && timestamp_s >= 0.0 {
        timestamp_s
    } else {
        0.0
    };
    let mw = max_width.clamp(64, 1920);
    let sec_args = ffmpeg_input_security_args();
    let vf = format!("scale='min({mw},iw)':-2");

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-ss",
        &format!("{ts:.3}"),
    ]);
    cmd.args(&sec_args);
    cmd.args([
        "-i",
        &path.to_string_lossy(),
        "-frames:v",
        "1",
        "-vf",
        &vf,
        "-vcodec",
        "bmp",
        "-f",
        "image2pipe",
        "-",
    ]);
    cmd.envs(gpu_env());
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| CoreError::Probe(format!("Failed to launch ffmpeg for preview: {e}")))?;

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
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if start.elapsed() >= Duration::from_secs(15) {
                    kill_child_tree(&mut child);
                    let _ = stdout_handle.join();
                    let err_txt = stderr_handle.join().unwrap_or_default();
                    let err_str = String::from_utf8_lossy(&err_txt).trim().to_string();
                    return Err(CoreError::Probe(if err_str.is_empty() {
                        "Frame preview timed out".into()
                    } else {
                        format!("Frame preview timed out: {err_str}")
                    }));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            Err(e) => {
                kill_child_tree(&mut child);
                return Err(CoreError::Probe(format!("Preview wait failed: {e}")));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();
    if !status.success() || stdout.is_empty() {
        let msg = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(CoreError::Probe(if msg.is_empty() {
            "Could not decode preview frame".into()
        } else {
            msg
        }));
    }

    let dyn_img = ImageReader::with_format(std::io::Cursor::new(stdout), image::ImageFormat::Bmp)
        .decode()
        .map_err(|e| CoreError::Probe(format!("Failed to decode preview BMP: {e}")))?;
    let rgba_img = dyn_img.to_rgba8();
    let (width, height) = rgba_img.dimensions();
    Ok(PreviewFrame {
        width,
        height,
        rgba: rgba_img.into_raw(),
        timestamp_s: ts,
    })
}

pub fn extract_filmstrip(
    path: &Path,
    duration_s: f64,
    count: usize,
    thumb_width: u32,
) -> Vec<PreviewFrame> {
    if count == 0 || !duration_s.is_finite() || duration_s <= 0.0 || !path.is_file() {
        return Vec::new();
    }
    let path_buf = path.to_path_buf();
    let mut handles = Vec::with_capacity(count);
    for idx in 0..count {
        let frac = if count == 1 {
            0.5
        } else {
            (idx as f64 + 0.5) / count as f64
        };
        let ts = (duration_s * frac).clamp(0.0, (duration_s - 0.05).max(0.0));
        let p = path_buf.clone();
        handles.push((
            idx,
            std::thread::spawn(move || extract_frame(&p, ts, thumb_width)),
        ));
    }

    let mut frames = Vec::new();
    for (_, handle) in handles {
        if let Ok(Ok(frame)) = handle.join() {
            frames.push(frame);
        }
    }
    frames.sort_by(|a, b| a.timestamp_s.total_cmp(&b.timestamp_s));
    frames
}

#[derive(Debug, Clone)]
pub enum PlayerEvent {
    Frame(PreviewFrame),
    Ended(f64),
    Error(String),
}

/// Lightweight FFmpeg raw RGBA frame streamer for inline GUI playback.
pub struct VideoPlayerSession {
    path: PathBuf,
    display_width: u32,
    display_height: u32,
    stop_flag: Arc<Mutex<bool>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl VideoPlayerSession {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        path: PathBuf,
        start_s: f64,
        end_s: Option<f64>,
        max_width: u32,
        source_w: u32,
        source_h: u32,
        tx: mpsc::UnboundedSender<PlayerEvent>,
        wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let target_w = source_w.min(max_width).max(2) & !1;
        let aspect = if source_w > 0 {
            source_h as f64 / source_w as f64
        } else {
            9.0 / 16.0
        };
        let target_h = (((target_w as f64 * aspect).round() as u32).max(2)) & !1;
        let stop_flag = Arc::new(Mutex::new(false));
        let flag_clone = Arc::clone(&stop_flag);
        let p = path.clone();

        let thread = std::thread::spawn(move || {
            Self::stream_loop(
                &p, start_s, end_s, target_w, target_h, flag_clone, tx, wakeup,
            );
        });

        Self {
            path,
            display_width: target_w,
            display_height: target_h,
            stop_flag,
            thread: Some(thread),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.display_width, self.display_height)
    }

    pub fn stop(&mut self) {
        if let Ok(mut stopped) = self.stop_flag.lock() {
            *stopped = true;
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stream_loop(
        path: &Path,
        start_s: f64,
        end_s: Option<f64>,
        w: u32,
        h: u32,
        stop_flag: Arc<Mutex<bool>>,
        tx: mpsc::UnboundedSender<PlayerEvent>,
        wakeup: Option<Arc<dyn Fn() + Send + Sync>>,
    ) {
        use std::io::Read;

        let fps = 24.0_f64;
        let frame_bytes = (w as usize) * (h as usize) * 4;
        if frame_bytes == 0 {
            return;
        }
        let sec_args = ffmpeg_input_security_args();
        let vf = format!("scale={w}:{h},fps={fps}");

        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-v",
            "error",
            "-ss",
            &format!("{:.3}", start_s.max(0.0)),
        ]);
        cmd.args(&sec_args);
        cmd.args(["-i", &path.to_string_lossy()]);
        if let Some(e) = end_s
            && e > start_s
        {
            cmd.args(["-t", &format!("{:.3}", e - start_s)]);
        }
        cmd.args([
            "-an", "-sn", "-dn", "-vf", &vf, "-f", "rawvideo", "-pix_fmt", "rgba", "-",
        ]);
        cmd.envs(gpu_env());
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(PlayerEvent::Error(format!("Playback failed: {e}")));
                if let Some(cb) = &wakeup {
                    cb();
                }
                return;
            }
        };

        let Some(mut stdout) = child.stdout.take() else {
            kill_child_tree(&mut child);
            return;
        };

        let mut buf = vec![0u8; frame_bytes];
        let mut frame_idx: u64 = 0;
        let playback_start = std::time::Instant::now();
        let frame_interval = Duration::from_secs_f64(1.0 / fps);

        loop {
            if stop_flag.lock().map(|g| *g).unwrap_or(true) {
                break;
            }

            let mut filled = 0;
            let mut eof = false;
            while filled < frame_bytes {
                if stop_flag.lock().map(|g| *g).unwrap_or(true) {
                    eof = true;
                    break;
                }
                match stdout.read(&mut buf[filled..]) {
                    Ok(0) => {
                        eof = true;
                        break;
                    }
                    Ok(n) => filled += n,
                    Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => {
                        eof = true;
                        break;
                    }
                }
            }
            if eof || filled < frame_bytes {
                break;
            }

            let target_elapsed = frame_interval.mul_f64(frame_idx as f64);
            let actual_elapsed = playback_start.elapsed();
            if target_elapsed > actual_elapsed {
                std::thread::sleep(
                    (target_elapsed - actual_elapsed).min(Duration::from_millis(50)),
                );
            }

            let ts = start_s + (frame_idx as f64 / fps);
            let _ = tx.send(PlayerEvent::Frame(PreviewFrame {
                width: w,
                height: h,
                rgba: buf.clone(),
                timestamp_s: ts,
            }));
            if let Some(cb) = &wakeup {
                cb();
            }
            frame_idx += 1;
        }

        kill_child_tree(&mut child);
        if !stop_flag.lock().map(|g| *g).unwrap_or(true) {
            let final_ts = start_s + (frame_idx as f64 / fps);
            let _ = tx.send(PlayerEvent::Ended(final_ts));
            if let Some(cb) = &wakeup {
                cb();
            }
        }
    }
}

impl Drop for VideoPlayerSession {
    fn drop(&mut self) {
        self.stop();
    }
}
