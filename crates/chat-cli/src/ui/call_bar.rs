use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget},
};
use streuen_chat::ActiveCallSnapshot;

use super::widgets::format_vu_bar;

pub(super) fn format_active_call_banner(call: Option<&ActiveCallSnapshot>) -> Option<String> {
    let call = call?;
    Some(format!(
        "{}{} ({})",
        call.channel_kind.icon(),
        call.channel_name,
        call.participants.len()
    ))
}

pub(super) fn render_global_active_call_bar(
    call: &ActiveCallSnapshot,
    call_window_open: bool,
    area: Rect,
    buf: &mut Buffer,
) {
    let border_color = if call.local_deafened || call.local_muted {
        Color::Yellow
    } else {
        Color::LightGreen
    };

    let meter = format_vu_bar(call.local_audio_level, 8);
    let meter_style = if call.local_muted {
        Style::default().fg(Color::DarkGray)
    } else if call.local_speaking {
        Style::default()
            .fg(Color::LightGreen)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Cyan)
    };

    let mut spans = vec![
        Span::styled(
            " ● LIVE CALL ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightGreen)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!(
                "{}{} ({} in call)",
                call.channel_kind.icon(),
                call.channel_name,
                call.participants.len()
            ),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(format!("[{meter}]"), meter_style),
        Span::raw("  "),
        Span::styled(
            if call.local_muted {
                " [Ctrl+U] 🔇 MUTED "
            } else {
                " [Ctrl+U] 🎙 MIC ON "
            },
            if call.local_muted {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            },
        ),
        Span::raw(" "),
        Span::styled(
            if call.local_deafened {
                " [Ctrl+F] 🔕 DEAF "
            } else {
                " [Ctrl+F] 🔊 AUDIO "
            },
            if call.local_deafened {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            },
        ),
    ];

    if call.channel_kind.supports_video() {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            if call.local_video_enabled {
                " [Ctrl+V] 📹 CAM ON "
            } else {
                " [Ctrl+V] 📹 CAM OFF "
            },
            if call.local_video_enabled {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD)
            },
        ));
    }

    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        if call.local_screen_sharing {
            " [Ctrl+E] 🖥 SHARING "
        } else {
            " [Ctrl+E] 🖥 SHARE "
        },
        if call.local_screen_sharing {
            Style::default()
                .fg(Color::Black)
                .bg(Color::LightCyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::White).bg(Color::DarkGray)
        },
    ));

    let sharing_peers = call
        .participants
        .iter()
        .filter(|p| p.screen_sharing)
        .count();
    if sharing_peers > 0 && !call.local_screen_sharing {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            format!(" [w] 🖥 {sharing_peers} LIVE "),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
    }

    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        if call_window_open {
            " [Ctrl+O] ↗ WINDOW "
        } else {
            " [Ctrl+O] ↗ POP OUT "
        },
        if call_window_open {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD)
        },
    ));

    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        " [Ctrl+X] ✕ DROP ",
        Style::default()
            .fg(Color::White)
            .bg(Color::Red)
            .add_modifier(Modifier::BOLD),
    ));

    Paragraph::new(Line::from(spans))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_type(BorderType::Double)
                .border_style(
                    Style::default()
                        .fg(border_color)
                        .add_modifier(Modifier::BOLD),
                ),
        )
        .render(area, buf);
}
