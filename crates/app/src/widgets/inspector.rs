use std::sync::Arc;

use egui::{Color32, CornerRadius, Stroke, Vec2};
use eightmb_core::bitrate::{QualityRating, effective_trim_duration, estimate_bitrate_budget};
use eightmb_core::constants::{CodecGroup, codec_definition};
use eightmb_core::engine::CompressionEngine;
use eightmb_core::pipeline::{
    AudioCodec, CompressJobConfig, ContainerFormat, NvencTune, PresetSpeed, ResolutionMode,
    TargetMode,
};
use eightmb_core::probe::MediaInfo;
use eightmb_core::settings::PresetProfile;

use crate::theme::{
    ACCENT_BLUE, AMBER, AMBER_BG, BG_SURFACE, BORDER_HAIRLINE, GREEN, GREEN_BG, RED, RED_BG,
    TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, elevated_frame, pill_badge, secondary_button,
    section_label, segmented_button, vendor_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorTargetMode {
    Size,
    Bitrate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorResolutionChoice {
    Original,
    Auto,
    Height(u32),
    Custom,
}

impl InspectorResolutionChoice {
    pub fn label(self) -> String {
        match self {
            Self::Original => "Original".into(),
            Self::Auto => "Auto (Bitrate Fit)".into(),
            Self::Height(2160) => "2160p (4K)".into(),
            Self::Height(h) => format!("{h}p"),
            Self::Custom => "Custom W×H".into(),
        }
    }
}

pub struct InspectorState {
    pub initialized_from_profile: bool,
    pub selected_preset: Option<String>,
    pub target_mode: InspectorTargetMode,
    pub target_mb: f64,
    pub target_video_kbps: f64,
    pub video_codec: String,
    pub audio_codec: AudioCodec,
    pub audio_kbps: u32,
    pub preset: PresetSpeed,
    pub tune: NvencTune,
    pub container: ContainerFormat,
    pub resolution_choice: InspectorResolutionChoice,
    pub min_auto_height: u32,
    pub custom_max_width: String,
    pub custom_max_height: String,
    pub max_fps_cap: Option<u32>,
    pub start_time: String,
    pub end_time: String,
    pub prefer_hw_decode: bool,
    pub fast_mp4_finalize: bool,
    pub audio_only: bool,
    pub advanced_open: bool,
    pub save_preset_open: bool,
    pub new_preset_name: String,
}

impl Default for InspectorState {
    fn default() -> Self {
        Self {
            initialized_from_profile: false,
            selected_preset: None,
            target_mode: InspectorTargetMode::Size,
            target_mb: 19.7,
            target_video_kbps: 2500.0,
            video_codec: "h264_nvenc".into(),
            audio_codec: AudioCodec::LibOpus,
            audio_kbps: 128,
            preset: PresetSpeed::P3,
            tune: NvencTune::Hq,
            container: ContainerFormat::Mp4,
            resolution_choice: InspectorResolutionChoice::Original,
            min_auto_height: 240,
            custom_max_width: String::new(),
            custom_max_height: String::new(),
            max_fps_cap: None,
            start_time: String::new(),
            end_time: String::new(),
            prefer_hw_decode: true,
            fast_mp4_finalize: false,
            audio_only: false,
            advanced_open: false,
            save_preset_open: false,
            new_preset_name: String::new(),
        }
    }
}

impl InspectorState {
    pub fn sync_from_engine(&mut self, engine: &Arc<CompressionEngine>) {
        let enabled = engine.enabled_codecs();
        if !self.initialized_from_profile {
            let settings = engine.settings();
            let profile = settings.default_profile();
            self.apply_profile(&profile);
            // If HW probe is done and profile codec isn't available, select preferred
            if !engine.is_hw_probing() && !enabled.contains(&self.video_codec) {
                self.video_codec = engine.hw_info().preferred_codec;
            }
            if !engine.is_hw_probing() {
                self.initialized_from_profile = true;
            }
        }
        if !enabled.is_empty() && !enabled.contains(&self.video_codec) {
            self.video_codec = enabled[0].clone();
        }
    }

    pub fn apply_profile(&mut self, profile: &PresetProfile) {
        self.selected_preset = Some(profile.name.clone());
        self.target_mb = profile.target_mb;
        self.target_mode = InspectorTargetMode::Size;
        self.video_codec = profile.video_codec.clone();
        self.audio_codec = AudioCodec::from_str_lossy(&profile.audio_codec);
        self.audio_kbps = profile.audio_kbps;
        self.preset = PresetSpeed::from_str_lossy(&profile.preset);
        self.tune = NvencTune::from_str_lossy(&profile.tune);
        self.container = ContainerFormat::from_str_lossy(&profile.container);
        self.max_fps_cap = profile.max_output_fps.map(|f| f.round() as u32);
        if profile.auto_resolution {
            self.resolution_choice = InspectorResolutionChoice::Auto;
        } else {
            self.resolution_choice = InspectorResolutionChoice::Original;
        }
    }

    pub fn reset_defaults(&mut self, engine: &Arc<CompressionEngine>) {
        let profile = engine.settings().default_profile();
        self.apply_profile(&profile);
        self.start_time.clear();
        self.end_time.clear();
        self.audio_only = false;
        self.fast_mp4_finalize = false;
        self.prefer_hw_decode = true;
        self.custom_max_width.clear();
        self.custom_max_height.clear();
        let enabled = engine.enabled_codecs();
        if !enabled.is_empty() && !enabled.contains(&self.video_codec) {
            self.video_codec = enabled[0].clone();
        }
    }

    pub fn to_job_config(&self, input_path: std::path::PathBuf) -> CompressJobConfig {
        let target = match self.target_mode {
            InspectorTargetMode::Size => TargetMode::SizeMb(self.target_mb.clamp(0.2, 51200.0)),
            InspectorTargetMode::Bitrate => {
                TargetMode::VideoBitrateKbps(self.target_video_kbps.clamp(48.0, 200_000.0))
            }
        };
        let resolution = match self.resolution_choice {
            InspectorResolutionChoice::Original => ResolutionMode::Original,
            InspectorResolutionChoice::Auto => ResolutionMode::Auto {
                min_height: self.min_auto_height,
            },
            InspectorResolutionChoice::Height(h) => ResolutionMode::Height(h),
            InspectorResolutionChoice::Custom => ResolutionMode::Custom {
                max_width: self
                    .custom_max_width
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v >= 16),
                max_height: self
                    .custom_max_height
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|&v| v >= 16),
            },
        };
        CompressJobConfig {
            input_path,
            output_path: None,
            output_dir: None,
            target,
            video_codec: self.video_codec.clone(),
            audio_codec: self.audio_codec,
            audio_bitrate_kbps: self.audio_kbps,
            preset: self.preset,
            tune: self.tune,
            container: self.container,
            resolution,
            max_output_fps: self.max_fps_cap.map(|f| f as f64),
            start_time: (!self.start_time.trim().is_empty()).then(|| self.start_time.trim().into()),
            end_time: (!self.end_time.trim().is_empty()).then(|| self.end_time.trim().into()),
            prefer_hw_decode: self.prefer_hw_decode,
            fast_mp4_finalize: self.fast_mp4_finalize,
            audio_only: self.audio_only,
        }
    }
}

pub enum InspectorAction {
    None,
    Toast(String),
    Error(String),
}

pub fn render_inspector(
    ui: &mut egui::Ui,
    engine: &Arc<CompressionEngine>,
    state: &mut InspectorState,
    media_info: Option<&MediaInfo>,
) -> InspectorAction {
    let mut action = InspectorAction::None;
    state.sync_from_engine(engine);

    let settings = engine.settings();
    let enabled_codecs = engine.enabled_codecs();
    let hw_info = engine.hw_info();

    // 1. Preset profile bar
    section_label(ui, "Preset Profile");
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let current_name = state
            .selected_preset
            .clone()
            .unwrap_or_else(|| "Custom".into());
        egui::ComboBox::from_id_salt("inspector_preset_combo")
            .selected_text(current_name)
            .width(ui.available_width() - 96.0)
            .show_ui(ui, |ui| {
                for p in &settings.preset_profiles {
                    let selected = state.selected_preset.as_deref() == Some(p.name.as_str());
                    if ui.selectable_label(selected, &p.name).clicked() {
                        state.apply_profile(p);
                        if !enabled_codecs.is_empty()
                            && !enabled_codecs.contains(&state.video_codec)
                        {
                            state.video_codec = enabled_codecs[0].clone();
                        }
                    }
                }
            });
        if ui
            .add(secondary_button("Save").min_size(Vec2::new(42.0, 24.0)))
            .clicked()
        {
            state.save_preset_open = !state.save_preset_open;
            if state.new_preset_name.is_empty() {
                state.new_preset_name = format!("Custom {:.1} MB", state.target_mb);
            }
        }
        if ui
            .add(secondary_button("Reset").min_size(Vec2::new(44.0, 24.0)))
            .clicked()
        {
            state.reset_defaults(engine);
        }
    });

    if state.save_preset_open {
        ui.add_space(4.0);
        elevated_frame().show(ui, |ui| {
            ui.label(
                egui::RichText::new("Save current settings as preset:")
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.new_preset_name)
                        .desired_width(ui.available_width() - 68.0)
                        .hint_text("Preset name"),
                );
                if ui.add(secondary_button("Create")).clicked() {
                    let profile = PresetProfile {
                        name: state.new_preset_name.trim().to_string(),
                        target_mb: state.target_mb,
                        video_codec: state.video_codec.clone(),
                        audio_codec: state.audio_codec.as_ffmpeg_str().unwrap_or("none").into(),
                        preset: state.preset.as_str().into(),
                        audio_kbps: state.audio_kbps,
                        container: state.container.ext().into(),
                        tune: state.tune.as_str().into(),
                        max_output_fps: state.max_fps_cap.map(|f| f as f64),
                        auto_resolution: state.resolution_choice == InspectorResolutionChoice::Auto,
                    };
                    match engine.upsert_preset_profile(profile.clone(), true) {
                        Ok(_) => {
                            state.selected_preset = Some(profile.name);
                            state.save_preset_open = false;
                            action = InspectorAction::Toast("Preset saved".into());
                        }
                        Err(e) => {
                            action = InspectorAction::Error(e.to_string());
                        }
                    }
                }
            });
        });
    }

    ui.add_space(10.0);

    // 2. Target mode & quick size pills
    section_label(ui, "Target Output");
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let half = (ui.available_width() - 6.0) * 0.5;
        if ui
            .add(
                segmented_button(
                    "Target Size (MB)",
                    state.target_mode == InspectorTargetMode::Size,
                )
                .min_size(Vec2::new(half, 26.0)),
            )
            .clicked()
        {
            state.target_mode = InspectorTargetMode::Size;
            state.selected_preset = None;
        }
        if ui
            .add(
                segmented_button(
                    "Fixed Bitrate (kbps)",
                    state.target_mode == InspectorTargetMode::Bitrate,
                )
                .min_size(Vec2::new(half, 26.0)),
            )
            .clicked()
        {
            state.target_mode = InspectorTargetMode::Bitrate;
            state.selected_preset = None;
        }
    });

    ui.add_space(6.0);
    match state.target_mode {
        InspectorTargetMode::Size => {
            ui.horizontal_wrapped(|ui| {
                for &mb in &settings.size_buttons {
                    let active = (state.target_mb - mb).abs() < 0.01;
                    let label = if (mb - mb.round()).abs() < 0.001 {
                        format!("{} MB", mb as u32)
                    } else {
                        format!("{mb} MB")
                    };
                    if ui.add(segmented_button(&label, active)).clicked() {
                        state.target_mb = mb;
                        state.selected_preset = None;
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Exact size:")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                if ui
                    .add(
                        egui::DragValue::new(&mut state.target_mb)
                            .range(0.5..=51200.0)
                            .speed(0.2)
                            .suffix(" MB"),
                    )
                    .changed()
                {
                    state.selected_preset = None;
                }
            });
        }
        InspectorTargetMode::Bitrate => {
            ui.horizontal_wrapped(|ui| {
                for kbps in [500.0, 1000.0, 2500.0, 5000.0, 8000.0, 12000.0] {
                    let active = (state.target_video_kbps - kbps).abs() < 1.0;
                    let label = if kbps >= 1000.0 {
                        format!("{:.1} Mbps", kbps / 1000.0)
                    } else {
                        format!("{} kbps", kbps as u32)
                    };
                    if ui.add(segmented_button(&label, active)).clicked() {
                        state.target_video_kbps = kbps;
                    }
                }
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Video bitrate:")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                ui.add(
                    egui::DragValue::new(&mut state.target_video_kbps)
                        .range(48.0..=200_000.0)
                        .speed(25.0)
                        .suffix(" kbps"),
                );
            });
        }
    }

    // 3. Bitrate quality budget meter (when media loaded)
    if let Some(info) = media_info {
        let trim_dur = effective_trim_duration(
            info.duration,
            (!state.start_time.trim().is_empty()).then_some(state.start_time.as_str()),
            (!state.end_time.trim().is_empty()).then_some(state.end_time.as_str()),
        )
        .unwrap_or(info.duration);

        let cur_h = match state.resolution_choice {
            InspectorResolutionChoice::Height(h) => Some(h),
            _ => None,
        };
        let est = estimate_bitrate_budget(
            trim_dur,
            state.target_mb,
            state.target_mode == InspectorTargetMode::Bitrate,
            state.target_video_kbps,
            state.audio_kbps,
            info.has_audio,
            !state.audio_only && state.audio_codec != AudioCodec::None,
            info.effective_width(),
            info.effective_height(),
            state.max_fps_cap.map(|f| f as f64).or(info.video_fps),
            cur_h,
            &state.video_codec,
        );

        ui.add_space(8.0);
        elevated_frame().show(ui, |ui| {
            let (fg, bg, border, fill_frac) = match est.rating {
                QualityRating::Great => (GREEN, GREEN_BG, GREEN, 1.0),
                QualityRating::Good => (ACCENT_BLUE, crate::theme::ACCENT_BG, ACCENT_BLUE, 0.72),
                QualityRating::Tight => (AMBER, AMBER_BG, AMBER, 0.42),
                QualityRating::VeryLow => (RED, RED_BG, RED, 0.20),
            };
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Video budget ~{} kbps",
                        est.video_kbps.round() as u32
                    ))
                    .strong()
                    .color(TEXT_PRIMARY),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill_badge(ui, est.rating.label(), fg, bg, border);
                });
            });
            ui.add_space(4.0);
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, CornerRadius::same(2), BG_SURFACE);
            let fill_rect = egui::Rect::from_min_max(
                rect.min,
                egui::pos2(rect.min.x + rect.width() * fill_frac, rect.max.y),
            );
            painter.rect_filled(fill_rect, CornerRadius::same(2), fg);

            ui.add_space(4.0);
            let orig_mb = info.file_size_bytes as f64 / (1024.0 * 1024.0);
            ui.label(
                egui::RichText::new(format!(
                    "{orig_mb:.1} MB -> {:.1} MB · Audio {} kbps · Duration {:.1}s",
                    est.expected_mb, est.effective_audio_kbps, est.duration_s
                ))
                .size(11.5)
                .color(TEXT_MUTED),
            );

            if !state.audio_only
                && state.resolution_choice != InspectorResolutionChoice::Auto
                && (est.suggested_height.is_some() || est.suggest_fps_30)
            {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if let Some(sh) = est.suggested_height
                        && ui.add(secondary_button(&format!("Use {sh}p"))).clicked()
                    {
                        state.resolution_choice = InspectorResolutionChoice::Height(sh);
                    }
                    if est.suggest_fps_30
                        && state.max_fps_cap != Some(30)
                        && ui.add(secondary_button("Cap 30 fps")).clicked()
                    {
                        state.max_fps_cap = Some(30);
                    }
                    if ui.add(secondary_button("Auto-Resolution")).clicked() {
                        state.resolution_choice = InspectorResolutionChoice::Auto;
                    }
                });
            }
        });
    }

    ui.add_space(10.0);
    section_label(ui, "Encoding Pipeline");
    ui.add_space(4.0);

    // 4. Core options grid
    egui::Grid::new("inspector_core_grid")
        .num_columns(2)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Video Codec").color(TEXT_MUTED));
            let current_def = codec_definition(&state.video_codec);
            let selected_label = current_def
                .map(|d| d.label.to_string())
                .unwrap_or_else(|| state.video_codec.clone());
            egui::ComboBox::from_id_salt("inspector_codec_combo")
                .selected_text(selected_label)
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for group in [
                        CodecGroup::Nvidia,
                        CodecGroup::Intel,
                        CodecGroup::Vaapi,
                        CodecGroup::Cpu,
                    ] {
                        let items: Vec<_> = enabled_codecs
                            .iter()
                            .filter_map(|id| codec_definition(id))
                            .filter(|def| def.group == group)
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        ui.label(
                            egui::RichText::new(group.label())
                                .size(11.0)
                                .strong()
                                .color(vendor_color(group)),
                        );
                        for def in items {
                            let selected = state.video_codec == def.id;
                            if ui.selectable_label(selected, def.label).clicked() {
                                state.video_codec = def.id.to_string();
                                state.selected_preset = None;
                            }
                        }
                        ui.separator();
                    }
                });
            ui.end_row();

            if !state.audio_only {
                ui.label(egui::RichText::new("Speed / Preset").color(TEXT_MUTED));
                egui::ComboBox::from_id_salt("inspector_preset_speed")
                    .selected_text(state.preset.label())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for &p in PresetSpeed::ALL {
                            if ui.selectable_label(state.preset == p, p.label()).clicked() {
                                state.preset = p;
                                state.selected_preset = None;
                            }
                        }
                    });
                ui.end_row();

                ui.label(egui::RichText::new("Resolution").color(TEXT_MUTED));
                egui::ComboBox::from_id_salt("inspector_res_combo")
                    .selected_text(state.resolution_choice.label())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        let choices = [
                            InspectorResolutionChoice::Original,
                            InspectorResolutionChoice::Auto,
                            InspectorResolutionChoice::Height(2160),
                            InspectorResolutionChoice::Height(1440),
                            InspectorResolutionChoice::Height(1080),
                            InspectorResolutionChoice::Height(720),
                            InspectorResolutionChoice::Height(480),
                            InspectorResolutionChoice::Height(360),
                            InspectorResolutionChoice::Height(240),
                            InspectorResolutionChoice::Custom,
                        ];
                        for c in choices {
                            if ui
                                .selectable_label(state.resolution_choice == c, c.label())
                                .clicked()
                            {
                                state.resolution_choice = c;
                            }
                        }
                    });
                ui.end_row();

                if state.resolution_choice == InspectorResolutionChoice::Auto {
                    ui.label(egui::RichText::new("Auto Floor").color(TEXT_MUTED));
                    egui::ComboBox::from_id_salt("inspector_auto_floor")
                        .selected_text(format!("{}p", state.min_auto_height))
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for h in [240u32, 360, 480, 720] {
                                if ui
                                    .selectable_label(state.min_auto_height == h, format!("{h}p"))
                                    .clicked()
                                {
                                    state.min_auto_height = h;
                                }
                            }
                        });
                    ui.end_row();
                } else if state.resolution_choice == InspectorResolutionChoice::Custom {
                    ui.label(egui::RichText::new("Max W × H").color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut state.custom_max_width)
                                .desired_width(68.0)
                                .hint_text("Width"),
                        );
                        ui.label("×");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.custom_max_height)
                                .desired_width(68.0)
                                .hint_text("Height"),
                        );
                    });
                    ui.end_row();
                }

                ui.label(egui::RichText::new("Frame Rate").color(TEXT_MUTED));
                let fps_label = state
                    .max_fps_cap
                    .map(|f| format!("Cap {f} fps"))
                    .unwrap_or_else(|| "Original".into());
                egui::ComboBox::from_id_salt("inspector_fps_combo")
                    .selected_text(fps_label)
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(state.max_fps_cap.is_none(), "Original (uncapped)")
                            .clicked()
                        {
                            state.max_fps_cap = None;
                        }
                        for f in [60u32, 30, 24] {
                            if ui
                                .selectable_label(
                                    state.max_fps_cap == Some(f),
                                    format!("Cap {f} fps"),
                                )
                                .clicked()
                            {
                                state.max_fps_cap = Some(f);
                            }
                        }
                    });
                ui.end_row();

                ui.label(egui::RichText::new("Container").color(TEXT_MUTED));
                ui.horizontal(|ui| {
                    if ui
                        .add(segmented_button(
                            "MP4",
                            state.container == ContainerFormat::Mp4,
                        ))
                        .clicked()
                    {
                        state.container = ContainerFormat::Mp4;
                    }
                    if ui
                        .add(segmented_button(
                            "MKV",
                            state.container == ContainerFormat::Mkv,
                        ))
                        .clicked()
                    {
                        state.container = ContainerFormat::Mkv;
                    }
                    ui.checkbox(&mut state.audio_only, "Audio only");
                });
                ui.end_row();
            } else {
                ui.label(egui::RichText::new("Mode").color(TEXT_MUTED));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut state.audio_only, "Extract audio only (.m4a)");
                });
                ui.end_row();
            }
        });

    if !state.audio_only
        && state.container == ContainerFormat::Mp4
        && state.audio_codec == AudioCodec::LibOpus
    {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Note: MP4 auto-switches Opus to AAC for universal Discord/player playback.",
            )
            .size(11.5)
            .color(AMBER),
        );
    }

    if engine.is_hw_probing() {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("Probing hardware encoders…")
                .size(11.5)
                .color(TEXT_DIM),
        );
    } else {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(format!(
                "Detected runtime: {}",
                hw_info.hw_type.to_uppercase()
            ))
            .size(11.5)
            .color(TEXT_DIM),
        );
    }

    ui.add_space(8.0);
    // 5. Collapsible Advanced Options
    let adv_header = egui::CollapsingHeader::new(
        egui::RichText::new("Advanced Options")
            .strong()
            .color(TEXT_PRIMARY),
    )
    .default_open(false)
    .show(ui, |ui| {
        egui::Grid::new("inspector_advanced_grid")
            .num_columns(2)
            .spacing([10.0, 8.0])
            .show(ui, |ui| {
                ui.label(egui::RichText::new("Audio Codec").color(TEXT_MUTED));
                egui::ComboBox::from_id_salt("adv_audio_codec")
                    .selected_text(state.audio_codec.label())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        for ac in [AudioCodec::LibOpus, AudioCodec::Aac, AudioCodec::None] {
                            if ui
                                .selectable_label(state.audio_codec == ac, ac.label())
                                .clicked()
                            {
                                state.audio_codec = ac;
                            }
                        }
                    });
                ui.end_row();

                if state.audio_codec != AudioCodec::None {
                    ui.label(egui::RichText::new("Audio Bitrate").color(TEXT_MUTED));
                    egui::ComboBox::from_id_salt("adv_audio_kbps")
                        .selected_text(format!("{} kbps", state.audio_kbps))
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for kb in [32u32, 48, 64, 96, 128, 160, 192, 256] {
                                if ui
                                    .selectable_label(state.audio_kbps == kb, format!("{kb} kbps"))
                                    .clicked()
                                {
                                    state.audio_kbps = kb;
                                }
                            }
                        });
                    ui.end_row();
                }

                if state.video_codec.ends_with("_nvenc") {
                    ui.label(egui::RichText::new("NVENC Tune").color(TEXT_MUTED));
                    egui::ComboBox::from_id_salt("adv_nvenc_tune")
                        .selected_text(state.tune.label())
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for &t in NvencTune::ALL {
                                if ui.selectable_label(state.tune == t, t.label()).clicked() {
                                    state.tune = t;
                                }
                            }
                        });
                    ui.end_row();
                }

                ui.label(egui::RichText::new("Trim Range").color(TEXT_MUTED));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.start_time)
                            .desired_width(72.0)
                            .hint_text("Start (s)"),
                    );
                    ui.label("->");
                    ui.add(
                        egui::TextEdit::singleline(&mut state.end_time)
                            .desired_width(72.0)
                            .hint_text("End (s)"),
                    );
                });
                ui.end_row();
            });

        ui.add_space(4.0);
        ui.checkbox(
            &mut state.prefer_hw_decode,
            "Prefer hardware decoding (CUDA / QSV)",
        );
        ui.checkbox(
            &mut state.fast_mp4_finalize,
            "Fast MP4 finalize (fragmented MP4, skips faststart)",
        );
    });
    state.advanced_open = adv_header.fully_open();

    let _ = (Color32::TRANSPARENT, Stroke::NONE, BORDER_HAIRLINE);
    action
}
