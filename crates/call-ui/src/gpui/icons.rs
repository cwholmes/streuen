//! Resolution-independent vector icons and lightweight hover tooltips for GPUI views.

use std::time::Duration;

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, FontWeight, Hsla, LineCap, LineJoin, PathBuilder,
    PathStyle, Pixels, Point, Render, SharedString, StrokeOptions, Window, canvas, div, point,
    prelude::*, px,
};

/// Built-in crisp vector icons rendered on a 24×24 coordinate grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconKind {
    /// Active microphone symbol.
    Mic,
    /// Muted microphone symbol with a diagonal slash line across it.
    MicOff,
    /// Active headphones symbol.
    Headphones,
    /// Deafened headphones symbol with a diagonal slash line across it.
    HeadphonesOff,
    /// Active video camera symbol.
    Video,
    /// Disabled video camera symbol with a diagonal slash line across it.
    VideoOff,
    /// Monitor with upward share arrow for screen sharing.
    ScreenShare,
    /// External window box with top-right arrow for popping out.
    PopOut,
    /// Right-sidebar collapse icon (hide members panel).
    PanelRightClose,
    /// Right-sidebar expand icon (open members panel).
    PanelRightOpen,
    /// Plus symbol (`+`) for inviting contacts.
    Plus,
    /// Three horizontal dots (`⋯`) for dropdown menu trigger.
    MoreHorizontal,
    /// Horizontal sliders icon for Audio/Video settings.
    Sliders,
    /// Doorway with exit arrow for leaving a channel.
    LogOut,
    /// People silhouette icon for member indicator.
    Users,
}

/// Default tooltip show delay so icon hover labels appear briskly without flicker.
pub const ICON_TOOLTIP_DELAY: Duration = Duration::from_millis(200);

/// Render a crisp vector icon of the given [`IconKind`] scaled to `size` in `color`.
pub fn render_icon(kind: IconKind, size: Pixels, color: Hsla) -> AnyElement {
    canvas(
        |_bounds, _window, _cx| {},
        move |bounds, _, window, _cx| {
            paint_icon(kind, bounds, color, window);
        },
    )
    .size(size)
    .flex_shrink_0()
    .into_any_element()
}

/// Minimal styled hover tooltip view.
struct TextTooltip {
    text: SharedString,
    bg: Hsla,
    border: Hsla,
    fg: Hsla,
}

impl Render for TextTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .bg(self.bg)
            .border_1()
            .border_color(self.border)
            .shadow_md()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(self.fg)
            .child(self.text.clone())
    }
}

/// Construct a tooltip builder closure suitable for `.tooltip(...)` on stateful GPUI elements.
pub fn tooltip_view(
    text: impl Into<SharedString>,
    bg: Hsla,
    border: Hsla,
    fg: Hsla,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        let text = text.clone();
        cx.new(move |_| TextTooltip {
            text,
            bg,
            border,
            fg,
        })
        .into()
    }
}

struct IconPainter<'a> {
    bounds: Bounds<Pixels>,
    color: Hsla,
    window: &'a mut Window,
}

impl<'a> IconPainter<'a> {
    fn pt(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.bounds.origin.x + self.bounds.size.width * (x / 24.0),
            self.bounds.origin.y + self.bounds.size.height * (y / 24.0),
        )
    }

    fn stroke_width(&self, nominal_24: f32) -> f32 {
        let w = f32::from(self.bounds.size.width).max(1.0);
        (nominal_24 * (w / 24.0)).max(1.25)
    }

    fn stroke(&mut self, nominal_24: f32, draw: impl FnOnce(&mut PathBuilder, &dyn Fn(f32, f32) -> Point<Pixels>)) {
        let width = self.stroke_width(nominal_24);
        let mut builder = PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(
            StrokeOptions {
                line_width: width,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..StrokeOptions::default()
            },
        ));
        let pt_fn = |x: f32, y: f32| self.pt(x, y);
        draw(&mut builder, &pt_fn);
        if let Ok(path) = builder.build() {
            self.window.paint_path(path, self.color);
        }
    }

    fn fill(&mut self, draw: impl FnOnce(&mut PathBuilder, &dyn Fn(f32, f32) -> Point<Pixels>)) {
        let mut builder = PathBuilder::fill();
        let pt_fn = |x: f32, y: f32| self.pt(x, y);
        draw(&mut builder, &pt_fn);
        if let Ok(path) = builder.build() {
            self.window.paint_path(path, self.color);
        }
    }
}

/// Draw a rounded rectangle subpath on the 24×24 grid.
fn add_rounded_rect(
    b: &mut PathBuilder,
    p: &dyn Fn(f32, f32) -> Point<Pixels>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
) {
    let r = r.min(w * 0.5).min(h * 0.5);
    let k = r * 0.552_284_8;
    let x1 = x + w;
    let y1 = y + h;

    b.move_to(p(x + r, y));
    b.line_to(p(x1 - r, y));
    b.cubic_bezier_to(p(x1, y + r), p(x1 - r + k, y), p(x1, y + r - k));
    b.line_to(p(x1, y1 - r));
    b.cubic_bezier_to(p(x1 - r, y1), p(x1, y1 - r + k), p(x1 - r + k, y1));
    b.line_to(p(x + r, y1));
    b.cubic_bezier_to(p(x, y1 - r), p(x + r - k, y1), p(x, y1 - r + k));
    b.line_to(p(x, y + r));
    b.cubic_bezier_to(p(x + r, y), p(x, y + r - k), p(x + r - k, y));
    b.close();
}

/// Draw a circle subpath centered at `(cx, cy)` with radius `r`.
fn add_circle(
    b: &mut PathBuilder,
    p: &dyn Fn(f32, f32) -> Point<Pixels>,
    cx: f32,
    cy: f32,
    r: f32,
) {
    let k = r * 0.552_284_8;
    b.move_to(p(cx, cy - r));
    b.cubic_bezier_to(p(cx + r, cy), p(cx + k, cy - r), p(cx + r, cy - k));
    b.cubic_bezier_to(p(cx, cy + r), p(cx + r, cy + k), p(cx + k, cy + r));
    b.cubic_bezier_to(p(cx - r, cy), p(cx - k, cy + r), p(cx - r, cy + k));
    b.cubic_bezier_to(p(cx, cy - r), p(cx - r, cy - k), p(cx - k, cy - r));
    b.close();
}

fn draw_mic_base(painter: &mut IconPainter<'_>) {
    // Capsule body: x=9..15, y=2.5..13.5, r=3
    painter.stroke(2.0, |b, p| {
        add_rounded_rect(b, p, 9.0, 2.5, 6.0, 11.0, 3.0);
    });
    // U-shaped cradle around bottom of capsule
    painter.stroke(2.0, |b, p| {
        let r = 6.5;
        let k = r * 0.552_284_8;
        b.move_to(p(5.5, 10.5));
        b.cubic_bezier_to(p(12.0, 17.0), p(5.5, 10.5 + k), p(12.0 - k, 17.0));
        b.cubic_bezier_to(p(18.5, 10.5), p(12.0 + k, 17.0), p(18.5, 10.5 + k));
    });
    // Stem & base stand
    painter.stroke(2.0, |b, p| {
        b.move_to(p(12.0, 17.0));
        b.line_to(p(12.0, 21.5));
    });
    painter.stroke(2.0, |b, p| {
        b.move_to(p(8.5, 21.5));
        b.line_to(p(15.5, 21.5));
    });
}

fn draw_headphones_base(painter: &mut IconPainter<'_>) {
    // Top headband arch: semicircle centered at (12, 12.5), radius 8.5
    painter.stroke(2.0, |b, p| {
        let r = 8.5;
        let k = r * 0.552_284_8;
        b.move_to(p(3.5, 14.5));
        b.line_to(p(3.5, 12.5));
        b.cubic_bezier_to(p(12.0, 4.0), p(3.5, 12.5 - k), p(12.0 - k, 4.0));
        b.cubic_bezier_to(p(20.5, 12.5), p(12.0 + k, 4.0), p(20.5, 12.5 - k));
        b.line_to(p(20.5, 14.5));
    });
    // Left earcup
    painter.stroke(2.0, |b, p| {
        add_rounded_rect(b, p, 3.5, 13.5, 4.0, 6.5, 1.5);
    });
    // Right earcup
    painter.stroke(2.0, |b, p| {
        add_rounded_rect(b, p, 16.5, 13.5, 4.0, 6.5, 1.5);
    });
}

fn draw_video_base(painter: &mut IconPainter<'_>) {
    // Camera body
    painter.stroke(2.0, |b, p| {
        add_rounded_rect(b, p, 2.5, 6.5, 13.0, 11.0, 2.0);
    });
    // Camera lens cone on right
    painter.stroke(2.0, |b, p| {
        b.move_to(p(15.5, 10.2));
        b.line_to(p(21.2, 7.0));
        b.line_to(p(21.2, 17.0));
        b.line_to(p(15.5, 13.8));
        b.close();
    });
}

fn draw_diagonal_slash(painter: &mut IconPainter<'_>) {
    painter.stroke(2.3, |b, p| {
        b.move_to(p(3.0, 3.0));
        b.line_to(p(21.0, 21.0));
    });
}

fn paint_icon(kind: IconKind, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let mut painter = IconPainter {
        bounds,
        color,
        window,
    };

    match kind {
        IconKind::Mic => {
            draw_mic_base(&mut painter);
        }
        IconKind::MicOff => {
            draw_mic_base(&mut painter);
            draw_diagonal_slash(&mut painter);
        }
        IconKind::Headphones => {
            draw_headphones_base(&mut painter);
        }
        IconKind::HeadphonesOff => {
            draw_headphones_base(&mut painter);
            draw_diagonal_slash(&mut painter);
        }
        IconKind::Video => {
            draw_video_base(&mut painter);
        }
        IconKind::VideoOff => {
            draw_video_base(&mut painter);
            draw_diagonal_slash(&mut painter);
        }
        IconKind::ScreenShare => {
            // Monitor bezel
            painter.stroke(2.0, |b, p| {
                add_rounded_rect(b, p, 2.5, 3.5, 19.0, 13.0, 2.0);
            });
            // Stand neck
            painter.stroke(2.0, |b, p| {
                b.move_to(p(12.0, 16.5));
                b.line_to(p(12.0, 20.5));
            });
            // Stand foot
            painter.stroke(2.0, |b, p| {
                b.move_to(p(8.0, 20.5));
                b.line_to(p(16.0, 20.5));
            });
            // Upward share arrow inside monitor
            painter.stroke(2.0, |b, p| {
                b.move_to(p(12.0, 13.5));
                b.line_to(p(12.0, 7.2));
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(9.0, 10.0));
                b.line_to(p(12.0, 7.0));
                b.line_to(p(15.0, 10.0));
            });
        }
        IconKind::PopOut => {
            // Square window frame with open top-right corner
            painter.stroke(2.0, |b, p| {
                let r = 2.0;
                let k = r * 0.552_284_8;
                b.move_to(p(12.5, 4.5));
                b.line_to(p(6.0, 4.5));
                b.cubic_bezier_to(p(4.0, 6.5), p(6.0 - k, 4.5), p(4.0, 6.5 - k));
                b.line_to(p(4.0, 18.0));
                b.cubic_bezier_to(p(6.0, 20.0), p(4.0, 18.0 + k), p(6.0 - k, 20.0));
                b.line_to(p(17.5, 20.0));
                b.cubic_bezier_to(p(19.5, 18.0), p(17.5 + k, 20.0), p(19.5, 18.0 + k));
                b.line_to(p(19.5, 11.5));
            });
            // Top-right corner arrow head
            painter.stroke(2.0, |b, p| {
                b.move_to(p(15.0, 4.0));
                b.line_to(p(20.0, 4.0));
                b.line_to(p(20.0, 9.0));
            });
            // Diagonal arrow shaft
            painter.stroke(2.0, |b, p| {
                b.move_to(p(11.5, 12.5));
                b.line_to(p(20.0, 4.0));
            });
        }
        IconKind::PanelRightClose => {
            painter.stroke(2.0, |b, p| {
                add_rounded_rect(b, p, 3.0, 3.5, 18.0, 17.0, 2.0);
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(15.0, 3.5));
                b.line_to(p(15.0, 20.5));
            });
            // Right-pointing chevron (collapse to right)
            painter.stroke(2.0, |b, p| {
                b.move_to(p(8.0, 9.5));
                b.line_to(p(11.0, 12.0));
                b.line_to(p(8.0, 14.5));
            });
        }
        IconKind::PanelRightOpen => {
            painter.stroke(2.0, |b, p| {
                add_rounded_rect(b, p, 3.0, 3.5, 18.0, 17.0, 2.0);
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(15.0, 3.5));
                b.line_to(p(15.0, 20.5));
            });
            // Left-pointing chevron (expand from right)
            painter.stroke(2.0, |b, p| {
                b.move_to(p(11.0, 9.5));
                b.line_to(p(8.0, 12.0));
                b.line_to(p(11.0, 14.5));
            });
        }
        IconKind::Plus => {
            painter.stroke(2.2, |b, p| {
                b.move_to(p(5.0, 12.0));
                b.line_to(p(19.0, 12.0));
            });
            painter.stroke(2.2, |b, p| {
                b.move_to(p(12.0, 5.0));
                b.line_to(p(12.0, 19.0));
            });
        }
        IconKind::MoreHorizontal => {
            painter.fill(|b, p| {
                add_circle(b, p, 5.5, 12.0, 1.75);
                add_circle(b, p, 12.0, 12.0, 1.75);
                add_circle(b, p, 18.5, 12.0, 1.75);
            });
        }
        IconKind::Sliders => {
            // Top slider row
            painter.stroke(2.0, |b, p| {
                b.move_to(p(4.0, 7.0));
                b.line_to(p(9.0, 7.0));
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(13.0, 7.0));
                b.line_to(p(20.0, 7.0));
            });
            painter.stroke(2.0, |b, p| {
                add_circle(b, p, 11.0, 7.0, 2.0);
            });
            // Middle slider row
            painter.stroke(2.0, |b, p| {
                b.move_to(p(4.0, 12.0));
                b.line_to(p(14.0, 12.0));
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(18.0, 12.0));
                b.line_to(p(20.0, 12.0));
            });
            painter.stroke(2.0, |b, p| {
                add_circle(b, p, 16.0, 12.0, 2.0);
            });
            // Bottom slider row
            painter.stroke(2.0, |b, p| {
                b.move_to(p(4.0, 17.0));
                b.line_to(p(7.0, 17.0));
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(11.0, 17.0));
                b.line_to(p(20.0, 17.0));
            });
            painter.stroke(2.0, |b, p| {
                add_circle(b, p, 9.0, 17.0, 2.0);
            });
        }
        IconKind::LogOut => {
            // Door frame on left
            painter.stroke(2.0, |b, p| {
                let r = 2.0;
                let k = r * 0.552_284_8;
                b.move_to(p(10.0, 4.0));
                b.line_to(p(6.0, 4.0));
                b.cubic_bezier_to(p(4.0, 6.0), p(6.0 - k, 4.0), p(4.0, 6.0 - k));
                b.line_to(p(4.0, 18.0));
                b.cubic_bezier_to(p(6.0, 20.0), p(4.0, 18.0 + k), p(6.0 - k, 20.0));
                b.line_to(p(10.0, 20.0));
            });
            // Arrow pointing right
            painter.stroke(2.0, |b, p| {
                b.move_to(p(15.5, 8.0));
                b.line_to(p(20.0, 12.0));
                b.line_to(p(15.5, 16.0));
            });
            painter.stroke(2.0, |b, p| {
                b.move_to(p(9.5, 12.0));
                b.line_to(p(20.0, 12.0));
            });
        }
        IconKind::Users => {
            // Primary head
            painter.stroke(2.0, |b, p| {
                add_circle(b, p, 9.5, 8.0, 3.2);
            });
            // Primary shoulders
            painter.stroke(2.0, |b, p| {
                b.move_to(p(3.5, 19.5));
                b.cubic_bezier_to(p(9.5, 14.5), p(3.5, 16.0), p(6.2, 14.5));
                b.cubic_bezier_to(p(15.5, 19.5), p(12.8, 14.5), p(15.5, 16.0));
            });
            // Secondary head silhouette on right
            painter.stroke(2.0, |b, p| {
                b.move_to(p(15.5, 5.5));
                b.cubic_bezier_to(p(18.0, 8.0), p(17.2, 5.7), p(18.0, 6.7));
                b.cubic_bezier_to(p(15.5, 10.5), p(18.0, 9.3), p(17.2, 10.3));
            });
            // Secondary shoulder on right
            painter.stroke(2.0, |b, p| {
                b.move_to(p(17.5, 14.8));
                b.cubic_bezier_to(p(21.0, 19.5), p(19.6, 15.2), p(21.0, 17.0));
            });
        }
    }
}
