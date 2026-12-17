//! Modern Dark Pro Studio theme, color tokens, and custom HiDPI vector console widgets:
//! - Studio Rotary Knob (glow arc, center detent, drag + scroll + double-click reset)
//! - Interactive 2D IntelliPan / 5.1 Surround Panpot XY Pad
//! - Precision Studio Fader (etched dB marks, machined thumb cap)
//! - 2-Channel and 6-Channel (5.1) Glowing LED Peak Meters with Draggable Brickwall Limiter
//! - Interactive 6-Band Parametric EQ Canvas with Real-Time FFT Spectrum

use crate::dsp::evaluate_eq_curve_db;
use crate::model::{
    EqBand, EqFilterType, IntelliPanMode, MeterLevel, CHANNEL_LABELS_51, CHANNELS_51,
    SPECTRUM_BINS,
};
use egui::{
    Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2,
};
use std::f32::consts::{FRAC_PI_4, PI, TAU};

// ================================================================================================
// MODERN DARK PRO STUDIO PALETTE
// ================================================================================================

pub const BG_OBSIDIAN: Color32 = Color32::from_rgb(10, 13, 20);
pub const BG_CARD: Color32 = Color32::from_rgb(19, 24, 35);
pub const BG_CARD_ALT: Color32 = Color32::from_rgb(23, 30, 44);
pub const BG_WELL: Color32 = Color32::from_rgb(12, 16, 24);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(38, 48, 68);
pub const BORDER_ACTIVE: Color32 = Color32::from_rgb(64, 82, 114);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(148, 163, 184);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(94, 110, 136);

pub const ACCENT_CYAN: Color32 = Color32::from_rgb(34, 211, 238);
pub const ACCENT_VIOLET: Color32 = Color32::from_rgb(167, 139, 250);
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(52, 211, 153);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const ACCENT_SKY: Color32 = Color32::from_rgb(56, 189, 248);
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(244, 63, 94);
pub const ACCENT_YELLOW: Color32 = Color32::from_rgb(250, 204, 21);
pub const ACCENT_RED: Color32 = Color32::from_rgb(239, 68, 68);

pub const EQ_BAND_COLORS: [Color32; 6] = [
    Color32::from_rgb(244, 114, 182), // Band 1 - Pink
    Color32::from_rgb(251, 146, 60),  // Band 2 - Orange
    Color32::from_rgb(250, 204, 21),  // Band 3 - Yellow
    Color32::from_rgb(52, 211, 153),  // Band 4 - Emerald
    Color32::from_rgb(56, 189, 248),  // Band 5 - Sky
    Color32::from_rgb(167, 139, 250), // Band 6 - Violet
];

pub fn apply_studio_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_CARD;
    visuals.panel_fill = BG_OBSIDIAN;
    visuals.faint_bg_color = BG_WELL;
    visuals.extreme_bg_color = Color32::from_rgb(8, 10, 16);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_ACTIVE);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.bg_fill = BG_CARD_ALT;
    visuals.widgets.inactive.weak_bg_fill = BG_CARD_ALT;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(31, 41, 61);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(31, 41, 61);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT_SKY);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(6);
    visuals.widgets.active.bg_fill = Color32::from_rgb(38, 52, 78);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(38, 52, 78);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.active.corner_radius = CornerRadius::same(6);
    visuals.widgets.open.bg_fill = Color32::from_rgb(28, 36, 52);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(28, 36, 52);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_CYAN);
    visuals.widgets.open.corner_radius = CornerRadius::same(6);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(56, 189, 248, 55);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_SKY);

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals.clone());
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(4.0, 4.0);
    style.spacing.button_padding = Vec2::new(6.0, 3.0);
    style.spacing.window_margin = egui::Margin::same(10);
    ctx.set_style(style);
}

/// Custom rotary studio knob with luminous value arc, machined cap, scroll adjust & double-click reset.
pub fn studio_knob(
    ui: &mut Ui,
    value: &mut f32,
    min: f32,
    max: f32,
    default_val: f32,
    label: &str,
    unit: &str,
    accent: Color32,
    bipolar: bool,
    locked: bool,
    diameter: f32,
) -> bool {
    let mut changed = false;
    let total_size = Vec2::new(diameter.max(46.0), diameter + 28.0);
    let (rect, response) = ui.allocate_exact_size(total_size, Sense::click_and_drag());

    if !locked {
        if response.double_clicked() {
            *value = default_val;
            changed = true;
        } else if response.dragged() {
            let delta = -response.drag_delta().y;
            let sensitivity = (max - min) / 150.0;
            *value = (*value + delta * sensitivity).clamp(min, max);
            changed = true;
        } else if response.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll.abs() > 0.1 {
                let step = (max - min) * 0.025 * scroll.signum();
                *value = (*value + step).clamp(min, max);
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let center = Pos2::new(rect.center().x, rect.top() + diameter * 0.5 + 10.0);
        let radius = diameter * 0.42;

        // Top label
        p.text(
            Pos2::new(rect.center().x, rect.top() + 5.0),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(9.5),
            TEXT_SECONDARY,
        );

        let start_ang = PI * 0.75; // 135 deg
        let sweep_total = PI * 1.5; // 270 deg
        let norm = ((*value - min) / (max - min).max(1e-6)).clamp(0.0, 1.0);
        let cur_ang = start_ang + norm * sweep_total;

        // Track arc
        draw_arc(
            p,
            center,
            radius + 3.0,
            start_ang,
            start_ang + sweep_total,
            Stroke::new(3.0_f32, Color32::from_rgb(30, 38, 55)),
        );

        // Active value glow arc
        if bipolar {
            let zero_norm = ((0.0 - min) / (max - min).max(1e-6)).clamp(0.0, 1.0);
            let zero_ang = start_ang + zero_norm * sweep_total;
            let (a0, a1) = if cur_ang >= zero_ang {
                (zero_ang, cur_ang)
            } else {
                (cur_ang, zero_ang)
            };
            if (a1 - a0).abs() > 0.02 {
                draw_arc(p, center, radius + 3.0, a0, a1, Stroke::new(3.2_f32, accent));
            }
        } else if norm > 0.005 {
            draw_arc(
                p,
                center,
                radius + 3.0,
                start_ang,
                cur_ang,
                Stroke::new(3.2_f32, accent),
            );
        }

        // Machined knob body
        p.circle_filled(center, radius, Color32::from_rgb(26, 33, 48));
        p.circle_stroke(
            center,
            radius,
            Stroke::new(
                1.2_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    BORDER_ACTIVE
                },
            ),
        );
        p.circle_filled(center, radius * 0.78, Color32::from_rgb(18, 23, 34));

        // Pointer tick
        let dir = Vec2::new(cur_ang.cos(), cur_ang.sin());
        let p0 = center + dir * (radius * 0.25);
        let p1 = center + dir * (radius * 0.86);
        p.line_segment([p0, p1], Stroke::new(2.2_f32, accent));

        // Bottom value readout
        let val_str = if unit.is_empty() {
            format!("{:.1}", *value)
        } else if bipolar && *value > 0.05 {
            format!("+{:.1}{unit}", *value)
        } else {
            format!("{:.1}{unit}", *value)
        };
        p.text(
            Pos2::new(rect.center().x, rect.bottom() - 5.5),
            Align2::CENTER_CENTER,
            val_str,
            FontId::monospace(9.5),
            if response.hovered() || response.dragged() {
                TEXT_PRIMARY
            } else {
                TEXT_SECONDARY
            },
        );
    }

    changed
}

fn draw_arc(
    p: &egui::Painter,
    center: Pos2,
    radius: f32,
    a0: f32,
    a1: f32,
    stroke: Stroke,
) {
    let steps = 28;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = a0 + (a1 - a0) * t;
            Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius)
        })
        .collect();
    p.add(Shape::line(pts, stroke));
}

/// Interactive 2D IntelliPan / 5.1 Surround Panpot XY Studio Pad.
pub fn xy_studio_pad(
    ui: &mut Ui,
    x: &mut f32,
    y: &mut f32,
    size: Vec2,
    accent: Color32,
    mode_label: &str,
    corner_labels: [&str; 4],
    locked: bool,
) -> (bool, Response) {
    let mut changed = false;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());

    if !locked {
        if response.double_clicked() {
            *x = 0.0;
            *y = 0.0;
            changed = true;
        } else if response.dragged() || response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let nx = ((pos.x - rect.left()) / rect.width() * 2.0 - 1.0).clamp(-1.0, 1.0);
                let ny = (1.0 - (pos.y - rect.top()) / rect.height() * 2.0).clamp(-1.0, 1.0);
                *x = nx;
                *y = ny;
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(7), BG_WELL);
        p.rect_stroke(
            rect,
            CornerRadius::same(7),
            Stroke::new(
                1.0_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    BORDER_SUBTLE
                },
            ),
            egui::StrokeKind::Inside,
        );

        let c = rect.center();
        // Crosshairs & concentric studio radar rings
        let grid_col = Color32::from_rgba_unmultiplied(148, 163, 184, 28);
        p.line_segment([Pos2::new(rect.left() + 4.0, c.y), Pos2::new(rect.right() - 4.0, c.y)], Stroke::new(1.0_f32, grid_col));
        p.line_segment([Pos2::new(c.x, rect.top() + 4.0), Pos2::new(c.x, rect.bottom() - 4.0)], Stroke::new(1.0_f32, grid_col));
        let r_min = rect.width().min(rect.height()) * 0.36;
        p.circle_stroke(c, r_min, Stroke::new(1.0_f32, grid_col));
        p.circle_stroke(c, r_min * 0.5, Stroke::new(1.0_f32, grid_col));

        // Subtle corner axis hints
        let hint_font = FontId::proportional(8.0);
        let hint_col = Color32::from_rgba_unmultiplied(148, 163, 184, 115);
        p.text(Pos2::new(rect.left() + 4.0, rect.top() + 3.0), Align2::LEFT_TOP, corner_labels[0], hint_font.clone(), hint_col);
        p.text(Pos2::new(rect.right() - 4.0, rect.top() + 3.0), Align2::RIGHT_TOP, corner_labels[1], hint_font.clone(), hint_col);
        p.text(Pos2::new(rect.left() + 4.0, rect.bottom() - 3.0), Align2::LEFT_BOTTOM, corner_labels[2], hint_font.clone(), hint_col);
        p.text(Pos2::new(rect.right() - 4.0, rect.bottom() - 3.0), Align2::RIGHT_BOTTOM, corner_labels[3], hint_font, hint_col);

        // Mode watermark
        p.text(
            Pos2::new(c.x, rect.top() + 8.0),
            Align2::CENTER_CENTER,
            mode_label,
            FontId::proportional(8.5),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 180),
        );

        // Glowing puck (guard clamp range on narrow/first-frame layouts)
        let px = rect.left() + (*x * 0.5 + 0.5) * rect.width();
        let py = rect.top() + (0.5 - *y * 0.5) * rect.height();
        let min_x = (rect.left() + 7.0).min(rect.center().x);
        let max_x = (rect.right() - 7.0).max(min_x);
        let min_y = (rect.top() + 7.0).min(rect.center().y);
        let max_y = (rect.bottom() - 7.0).max(min_y);
        let puck = Pos2::new(px.clamp(min_x, max_x), py.clamp(min_y, max_y));

        p.line_segment([c, puck], Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 95)));
        p.circle_filled(puck, 11.0, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 36));
        p.circle_filled(puck, 5.5, accent);
        p.circle_stroke(puck, 5.5, Stroke::new(1.2_f32, Color32::WHITE));
    }

    (changed, response)
}

pub fn intellipan_corners(mode: IntelliPanMode) -> [&'static str; 4] {
    match mode {
        IntelliPanMode::Color => ["Warm", "Bright", "Deep", "Crisp"],
        IntelliPanMode::Position3D => ["FL", "FR", "RL", "RR"],
        IntelliPanMode::Modulation => ["Slow", "Fast", "Soft", "Wide"],
    }
}

/// Precision tall studio fader (`-60.0 ..= +12.0 dB`) with etched dB scale and machined cap.
pub fn studio_fader(
    ui: &mut Ui,
    gain_db: &mut f32,
    height: f32,
    accent: Color32,
    locked: bool,
) -> bool {
    let mut changed = false;
    let width = 38.0;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());

    let track_top = rect.top() + 10.0;
    let track_bottom = rect.bottom() - 10.0;
    let track_h = (track_bottom - track_top).max(20.0);

    let db_to_y = |db: f32| -> f32 {
        let norm = ((db + 60.0) / 72.0).clamp(0.0, 1.0);
        track_bottom - norm * track_h
    };
    let y_to_db = |y: f32| -> f32 {
        let norm = ((track_bottom - y) / track_h).clamp(0.0, 1.0);
        (norm * 72.0 - 60.0).clamp(-60.0, 12.0)
    };

    if !locked {
        if response.double_clicked() {
            *gain_db = 0.0;
            changed = true;
        } else if response.dragged() || response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                let mut new_db = y_to_db(pos.y);
                // Magnetic gentle snap near 0.0 dB unity
                if new_db.abs() < 0.45 {
                    new_db = 0.0;
                }
                *gain_db = (new_db * 10.0).round() / 10.0;
                changed = true;
            }
        } else if response.hovered() {
            let scroll = ui.input(|i| i.raw_scroll_delta.y);
            if scroll.abs() > 0.1 {
                *gain_db = (*gain_db + scroll.signum() * 0.5).clamp(-60.0, 12.0);
                changed = true;
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let cx = rect.left() + 24.0;

        // Etched dB tick marks along left edge
        for &db in &[12.0_f32, 6.0, 0.0, -6.0, -12.0, -24.0, -40.0, -60.0] {
            let y = db_to_y(db);
            let is_zero = db.abs() < 0.1;
            let tick_col = if is_zero { accent } else { TEXT_MUTED };
            p.line_segment(
                [Pos2::new(cx - 9.0, y), Pos2::new(cx - 5.0, y)],
                Stroke::new(if is_zero { 1.5_f32 } else { 1.0_f32 }, tick_col),
            );
            let lbl = if db <= -59.5 {
                "-inf".to_string()
            } else if db > 0.0 {
                format!("+{}", db as i32)
            } else {
                format!("{}", db as i32)
            };
            p.text(
                Pos2::new(rect.left() + 13.0, y),
                Align2::RIGHT_CENTER,
                lbl,
                FontId::monospace(7.0),
                tick_col,
            );
        }

        // Recessed fader slot
        let slot = Rect::from_min_max(
            Pos2::new(cx - 3.0, track_top),
            Pos2::new(cx + 3.0, track_bottom),
        );
        p.rect_filled(slot, CornerRadius::same(3), BG_WELL);
        p.rect_stroke(slot, CornerRadius::same(3), Stroke::new(1.0_f32, BORDER_SUBTLE), egui::StrokeKind::Inside);

        // Glowing fill from bottom to thumb
        let thumb_y = db_to_y(*gain_db);
        let fill = Rect::from_min_max(
            Pos2::new(cx - 2.0, thumb_y),
            Pos2::new(cx + 2.0, track_bottom - 1.0),
        );
        p.rect_filled(fill, CornerRadius::same(2), accent);

        // Machined metal fader cap
        let cap = Rect::from_center_size(Pos2::new(cx, thumb_y), Vec2::new(22.0, 15.0));
        p.rect_filled(cap, CornerRadius::same(3), Color32::from_rgb(44, 54, 74));
        p.rect_stroke(
            cap,
            CornerRadius::same(3),
            Stroke::new(
                1.2_f32,
                if response.hovered() || response.dragged() {
                    accent
                } else {
                    Color32::from_rgb(100, 116, 139)
                },
            ),
            egui::StrokeKind::Inside,
        );
        // Illuminated center notch line
        p.line_segment(
            [Pos2::new(cap.left() + 3.0, thumb_y), Pos2::new(cap.right() - 3.0, thumb_y)],
            Stroke::new(2.0_f32, if *gain_db == 0.0 { accent } else { Color32::WHITE }),
        );
    }

    changed
}

/// High-precision glowing LED Peak + Peak-Hold VU Meter (2ch for HW strips OR 6ch 5.1 for Virtual/Master Buses)
/// with optional draggable Brickwall Limiter ceiling line directly on the meter!
pub fn vu_meter(
    ui: &mut Ui,
    meter: &MeterLevel,
    multichannel_51: bool,
    height: f32,
    mut limiter_db: Option<&mut f32>,
    locked: bool,
) -> bool {
    let mut lim_changed = false;
    let num_bars = if multichannel_51 { CHANNELS_51 } else { 2 };
    let bar_w = if multichannel_51 { 4.5 } else { 8.0 };
    let gap = 1.5;
    let total_w = num_bars as f32 * bar_w + (num_bars as f32 - 1.0) * gap + 6.0;

    let sense = if limiter_db.is_some() {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(Vec2::new(total_w, height), sense);

    let top = rect.top() + 8.0;
    let bottom = rect.bottom() - if multichannel_51 { 14.0 } else { 8.0 };
    let meter_h = (bottom - top).max(20.0);

    let db_to_y = |db: f32| -> f32 {
        let norm = ((db + 60.0) / 66.0).clamp(0.0, 1.0); // -60 dB .. +6 dB
        bottom - norm * meter_h
    };
    let y_to_db = |y: f32| -> f32 {
        let norm = ((bottom - y) / meter_h).clamp(0.0, 1.0);
        norm * 66.0 - 60.0
    };

    if !locked {
        if let Some(lim) = limiter_db.as_deref_mut() {
            if response.double_clicked() {
                *lim = 0.0;
                lim_changed = true;
            } else if response.dragged() {
                if let Some(pos) = response.interact_pointer_pos() {
                    *lim = y_to_db(pos.y).clamp(-24.0, 0.0);
                    lim_changed = true;
                }
            }
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(5), BG_WELL);
        p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0_f32, BORDER_SUBTLE), egui::StrokeKind::Inside);

        let segments = 24;
        let seg_h = (meter_h / segments as f32) - 1.2;
        let start_x = rect.left() + 3.0;

        for ch in 0..num_bars {
            let x0 = start_x + ch as f32 * (bar_w + gap);
            let peak_db = meter.peak_db[ch];
            let hold_db = meter.hold_db[ch];

            for s in 0..segments {
                let frac = (s as f32 + 0.5) / segments as f32;
                let seg_db = -60.0 + frac * 66.0;
                let y1 = bottom - (s as f32) * (meter_h / segments as f32);
                let y0 = y1 - seg_h;
                let lit = peak_db >= seg_db;

                let col = if seg_db >= 0.0 {
                    if lit { ACCENT_RED } else { Color32::from_rgb(48, 18, 24) }
                } else if seg_db >= -9.0 {
                    if lit { ACCENT_AMBER } else { Color32::from_rgb(46, 36, 16) }
                } else if ch == 3 && multichannel_51 {
                    // Subtle violet-sky highlight for LFE Sub bar
                    if lit { ACCENT_VIOLET } else { Color32::from_rgb(28, 24, 44) }
                } else if lit {
                    ACCENT_EMERALD
                } else {
                    Color32::from_rgb(16, 36, 32)
                };

                p.rect_filled(
                    Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x0 + bar_w, y1)),
                    CornerRadius::same(1),
                    col,
                );
            }

            // Peak-hold glowing tick
            if hold_db > -58.0 {
                let hy = db_to_y(hold_db);
                let hcol = if hold_db >= 0.0 {
                    ACCENT_RED
                } else if hold_db >= -9.0 {
                    ACCENT_AMBER
                } else {
                    Color32::WHITE
                };
                p.line_segment(
                    [Pos2::new(x0, hy), Pos2::new(x0 + bar_w, hy)],
                    Stroke::new(1.8_f32, hcol),
                );
            }

            if multichannel_51 {
                let short_lbl = match ch {
                    0 => "L",
                    1 => "R",
                    2 => "C",
                    3 => "S",
                    4 => "l",
                    _ => "r",
                };
                p.text(
                    Pos2::new(x0 + bar_w * 0.5, rect.bottom() - 6.0),
                    Align2::CENTER_CENTER,
                    short_lbl,
                    FontId::monospace(7.0),
                    if meter.peak_db[ch] > -50.0 {
                        TEXT_PRIMARY
                    } else {
                        TEXT_MUTED
                    },
                );
            }
        }

        // Draggable Brickwall Limiter ceiling line
        if let Some(lim) = limiter_db {
            let ly = db_to_y(*lim);
            let lim_col = if meter.limiter_gr_db > 0.2 {
                ACCENT_RED
            } else {
                ACCENT_AMBER
            };
            p.line_segment(
                [Pos2::new(rect.left() + 2.0, ly), Pos2::new(rect.right() - 2.0, ly)],
                Stroke::new(2.0_f32, lim_col),
            );
            p.text(
                Pos2::new(rect.center().x, (ly - 6.0).max(rect.top() + 6.0)),
                Align2::CENTER_CENTER,
                format!("{:.0}", *lim),
                FontId::monospace(7.5),
                lim_col,
            );
        }
    }

    if multichannel_51 {
        let tip = (0..CHANNELS_51)
            .map(|c| format!("{}: {:.1} dB", CHANNEL_LABELS_51[c], meter.peak_db[c]))
            .collect::<Vec<_>>()
            .join(" | ");
        response.on_hover_text(tip);
    }

    lim_changed
}

/// Sleek glowing toggle pill button used for A1-A3, B1-B2, MUTE, SOLO, MONO, EQ, M.C., K.
pub fn pill_toggle(
    ui: &mut Ui,
    label: &str,
    active: bool,
    active_color: Color32,
    size: Vec2,
    locked: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg = if active {
            Color32::from_rgba_unmultiplied(
                active_color.r(),
                active_color.g(),
                active_color.b(),
                48,
            )
        } else if response.hovered() && !locked {
            Color32::from_rgb(30, 39, 58)
        } else {
            BG_WELL
        };
        let border = if active {
            active_color
        } else if response.hovered() && !locked {
            BORDER_ACTIVE
        } else {
            BORDER_SUBTLE
        };
        let text_col = if active {
            Color32::WHITE
        } else {
            TEXT_SECONDARY
        };

        p.rect_filled(rect, CornerRadius::same(5), bg);
        p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.1_f32, border), egui::StrokeKind::Inside);
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(10.0),
            text_col,
        );
    }
    response
}

/// Animated dual-reel cassette graphic for the modern Tape Recorder / Player deck.
pub fn cassette_reels_widget(
    ui: &mut Ui,
    spinning: bool,
    recording: bool,
    time_secs: f64,
    peak_db: f32,
    size: Vec2,
) {
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), BG_WELL);
    p.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0_f32, if recording { ACCENT_RED } else { BORDER_SUBTLE }),
        egui::StrokeKind::Inside,
    );

    let angle = if spinning || recording {
        (time_secs * 3.5) as f32
    } else {
        0.0
    };
    let r = (rect.height() * 0.34).min(13.0);
    let c1 = Pos2::new(rect.left() + rect.width() * 0.27, rect.center().y);
    let c2 = Pos2::new(rect.left() + rect.width() * 0.73, rect.center().y);

    // Tape ribbon bridge
    let accent = if recording {
        ACCENT_RED
    } else if spinning {
        ACCENT_CYAN
    } else {
        TEXT_MUTED
    };
    p.line_segment(
        [Pos2::new(c1.x, c1.y + r * 0.75), Pos2::new(c2.x, c2.y + r * 0.75)],
        Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 120)),
    );

    for center in [c1, c2] {
        p.circle_filled(center, r, Color32::from_rgb(20, 26, 38));
        p.circle_stroke(center, r, Stroke::new(1.2_f32, accent));
        p.circle_filled(center, r * 0.35, BG_OBSIDIAN);
        for spoke in 0..3 {
            let a = angle + spoke as f32 * (TAU / 3.0);
            let dir = Vec2::new(a.cos(), a.sin());
            p.line_segment(
                [center + dir * (r * 0.36), center + dir * (r * 0.85)],
                Stroke::new(1.5_f32, accent),
            );
        }
    }

    // Tiny live level bar at the bottom of the reel window
    let lvl = ((peak_db + 60.0) / 60.0).clamp(0.0, 1.0);
    let bar_w = (rect.width() - 8.0) * lvl;
    if bar_w > 1.0 {
        p.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left() + 4.0, rect.bottom() - 3.5),
                Vec2::new(bar_w, 2.0),
            ),
            CornerRadius::same(1),
            accent,
        );
    }
}

/// Interactive 6-Band Full Parametric Equalizer Graph with Real-Time FFT Spectrum & Draggable Nodes.
pub fn parametric_eq_canvas(
    ui: &mut Ui,
    bands: &mut [EqBand; 6],
    selected_band: &mut usize,
    spectrum_db: &[f32; SPECTRUM_BINS],
    eq_enabled: bool,
    size: Vec2,
) -> bool {
    let mut changed = false;
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());

    let min_f = 20.0_f32;
    let max_f = 20_000.0_f32;
    let log_span = (max_f / min_f).ln();

    let freq_to_x = |f: f32| -> f32 {
        let t = ((f.clamp(min_f, max_f) / min_f).ln() / log_span).clamp(0.0, 1.0);
        rect.left() + t * rect.width()
    };
    let x_to_freq = |x: f32| -> f32 {
        let t = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        (min_f * (t * log_span).exp()).clamp(20.0, 20_000.0)
    };
    let db_to_y = |db: f32| -> f32 {
        let t = ((db + 18.0) / 36.0).clamp(0.0, 1.0);
        rect.bottom() - t * rect.height()
    };
    let y_to_db = |y: f32| -> f32 {
        let t = ((rect.bottom() - y) / rect.height()).clamp(0.0, 1.0);
        (t * 36.0 - 18.0).clamp(-18.0, 18.0)
    };

    // Node picking & dragging
    if response.drag_started() || response.clicked() {
        if let Some(pos) = response.interact_pointer_pos() {
            let mut best_idx = *selected_band;
            let mut best_dist = f32::MAX;
            for (i, b) in bands.iter().enumerate() {
                let p = Pos2::new(freq_to_x(b.freq_hz), db_to_y(b.gain_db));
                let d = p.distance(pos);
                if d < best_dist {
                    best_dist = d;
                    best_idx = i;
                }
            }
            if best_dist < 28.0 {
                *selected_band = best_idx;
            }
        }
    }
    if response.double_clicked() {
        bands[*selected_band].gain_db = 0.0;
        changed = true;
    } else if response.dragged() {
        if let Some(pos) = response.interact_pointer_pos() {
            let b = &mut bands[*selected_band];
            b.freq_hz = x_to_freq(pos.x).round();
            if !matches!(b.filter_type, EqFilterType::LowPass | EqFilterType::HighPass | EqFilterType::Notch) {
                b.gain_db = (y_to_db(pos.y) * 10.0).round() / 10.0;
            }
            changed = true;
        }
    } else if response.hovered() {
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll.abs() > 0.1 {
            let b = &mut bands[*selected_band];
            b.q = (b.q + scroll.signum() * 0.15).clamp(0.2, 12.0);
            changed = true;
        }
    }

    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), BG_WELL);
        p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0_f32, BORDER_ACTIVE), egui::StrokeKind::Inside);

        // Log frequency vertical grid lines
        for &f in &[30.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10000.0, 16000.0] {
            let x = freq_to_x(f);
            p.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 24)),
            );
            let lbl = if f >= 1000.0 {
                format!("{}k", (f / 1000.0) as i32)
            } else {
                format!("{}", f as i32)
            };
            p.text(
                Pos2::new(x + 2.0, rect.bottom() - 4.0),
                Align2::LEFT_BOTTOM,
                lbl,
                FontId::monospace(8.5),
                TEXT_MUTED,
            );
        }

        // Horizontal dB lines
        for &db in &[-12.0, -6.0, 0.0, 6.0, 12.0] {
            let y = db_to_y(db);
            let col = if db == 0.0 {
                Color32::from_rgba_unmultiplied(148, 163, 184, 70)
            } else {
                Color32::from_rgba_unmultiplied(148, 163, 184, 22)
            };
            p.line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0_f32, col));
            p.text(
                Pos2::new(rect.left() + 4.0, y - 2.0),
                Align2::LEFT_BOTTOM,
                format!("{:+.0}dB", db),
                FontId::monospace(8.0),
                TEXT_MUTED,
            );
        }

        // Live FFT Spectrum bars behind the EQ curve
        let bin_w = rect.width() / SPECTRUM_BINS as f32;
        for (i, &db) in spectrum_db.iter().enumerate() {
            let norm = ((db + 84.0) / 84.0).clamp(0.0, 1.0);
            if norm > 0.01 {
                let h = norm * rect.height() * 0.88;
                let x = rect.left() + i as f32 * bin_w;
                p.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x, rect.bottom() - h),
                        Pos2::new(x + (bin_w - 1.0).max(1.0), rect.bottom()),
                    ),
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(56, 189, 248, 34),
                );
            }
        }

        // Combined EQ magnitude response curve
        let steps = 160;
        let curve_col = if eq_enabled { ACCENT_SKY } else { TEXT_MUTED };
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let f = min_f * (t * log_span).exp();
            let db = evaluate_eq_curve_db(bands, f);
            pts.push(Pos2::new(rect.left() + t * rect.width(), db_to_y(db)));
        }
        p.add(Shape::line(pts, Stroke::new(2.4_f32, curve_col)));

        // Draggable glowing band nodes
        for (i, b) in bands.iter().enumerate() {
            let pos = Pos2::new(freq_to_x(b.freq_hz), db_to_y(b.gain_db));
            let col = if b.enabled {
                EQ_BAND_COLORS[i]
            } else {
                TEXT_MUTED
            };
            let is_sel = i == *selected_band;
            if is_sel {
                p.circle_filled(
                    pos,
                    14.0,
                    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 45),
                );
            }
            p.circle_filled(pos, if is_sel { 8.5 } else { 7.0 }, col);
            p.circle_stroke(
                pos,
                if is_sel { 8.5 } else { 7.0 },
                Stroke::new(1.5_f32, Color32::WHITE),
            );
            p.text(
                pos,
                Align2::CENTER_CENTER,
                format!("{}", i + 1),
                FontId::proportional(9.5),
                BG_OBSIDIAN,
            );
        }
    }

    changed
}

/// Custom app logo badge drawn in crisp vector geometry.
pub fn draw_brand_badge(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(26.0, 26.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(7), Color32::from_rgb(18, 32, 48));
    p.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.2_f32, ACCENT_CYAN), egui::StrokeKind::Inside);

    // 3 stylized glowing mixer fader bars inside the icon
    let heights = [0.55_f32, 0.85, 0.68];
    let colors = [ACCENT_CYAN, ACCENT_VIOLET, ACCENT_EMERALD];
    for i in 0..3 {
        let x = rect.left() + 6.0 + i as f32 * 6.5;
        let top = rect.bottom() - 4.0 - heights[i] * 16.0;
        p.line_segment(
            [Pos2::new(x, rect.bottom() - 4.0), Pos2::new(x, top)],
            Stroke::new(2.4_f32, colors[i]),
        );
        p.circle_filled(Pos2::new(x, top), 2.1, Color32::WHITE);
    }
}

/// Tiny decorative angle helper silence check
#[allow(dead_code)]
fn _unused_const() -> f32 {
    FRAC_PI_4
}
