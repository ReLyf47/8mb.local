use std::path::Path;
use std::sync::Arc;

use eightmb_core::engine::CompressionEngine;

use crate::theme::{
    AMBER, AMBER_BG, GREEN, GREEN_BG, TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, card_frame,
    danger_button, pill_badge, secondary_button,
};
use crate::views::{open_file_or_folder, show_in_folder};

#[derive(Default)]
pub struct HistoryView {
    search: String,
    confirm_clear: bool,
}

impl HistoryView {
    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &Arc<CompressionEngine>) -> Option<String> {
        let mut toast = None;
        let settings = engine.settings();
        let entries = engine.history();

        ui.horizontal(|ui| {
            ui.heading(
                egui::RichText::new("Compression History")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(12.0);
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .desired_width(220.0)
                    .hint_text("Search filename or codec…"),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !entries.is_empty() {
                    if self.confirm_clear {
                        if ui.add(danger_button("Confirm Clear All")).clicked() {
                            engine.clear_history();
                            self.confirm_clear = false;
                            toast = Some("History cleared".into());
                        }
                        if ui.add(secondary_button("Cancel")).clicked() {
                            self.confirm_clear = false;
                        }
                    } else if ui.add(danger_button("Clear All")).clicked() {
                        self.confirm_clear = true;
                    }
                }
                ui.label(
                    egui::RichText::new(format!("{} entries", entries.len()))
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
            });
        });

        ui.add_space(10.0);

        if !settings.history_enabled {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    pill_badge(ui, "History Disabled", AMBER, AMBER_BG, AMBER);
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(
                            "History tracking is disabled in Settings -> General & Output.",
                        )
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(24.0);
                });
            });
            return toast;
        }

        let needle = self.search.trim().to_ascii_lowercase();
        let filtered: Vec<_> = entries
            .iter()
            .filter(|e| {
                needle.is_empty()
                    || e.filename.to_ascii_lowercase().contains(&needle)
                    || e.video_codec.to_ascii_lowercase().contains(&needle)
                    || e.container.to_ascii_lowercase().contains(&needle)
            })
            .collect();

        if filtered.is_empty() {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(
                        egui::RichText::new(if entries.is_empty() {
                            "No compression history yet"
                        } else {
                            "No entries match your search"
                        })
                        .size(16.0)
                        .strong()
                        .color(TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Completed encodes will appear here with size savings and direct file actions.",
                        )
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(36.0);
                });
            });
            return toast;
        }

        egui::ScrollArea::vertical()
            .id_salt("history_scroll")
            .show(ui, |ui| {
                for entry in filtered {
                    let out_path = Path::new(&entry.output_path);
                    let out_exists = out_path.is_file();

                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(&entry.filename)
                                        .strong()
                                        .size(14.5)
                                        .color(TEXT_PRIMARY),
                                );
                                ui.label(
                                    egui::RichText::new(&entry.timestamp)
                                        .size(11.5)
                                        .color(TEXT_DIM),
                                );
                            });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.add(danger_button("Delete")).clicked() {
                                        engine.delete_history_entry(&entry.task_id);
                                    }
                                    if out_exists {
                                        if ui.add(secondary_button("Copy Path")).clicked() {
                                            ui.ctx().copy_text(entry.output_path.clone());
                                            toast = Some("Copied output path".into());
                                        }
                                        if ui.add(secondary_button("Folder")).clicked() {
                                            show_in_folder(out_path);
                                        }
                                        if ui.add(secondary_button("Open")).clicked() {
                                            open_file_or_folder(out_path);
                                        }
                                    } else {
                                        ui.label(
                                            egui::RichText::new("File moved/deleted")
                                                .size(11.5)
                                                .color(TEXT_DIM),
                                        );
                                    }
                                },
                            );
                        });

                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.2} MB -> {:.2} MB",
                                    entry.original_size_mb, entry.compressed_size_mb
                                ))
                                .strong()
                                .color(TEXT_PRIMARY),
                            );
                            pill_badge(
                                ui,
                                &format!("{:.1}% smaller", entry.reduction_percent),
                                GREEN,
                                GREEN_BG,
                                GREEN,
                            );
                            pill_badge(
                                ui,
                                &entry.video_codec,
                                TEXT_MUTED,
                                crate::theme::BG_SURFACE,
                                crate::theme::BORDER_HAIRLINE,
                            );
                            pill_badge(
                                ui,
                                &entry.audio_codec,
                                TEXT_MUTED,
                                crate::theme::BG_SURFACE,
                                crate::theme::BORDER_HAIRLINE,
                            );
                            pill_badge(
                                ui,
                                &entry.preset,
                                TEXT_MUTED,
                                crate::theme::BG_SURFACE,
                                crate::theme::BORDER_HAIRLINE,
                            );
                            pill_badge(
                                ui,
                                &format!("{:.1}s encode", entry.duration_seconds),
                                TEXT_MUTED,
                                crate::theme::BG_SURFACE,
                                crate::theme::BORDER_HAIRLINE,
                            );
                        });
                    });
                    ui.add_space(6.0);
                }
            });

        toast
    }
}
