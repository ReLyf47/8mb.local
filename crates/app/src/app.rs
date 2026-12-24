use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Margin, Stroke, Vec2};
use eightmb_core::constants::{CodecGroup, is_video_path};
use eightmb_core::engine::{CompressionEngine, EngineEvent, JobState};
use eightmb_core::version::display_version;

use crate::theme::{
    ACCENT_BG, ACCENT_BLUE, BG_BASE, BG_PANEL, BG_RAIL, BG_SURFACE, BORDER_HAIRLINE, GREEN, RED,
    RED_BG, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, apply_workstation_theme, pill_badge, vendor_color,
};
use crate::views::batch::{BatchView, BatchViewOutput};
use crate::views::compress::{CompressView, CompressViewOutput};
use crate::views::history::HistoryView;
use crate::views::open_file_or_folder;
use crate::views::queue::QueueView;
use crate::views::settings::SettingsView;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Compress,
    Batch,
    Queue,
    History,
    Settings,
}

impl NavTab {
    fn label(self) -> &'static str {
        match self {
            Self::Compress => "Compress",
            Self::Batch => "Batch",
            Self::Queue => "Queue",
            Self::History => "History",
            Self::Settings => "Settings",
        }
    }

    const ALL: &'static [Self] = &[
        Self::Compress,
        Self::Batch,
        Self::Queue,
        Self::History,
        Self::Settings,
    ];
}

struct Toast {
    message: String,
    is_error: bool,
    until: Instant,
}

pub struct EightMbApp {
    engine: Arc<CompressionEngine>,
    active_tab: NavTab,
    compress_view: CompressView,
    batch_view: BatchView,
    queue_view: QueueView,
    history_view: HistoryView,
    settings_view: SettingsView,
    logo_texture: Option<egui::TextureHandle>,
    toast: Option<Toast>,
    initial_files: Vec<PathBuf>,
    initialized: bool,
}

impl EightMbApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        engine: Arc<CompressionEngine>,
        initial_files: Vec<PathBuf>,
    ) -> Self {
        apply_workstation_theme(&cc.egui_ctx);
        let ctx_clone = cc.egui_ctx.clone();
        engine.set_wakeup(Arc::new(move || ctx_clone.request_repaint()));

        let logo_texture = load_embedded_logo(&cc.egui_ctx);

        Self {
            engine,
            active_tab: if initial_files.len() > 1 {
                NavTab::Batch
            } else {
                NavTab::Compress
            },
            compress_view: CompressView::default(),
            batch_view: BatchView::default(),
            queue_view: QueueView::default(),
            history_view: HistoryView::default(),
            settings_view: SettingsView::default(),
            logo_texture,
            toast: None,
            initial_files,
            initialized: false,
        }
    }

    fn show_toast(&mut self, message: String, is_error: bool) {
        self.toast = Some(Toast {
            message,
            is_error,
            until: Instant::now() + Duration::from_secs(if is_error { 7 } else { 4 }),
        });
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| p.is_file() && is_video_path(p))
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if dropped.len() == 1 && self.active_tab != NavTab::Batch {
            self.active_tab = NavTab::Compress;
            self.compress_view.load_file(dropped[0].clone(), ctx);
        } else {
            self.active_tab = NavTab::Batch;
            self.batch_view.add_files(dropped, ctx);
        }
    }
}

impl eframe::App for EightMbApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.initialized {
            self.initialized = true;
            if self.initial_files.len() == 1 {
                self.compress_view
                    .load_file(self.initial_files[0].clone(), ctx);
            } else if self.initial_files.len() > 1 {
                self.batch_view.add_files(self.initial_files.clone(), ctx);
            }
        }

        for ev in self.engine.drain_events() {
            if let EngineEvent::JobFinished(task_id) = ev
                && self.engine.settings().auto_open_folder_on_done
                && let Some(job) = self.engine.job_snapshot(&task_id)
                && job.state == JobState::Completed
                && let Some(parent) = job.output_path.parent()
            {
                open_file_or_folder(parent);
            }
        }

        if let Some(ref t) = self.toast
            && Instant::now() >= t.until
        {
            self.toast = None;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_dropped_files(&ctx);

        // Global navigation shortcuts Ctrl+1..5
        if !ctx.egui_wants_keyboard_input() {
            ctx.input(|i| {
                if i.modifiers.command {
                    if i.key_pressed(egui::Key::Num1) {
                        self.active_tab = NavTab::Compress;
                    } else if i.key_pressed(egui::Key::Num2) {
                        self.active_tab = NavTab::Batch;
                    } else if i.key_pressed(egui::Key::Num3) {
                        self.active_tab = NavTab::Queue;
                    } else if i.key_pressed(egui::Key::Num4) {
                        self.active_tab = NavTab::History;
                    } else if i.key_pressed(egui::Key::Num5) {
                        self.active_tab = NavTab::Settings;
                    }
                }
            });
        }

        let (queued, running, _) = self.engine.queue_counts();
        let active_total = queued + running;

        // Left Navigation Rail
        egui::Panel::left("nav_rail")
            .exact_size(192.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(BG_RAIL)
                    .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
                    .inner_margin(Margin::same(12)),
            )
            .show(ui, |ui| {
                // Brand Header
                ui.horizontal(|ui| {
                    if let Some(ref tex) = self.logo_texture {
                        ui.image((tex.id(), Vec2::splat(28.0)));
                    }
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("8mb.local")
                                .size(16.0)
                                .strong()
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            egui::RichText::new(format!("v{}", display_version()))
                                .size(11.0)
                                .color(TEXT_DIM),
                        );
                    });
                });

                ui.add_space(16.0);

                // Navigation Tabs
                for &tab in NavTab::ALL {
                    let is_active = self.active_tab == tab;
                    let fill = if is_active {
                        ACCENT_BG
                    } else {
                        Color32::TRANSPARENT
                    };
                    let stroke = if is_active {
                        Stroke::new(1.0, ACCENT_BLUE)
                    } else {
                        Stroke::NONE
                    };
                    let text_col = if is_active {
                        Color32::WHITE
                    } else {
                        TEXT_MUTED
                    };

                    let mut label = tab.label().to_string();
                    if tab == NavTab::Queue && active_total > 0 {
                        label = format!("Queue  [{active_total}]");
                    }

                    let btn = egui::Button::new(
                        egui::RichText::new(label)
                            .size(13.5)
                            .strong()
                            .color(text_col),
                    )
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(CornerRadius::same(5))
                    .min_size(Vec2::new(ui.available_width(), 34.0));

                    if ui.add(btn).clicked() {
                        self.active_tab = tab;
                    }
                    ui.add_space(3.0);
                }

                // Bottom Status Dock
                ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                    let hw = self.engine.hw_info();
                    let caps = self.engine.system_caps();
                    let fw = self.engine.folder_watch_status();

                    egui::Frame::new()
                        .fill(BG_SURFACE)
                        .stroke(Stroke::new(1.0, BORDER_HAIRLINE))
                        .corner_radius(CornerRadius::same(5))
                        .inner_margin(Margin::same(8))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            if self.engine.is_hw_probing() {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(
                                        egui::RichText::new("Probing GPU…")
                                            .size(11.5)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            } else {
                                let grp = CodecGroup::from_encoder(&hw.preferred_codec);
                                let dot_col = vendor_color(grp);
                                ui.horizontal(|ui| {
                                    let (dot_r, _) = ui.allocate_exact_size(
                                        Vec2::splat(8.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(dot_r.center(), 4.0, dot_col);
                                    ui.label(
                                        egui::RichText::new(hw.hw_type.to_uppercase())
                                            .size(11.5)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                });
                                if let Some(gpu) = caps.gpus.first() {
                                    ui.label(
                                        egui::RichText::new(&gpu.name).size(10.5).color(TEXT_DIM),
                                    );
                                } else {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} threads",
                                            caps.cores_logical
                                        ))
                                        .size(10.5)
                                        .color(TEXT_DIM),
                                    );
                                }
                            }
                            if fw.running {
                                ui.add_space(2.0);
                                ui.label(
                                    egui::RichText::new("● Folder Watch active")
                                        .size(10.5)
                                        .color(GREEN),
                                );
                            }
                        });

                    if active_total > 0 {
                        ui.add_space(6.0);
                        let jobs = self.engine.jobs_snapshot();
                        if let Some(active) = jobs.iter().find(|j| j.state == JobState::Running) {
                            egui::Frame::new()
                                .fill(ACCENT_BG)
                                .stroke(Stroke::new(1.0, ACCENT_BLUE))
                                .corner_radius(CornerRadius::same(5))
                                .inner_margin(Margin::same(8))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.label(
                                        egui::RichText::new(&active.filename)
                                            .size(11.0)
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );
                                    ui.add(
                                        egui::ProgressBar::new(
                                            (active.progress / 100.0).clamp(0.0, 1.0),
                                        )
                                        .desired_height(10.0)
                                        .fill(ACCENT_BLUE)
                                        .show_percentage(),
                                    );
                                });
                        }
                    }
                });
            });

        // Main Content Panel
        let content_margin = match self.active_tab {
            NavTab::Compress | NavTab::Batch => Margin::ZERO,
            _ => Margin::same(16),
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_BASE)
                    .inner_margin(content_margin),
            )
            .show(ui, |ui| match self.active_tab {
                NavTab::Compress => match self.compress_view.ui(ui, &self.engine) {
                    CompressViewOutput::None => {}
                    CompressViewOutput::Toast(m) => self.show_toast(m, false),
                    CompressViewOutput::Error(e) => self.show_toast(e, true),
                    CompressViewOutput::SwitchToBatch(files) => {
                        self.batch_view.add_files(files, &ctx);
                        self.active_tab = NavTab::Batch;
                    }
                },
                NavTab::Batch => match self.batch_view.ui(ui, &self.engine) {
                    BatchViewOutput::None => {}
                    BatchViewOutput::Toast(m) => self.show_toast(m, false),
                    BatchViewOutput::Error(e) => self.show_toast(e, true),
                },
                NavTab::Queue => self.queue_view.ui(ui, &self.engine),
                NavTab::History => {
                    if let Some(msg) = self.history_view.ui(ui, &self.engine) {
                        self.show_toast(msg, false);
                    }
                }
                NavTab::Settings => {
                    let (t, e) = self.settings_view.ui(ui, &self.engine);
                    if let Some(msg) = t {
                        self.show_toast(msg, false);
                    }
                    if let Some(err) = e {
                        self.show_toast(err, true);
                    }
                }
            });

        // Global file-hover drag overlay
        let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());
        if hovering_files {
            let screen = ctx.content_rect();
            let painter = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("drag_overlay"),
            ));
            painter.rect_filled(
                screen,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(14, 16, 20, 180),
            );
            painter.rect_stroke(
                screen.shrink(16.0),
                CornerRadius::same(12),
                Stroke::new(2.5, ACCENT_BLUE),
                egui::StrokeKind::Inside,
            );
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                "Drop video(s) to load",
                egui::FontId::proportional(22.0),
                Color32::WHITE,
            );
        }

        // Transient Toast overlay
        if let Some(ref t) = self.toast {
            let screen = ctx.content_rect();
            let fg = if t.is_error { RED } else { GREEN };
            let bg = if t.is_error { RED_BG } else { BG_PANEL };
            egui::Area::new(egui::Id::unique("toast_overlay"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(screen.max.x - 320.0, screen.min.y + 14.0))
                .show(&ctx, |ui| {
                    ui.set_max_width(300.0);
                    pill_badge(ui, &t.message, fg, bg, fg);
                });
        }
    }

    fn on_exit(&mut self) {
        self.compress_view.stop_playback();
        self.engine.shutdown();
    }
}

fn load_embedded_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let png_bytes = include_bytes!("../../../assets/icon.png");
    let img = image::load_from_memory(png_bytes).ok()?.to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("8mb_logo", color_img, egui::TextureOptions::LINEAR))
}
