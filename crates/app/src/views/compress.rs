use std::path::PathBuf;
use std::sync::{Arc, mpsc as std_mpsc};
use std::time::Instant;

use egui::{Color32, CornerRadius, Margin, Sense, Stroke, Vec2};
use eightmb_core::bitrate::{effective_trim_duration, format_timestamp, parse_time_string};
use eightmb_core::constants::{CodecGroup, VIDEO_EXTENSIONS, codec_friendly_name};
use eightmb_core::engine::{CompressionEngine, JobState};
use eightmb_core::preview::{
    PlayerEvent, PreviewFrame, VideoPlayerSession, extract_filmstrip, extract_frame,
};
use eightmb_core::probe::{MediaInfo, ffprobe_info};
use tokio::sync::mpsc;

use crate::theme::{
    ACCENT_BG, ACCENT_BLUE, AMBER, AMBER_BG, BG_BASE, BG_PANEL, BG_SURFACE, BORDER_HAIRLINE,
    BORDER_STRONG, GREEN, GREEN_BG, PURPLE, RED, RED_BG, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY,
    card_frame, danger_button, elevated_frame, format_bytes, format_eta, pill_badge,
    primary_button, secondary_button, vendor_color,
};
use crate::views::{open_file_or_folder, show_in_folder};
use crate::widgets::inspector::{InspectorAction, InspectorState, render_inspector};
use crate::widgets::timeline::{TimelineEvent, render_filmstrip_timeline};

enum ProbeMsg {
    Probed {
        generation: u64,
        result: Box<Result<MediaInfo, String>>,
    },
    Preview {
        generation: u64,
        frame: PreviewFrame,
    },
    Filmstrip {
        generation: u64,
        frames: Vec<PreviewFrame>,
    },
    ScrubFrame {
        generation: u64,
        frame: PreviewFrame,
    },
}

pub enum CompressViewOutput {
    None,
    Toast(String),
    Error(String),
    SwitchToBatch(Vec<PathBuf>),
}

pub struct CompressView {
    selected_path: Option<PathBuf>,
    media_info: Option<MediaInfo>,
    probe_error: Option<String>,
    is_probing: bool,
    probe_generation: u64,
    probe_tx: mpsc::UnboundedSender<ProbeMsg>,
    probe_rx: mpsc::UnboundedReceiver<ProbeMsg>,
    preview_texture: Option<egui::TextureHandle>,
    filmstrip_textures: Vec<egui::TextureHandle>,
    playhead_s: f64,
    is_playing: bool,
    player: Option<VideoPlayerSession>,
    player_tx: mpsc::UnboundedSender<PlayerEvent>,
    player_rx: mpsc::UnboundedReceiver<PlayerEvent>,
    scrub_pending_ts: Option<f64>,
    last_scrub_spawn: Instant,
    pub inspector: InspectorState,
    active_task_id: Option<String>,
    logs_open: bool,
    file_dialog_rx: Option<std_mpsc::Receiver<Option<Vec<PathBuf>>>>,
}

impl Default for CompressView {
    fn default() -> Self {
        let (probe_tx, probe_rx) = mpsc::unbounded_channel();
        let (player_tx, player_rx) = mpsc::unbounded_channel();
        Self {
            selected_path: None,
            media_info: None,
            probe_error: None,
            is_probing: false,
            probe_generation: 0,
            probe_tx,
            probe_rx,
            preview_texture: None,
            filmstrip_textures: Vec::new(),
            playhead_s: 0.0,
            is_playing: false,
            player: None,
            player_tx,
            player_rx,
            scrub_pending_ts: None,
            last_scrub_spawn: Instant::now() - std::time::Duration::from_secs(1),
            inspector: InspectorState::default(),
            active_task_id: None,
            logs_open: false,
            file_dialog_rx: None,
        }
    }
}

impl CompressView {
    pub fn load_file(&mut self, path: PathBuf, ctx: &egui::Context) {
        self.stop_playback();
        self.probe_generation = self.probe_generation.wrapping_add(1);
        let generation = self.probe_generation;
        self.selected_path = Some(path.clone());
        self.media_info = None;
        self.probe_error = None;
        self.is_probing = true;
        self.preview_texture = None;
        self.filmstrip_textures.clear();
        self.playhead_s = 0.0;
        self.inspector.start_time.clear();
        self.inspector.end_time.clear();
        self.active_task_id = None;
        self.scrub_pending_ts = None;

        let tx = self.probe_tx.clone();
        let wakeup_ctx = ctx.clone();
        std::thread::spawn(move || {
            let probe_res = ffprobe_info(&path, true).map_err(|e| e.to_string());
            let duration = probe_res.as_ref().map(|m| m.duration).unwrap_or(0.0);
            let has_video = probe_res.as_ref().is_ok_and(|m| m.has_video);
            let _ = tx.send(ProbeMsg::Probed {
                generation,
                result: Box::new(probe_res),
            });
            wakeup_ctx.request_repaint();

            if has_video {
                let first_ts = (duration * 0.1).clamp(0.0, 1.0);
                if let Ok(frame) = extract_frame(&path, first_ts, 960) {
                    let _ = tx.send(ProbeMsg::Preview { generation, frame });
                    wakeup_ctx.request_repaint();
                }
                let strip = extract_filmstrip(&path, duration, 8, 160);
                if !strip.is_empty() {
                    let _ = tx.send(ProbeMsg::Filmstrip {
                        generation,
                        frames: strip,
                    });
                    wakeup_ctx.request_repaint();
                }
            }
        });
    }

    pub fn clear_file(&mut self) {
        self.stop_playback();
        self.probe_generation = self.probe_generation.wrapping_add(1);
        self.selected_path = None;
        self.media_info = None;
        self.probe_error = None;
        self.is_probing = false;
        self.preview_texture = None;
        self.filmstrip_textures.clear();
        self.playhead_s = 0.0;
        self.active_task_id = None;
    }

    pub fn stop_playback(&mut self) {
        if let Some(mut session) = self.player.take() {
            session.stop();
        }
        self.is_playing = false;
    }

    fn toggle_playback(&mut self, ctx: &egui::Context) {
        if self.is_playing {
            self.stop_playback();
            return;
        }
        let (Some(path), Some(info)) = (self.selected_path.clone(), self.media_info.as_ref())
        else {
            return;
        };
        if !info.has_video || info.duration <= 0.0 {
            return;
        }
        let (w, h) = (
            info.effective_width().unwrap_or(1280),
            info.effective_height().unwrap_or(720),
        );
        let parsed_end = (!self.inspector.end_time.trim().is_empty())
            .then(|| parse_time_string(&self.inspector.end_time).ok())
            .flatten();
        let parsed_start = (!self.inspector.start_time.trim().is_empty())
            .then(|| parse_time_string(&self.inspector.start_time).ok())
            .flatten()
            .unwrap_or(0.0);

        let start_from = if self.playhead_s < parsed_start
            || parsed_end.is_some_and(|e| self.playhead_s >= e - 0.1)
            || self.playhead_s >= info.duration - 0.1
        {
            parsed_start
        } else {
            self.playhead_s
        };

        let ctx_clone = ctx.clone();
        let wakeup = Arc::new(move || ctx_clone.request_repaint());
        let session = VideoPlayerSession::start(
            path,
            start_from,
            parsed_end,
            720,
            w,
            h,
            self.player_tx.clone(),
            Some(wakeup),
        );
        self.player = Some(session);
        self.is_playing = true;
    }

    fn request_scrub_frame(&mut self, ts: f64, ctx: &egui::Context) {
        self.playhead_s = ts.max(0.0);
        if self.is_playing {
            self.stop_playback();
        }
        self.scrub_pending_ts = Some(self.playhead_s);
        self.flush_scrub(ctx);
    }

    fn flush_scrub(&mut self, ctx: &egui::Context) {
        let Some(ts) = self.scrub_pending_ts else {
            return;
        };
        if self.last_scrub_spawn.elapsed() < std::time::Duration::from_millis(85) {
            return;
        }
        let Some(path) = self.selected_path.clone() else {
            self.scrub_pending_ts = None;
            return;
        };
        self.scrub_pending_ts = None;
        self.last_scrub_spawn = Instant::now();
        let generation = self.probe_generation;
        let tx = self.probe_tx.clone();
        let wakeup_ctx = ctx.clone();
        std::thread::spawn(move || {
            if let Ok(frame) = extract_frame(&path, ts, 960) {
                let _ = tx.send(ProbeMsg::ScrubFrame { generation, frame });
                wakeup_ctx.request_repaint();
            }
        });
    }

    fn spawn_file_picker(&mut self, ctx: &egui::Context) {
        let (tx, rx) = std_mpsc::channel();
        self.file_dialog_rx = Some(rx);
        let ctx_clone = ctx.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .add_filter("Video files", VIDEO_EXTENSIONS)
                .pick_files();
            let _ = tx.send(picked);
            ctx_clone.request_repaint();
        });
    }

    fn start_encode(&mut self, engine: &Arc<CompressionEngine>) -> Option<String> {
        let path = self.selected_path.clone()?;
        if let Some(ref info) = self.media_info
            && let Err(e) = effective_trim_duration(
                info.duration,
                (!self.inspector.start_time.trim().is_empty())
                    .then_some(self.inspector.start_time.as_str()),
                (!self.inspector.end_time.trim().is_empty())
                    .then_some(self.inspector.end_time.as_str()),
            )
        {
            return Some(e.to_string());
        }
        self.stop_playback();
        let cfg = self.inspector.to_job_config(path);
        let task_id = engine.submit_job(cfg);
        self.active_task_id = Some(task_id);
        None
    }

    fn drain_background(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.probe_rx.try_recv() {
            match msg {
                ProbeMsg::Probed { generation, result } if generation == self.probe_generation => {
                    self.is_probing = false;
                    match *result {
                        Ok(info) => {
                            self.media_info = Some(info);
                            self.probe_error = None;
                        }
                        Err(err) => {
                            self.media_info = None;
                            self.probe_error = Some(err);
                        }
                    }
                }
                ProbeMsg::Preview { generation, frame }
                | ProbeMsg::ScrubFrame { generation, frame }
                    if generation == self.probe_generation =>
                {
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [frame.width as usize, frame.height as usize],
                        &frame.rgba,
                    );
                    self.preview_texture = Some(ctx.load_texture(
                        format!("preview_gen_{generation}"),
                        img,
                        egui::TextureOptions::LINEAR,
                    ));
                }
                ProbeMsg::Filmstrip { generation, frames }
                    if generation == self.probe_generation =>
                {
                    self.filmstrip_textures = frames
                        .into_iter()
                        .enumerate()
                        .map(|(i, f)| {
                            let img = egui::ColorImage::from_rgba_unmultiplied(
                                [f.width as usize, f.height as usize],
                                &f.rgba,
                            );
                            ctx.load_texture(
                                format!("strip_{generation}_{i}"),
                                img,
                                egui::TextureOptions::LINEAR,
                            )
                        })
                        .collect();
                }
                _ => {}
            }
        }

        while let Ok(ev) = self.player_rx.try_recv() {
            match ev {
                PlayerEvent::Frame(frame) => {
                    if self.is_playing {
                        self.playhead_s = frame.timestamp_s;
                        let img = egui::ColorImage::from_rgba_unmultiplied(
                            [frame.width as usize, frame.height as usize],
                            &frame.rgba,
                        );
                        if let Some(ref mut tex) = self.preview_texture {
                            tex.set(img, egui::TextureOptions::LINEAR);
                        } else {
                            self.preview_texture = Some(ctx.load_texture(
                                "preview_live",
                                img,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
                PlayerEvent::Ended(ts) => {
                    self.is_playing = false;
                    self.player = None;
                    self.playhead_s = ts;
                }
                PlayerEvent::Error(_) => {
                    self.is_playing = false;
                    self.player = None;
                }
            }
        }

        self.flush_scrub(ctx);
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &Arc<CompressionEngine>) -> CompressViewOutput {
        let mut output = CompressViewOutput::None;
        let ctx = ui.ctx().clone();
        self.drain_background(&ctx);

        // Poll file picker result
        if let Some(ref rx) = self.file_dialog_rx
            && let Ok(picked_opt) = rx.try_recv()
        {
            self.file_dialog_rx = None;
            if let Some(mut files) = picked_opt
                && !files.is_empty()
            {
                if files.len() > 1 {
                    return CompressViewOutput::SwitchToBatch(files);
                }
                self.load_file(files.remove(0), &ctx);
            }
        }

        // Keyboard shortcuts when not editing a text field
        let wants_kb = ctx.egui_wants_keyboard_input();
        if !wants_kb && self.media_info.is_some() {
            let dur = self.media_info.as_ref().map(|m| m.duration).unwrap_or(0.0);
            ctx.input(|i| {
                if i.key_pressed(egui::Key::Space) {
                    self.toggle_playback(&ctx);
                } else if i.key_pressed(egui::Key::I) {
                    self.inspector.start_time = if self.playhead_s <= 0.05 {
                        String::new()
                    } else {
                        format!("{:.1}", self.playhead_s)
                    };
                } else if i.key_pressed(egui::Key::O) {
                    self.inspector.end_time = if self.playhead_s >= dur - 0.05 {
                        String::new()
                    } else {
                        format!("{:.1}", self.playhead_s)
                    };
                } else if i.key_pressed(egui::Key::ArrowLeft) {
                    let step = if i.modifiers.shift { 5.0 } else { 1.0 };
                    self.request_scrub_frame((self.playhead_s - step).max(0.0), &ctx);
                } else if i.key_pressed(egui::Key::ArrowRight) {
                    let step = if i.modifiers.shift { 5.0 } else { 1.0 };
                    self.request_scrub_frame((self.playhead_s + step).min(dur), &ctx);
                }
            });
        }

        let active_job = self
            .active_task_id
            .as_deref()
            .and_then(|id| engine.job_snapshot(id));
        let job_running = active_job.as_ref().is_some_and(|j| !j.state.is_terminal());

        let can_start = self.selected_path.is_some()
            && self.media_info.is_some()
            && !self.is_probing
            && !job_running;

        if can_start
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::Enter))
            && let Some(err) = self.start_encode(engine)
        {
            output = CompressViewOutput::Error(err);
        }

        // Right Inspector Panel
        egui::Panel::right("compress_inspector_panel")
            .default_size(392.0)
            .size_range(340.0..=460.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_PANEL)
                    .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
                    .inner_margin(Margin::same(14)),
            )
            .show(ui, |ui| {
                // Bottom pinned CTA
                egui::Panel::bottom("compress_cta_footer")
                    .resizable(false)
                    .frame(
                        egui::Frame::new()
                            .fill(BG_PANEL)
                            .inner_margin(Margin::symmetric(0, 8)),
                    )
                    .show(ui, |ui| {
                        ui.separator();
                        ui.add_space(6.0);
                        if job_running {
                            if ui
                                .add(
                                    danger_button("Cancel Compression")
                                        .min_size(Vec2::new(ui.available_width(), 38.0)),
                                )
                                .clicked()
                                && let Some(ref tid) = self.active_task_id
                            {
                                engine.cancel_job(tid);
                            }
                        } else {
                            ui.add_enabled_ui(can_start, |ui| {
                                let label = if self.inspector.audio_only {
                                    "Extract Audio (.m4a)"
                                } else {
                                    "Compress Video"
                                };
                                if ui
                                    .add(
                                        primary_button(label)
                                            .min_size(Vec2::new(ui.available_width(), 38.0)),
                                    )
                                    .clicked()
                                    && let Some(err) = self.start_encode(engine)
                                {
                                    output = CompressViewOutput::Error(err);
                                }
                            });
                            if self.selected_path.is_some() {
                                ui.add_space(2.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(
                                        egui::RichText::new("Shortcut: Ctrl+Enter")
                                            .size(11.0)
                                            .color(TEXT_DIM),
                                    );
                                });
                            }
                        }
                    });

                egui::ScrollArea::vertical()
                    .id_salt("compress_inspector_scroll")
                    .show(ui, |ui| {
                        match render_inspector(
                            ui,
                            engine,
                            &mut self.inspector,
                            self.media_info.as_ref(),
                        ) {
                            InspectorAction::None => {}
                            InspectorAction::Toast(t) => output = CompressViewOutput::Toast(t),
                            InspectorAction::Error(e) => output = CompressViewOutput::Error(e),
                        }
                    });
            });

        // Main left workspace (preview + trim + live status)
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_BASE)
                    .inner_margin(Margin::same(14)),
            )
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("compress_main_scroll")
                    .show(ui, |ui| {
                        if self.selected_path.is_none() {
                            self.render_empty_dropzone(ui, &ctx);
                            return;
                        }

                        self.render_file_header(ui, &ctx);
                        ui.add_space(10.0);

                        if self.is_probing {
                            card_frame().show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label("Analyzing media with ffprobe…");
                                });
                            });
                        } else if let Some(ref err) = self.probe_error {
                            card_frame().show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.label(
                                    egui::RichText::new(format!("Could not inspect file: {err}"))
                                        .color(RED),
                                );
                            });
                        } else if let Some(ref info) = self.media_info.clone() {
                            self.render_preview_and_trim(ui, &ctx, info);
                        }

                        if let Some(ref job) = active_job {
                            ui.add_space(10.0);
                            if let Some(msg) = self.render_active_job_card(ui, engine, job) {
                                output = CompressViewOutput::Toast(msg);
                            }
                        }
                    });
            });

        output
    }

    fn render_empty_dropzone(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let avail = ui.available_size();
        let target_h = (avail.y - 16.0).max(360.0);
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), target_h), Sense::click());

        let hovered = resp.hovered();
        let painter = ui.painter();
        painter.rect_filled(rect, CornerRadius::same(8), BG_PANEL);
        painter.rect_stroke(
            rect,
            CornerRadius::same(8),
            Stroke::new(1.5, if hovered { ACCENT_BLUE } else { BORDER_STRONG }),
            egui::StrokeKind::Inside,
        );

        let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child_ui.vertical_centered(|ui| {
            ui.add_space((target_h * 0.34).max(40.0));
            ui.label(
                egui::RichText::new("Drop a video anywhere to compress")
                    .size(20.0)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "MP4, MKV, MOV, WebM, AVI, TS — drop 2+ files to jump straight into Batch mode",
                )
                .size(13.0)
                .color(TEXT_MUTED),
            );
            ui.add_space(18.0);
            if ui
                .add(primary_button("Choose Video File").min_size(Vec2::new(190.0, 38.0)))
                .clicked()
                || resp.clicked()
            {
                self.spawn_file_picker(ctx);
            }
        });
    }

    fn render_file_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ref path) = self.selected_path else {
            return;
        };
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("video")
            .to_string();

        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(&filename)
                            .strong()
                            .size(15.0)
                            .color(TEXT_PRIMARY),
                    );
                    if let Some(ref info) = self.media_info {
                        let fps_txt = info
                            .video_fps
                            .map(|f| format!("{f:.2} fps"))
                            .unwrap_or_else(|| "? fps".into());
                        let codec_txt = info.video_codec.as_deref().unwrap_or("audio");
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {} · {} · {} · {}",
                                info.resolution_label(),
                                fps_txt,
                                codec_txt,
                                format_timestamp(info.duration),
                                format_bytes(info.file_size_bytes)
                            ))
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(secondary_button("Clear")).clicked() {
                        self.clear_file();
                        return;
                    }
                    if ui.add(secondary_button("Replace")).clicked() {
                        self.spawn_file_picker(ctx);
                    }
                });
            });
        });
    }

    fn render_preview_and_trim(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        info: &MediaInfo,
    ) {
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if info.has_video {
                let avail_w = ui.available_width().max(200.0);
                let preview_h = 310.0_f32.min((avail_w * 9.0 / 16.0).max(200.0));
                let (canvas_rect, canvas_resp) =
                    ui.allocate_exact_size(Vec2::new(avail_w, preview_h), Sense::click());
                let painter = ui.painter_at(canvas_rect);
                painter.rect_filled(canvas_rect, CornerRadius::same(5), BG_BASE);

                if let Some(ref tex) = self.preview_texture {
                    let tex_sz = tex.resolution_vec2();
                    let scale = (canvas_rect.width() / tex_sz.x.max(1.0))
                        .min(canvas_rect.height() / tex_sz.y.max(1.0));
                    let draw_sz = tex_sz * scale;
                    let img_rect = egui::Rect::from_center_size(canvas_rect.center(), draw_sz);
                    painter.image(
                        tex.id(),
                        img_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    painter.text(
                        canvas_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Extracting preview frame…",
                        egui::FontId::proportional(13.0),
                        TEXT_DIM,
                    );
                }

                if canvas_resp.clicked() {
                    self.toggle_playback(ctx);
                }

                if !self.is_playing && self.preview_texture.is_some() {
                    let badge_rect =
                        egui::Rect::from_center_size(canvas_rect.center(), Vec2::new(46.0, 32.0));
                    painter.rect_filled(
                        badge_rect,
                        CornerRadius::same(8),
                        Color32::from_rgba_unmultiplied(14, 16, 20, 185),
                    );
                    painter.text(
                        badge_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "▶",
                        egui::FontId::proportional(16.0),
                        Color32::WHITE,
                    );
                }

                ui.add_space(8.0);
                let ev = render_filmstrip_timeline(
                    ui,
                    info.duration,
                    self.playhead_s,
                    self.is_playing,
                    &mut self.inspector.start_time,
                    &mut self.inspector.end_time,
                    &self.filmstrip_textures,
                );
                match ev {
                    TimelineEvent::None => {}
                    TimelineEvent::Scrubbed(ts) => self.request_scrub_frame(ts, ctx),
                    TimelineEvent::TogglePlay => self.toggle_playback(ctx),
                }
            } else {
                ui.label(
                    egui::RichText::new("Audio-only media loaded — ready for audio extraction.")
                        .color(TEXT_MUTED),
                );
            }
        });
    }

    fn render_active_job_card(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        job: &eightmb_core::engine::JobRecord,
    ) -> Option<String> {
        let mut toast = None;
        card_frame().show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                let title = match job.state {
                    JobState::Queued => "Queued for encoding…",
                    JobState::Running => "Compressing…",
                    JobState::Completed => "Compression Complete",
                    JobState::Failed => "Compression Failed",
                    JobState::Canceled => "Compression Canceled",
                };
                ui.label(
                    egui::RichText::new(title)
                        .strong()
                        .size(14.5)
                        .color(TEXT_PRIMARY),
                );

                if let Some(ref tel) = job.telemetry {
                    let actual = tel
                        .actual_encoder
                        .as_deref()
                        .unwrap_or(&tel.resolved_encoder);
                    let grp = CodecGroup::from_encoder(actual);
                    pill_badge(
                        ui,
                        &codec_friendly_name(actual),
                        if tel.hardware_used == Some(true) {
                            vendor_color(grp)
                        } else {
                            TEXT_MUTED
                        },
                        BG_SURFACE,
                        BORDER_HAIRLINE,
                    );
                    if tel.decoder.hardware_used {
                        pill_badge(
                            ui,
                            &format!("Dec: {}", tel.decoder.name),
                            PURPLE,
                            BG_SURFACE,
                            BORDER_HAIRLINE,
                        );
                    }
                    if tel.fallback_occurred {
                        pill_badge(ui, "CPU Fallback", AMBER, AMBER_BG, AMBER);
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(secondary_button(if self.logs_open {
                            "Hide Logs"
                        } else {
                            "FFmpeg Logs"
                        }))
                        .clicked()
                    {
                        self.logs_open = !self.logs_open;
                    }
                    if !job.state.is_terminal() && ui.add(danger_button("Cancel")).clicked() {
                        engine.cancel_job(&job.task_id);
                    }
                });
            });

            ui.add_space(6.0);
            let frac = (job.progress / 100.0).clamp(0.0, 1.0);
            let bar_color = match job.state {
                JobState::Completed => GREEN,
                JobState::Failed => RED,
                JobState::Canceled => TEXT_DIM,
                _ => ACCENT_BLUE,
            };
            let mut bar_text = format!("{:.1}% · {}", job.progress, job.phase);
            if let Some(sp) = job.speed_x {
                bar_text.push_str(&format!(" · {sp:.2}x"));
            }
            if let Some(eta) = job.eta_seconds
                && job.state == JobState::Running
            {
                bar_text.push_str(&format!(" · ETA {}", format_eta(eta)));
            }
            ui.add(
                egui::ProgressBar::new(frac)
                    .desired_height(18.0)
                    .fill(bar_color)
                    .text(bar_text),
            );

            if job.state == JobState::Completed {
                ui.add_space(8.0);
                let final_b = job.final_size_bytes.unwrap_or(0);
                let orig_b = job.original_size_bytes;
                let reduction = if orig_b > 0 {
                    (1.0 - (final_b as f64 / orig_b as f64)) * 100.0
                } else {
                    0.0
                };
                let elapsed = job
                    .completed_at
                    .zip(job.started_at)
                    .map(|(c, s)| (c - s).max(0.0))
                    .unwrap_or(0.0);

                elevated_frame().fill(GREEN_BG).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{} -> {} ({:.1}% smaller) in {:.1}s",
                                format_bytes(orig_b),
                                format_bytes(final_b),
                                reduction,
                                elapsed
                            ))
                            .strong()
                            .color(GREEN),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(secondary_button("Copy Path")).clicked() {
                                ui.ctx()
                                    .copy_text(job.output_path.to_string_lossy().into_owned());
                                toast = Some("Copied output path".into());
                            }
                            if ui.add(secondary_button("Show in Folder")).clicked() {
                                show_in_folder(&job.output_path);
                            }
                            if ui.add(primary_button("Open Video")).clicked() {
                                open_file_or_folder(&job.output_path);
                            }
                        });
                    });
                    ui.label(
                        egui::RichText::new(job.output_path.to_string_lossy().as_ref())
                            .size(11.5)
                            .color(TEXT_MUTED),
                    );
                });
            } else if let Some(ref err) = job.error {
                ui.add_space(6.0);
                elevated_frame().fill(RED_BG).show(ui, |ui| {
                    ui.label(egui::RichText::new(err).size(12.0).color(RED));
                });
            }

            if self.logs_open {
                ui.add_space(8.0);
                elevated_frame().fill(BG_BASE).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt("compress_live_logs")
                        .max_height(160.0)
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            if job.logs.is_empty() {
                                ui.label(
                                    egui::RichText::new("Waiting for FFmpeg output…")
                                        .monospace()
                                        .size(11.5)
                                        .color(TEXT_DIM),
                                );
                            } else {
                                for line in &job.logs {
                                    ui.label(
                                        egui::RichText::new(line)
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                }
                            }
                        });
                });
            }
        });
        let _ = ACCENT_BG;
        toast
    }
}
