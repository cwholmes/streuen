use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget},
};
use streuen_call_ui::format_participant_badges;
use streuen_chat::{ActiveCallSnapshot, CallParticipant};
use streuen_storage::{ChannelInfo, ConversationId, UserId};

use crate::ui::chat_view::resolve_name;
use crate::ui::widgets::format_vu_bar;

pub(super) struct CallStageContext<'a> {
    pub channel: &'a ChannelInfo,
    pub active_call: Option<&'a ActiveCallSnapshot>,
    pub call_window_open: bool,
    pub call_participants_by_channel: &'a HashMap<ConversationId, Vec<CallParticipant>>,
    pub local_user_id: &'a UserId,
    pub nicknames: &'a HashMap<UserId, String>,
}

/// Render the Voice/Video Call Stage panel (text controls & roster only; video is shown only
/// once the call is popped out to a dedicated window).
pub(super) fn render_call_stage_panel(ctx: &CallStageContext<'_>, area: Rect, buf: &mut Buffer) {
    let ch = ctx.channel;
    let in_this_call = ctx
        .active_call
        .map(|c| c.conversation_id == ch.conversation_id)
        .unwrap_or(false);

    let (border_color, border_type) = if in_this_call {
        (Color::LightGreen, BorderType::Double)
    } else {
        (Color::Cyan, BorderType::Rounded)
    };

    let title_line = if in_this_call {
        Line::from(vec![
            Span::raw(" "),
            Span::styled(
                format!(" ● LIVE {} CALL — CONNECTED ", ch.kind.label().to_uppercase()),
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("  {}{} · 🔒 PQ-E2EE ", ch.kind.icon(), ch.name),
                Style::default()
                    .fg(Color::LightGreen)
                    .add_modifier(Modifier::BOLD),
            ),
        ])
    } else {
        Line::from(Span::styled(
            format!(
                " {} {} Channel — Ready [c: Join Call] ",
                ch.kind.icon(),
                ch.kind.label()
            ),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
    };

    let outer = Block::default()
        .title(title_line)
        .borders(Borders::ALL)
        .border_type(border_type)
        .border_style(
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        );
    let inner = outer.inner(area);
    outer.render(area, buf);

    if in_this_call {
        if let Some(call) = ctx.active_call {
            render_call_info_and_roster(
                call,
                ctx.call_window_open,
                ctx.local_user_id,
                ctx.nicknames,
                inner,
                buf,
            );
        }
    } else {
        let callers = ctx
            .call_participants_by_channel
            .get(&ch.conversation_id)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        let mut lines = Vec::new();
        if callers.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No one is currently in this call.",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            let names: Vec<String> = callers
                .iter()
                .map(|p| resolve_name(&p.user_id, ctx.local_user_id, ctx.nicknames))
                .collect();
            lines.push(Line::from(vec![
                Span::styled(
                    format!("  ● {} in call: ", callers.len()),
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(names.join(", "), Style::default().fg(Color::White)),
            ]));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(vec![
            Span::styled(
                "  [c] Join Call",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled("[i] Invite DM User", Style::default().fg(Color::Yellow)),
            Span::raw("   "),
            Span::styled(
                "[4] Audio/Video Settings",
                Style::default().fg(Color::Cyan),
            ),
        ]));
        Paragraph::new(lines).render(inner, buf);
    }
}

fn render_call_info_and_roster(
    call: &ActiveCallSnapshot,
    call_window_open: bool,
    local_user_id: &UserId,
    nicknames: &HashMap<UserId, String>,
    area: Rect,
    buf: &mut Buffer,
) {
    let mut lines = Vec::new();

    let mut ctrl_spans = vec![
        Span::styled(
            " [x] Drop ",
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            if call.local_muted {
                " [u] Unmute 🔇 "
            } else {
                " [u] Mute 🎙 "
            },
            if call.local_muted {
                Style::default().fg(Color::Black).bg(Color::Yellow)
            } else {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            },
        ),
        Span::raw(" "),
        Span::styled(
            if call.local_deafened {
                " [f] Undeaf 🔕 "
            } else {
                " [f] Deafen 🔊 "
            },
            if call.local_deafened {
                Style::default().fg(Color::Black).bg(Color::Yellow)
            } else {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            },
        ),
    ];
    if call.channel_kind.supports_video() {
        ctrl_spans.push(Span::raw(" "));
        ctrl_spans.push(Span::styled(
            if call.local_video_enabled {
                " [v] Cam Off 📹 "
            } else {
                " [v] Cam On 📹 "
            },
            if call.local_video_enabled {
                Style::default().fg(Color::Black).bg(Color::Green)
            } else {
                Style::default().fg(Color::White).bg(Color::DarkGray)
            },
        ));
    }
    ctrl_spans.push(Span::raw(" "));
    ctrl_spans.push(Span::styled(
        if call.local_screen_sharing {
            " [s] Stop Share 🖥 "
        } else {
            " [s] Share Screen 🖥 "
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
    let remote_sharer_count = call
        .participants
        .iter()
        .filter(|p| &p.user_id != local_user_id && p.screen_sharing)
        .count();
    if remote_sharer_count > 0 {
        ctrl_spans.push(Span::raw(" "));
        ctrl_spans.push(Span::styled(
            format!(" [w] Watch Screen ({remote_sharer_count}) 🖥 "),
            Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
        ));
    }
    ctrl_spans.push(Span::raw(" "));
    ctrl_spans.push(Span::styled(
        if call_window_open {
            " [o] Focus Window ↗ "
        } else {
            " [o] Pop Out ↗ "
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
    if call_window_open {
        ctrl_spans.push(Span::raw(" "));
        ctrl_spans.push(Span::styled(
            " [O] Close Window ",
            Style::default().fg(Color::White).bg(Color::DarkGray),
        ));
    }
    lines.push(Line::from(ctrl_spans));

    lines.push(Line::from(vec![
        Span::styled("  Audio:   ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            call.audio_engine_status.clone(),
            Style::default().fg(Color::Gray),
        ),
    ]));
    if call.channel_kind.supports_video() {
        let video_hint = if call_window_open {
            format!(
                "{} · Video open in popped-out window",
                call.video_engine_status
            )
        } else {
            format!(
                "{} · Video shown only when popped out (press [o] or Ctrl+O)",
                call.video_engine_status
            )
        };
        lines.push(Line::from(vec![
            Span::styled("  Video:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(video_hint, Style::default().fg(Color::Magenta)),
        ]));
    }
    if call.local_screen_sharing {
        let lbl = call
            .local_screen_share_label
            .as_deref()
            .unwrap_or("Screen");
        let audio_tag = if call.local_screen_share_audio {
            " + App Audio 🔊"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            Span::styled("  Screen:  ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("Sharing {lbl}{audio_tag} ({})", call.screen_share_status),
                Style::default()
                    .fg(Color::LightCyan)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }
    let screen_suffix = if call.tx_screen_frames > 0 || call.rx_screen_frames > 0 {
        format!(
            " · Screen {}/{}",
            call.tx_screen_frames, call.rx_screen_frames
        )
    } else {
        String::new()
    };
    let relay_suffix = if call.relayed_tx_packets > 0 || call.relayed_rx_packets > 0 {
        format!(
            " · Relay {}/{}",
            call.relayed_tx_packets, call.relayed_rx_packets
        )
    } else {
        String::new()
    };
    lines.push(Line::from(vec![
        Span::styled("  Stream:  ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            format!(
                "TX/RX Audio {}/{} · Video {}/{}{screen_suffix}{relay_suffix}",
                call.tx_audio_packets,
                call.rx_audio_packets,
                call.tx_video_frames,
                call.rx_video_frames
            ),
            Style::default().fg(Color::Cyan),
        ),
    ]));

    for p in &call.participants {
        let name = resolve_name(&p.user_id, local_user_id, nicknames);
        let meter = format_vu_bar(p.audio_level, 8);
        let dot_style = if p.speaking && !p.muted {
            Style::default()
                .fg(Color::LightGreen)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        let raw_badges = format_participant_badges(p);
        let badges = if raw_badges.is_empty() {
            String::new()
        } else {
            format!(" {raw_badges}")
        };
        let mut row_spans = vec![
            Span::styled("  ● ", dot_style),
            Span::styled(
                format!("{name:<12} "),
                Style::default()
                    .fg(if &p.user_id == local_user_id {
                        Color::Green
                    } else {
                        Color::White
                    })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("[{meter}]"), dot_style),
            Span::styled(badges, Style::default().fg(Color::Yellow)),
        ];
        if p.screen_sharing {
            let lbl = p.screen_share_label.as_deref().unwrap_or("Screen");
            let watching = call.watched_screen_shares.contains(&p.user_id);
            let tag = if &p.user_id == local_user_id {
                format!("  Sharing: {lbl}")
            } else if watching {
                format!("  Sharing: {lbl} [Watching — W to stop]")
            } else {
                format!("  Sharing: {lbl} [w: Watch]")
            };
            row_spans.push(Span::styled(
                tag,
                Style::default()
                    .fg(if watching {
                        Color::LightGreen
                    } else {
                        Color::LightCyan
                    })
                    .add_modifier(Modifier::BOLD),
            ));
        }
        lines.push(Line::from(row_spans));
    }

    Paragraph::new(lines).render(area, buf);
}
