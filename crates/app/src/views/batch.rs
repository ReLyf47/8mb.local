use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, mpsc as std_mpsc};

use egui::{Margin, Stroke, Vec2};
use eightmb_core::bitrate::format_timestamp;
use eightmb_core::constants::VIDEO_EXTENSIONS;
use eightmb_core::engine::{CompressionEngine, JobState};
use eightmb_core::probe::{MediaInfo, ffprobe_info};
use tokio::sync::mpsc;

use crate::theme::{
    ACCENT_BG, ACCENT_BLUE, AMBER, AMBER_BG, BG_BASE, BG_PANEL, BG_SURFACE, BORDER_HAIRLINE, GREEN,
    GREEN_BG, RED, RED_BG, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, card_frame, danger_button,
    elevated_frame, format_bytes, format_eta, pill_badge, primary_button, secondary_button,
};
use crate::views::{open_file_or_folder, show_in_folder};
use crate::widgets::inspector::{InspectorAction, InspectorState, render_inspector};

struct BatchEntry {
    path: PathBuf,
    filename: String,
    size_bytes: u64,
    media_info: Option<MediaInfo>,
    probe_error: Option<String>,
    task_id: Option<String>,
}

enum BatchProbeResult {
    Done {
        path: PathBuf,
        result: Result<MediaInfo, String>,
    },
}

pub enum BatchViewOutput {
    None,
    Toast(String),
    Error(String),
}

pub struct BatchView {
    entries: Vec<BatchEntry>,
    pub inspector: InspectorState,
    probe_tx: mpsc::UnboundedSender<BatchProbeResult>,
    probe_rx: mpsc::UnboundedReceiver<BatchProbeResult>,
    expanded_log_task: Option<String>,
    file_dialog_rx: Option<std_mpsc::Receiver<Option<Vec<PathBuf>>>>,
}

impl Default for BatchView {
    fn default() -> Self {
        let (probe_tx, probe_rx) = mpsc::unbounded_channel();
        Self {
            entries: Vec::new(),
            inspector: InspectorState::default(),
            probe_tx,
            probe_rx,
            expanded_log_task: None,
            file_dialog_rx: None,
        }
    }
}

impl BatchView {
    pub fn add_files(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context) {
        let existing: HashSet<PathBuf> = self.entries.iter().map(|e| e.path.clone()).collect();
        let mut to_probe = Vec::new();
        for p in paths {
            if existing.contains(&p) || !p.is_file() {
                continue;
            }
            let filename = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("video")
                .to_string();
            let size_bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            to_probe.push(p.clone());
            self.entries.push(BatchEntry {
                path: p,
                filename,
                size_bytes,
                media_info: None,
                probe_error: None,
                task_id: None,
            });
        }
        if !to_probe.is_empty() {
            let tx = self.probe_tx.clone();
            let ctx_c = ctx.clone();
            std::thread::spawn(move || {
                for path in to_probe {
                    let res = ffprobe_info(&path, true).map_err(|e| e.to_string());
                    let _ = tx.send(BatchProbeResult::Done { path, result: res });
                    ctx_c.request_repaint();
                }
            });
        }
    }

    fn spawn_file_picker(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std_mpsc::channel();
        self.file_dialog_rx = Some(rx);
        let ctx_c = ctx.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .add_filter("Video files", VIDEO_EXTENSIONS)
                .pick_files();
            let _ = tx.send(picked);
            ctx_c.request_repaint();
        });
    }

    fn start_batch(&mut self, engine: &Arc<CompressionEngine>) {
        let batch_id = uuid::Uuid::new_v4().to_string();
        for entry in &mut self.entries {
            if entry.probe_error.is_some() {
                continue;
            }
            let already_active = entry
                .task_id
                .as_deref()
                .and_then(|id| engine.job_snapshot(id))
                .is_some_and(|j| !j.state.is_terminal());
            if already_active {
                continue;
            }
            let cfg = self.inspector.to_job_config(entry.path.clone());
            let tid = engine.submit_job_with_batch(cfg, Some(batch_id.clone()));
            entry.task_id = Some(tid);
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &Arc<CompressionEngine>) -> BatchViewOutput {
        let mut output = BatchViewOutput::None;
        let ctx = ui.ctx().clone();

        while let Ok(BatchProbeResult::Done { path, result }) = self.probe_rx.try_recv() {
            if let Some(entry) = self.entries.iter_mut().find(|e| e.path == path) {
                match result {
                    Ok(info) => {
                        entry.media_info = Some(info);
                        entry.probe_error = None;
                    }
                    Err(e) => {
                        entry.probe_error = Some(e);
                    }
                }
            }
        }

        if let Some(ref rx) = self.file_dialog_rx
            && let Ok(picked_opt) = rx.try_recv()
        {
            self.file_dialog_rx = None;
            if let Some(files) = picked_opt {
                self.add_files(files, &ctx);
            }
        }

        let active_count = self
            .entries
            .iter()
            .filter(|e| {
                e.task_id
                    .as_deref()
                    .and_then(|id| engine.job_snapshot(id))
                    .is_some_and(|j| !j.state.is_terminal())
            })
            .count();

        let eligible_count = self
            .entries
            .iter()
            .filter(|e| e.probe_error.is_none())
            .count();

        // Right Inspector Panel
        egui::Panel::right("batch_inspector_panel")
            .default_size(392.0)
            .size_range(340.0..=460.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
                    .inner_margin(Margin::same(14)),
            )
            .show(ui, |ui| {
                egui::Panel::bottom("batch_cta_footer")
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(BG_PANEL)
                            .inner_margin(Margin::symmetric(0, 8)),
                    )
                    .show(ui, |ui| {
                        ui.separator();
                        ui.add_space(6.0);
                        if active_count > 0 {
                            if ui
                                .add(
                                    danger_button(&format!("Cancel Active ({active_count})"))
                                        .min_size(Vec2::new(ui.available_width(), 38.0)),
                                )
                                .clicked()
                            {
                                for e in &self.entries {
                                    if let Some(ref tid) = e.task_id {
                                        engine.cancel_job(tid);
                                    }
                                }
                            }
                        } else {
                            ui.add_enabled_ui(eligible_count > 0, |ui| {
                                if ui
                                    .add(
                                        primary_button(&format!("Compress All ({eligible_count})"))
                                            .min_size(Vec2::new(ui.available_width(), 38.0)),
                                    )
                                    .clicked()
                                {
                                    self.start_batch(engine);
                                }
                            });
                        }
                    });

                egui::ScrollArea::vertical()
                    .id_salt("batch_inspector_scroll")
                    .show(ui, |ui| {
                        let first_info = self.entries.iter().find_map(|e| e.media_info.as_ref());
                        match render_inspector(ui, engine, &mut self.inspector, first_info) {
                            InspectorAction::None => {}
                            InspectorAction::Toast(t) => output = BatchViewOutput::Toast(t),
                            InspectorAction::Error(e) => output = BatchViewOutput::Error(e),
                        }
                    });
            });

        // Main Batch Table Area
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(BG_BASE).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading(
                        egui::RichText::new("Batch Compression")
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(8.0);
                    let total_bytes: u64 = self.entries.iter().map(|e| e.size_bytes).sum();
                    if !self.entries.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} files · {}",
                                self.entries.len(),
                                format_bytes(total_bytes)
                            ))
                            .size(12.5)
                            .color(TEXT_MUTED),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.entries.is_empty()
                            && active_count == 0
                            && ui.add(secondary_button("Clear List")).clicked()
                        {
                            self.entries.clear();
                            self.expanded_log_task = None;
                        }
                        if ui.add(primary_button("Add Videos")).clicked() {
                            self.spawn_file_picker(&ctx);
                        }
                    });
                });

                ui.add_space(10.0);

                if self.entries.is_empty() {
                    card_frame().show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            ui.add_space(48.0);
                            ui.label(
                                egui::RichText::new("Drop multiple videos to batch compress")
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT_PRIMARY),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(
                                    "All queued videos encode concurrently up to your adaptive GPU/CPU concurrency limit.",
                                )
                                .color(TEXT_MUTED),
                            );
                            ui.add_space(16.0);
                            if ui
                                .add(primary_button("Select Videos").min_size(Vec2::new(160.0, 34.0)))
                                .clicked()
                            {
                                self.spawn_file_picker(&ctx);
                            }
                            ui.add_space(48.0);
                        });
                    });
                    return;
                }

                // Overall batch progress when started
                let started_jobs: Vec<_> = self
                    .entries
                    .iter()
                    .filter_map(|e| e.task_id.as_deref().and_then(|id| engine.job_snapshot(id)))
                    .collect();
                if !started_jobs.is_empty() {
                    let sum_prog: f32 = started_jobs.iter().map(|j| j.progress).sum();
                    let overall = (sum_prog / (started_jobs.len() as f32 * 100.0)).clamp(0.0, 1.0);
                    let done_cnt = started_jobs
                        .iter()
                        .filter(|j| j.state == JobState::Completed)
                        .count();
                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Batch Progress: {done_cnt}/{} completed",
                                    started_jobs.len()
                                ))
                                .strong()
                                .color(TEXT_PRIMARY),
                            );
                        });
                        ui.add_space(4.0);
                        ui.add(
                            egui::ProgressBar::new(overall)
                                .desired_height(14.0)
                                .fill(if done_cnt == started_jobs.len() {
                                    GREEN
                                } else {
                                    ACCENT_BLUE
                                })
                                .show_percentage(),
                        );
                    });
                    ui.add_space(8.0);
                }

                let mut remove_idx: Option<usize> = None;
                egui::ScrollArea::vertical()
                    .id_salt("batch_entries_scroll")
                    .show(ui, |ui| {
                        for (idx, entry) in self.entries.iter().enumerate() {
                            let job = entry
                                .task_id
                                .as_deref()
                                .and_then(|id| engine.job_snapshot(id));

                            card_frame().show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new(&entry.filename)
                                                .strong()
                                                .color(TEXT_PRIMARY),
                                        );
                                        let meta = if let Some(ref info) = entry.media_info {
                                            format!(
                                                "{} · {} · {}",
                                                info.resolution_label(),
                                                format_timestamp(info.duration),
                                                format_bytes(entry.size_bytes)
                                            )
                                        } else if let Some(ref err) = entry.probe_error {
                                            format!("Probe error: {err}")
                                        } else {
                                            format!("{} · Probing…", format_bytes(entry.size_bytes))
                                        };
                                        ui.label(
                                            egui::RichText::new(meta)
                                                .size(11.5)
                                                .color(if entry.probe_error.is_some() {
                                                    RED
                                                } else {
                                                    TEXT_MUTED
                                                }),
                                        );
                                    });

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if let Some(ref j) = job {
                                                if ui.add(secondary_button("Logs")).clicked() {
                                                    if self.expanded_log_task.as_deref()
                                                        == Some(j.task_id.as_str())
                                                    {
                                                        self.expanded_log_task = None;
                                                    } else {
                                                        self.expanded_log_task =
                                                            Some(j.task_id.clone());
                                                    }
                                                }
                                                if !j.state.is_terminal() {
                                                    if ui.add(danger_button("Cancel")).clicked() {
                                                        engine.cancel_job(&j.task_id);
                                                    }
                                                } else if j.state == JobState::Completed {
                                                    if ui.add(secondary_button("Folder")).clicked() {
                                                        show_in_folder(&j.output_path);
                                                    }
                                                    if ui.add(secondary_button("Open")).clicked() {
                                                        open_file_or_folder(&j.output_path);
                                                    }
                                                }
                                                let (fg, bg, brd) = match j.state {
                                                    JobState::Queued => (AMBER, AMBER_BG, AMBER),
                                                    JobState::Running => {
                                                        (ACCENT_BLUE, ACCENT_BG, ACCENT_BLUE)
                                                    }
                                                    JobState::Completed => (GREEN, GREEN_BG, GREEN),
                                                    JobState::Failed => (RED, RED_BG, RED),
                                                    JobState::Canceled => {
                                                        (TEXT_MUTED, BG_SURFACE, BORDER_HAIRLINE)
                                                    }
                                                };
                                                pill_badge(ui, j.state.label(), fg, bg, brd);
                                            } else if ui.add(secondary_button("Remove")).clicked() {
                                                remove_idx = Some(idx);
                                            }
                                        },
                                    );
                                });

                                if let Some(ref j) = job {
                                    ui.add_space(4.0);
                                    let frac = (j.progress / 100.0).clamp(0.0, 1.0);
                                    let bar_col = match j.state {
                                        JobState::Completed => GREEN,
                                        JobState::Failed => RED,
                                        JobState::Canceled => TEXT_DIM,
                                        _ => ACCENT_BLUE,
                                    };
                                    let mut txt = format!("{:.1}%", j.progress);
                                    if let Some(sp) = j.speed_x {
                                        txt.push_str(&format!(" · {sp:.2}x"));
                                    }
                                    if let Some(eta) = j.eta_seconds
                                        && j.state == JobState::Running
                                    {
                                        txt.push_str(&format!(" · ETA {}", format_eta(eta)));
                                    }
                                    if let Some(fb) = j.final_size_bytes {
                                        txt = format!("100% · {}", format_bytes(fb));
                                    }
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .desired_height(14.0)
                                            .fill(bar_col)
                                            .text(txt),
                                    );
                                    if let Some(ref err) = j.error {
                                        ui.label(egui::RichText::new(err).size(11.5).color(RED));
                                    }
                                    if self.expanded_log_task.as_deref() == Some(j.task_id.as_str())
                                    {
                                        ui.add_space(4.0);
                                        elevated_frame().fill(BG_BASE).show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            egui::ScrollArea::vertical()
                                                .id_salt(("blog", &j.task_id))
                                                .max_height(110.0)
                                                .stick_to_bottom(true)
                                                .show(ui, |ui| {
                                                    for ln in &j.logs {
                                                        ui.label(
                                                            egui::RichText::new(ln)
                                                                .monospace()
                                                                .size(11.0)
                                                                .color(TEXT_MUTED),
                                                        );
                                                    }
                                                });
                                        });
                                    }
                                }
                            });
                            ui.add_space(6.0);
                        }
                    });
                if let Some(idx) = remove_idx {
                    self.entries.remove(idx);
                }
            });

        output
    }
}
