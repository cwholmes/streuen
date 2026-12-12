use crossterm::event::{KeyCode, KeyEvent};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget, Wrap},
};

use crate::event::{AppEvent, EventSender};

#[derive(Default)]
pub struct Help;

impl Widget for &Help {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);

        let left_lines = vec![
            section_header("Global Navigation"),
            shortcut("1 - 5", "Jump directly to tab (in Normal mode)"),
            shortcut("Alt+1..5 / F1..F5", "Jump to tab from anywhere"),
            shortcut("Shift+Left / Right", "Cycle previous / next tab"),
            shortcut("Ctrl+C", "Quit Streuen immediately"),
            Line::from(""),
            section_header("Direct Messages Tab [2]"),
            shortcut("j/k or Up/Down", "Select a DM contact"),
            shortcut("Enter or Tab", "Focus message composer to type"),
            shortcut("a  (or Ctrl+A)", "Add a new DM user (Ticket / PeerId / Addr)"),
            shortcut("i  (or Ctrl+I)", "Invite selected DM user to a channel"),
            shortcut("d", "Remove selected DM contact"),
            shortcut("c", "Copy your Contact Ticket to clipboard"),
            shortcut("PgUp / PgDn", "Scroll conversation history"),
        ];

        let right_lines = vec![
            section_header("Channels Tab [3]"),
            shortcut("j/k or Up/Down", "Select a channel"),
            shortcut("Enter or Tab", "Focus message composer to type"),
            shortcut("n  (or Ctrl+N)", "Create a new channel"),
            shortcut("i  (or Ctrl+I)", "Invite a DM contact to this channel"),
            shortcut("m", "Toggle channel Members sidebar"),
            shortcut("d", "Leave selected channel"),
            shortcut("PgUp / PgDn", "Scroll channel history"),
            Line::from(""),
            section_header("Message Composer (Typing Mode)"),
            shortcut("Enter", "Sign, store, and send message block"),
            shortcut("Esc or Tab", "Return focus to sidebar (Normal mode)"),
            shortcut("Left/Right/Home/End", "Move text cursor"),
            Line::from(""),
            section_header("Multi-Device & Settings [4]"),
            shortcut("1 / 2 / 3", "Copy Contact Ticket / PeerId / Pairing Ticket"),
            shortcut("4 / 5", "Connect or Pair / Change Display Name"),
        ];

        Paragraph::new(left_lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(" Keyboard Shortcuts (Navigation & DMs) ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .render(cols[0], buf);

        Paragraph::new(right_lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .title(" Keyboard Shortcuts (Channels & Composer) ")
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Color::Cyan)),
            )
            .render(cols[1], buf);
    }
}

fn section_header(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        format!("  {title}"),
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD),
    ))
}

fn shortcut(key: &str, desc: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("  {key:<20}"),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(desc.to_string(), Style::default().fg(Color::White)),
    ])
}

impl super::Handler for Help {
    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        match key_event.code {
            KeyCode::Char('q') => event_sender.send(AppEvent::Quit),
            _ => Ok(()),
        }
    }
}
