use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Flex, Layout, Rect},
    style::Color,
};
use streuen_chat::VideoFrame;

/// Shared pane focus state for two-pane (Sidebar + Composer) chat views.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneFocus {
    Sidebar,
    Composer,
}

/// Format a 0..=100 audio level into an ASCII/block VU meter bar of fixed character `width`.
pub fn format_vu_bar(level: u8, width: usize) -> String {
    let filled = (((level as usize) * width) + 50) / 100;
    let filled = filled.min(width);
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

/// Compute a centered modal rectangle of `width_pct`% width and `height` rows inside `area`.
pub fn centered_modal_rect(area: Rect, width_pct: u16, height: u16) -> Rect {
    let [v] = Layout::vertical([Constraint::Length(height)])
        .flex(Flex::Center)
        .areas(area);
    let [popup] = Layout::horizontal([Constraint::Percentage(width_pct)])
        .flex(Flex::Center)
        .areas(v);
    popup
}

/// Render an RGB24 `VideoFrame` into `area` using Unicode upper-half-block (`▀`) truecolor cells.
/// Used exclusively for the Settings camera test preview (active calls render video in pop-out windows).
pub fn render_rgb_halfblock_frame(frame: &VideoFrame, area: Rect, buf: &mut Buffer) {
    if !frame.is_valid() || area.width == 0 || area.height == 0 {
        return;
    }
    let cols = area.width as usize;
    let rows = area.height as usize;
    let fw = frame.width as usize;
    let fh = frame.height as usize;

    for row in 0..rows {
        let y_top = ((row * 2) * fh) / (rows * 2).max(1);
        let y_bot = ((row * 2 + 1) * fh) / (rows * 2).max(1);
        for col in 0..cols {
            let x = (col * fw) / cols.max(1);
            let (tr, tg, tb) = frame.pixel(x as u16, y_top as u16);
            let (br, bg, bb) = frame.pixel(x as u16, y_bot as u16);
            if let Some(cell) = buf.cell_mut((area.x + col as u16, area.y + row as u16)) {
                cell.set_symbol("▀")
                    .set_fg(Color::Rgb(tr, tg, tb))
                    .set_bg(Color::Rgb(br, bg, bb));
            }
        }
    }
}
