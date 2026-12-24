use std::collections::HashSet;
use std::sync::Arc;

use egui::Vec2;
use eightmb_core::constants::{CodecGroup, codec_friendly_name};
use eightmb_core::engine::{CompressionEngine, JobState};

use crate::theme::{
    ACCENT_BG, ACCENT_BLUE, AMBER, AMBER_BG, BG_BASE, GREEN, GREEN_BG, PURPLE, RED, RED_BG,
    TEXT_DIM, TEXT_MUTED, TEXT_PRIMARY, card_frame, danger_button, elevated_frame, format_bytes,
    format_eta, pill_badge, secondary_button,
};
use crate::views::{open_file_or_folder, show_in_folder};

#[derive(Default)]
pub struct QueueView {
    expanded_logs: HashSet<String>,
}

impl QueueView {
    pub fn ui(&mut self, ui: &mut egui::Ui, engine: &Arc<CompressionEngine>) {
        let jobs = engine.jobs_snapshot();
        let (queued, running, completed) = engine.queue_counts();
        let (active_slots, slot_limit) = engine.active_slots();

        // Top summary & actions bar
        ui.horizontal(|ui| {
            ui.heading(
                egui::RichText::new("Live Queue")
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(12.0);
            pill_badge(
                ui,
                &format!("Running {running}"),
                ACCENT_BLUE,
                ACCENT_BG,
                ACCENT_BLUE,
            );
            pill_badge(ui, &format!("Queued {queued}"), AMBER, AMBER_BG, AMBER);
            pill_badge(ui, &format!("Done {completed}"), GREEN, GREEN_BG, GREEN);
            pill_badge(
                ui,
                &format!("Slots {active_slots}/{slot_limit}"),
                TEXT_MUTED,
                crate::theme::BG_SURFACE,
                crate::theme::BORDER_HAIRLINE,
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if (running > 0 || queued > 0) && ui.add(danger_button("Cancel All")).clicked() {
                    engine.cancel_all();
                }
                if jobs.iter().any(|j| j.state.is_terminal())
                    && ui.add(secondary_button("Clear Finished")).clicked()
                {
                    engine.clear_finished_jobs();
                }
            });
        });

        ui.add_space(10.0);

        if jobs.is_empty() {
            card_frame().show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(36.0);
                    ui.label(
                        egui::RichText::new("No active or recent jobs in this session")
                            .size(16.0)
                            .strong()
                            .color(TEXT_PRIMARY),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Start a single encode, batch encode, or Folder Watch job to monitor live progress and FFmpeg logs here.",
                        )
                        .color(TEXT_MUTED),
                    );
                    ui.add_space(36.0);
                });
            });
            return;
        }

        egui::ScrollArea::vertical()
            .id_salt("queue_scroll")
            .show(ui, |ui| {
                for job in &jobs {
                    card_frame().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(&job.filename)
                                        .strong()
                                        .size(14.5)
                                        .color(TEXT_PRIMARY),
                                );
                                let target_str = if job.target_mb > 0.0 {
                                    format!("Target {:.1} MB", job.target_mb)
                                } else {
                                    "Fixed bitrate".into()
                                };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{target_str} · Orig {} · {}",
                                        format_bytes(job.original_size_bytes),
                                        job.phase
                                    ))
                                    .size(12.0)
                                    .color(TEXT_MUTED),
                                );
                            });

                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let is_open = self.expanded_logs.contains(&job.task_id);
                                    if ui
                                        .add(secondary_button(if is_open {
                                            "Hide Logs"
                                        } else {
                                            "Logs"
                                        }))
                                        .clicked()
                                    {
                                        if is_open {
                                            self.expanded_logs.remove(&job.task_id);
                                        } else {
                                            self.expanded_logs.insert(job.task_id.clone());
                                        }
                                    }

                                    if !job.state.is_terminal() {
                                        if ui.add(danger_button("Cancel")).clicked() {
                                            engine.cancel_job(&job.task_id);
                                        }
                                    } else if job.state == JobState::Completed {
                                        if ui.add(secondary_button("Folder")).clicked() {
                                            show_in_folder(&job.output_path);
                                        }
                                        if ui.add(secondary_button("Open")).clicked() {
                                            open_file_or_folder(&job.output_path);
                                        }
                                    }

                                    let (fg, bg, border) = match job.state {
                                        JobState::Queued => (AMBER, AMBER_BG, AMBER),
                                        JobState::Running => (ACCENT_BLUE, ACCENT_BG, ACCENT_BLUE),
                                        JobState::Completed => (GREEN, GREEN_BG, GREEN),
                                        JobState::Failed => (RED, RED_BG, RED),
                                        JobState::Canceled => (
                                            TEXT_MUTED,
                                            crate::theme::BG_SURFACE,
                                            crate::theme::BORDER_HAIRLINE,
                                        ),
                                    };
                                    pill_badge(ui, job.state.label(), fg, bg, border);
                                },
                            );
                        });

                        ui.add_space(6.0);
                        let frac = (job.progress / 100.0).clamp(0.0, 1.0);
                        let bar_color = match job.state {
                            JobState::Completed => GREEN,
                            JobState::Failed => RED,
                            JobState::Canceled => TEXT_DIM,
                            _ => ACCENT_BLUE,
                        };
                        let mut bar_text = format!("{:.1}%", job.progress);
                        if let Some(sp) = job.speed_x {
                            bar_text.push_str(&format!(" · {sp:.2}x"));
                        }
                        if let Some(eta) = job.eta_seconds
                            && job.state == JobState::Running
                        {
                            bar_text.push_str(&format!(" · ETA {}", format_eta(eta)));
                        }
                        if let Some(final_b) = job.final_size_bytes {
                            bar_text = format!("100% · {}", format_bytes(final_b));
                        }
                        ui.add(
                            egui::ProgressBar::new(frac)
                                .desired_height(16.0)
                                .fill(bar_color)
                                .text(bar_text),
                        );

                        if let Some(ref tel) = job.telemetry {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let actual = tel
                                    .actual_encoder
                                    .as_deref()
                                    .unwrap_or(&tel.resolved_encoder);
                                let grp = CodecGroup::from_encoder(actual);
                                let fg = if tel.hardware_used == Some(true) {
                                    crate::theme::vendor_color(grp)
                                } else {
                                    TEXT_MUTED
                                };
                                pill_badge(
                                    ui,
                                    &format!("Enc: {}", codec_friendly_name(actual)),
                                    fg,
                                    crate::theme::BG_SURFACE,
                                    crate::theme::BORDER_HAIRLINE,
                                );
                                pill_badge(
                                    ui,
                                    &format!("Dec: {}", tel.decoder.name),
                                    if tel.decoder.hardware_used {
                                        PURPLE
                                    } else {
                                        TEXT_MUTED
                                    },
                                    crate::theme::BG_SURFACE,
                                    crate::theme::BORDER_HAIRLINE,
                                );
                                if tel.fallback_occurred {
                                    pill_badge(
                                        ui,
                                        &format!("Fallback ({})", tel.fallback_stage),
                                        AMBER,
                                        AMBER_BG,
                                        AMBER,
                                    );
                                }
                            });
                        }

                        if let Some(ref err) = job.error {
                            ui.add_space(4.0);
                            ui.label(egui::RichText::new(err).size(12.0).color(RED));
                        }

                        if self.expanded_logs.contains(&job.task_id) {
                            ui.add_space(6.0);
                            elevated_frame().fill(BG_BASE).show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                egui::ScrollArea::vertical()
                                    .id_salt(("qlog", &job.task_id))
                                    .max_height(150.0)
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
                    ui.add_space(8.0);
                }
            });

        let _ = Vec2::ZERO;
    }
}
