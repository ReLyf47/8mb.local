use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Vec2};
use eightmb_core::bitrate::{format_timestamp, parse_time_string};

use crate::theme::{
    ACCENT_BLUE, ACCENT_CYAN, BG_BASE, BG_SURFACE, BORDER_HAIRLINE, TEXT_MUTED, TEXT_PRIMARY,
    secondary_button,
};

pub enum TimelineEvent {
    None,
    Scrubbed(f64),
    TogglePlay,
}

fn format_trim_num(sec: f64) -> String {
    let rounded = (sec * 10.0).round() / 10.0;
    if (rounded - rounded.round()).abs() < 0.05 {
        format!("{:.0}", rounded.round())
    } else {
        format!("{rounded:.1}")
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_filmstrip_timeline(
    ui: &mut egui::Ui,
    duration: f64,
    playhead: f64,
    is_playing: bool,
    start_time: &mut String,
    end_time: &mut String,
    filmstrip_textures: &[egui::TextureHandle],
) -> TimelineEvent {
    if duration <= 0.0 {
        return TimelineEvent::None;
    }

    let mut event = TimelineEvent::None;

    let parsed_start = (!start_time.trim().is_empty())
        .then(|| parse_time_string(start_time).ok())
        .flatten();
    let parsed_end = (!end_time.trim().is_empty())
        .then(|| parse_time_string(end_time).ok())
        .flatten();

    let mut s_val = parsed_start.unwrap_or(0.0).clamp(0.0, duration);
    let mut e_val = parsed_end.unwrap_or(duration).clamp(s_val, duration);

    let track_height = 46.0;
    let avail_w = ui.available_width().max(120.0);
    let (track_rect, track_resp) =
        ui.allocate_exact_size(Vec2::new(avail_w, track_height), Sense::click_and_drag());

    let painter = ui.painter_at(track_rect);
    painter.rect_filled(track_rect, CornerRadius::same(5), BG_BASE);

    // Draw filmstrip frames across the track
    if !filmstrip_textures.is_empty() {
        let count = filmstrip_textures.len();
        let tile_w = track_rect.width() / count as f32;
        for (i, tex) in filmstrip_textures.iter().enumerate() {
            let x0 = track_rect.min.x + i as f32 * tile_w;
            let x1 = x0 + tile_w;
            let tile_rect = Rect::from_min_max(
                Pos2::new(x0, track_rect.min.y + 1.0),
                Pos2::new(x1, track_rect.max.y - 1.0),
            );
            painter.image(
                tex.id(),
                tile_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    } else {
        painter.rect_filled(track_rect.shrink(1.0), CornerRadius::same(4), BG_SURFACE);
    }

    let s_frac = (s_val / duration) as f32;
    let e_frac = (e_val / duration) as f32;
    let p_frac = (playhead / duration).clamp(0.0, 1.0) as f32;

    let sx = track_rect.min.x + s_frac * track_rect.width();
    let ex = track_rect.min.x + e_frac * track_rect.width();
    let px = track_rect.min.x + p_frac * track_rect.width();

    // Shade trimmed-out outer regions
    if sx > track_rect.min.x {
        painter.rect_filled(
            Rect::from_min_max(track_rect.min, Pos2::new(sx, track_rect.max.y)),
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(8, 10, 14, 185),
        );
    }
    if ex < track_rect.max.x {
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(ex, track_rect.min.y), track_rect.max),
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(8, 10, 14, 185),
        );
    }

    // Active range border
    let active_rect = Rect::from_min_max(
        Pos2::new(sx, track_rect.min.y),
        Pos2::new(ex.max(sx + 2.0), track_rect.max.y),
    );
    painter.rect_stroke(
        active_rect,
        CornerRadius::same(3),
        Stroke::new(2.0, ACCENT_BLUE),
        egui::StrokeKind::Inside,
    );

    // Draggable Start / End handles + Playhead
    let handle_w = 12.0;
    let start_handle_rect = Rect::from_center_size(
        Pos2::new(sx, track_rect.center().y),
        Vec2::new(handle_w, track_height + 4.0),
    );
    let end_handle_rect = Rect::from_center_size(
        Pos2::new(ex, track_rect.center().y),
        Vec2::new(handle_w, track_height + 4.0),
    );

    let start_id = ui.scope_id().with("trim_start_handle");
    let end_id = ui.scope_id().with("trim_end_handle");
    let start_resp = ui.interact(start_handle_rect, start_id, Sense::drag());
    let end_resp = ui.interact(end_handle_rect, end_id, Sense::drag());

    if start_resp.dragged()
        && let Some(pos) = start_resp.interact_pointer_pos()
    {
        let frac = ((pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0) as f64;
        let next = (frac * duration).min((e_val - 0.1).max(0.0));
        s_val = next;
        *start_time = if next <= 0.05 {
            String::new()
        } else {
            format_trim_num(next)
        };
        event = TimelineEvent::Scrubbed(next);
    } else if end_resp.dragged()
        && let Some(pos) = end_resp.interact_pointer_pos()
    {
        let frac = ((pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0) as f64;
        let next = (frac * duration).max((s_val + 0.1).min(duration));
        e_val = next;
        *end_time = if next >= duration - 0.05 {
            String::new()
        } else {
            format_trim_num(next)
        };
        event = TimelineEvent::Scrubbed(next);
    } else if (track_resp.clicked() || track_resp.dragged())
        && let Some(pos) = track_resp.interact_pointer_pos()
    {
        let frac = ((pos.x - track_rect.min.x) / track_rect.width()).clamp(0.0, 1.0) as f64;
        event = TimelineEvent::Scrubbed(frac * duration);
    }

    if start_resp.hovered() || end_resp.hovered() || start_resp.dragged() || end_resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }

    // Paint handle bars
    let draw_handle = |center_x: f32, active: bool| {
        let hrect = Rect::from_center_size(
            Pos2::new(center_x, track_rect.center().y),
            Vec2::new(7.0, track_height),
        );
        let fill = if active { ACCENT_CYAN } else { ACCENT_BLUE };
        painter.rect_filled(hrect, CornerRadius::same(2), fill);
        painter.line_segment(
            [
                Pos2::new(center_x, hrect.min.y + 10.0),
                Pos2::new(center_x, hrect.max.y - 10.0),
            ],
            Stroke::new(1.5, Color32::WHITE),
        );
    };
    draw_handle(sx, start_resp.hovered() || start_resp.dragged());
    draw_handle(ex, end_resp.hovered() || end_resp.dragged());

    // Paint playhead line
    painter.line_segment(
        [
            Pos2::new(px, track_rect.min.y - 2.0),
            Pos2::new(px, track_rect.max.y + 2.0),
        ],
        Stroke::new(2.0, Color32::WHITE),
    );

    painter.rect_stroke(
        track_rect,
        CornerRadius::same(5),
        Stroke::new(1.0, BORDER_HAIRLINE),
        egui::StrokeKind::Inside,
    );

    ui.add_space(6.0);
    // Transport & trim buttons bar
    let is_trimmed = s_val > 0.05 || e_val < duration - 0.05;
    let trimmed_dur = (e_val - s_val).max(0.0);

    ui.horizontal(|ui| {
        let play_lbl = if is_playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        };
        if ui.add(secondary_button(play_lbl)).clicked() {
            event = TimelineEvent::TogglePlay;
        }
        if ui.add(secondary_button("Set In (I)")).clicked() {
            let next = playhead.min((e_val - 0.1).max(0.0));
            *start_time = if next <= 0.05 {
                String::new()
            } else {
                format_trim_num(next)
            };
        }
        if ui.add(secondary_button("Set Out (O)")).clicked() {
            let next = playhead.max((s_val + 0.1).min(duration));
            *end_time = if next >= duration - 0.05 {
                String::new()
            } else {
                format_trim_num(next)
            };
        }
        if is_trimmed && ui.add(secondary_button("Clear Trim")).clicked() {
            start_time.clear();
            end_time.clear();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let info_text = if is_trimmed {
                format!(
                    "{} / {} · Trimmed {} ({} -> {})",
                    format_timestamp(playhead),
                    format_timestamp(duration),
                    format_timestamp(trimmed_dur),
                    format_timestamp(s_val),
                    format_timestamp(e_val)
                )
            } else {
                format!(
                    "{} / {}",
                    format_timestamp(playhead),
                    format_timestamp(duration)
                )
            };
            ui.label(
                egui::RichText::new(info_text)
                    .size(12.0)
                    .color(if is_trimmed { TEXT_PRIMARY } else { TEXT_MUTED }),
            );
        });
    });

    event
}
