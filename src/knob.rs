use eframe::egui::{self, Color32, Pos2, Sense, Stroke, StrokeKind, Vec2};

/// Physical-look circular drag knob for EQ gains in `0.0..=2.0` (1.0 = unity).
pub fn eq_knob(ui: &mut egui::Ui, value: &mut f32, color: Color32) -> egui::Response {
    let size = Vec2::splat(52.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    let center = rect.center();
    let outer_radius = rect.width() * 0.46;
    let face_radius = outer_radius * 0.82;
    let arc_radius = face_radius * 0.78;

    let t = (*value).clamp(0.0, 2.0) / 2.0;
    let start = std::f32::consts::FRAC_PI_2 + 0.75; // lower-left
    let sweep = std::f32::consts::TAU * 0.75;
    let angle = start + sweep * t;

    // Outer bezel ring
    painter.circle_filled(center, outer_radius, Color32::from_gray(18));
    painter.circle_stroke(center, outer_radius, Stroke::new(1.5, Color32::from_gray(55)));

    // Face
    painter.circle_filled(center, face_radius, Color32::from_gray(42));

    // Tick marks at 9 stops around the arc
    let tick_count = 8u32;
    for i in 0..=tick_count {
        let tick_t = i as f32 / tick_count as f32;
        let tick_angle = start + sweep * tick_t;
        let outer_pt = polar(center, outer_radius - 1.5, tick_angle);
        let inner_pt = polar(center, outer_radius - 5.5, tick_angle);
        let tick_color = if tick_t <= t {
            color.gamma_multiply(0.65)
        } else {
            Color32::from_gray(58)
        };
        painter.line_segment([outer_pt, inner_pt], Stroke::new(1.5, tick_color));
    }

    // Value arc
    let arc_steps = 36;
    for i in 0..arc_steps {
        if t <= 0.0 {
            break;
        }
        let a0 = start + sweep * (i as f32 / arc_steps as f32) * t;
        let a1 = start + sweep * ((i + 1) as f32 / arc_steps as f32) * t;
        if a1 <= a0 {
            continue;
        }
        let p0 = polar(center, arc_radius, a0);
        let p1 = polar(center, arc_radius, a1);
        painter.line_segment([p0, p1], Stroke::new(3.5, color.gamma_multiply(0.95)));
    }

    // Inner ring border
    painter.circle_stroke(center, face_radius, Stroke::new(1.0, color.gamma_multiply(0.4)));

    // Pointer line + center dot
    let tip = polar(center, arc_radius - 4.0, angle);
    painter.line_segment([center, tip], Stroke::new(2.5, Color32::WHITE));
    painter.circle_filled(center, 3.5, Color32::WHITE);

    if response.dragged() {
        let delta = response.drag_delta().y;
        *value = (*value - delta * 0.012).clamp(0.0, 2.0);
        response.mark_changed();
    }
    if response.double_clicked() {
        *value = 1.0;
        response.mark_changed();
    }

    response.on_hover_text(format!(
        "{:.0}%  (drag ↑/↓, double-click = reset)",
        *value * 100.0
    ))
}

/// Horizontal tempo fader in `0.5..=1.5` (1.0 = original speed).
/// `bpm_hint` is the track's analyzed BPM, used in the label.
pub fn tempo_fader(
    ui: &mut egui::Ui,
    value: &mut f32,
    bpm_hint: Option<f32>,
) -> egui::Response {
    const MIN: f32 = 0.5;
    const MAX: f32 = 1.5;
    const RANGE: f32 = MAX - MIN;

    let track_w = 150.0f32;
    let height = 34.0f32;
    let (rect, mut response) =
        ui.allocate_exact_size(Vec2::new(track_w + 24.0, height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    let t = ((*value - MIN) / RANGE).clamp(0.0, 1.0);
    let groove_y = rect.center().y;

    // Track groove
    let groove = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 12.0, groove_y - 3.0),
        Vec2::new(track_w, 6.0),
    );
    painter.rect_filled(groove, 3.0, Color32::from_gray(22));
    painter.rect_stroke(
        groove,
        3.0,
        Stroke::new(1.0, Color32::from_gray(52)),
        StrokeKind::Inside,
    );

    // Centre tick (tempo = 1.0)
    let center_x = groove.left() + groove.width() * 0.5;
    painter.line_segment(
        [
            egui::pos2(center_x, groove_y - 7.0),
            egui::pos2(center_x, groove_y + 7.0),
        ],
        Stroke::new(1.5, Color32::from_gray(100)),
    );

    // Filled range from centre to cap
    let cap_x = groove.left() + t * groove.width();
    let fill_rect = if *value >= 1.0 {
        egui::Rect::from_min_max(egui::pos2(center_x, groove_y - 3.0), egui::pos2(cap_x, groove_y + 3.0))
    } else {
        egui::Rect::from_min_max(egui::pos2(cap_x, groove_y - 3.0), egui::pos2(center_x, groove_y + 3.0))
    };
    if fill_rect.width() > 0.5 {
        let fill_color = if *value > 1.01 {
            Color32::from_rgb(200, 110, 30)
        } else if *value < 0.99 {
            Color32::from_rgb(30, 110, 200)
        } else {
            Color32::from_gray(90)
        };
        painter.rect_filled(fill_rect, 0.0, fill_color.gamma_multiply(0.5));
    }

    // Fader cap
    let cap_color = if (*value - 1.0).abs() < 0.01 {
        Color32::from_gray(160)
    } else if *value > 1.0 {
        Color32::from_rgb(220, 130, 50)
    } else {
        Color32::from_rgb(50, 130, 220)
    };
    let cap = egui::Rect::from_center_size(egui::pos2(cap_x, groove_y), Vec2::new(14.0, 28.0));
    painter.rect_filled(cap, 3.0, cap_color);
    painter.rect_stroke(
        cap,
        3.0,
        Stroke::new(1.5, Color32::from_gray(200)),
        StrokeKind::Inside,
    );
    // Grip lines
    for dy in [-4.5f32, 0.0, 4.5] {
        let y = groove_y + dy;
        painter.line_segment(
            [
                egui::pos2(cap.left() + 3.0, y),
                egui::pos2(cap.right() - 3.0, y),
            ],
            Stroke::new(1.0, Color32::from_gray(80)),
        );
    }

    if response.dragged() {
        let dx = response.drag_delta().x;
        *value = (*value + dx * RANGE / track_w).clamp(MIN, MAX);
        response.mark_changed();
    }
    if response.double_clicked() {
        *value = 1.0;
        response.mark_changed();
    }

    let bpm_str = bpm_hint
        .map(|b| format!(" = {:.1} BPM", b * *value))
        .unwrap_or_default();
    response.on_hover_text(format!(
        "Tempo ×{:.2}{bpm_str}  (drag, double-click = 1.0×)",
        *value
    ))
}

fn polar(center: Pos2, radius: f32, angle: f32) -> Pos2 {
    Pos2::new(
        center.x + radius * angle.cos(),
        center.y + radius * angle.sin(),
    )
}
