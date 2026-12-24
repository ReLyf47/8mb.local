use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use eightmb_core::constants::{CODEC_DEFINITIONS, CodecGroup};
use eightmb_core::engine::CompressionEngine;
use eightmb_core::settings::{
    AppSettings, ExistingFilesPolicy, FolderWatchConfig, FolderWatchOutputMode, OriginalBehavior,
    OutputMode, PresetProfile,
};

use crate::theme::{
    ACCENT_BG, ACCENT_BLUE, AMBER, AMBER_BG, GREEN, GREEN_BG, RED, RED_BG, TEXT_DIM, TEXT_MUTED,
    TEXT_PRIMARY, card_frame, danger_button, elevated_frame, pill_badge, primary_button,
    secondary_button, section_label, segmented_button, vendor_color,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSubTab {
    Hardware,
    Presets,
    Codecs,
    General,
    FolderWatch,
}

enum FolderPickTarget {
    CustomOutput,
    WatchInput,
    WatchOutput,
}

pub struct SettingsView {
    tab: SettingsSubTab,
    new_size_mb: f64,
    codec_draft: Option<BTreeMap<String, bool>>,
    fw_draft: Option<FolderWatchConfig>,
    custom_out_draft: Option<String>,
    concurrency_manual_val: usize,
    folder_pick_rx: Option<(FolderPickTarget, mpsc::Receiver<Option<PathBuf>>)>,
}

impl Default for SettingsView {
    fn default() -> Self {
        Self {
            tab: SettingsSubTab::Hardware,
            new_size_mb: 25.0,
            codec_draft: None,
            fw_draft: None,
            custom_out_draft: None,
            concurrency_manual_val: 4,
            folder_pick_rx: None,
        }
    }
}

impl SettingsView {
    fn spawn_folder_picker(&mut self, target: FolderPickTarget, ctx: egui::Context) {
        let (tx, rx) = mpsc::channel();
        self.folder_pick_rx = Some((target, rx));
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new().pick_folder();
            let _ = tx.send(picked);
            ctx.request_repaint();
        });
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
    ) -> (Option<String>, Option<String>) {
        let mut toast = None;
        let mut error = None;

        // Poll folder dialog
        if let Some((ref target, ref rx)) = self.folder_pick_rx
            && let Ok(picked_opt) = rx.try_recv()
        {
            if let Some(path) = picked_opt {
                let s = path.to_string_lossy().into_owned();
                match target {
                    FolderPickTarget::CustomOutput => {
                        self.custom_out_draft = Some(s);
                    }
                    FolderPickTarget::WatchInput => {
                        if let Some(ref mut fw) = self.fw_draft {
                            fw.input_folder = s;
                        }
                    }
                    FolderPickTarget::WatchOutput => {
                        if let Some(ref mut fw) = self.fw_draft {
                            fw.output_folder = s;
                        }
                    }
                }
            }
            self.folder_pick_rx = None;
        }

        ui.horizontal(|ui| {
            ui.heading(egui::RichText::new("Settings").strong().color(TEXT_PRIMARY));
            ui.add_space(16.0);
            for (t, label) in [
                (SettingsSubTab::Hardware, "Hardware & Tests"),
                (SettingsSubTab::Presets, "Presets & Sizes"),
                (SettingsSubTab::Codecs, "Codecs"),
                (SettingsSubTab::General, "General & Output"),
                (SettingsSubTab::FolderWatch, "Folder Watch"),
            ] {
                if ui.add(segmented_button(label, self.tab == t)).clicked() {
                    self.tab = t;
                }
            }
        });

        ui.add_space(10.0);

        egui::ScrollArea::vertical()
            .id_salt("settings_scroll")
            .show(ui, |ui| match self.tab {
                SettingsSubTab::Hardware => self.render_hardware_tab(ui, engine, &mut toast),
                SettingsSubTab::Presets => {
                    self.render_presets_tab(ui, engine, &mut toast, &mut error)
                }
                SettingsSubTab::Codecs => {
                    self.render_codecs_tab(ui, engine, &mut toast, &mut error)
                }
                SettingsSubTab::General => {
                    self.render_general_tab(ui, engine, &mut toast, &mut error)
                }
                SettingsSubTab::FolderWatch => {
                    self.render_folder_watch_tab(ui, engine, &mut toast, &mut error)
                }
            });

        (toast, error)
    }

    fn render_hardware_tab(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        toast: &mut Option<String>,
    ) {
        let caps = engine.system_caps();
        let hw = engine.hw_info();
        let conc = engine.concurrency_details();
        let probing = engine.is_hw_probing();

        ui.columns(2, |cols| {
            card_frame().show(&mut cols[0], |ui| {
                section_label(ui, "Host System");
                ui.add_space(6.0);
                egui::Grid::new("sys_caps_grid")
                    .num_columns(2)
                    .spacing([12.0, 5.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("OS").color(TEXT_MUTED));
                        ui.label(&caps.os_name);
                        ui.end_row();

                        ui.label(egui::RichText::new("CPU").color(TEXT_MUTED));
                        ui.label(format!(
                            "{} ({}P / {}L)",
                            caps.cpu_brand, caps.cores_physical, caps.cores_logical
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("Memory").color(TEXT_MUTED));
                        ui.label(format!(
                            "{:.1} GB free / {:.1} GB total",
                            caps.mem_available_gb, caps.mem_total_gb
                        ));
                        ui.end_row();

                        ui.label(egui::RichText::new("Concurrency").color(TEXT_MUTED));
                        ui.label(format!("{} job(s) ({})", conc.concurrency, conc.mode));
                        ui.end_row();

                        ui.label(egui::RichText::new("FFmpeg").color(TEXT_MUTED));
                        ui.label(
                            caps.ffmpeg_version
                                .as_deref()
                                .unwrap_or("Not found on PATH"),
                        );
                        ui.end_row();
                    });
            });

            card_frame().show(&mut cols[1], |ui| {
                section_label(ui, "Graphics & Video Acceleration");
                ui.add_space(6.0);
                if caps.gpus.is_empty() && caps.dri_devices.is_empty() {
                    if hw.hw_type != "cpu" && !hw.hw_type.is_empty() {
                        ui.horizontal(|ui| {
                            pill_badge(
                                ui,
                                &hw.hw_type.to_uppercase(),
                                ACCENT_BLUE,
                                ACCENT_BG,
                                ACCENT_BLUE,
                            );
                            ui.label("Hardware video acceleration active");
                        });
                    } else {
                        ui.label(
                            egui::RichText::new(
                                "No dedicated GPU or hardware accelerator detected (CPU fallback active).",
                            )
                            .color(TEXT_MUTED),
                        );
                    }
                } else {
                    for gpu in &caps.gpus {
                        ui.horizontal(|ui| {
                            pill_badge(ui, "NVIDIA", GREEN, GREEN_BG, GREEN);
                            ui.label(format!(
                                "{} · {} MB free / {} MB (Driver {})",
                                gpu.name,
                                gpu.memory_free_mb,
                                gpu.memory_total_mb,
                                gpu.driver_version.as_deref().unwrap_or("?")
                            ));
                        });
                    }
                    for dev in &caps.dri_devices {
                        ui.horizontal(|ui| {
                            pill_badge(
                                ui,
                                &dev.vendor.to_uppercase(),
                                ACCENT_BLUE,
                                ACCENT_BG,
                                ACCENT_BLUE,
                            );
                            ui.label(&dev.path);
                        });
                    }
                }
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Active Backend: {} · Preferred Codec: {}",
                        hw.hw_type.to_uppercase(),
                        hw.preferred_codec
                    ))
                    .size(12.0)
                    .color(TEXT_MUTED),
                );
            });
        });

        ui.add_space(10.0);

        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "Live Encoder & Decoder Validation Tests");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if probing {
                        ui.label(
                            egui::RichText::new("Running 1-frame FFmpeg probes…")
                                .color(ACCENT_BLUE),
                        );
                    } else if ui.add(primary_button("Re-run Hardware Tests")).clicked() {
                        engine.refresh_hardware_async();
                        *toast = Some("Hardware probes started".into());
                    }
                });
            });
            ui.add_space(8.0);

            if hw.encoder_test_results.is_empty() {
                ui.label(egui::RichText::new("No probe results yet.").color(TEXT_MUTED));
            } else {
                egui::Grid::new("enc_probe_grid")
                    .num_columns(4)
                    .striped(true)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Encoder").strong().color(TEXT_DIM));
                        ui.label(egui::RichText::new("Encode").strong().color(TEXT_DIM));
                        ui.label(egui::RichText::new("Decode").strong().color(TEXT_DIM));
                        ui.label(egui::RichText::new("Diagnostic").strong().color(TEXT_DIM));
                        ui.end_row();

                        for (codec, res) in &hw.encoder_test_results {
                            let grp = CodecGroup::from_encoder(codec);
                            ui.label(
                                egui::RichText::new(codec)
                                    .monospace()
                                    .color(vendor_color(grp)),
                            );
                            if res.encode_passed {
                                pill_badge(ui, "PASS", GREEN, GREEN_BG, GREEN);
                            } else {
                                pill_badge(ui, "FAIL", RED, RED_BG, RED);
                            }
                            match res.decode_passed {
                                Some(true) => pill_badge(ui, "PASS", GREEN, GREEN_BG, GREEN),
                                Some(false) => pill_badge(ui, "FAIL", AMBER, AMBER_BG, AMBER),
                                None => {
                                    ui.label(egui::RichText::new("—").color(TEXT_DIM));
                                }
                            }
                            ui.label(
                                egui::RichText::new(&res.encode_message)
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                            );
                            ui.end_row();
                        }
                    });
            }
        });
    }

    fn render_presets_tab(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        toast: &mut Option<String>,
        error: &mut Option<String>,
    ) {
        let settings = engine.settings();

        card_frame().show(ui, |ui| {
            section_label(ui, "Quick Size Buttons (MB)");
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                for &mb in &settings.size_buttons {
                    elevated_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!("{mb} MB"));
                            if settings.size_buttons.len() > 1
                                && ui.add(secondary_button("×")).clicked()
                            {
                                let target = mb;
                                match engine.update_settings(|s| {
                                    s.size_buttons.retain(|x| (*x - target).abs() > 0.001);
                                }) {
                                    Ok(_) => *toast = Some("Removed size button".into()),
                                    Err(e) => *error = Some(e.to_string()),
                                }
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut self.new_size_mb)
                        .range(0.5..=51200.0)
                        .speed(0.5)
                        .suffix(" MB"),
                );
                if ui.add(primary_button("Add Size Button")).clicked() {
                    let val = (self.new_size_mb * 100.0).round() / 100.0;
                    match engine.update_settings(|s| {
                        if !s.size_buttons.iter().any(|x| (*x - val).abs() < 0.001) {
                            s.size_buttons.push(val);
                            s.size_buttons.sort_by(|a, b| a.total_cmp(b));
                        }
                    }) {
                        Ok(_) => *toast = Some(format!("Added {val} MB button")),
                        Err(e) => *error = Some(e.to_string()),
                    }
                }
            });
        });

        ui.add_space(10.0);

        card_frame().show(ui, |ui| {
            section_label(ui, "Saved Preset Profiles");
            ui.add_space(6.0);
            for p in &settings.preset_profiles {
                let is_default = settings.default_preset == p.name;
                elevated_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&p.name).strong().color(TEXT_PRIMARY));
                                if is_default {
                                    pill_badge(ui, "Default", ACCENT_BLUE, ACCENT_BG, ACCENT_BLUE);
                                }
                            });
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} MB · {} · {} · {} · {} kbps audio · .{}",
                                    p.target_mb,
                                    p.video_codec,
                                    p.preset,
                                    p.audio_codec,
                                    p.audio_kbps,
                                    p.container
                                ))
                                .size(12.0)
                                .color(TEXT_MUTED),
                            );
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if settings.preset_profiles.len() > 1
                                && ui.add(danger_button("Delete")).clicked()
                            {
                                let name = p.name.clone();
                                match engine.update_settings(|s| {
                                    s.preset_profiles.retain(|x| x.name != name);
                                }) {
                                    Ok(_) => *toast = Some("Preset deleted".into()),
                                    Err(e) => *error = Some(e.to_string()),
                                }
                            }
                            if !is_default && ui.add(secondary_button("Set Default")).clicked() {
                                let name = p.name.clone();
                                match engine.update_settings(|s| {
                                    s.default_preset = name;
                                }) {
                                    Ok(_) => *toast = Some("Default preset updated".into()),
                                    Err(e) => *error = Some(e.to_string()),
                                }
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
        });

        let _ = PresetProfile {
            name: String::new(),
            target_mb: 8.0,
            video_codec: String::new(),
            audio_codec: String::new(),
            preset: String::new(),
            audio_kbps: 128,
            container: String::new(),
            tune: String::new(),
            max_output_fps: None,
            auto_resolution: false,
        };
    }

    fn render_codecs_tab(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        toast: &mut Option<String>,
        error: &mut Option<String>,
    ) {
        let settings = engine.settings();
        let draft = self
            .codec_draft
            .get_or_insert_with(|| settings.codec_visibility.clone());

        card_frame().show(ui, |ui| {
            section_label(ui, "Visible Encoders in Compress & Batch Dropdowns");
            ui.label(
                egui::RichText::new(
                    "At least one CPU software encoder must stay enabled as a fallback.",
                )
                .size(12.0)
                .color(TEXT_MUTED),
            );
            ui.add_space(8.0);

            #[cfg(windows)]
            let codec_groups = [
                CodecGroup::Nvidia,
                CodecGroup::Intel,
                CodecGroup::Amd,
                CodecGroup::Windows,
                CodecGroup::Cpu,
            ];
            #[cfg(not(windows))]
            let codec_groups = [
                CodecGroup::Nvidia,
                CodecGroup::Intel,
                CodecGroup::Vaapi,
                CodecGroup::Cpu,
            ];

            for group in codec_groups {
                ui.label(
                    egui::RichText::new(group.label())
                        .strong()
                        .color(vendor_color(group)),
                );
                ui.horizontal_wrapped(|ui| {
                    for def in CODEC_DEFINITIONS.iter().filter(|d| d.group == group) {
                        let entry = draft.entry(def.visibility_key.into()).or_insert(true);
                        ui.checkbox(entry, def.label);
                    }
                });
                ui.add_space(6.0);
            }

            ui.add_space(6.0);
            if ui.add(primary_button("Save Codec Visibility")).clicked() {
                if let Err(e) = AppSettings::validate_codec_visibility(draft) {
                    *error = Some(e.to_string());
                } else {
                    let cloned = draft.clone();
                    match engine.update_settings(|s| {
                        s.codec_visibility = cloned;
                    }) {
                        Ok(_) => *toast = Some("Codec visibility saved".into()),
                        Err(e) => *error = Some(e.to_string()),
                    }
                }
            }
        });
    }

    fn render_general_tab(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        toast: &mut Option<String>,
        error: &mut Option<String>,
    ) {
        let settings = engine.settings();
        let custom_dir = self
            .custom_out_draft
            .get_or_insert_with(|| settings.custom_output_dir.clone())
            .clone();

        card_frame().show(ui, |ui| {
            section_label(ui, "Output Location & History");
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label("Output destination:");
                if ui
                    .add(segmented_button(
                        "Same folder as input",
                        settings.output_mode == OutputMode::SameAsSource,
                    ))
                    .clicked()
                {
                    let _ = engine.update_settings(|s| s.output_mode = OutputMode::SameAsSource);
                    *toast = Some("Output mode updated".into());
                }
                if ui
                    .add(segmented_button(
                        "Custom directory",
                        settings.output_mode == OutputMode::CustomDir,
                    ))
                    .clicked()
                {
                    let _ = engine.update_settings(|s| s.output_mode = OutputMode::CustomDir);
                    *toast = Some("Output mode updated".into());
                }
            });

            if settings.output_mode == OutputMode::CustomDir {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if let Some(ref mut d) = self.custom_out_draft {
                        let hint_compressed = if cfg!(windows) {
                            r"C:\Users\You\Videos\Compressed"
                        } else {
                            "/home/user/Videos/Compressed"
                        };
                        ui.add(
                            egui::TextEdit::singleline(d)
                                .desired_width(340.0)
                                .hint_text(hint_compressed),
                        );
                    }
                    if ui.add(secondary_button("Browse…")).clicked() {
                        self.spawn_folder_picker(FolderPickTarget::CustomOutput, ui.ctx().clone());
                    }
                    if ui.add(primary_button("Save Dir")).clicked() {
                        let val = custom_dir.trim().to_string();
                        match engine.update_settings(|s| s.custom_output_dir = val) {
                            Ok(_) => *toast = Some("Output directory saved".into()),
                            Err(e) => *error = Some(e.to_string()),
                        }
                    }
                });
            }

            ui.add_space(8.0);
            let mut hist_on = settings.history_enabled;
            if ui
                .checkbox(&mut hist_on, "Record completed jobs in History")
                .changed()
            {
                let _ = engine.update_settings(|s| s.history_enabled = hist_on);
            }
            let mut auto_open = settings.auto_open_folder_on_done;
            if ui
                .checkbox(
                    &mut auto_open,
                    "Open output folder automatically when job finishes",
                )
                .changed()
            {
                let _ = engine.update_settings(|s| s.auto_open_folder_on_done = auto_open);
            }

            ui.add_space(12.0);
            section_label(ui, "Parallel Encode Concurrency");
            ui.add_space(4.0);
            let is_auto = settings.worker_concurrency.eq_ignore_ascii_case("auto");
            if let Ok(n) = settings.worker_concurrency.parse::<usize>() {
                self.concurrency_manual_val = n.clamp(1, 20);
            }
            ui.horizontal(|ui| {
                if ui
                    .add(segmented_button("Auto (VRAM/RAM aware)", is_auto))
                    .clicked()
                {
                    let _ = engine.update_settings(|s| s.worker_concurrency = "auto".into());
                    *toast = Some("Concurrency set to Auto".into());
                }
                if ui.add(segmented_button("Manual limit", !is_auto)).clicked() {
                    let v = self.concurrency_manual_val.to_string();
                    let _ = engine.update_settings(|s| s.worker_concurrency = v);
                }
                if !is_auto {
                    ui.add(egui::DragValue::new(&mut self.concurrency_manual_val).range(1..=20));
                    if ui.add(primary_button("Apply")).clicked() {
                        let v = self.concurrency_manual_val.to_string();
                        let _ = engine.update_settings(|s| s.worker_concurrency = v);
                        *toast = Some("Concurrency limit updated".into());
                    }
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "App data directory: {}",
                    engine.data_dir().display()
                ))
                .size(11.5)
                .color(TEXT_DIM),
            );
        });
    }

    fn render_folder_watch_tab(
        &mut self,
        ui: &mut egui::Ui,
        engine: &Arc<CompressionEngine>,
        toast: &mut Option<String>,
        error: &mut Option<String>,
    ) {
        let settings = engine.settings();
        let fw_status = engine.folder_watch_status();
        let ctx = ui.ctx().clone();
        let mut pick_req: Option<FolderPickTarget> = None;

        let fw = self
            .fw_draft
            .get_or_insert_with(|| settings.folder_watch.clone());

        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                section_label(ui, "Automated Folder Watch");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fw_status.running {
                        pill_badge(ui, "Watching", GREEN, GREEN_BG, GREEN);
                    } else {
                        pill_badge(
                            ui,
                            "Stopped",
                            TEXT_MUTED,
                            crate::theme::BG_SURFACE,
                            crate::theme::BORDER_HAIRLINE,
                        );
                    }
                });
            });
            ui.add_space(6.0);
            ui.checkbox(&mut fw.enabled, "Enable Folder Watch");
            ui.add_space(6.0);

            egui::Grid::new("fw_grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Input Folder").color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        let hint_drop = if cfg!(windows) {
                            r"C:\Users\You\Videos\Drop"
                        } else {
                            "/home/user/Videos/Drop"
                        };
                        ui.add(
                            egui::TextEdit::singleline(&mut fw.input_folder)
                                .desired_width(320.0)
                                .hint_text(hint_drop),
                        );
                        if ui.add(secondary_button("Browse…")).clicked() {
                            pick_req = Some(FolderPickTarget::WatchInput);
                        }
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Preset Profile").color(TEXT_MUTED));
                    let prof_label = fw
                        .profile
                        .clone()
                        .unwrap_or_else(|| format!("Default ({})", settings.default_preset));
                    egui::ComboBox::from_id_salt("fw_profile_combo")
                        .selected_text(prof_label)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(fw.profile.is_none(), "Use default preset")
                                .clicked()
                            {
                                fw.profile = None;
                            }
                            for p in &settings.preset_profiles {
                                if ui
                                    .selectable_label(
                                        fw.profile.as_deref() == Some(p.name.as_str()),
                                        &p.name,
                                    )
                                    .clicked()
                                {
                                    fw.profile = Some(p.name.clone());
                                }
                            }
                        });
                    ui.end_row();

                    ui.label(egui::RichText::new("Output Mode").color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        if ui
                            .add(segmented_button(
                                "Same as input",
                                fw.output_mode == FolderWatchOutputMode::SameFolder,
                            ))
                            .clicked()
                        {
                            fw.output_mode = FolderWatchOutputMode::SameFolder;
                        }
                        if ui
                            .add(segmented_button(
                                "Specific folder",
                                fw.output_mode == FolderWatchOutputMode::SpecificFolder,
                            ))
                            .clicked()
                        {
                            fw.output_mode = FolderWatchOutputMode::SpecificFolder;
                        }
                    });
                    ui.end_row();

                    if fw.output_mode == FolderWatchOutputMode::SpecificFolder {
                        ui.label(egui::RichText::new("Output Folder").color(TEXT_MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut fw.output_folder)
                                    .desired_width(320.0),
                            );
                            if ui.add(secondary_button("Browse…")).clicked() {
                                pick_req = Some(FolderPickTarget::WatchOutput);
                            }
                        });
                        ui.end_row();
                    }

                    ui.label(egui::RichText::new("Original File").color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        for (b, lbl) in [
                            (OriginalBehavior::Keep, "Keep"),
                            (OriginalBehavior::Move, "Move to processed/"),
                            (OriginalBehavior::Delete, "Delete"),
                        ] {
                            if ui
                                .add(segmented_button(lbl, fw.original_behavior == b))
                                .clicked()
                            {
                                fw.original_behavior = b;
                            }
                        }
                    });
                    ui.end_row();

                    ui.label(egui::RichText::new("Existing Files").color(TEXT_MUTED));
                    ui.horizontal(|ui| {
                        if ui
                            .add(segmented_button(
                                "New files only",
                                fw.existing_files == ExistingFilesPolicy::NewOnly,
                            ))
                            .clicked()
                        {
                            fw.existing_files = ExistingFilesPolicy::NewOnly;
                        }
                        if ui
                            .add(segmented_button(
                                "Process existing",
                                fw.existing_files == ExistingFilesPolicy::ProcessExisting,
                            ))
                            .clicked()
                        {
                            fw.existing_files = ExistingFilesPolicy::ProcessExisting;
                        }
                    });
                    ui.end_row();
                });

            ui.add_space(4.0);
            ui.checkbox(&mut fw.recursive, "Watch subfolders recursively");
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Settle delay (s):").color(TEXT_MUTED));
                ui.add(egui::DragValue::new(&mut fw.stable_seconds).range(2..=60));
                ui.add_space(12.0);
                ui.label(egui::RichText::new("Poll interval (s):").color(TEXT_MUTED));
                ui.add(egui::DragValue::new(&mut fw.poll_interval_seconds).range(2..=300));
            });

            if let Some(ref err) = fw_status.last_error {
                ui.add_space(4.0);
                ui.label(egui::RichText::new(err).color(RED).size(12.0));
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!(
                    "Queued: {} · Total watched jobs: {}",
                    fw_status.queued_count, fw_status.queued_total
                ))
                .size(12.0)
                .color(TEXT_DIM),
            );

            ui.add_space(8.0);
            let fw_to_save = fw.clone();
            if ui.add(primary_button("Save Folder Watch")).clicked() {
                match engine.update_folder_watch(fw_to_save) {
                    Ok(_) => *toast = Some("Folder Watch updated".into()),
                    Err(e) => *error = Some(e.to_string()),
                }
            }
        });

        if let Some(req) = pick_req {
            self.spawn_folder_picker(req, ctx);
        }
    }
}
