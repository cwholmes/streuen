use crossterm::event::{Event as CrosstermEvent, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget},
};
use streuen_chat::{ActiveCallSnapshot, DeviceInventory, app::ToApp};
use streuen_storage::{ConversationId, UserId};

use crate::event::{self, AppEvent, EventSender};

pub mod channels;
mod chat_view;
pub mod direct_messages;
mod help;
mod home;
mod input;
mod nav;
mod settings;

const TAB_COUNT: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveTab {
    Home = 0,
    DirectMessages = 1,
    Channels = 2,
    Settings = 3,
    Help = 4,
}

impl ActiveTab {
    pub fn from_index(idx: usize) -> Self {
        match idx % TAB_COUNT {
            0 => Self::Home,
            1 => Self::DirectMessages,
            2 => Self::Channels,
            3 => Self::Settings,
            _ => Self::Help,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

pub trait Handler {
    fn handle(
        &mut self,
        event_sender: &mut EventSender,
        event: event::Event,
    ) -> color_eyre::Result<()> {
        match event {
            event::Event::App(_) => Ok(()),
            event::Event::Tick => Ok(()),
            event::Event::Crossterm(crossterm_event) => match crossterm_event {
                CrosstermEvent::Key(key_event) => self.handle_key(event_sender, key_event),
                _ => Ok(()),
            },
        }
    }

    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()>;
}

pub struct State {
    active_tab: ActiveTab,
    nav_bar: nav::NavBar,
    active_call: Option<ActiveCallSnapshot>,
    call_window_open: bool,
    home: home::Home,
    direct_messages: direct_messages::DirectMessages,
    channels: channels::Channels,
    settings: settings::Settings,
    help: help::Help,
    status: String,
}

impl State {
    pub fn new(chat_app: &streuen_chat::ChatApp) -> Self {
        let user_id = chat_app.user_id();
        let display_name = chat_app.current_user().name().to_string();
        let device_peer_id = chat_app.device_peer_id();
        let linked_devices = chat_app.identity_chain().active_devices().len();
        let connected_peers = chat_app.connected_peer_count();
        let contacts = chat_app.contacts();
        let channels_list = chat_app.channels();

        let active_call = chat_app.active_call_light().map(|(s, _, _)| s);
        let active_call_banner = format_active_call_banner(active_call.as_ref());

        let mut nav_bar = nav::NavBar::default();
        nav_bar.update_counts(
            contacts.len(),
            channels_list.len(),
            connected_peers,
            active_call_banner,
        );

        let home = home::Home::new(
            display_name.clone(),
            user_id.clone(),
            device_peer_id,
            linked_devices,
            connected_peers,
            contacts.len(),
            channels_list.len(),
        );

        let mut direct_messages = direct_messages::DirectMessages::new(user_id.clone());
        direct_messages.refresh(chat_app);

        let mut channels = channels::Channels::new(user_id.clone());
        channels.refresh(chat_app);

        let settings = settings::Settings::new(
            display_name,
            user_id,
            device_peer_id,
            linked_devices,
            connected_peers,
            chat_app.listen_addrs(),
            chat_app.media_settings(),
            chat_app.enumerate_media_devices(),
        );

        Self {
            active_tab: ActiveTab::Home,
            nav_bar,
            active_call,
            call_window_open: false,
            home,
            direct_messages,
            channels,
            settings,
            help: help::Help,
            status: "Ready — press [2] for Direct Messages, [3] for Channels, [5] for Help"
                .to_string(),
        }
    }

    pub fn set_call_window_open(&mut self, open: bool) {
        self.call_window_open = open;
        self.channels.set_call_window_open(open);
    }

    pub fn active_tab(&self) -> ActiveTab {
        self.active_tab
    }

    pub fn select_tab(&mut self, tab: ActiveTab) {
        self.active_tab = tab;
        self.nav_bar.navigate(tab.index());
    }

    pub fn set_status(&mut self, status: String) {
        self.status = status;
    }

    pub fn select_dm_contact(&mut self, user_id: &UserId) {
        self.direct_messages.select_contact_by_user_id(user_id);
    }

    pub fn select_channel(&mut self, id: &ConversationId) {
        self.channels.select_channel_by_id(id);
    }

    pub fn refresh_media_devices(&mut self, inventory: DeviceInventory) {
        self.settings.update_device_inventory(inventory);
    }

    pub fn is_capturing_text(&self) -> bool {
        match self.active_tab {
            ActiveTab::DirectMessages => self.direct_messages.is_capturing_text(),
            ActiveTab::Channels => self.channels.is_capturing_text(),
            ActiveTab::Settings => self.settings.is_capturing_text(),
            ActiveTab::Home | ActiveTab::Help => false,
        }
    }

    pub fn sync_from_app(&mut self, chat_app: &streuen_chat::ChatApp, events: &[ToApp]) {
        let user_id = chat_app.user_id();
        let display_name = chat_app.current_user().name().to_string();
        let linked_devices = chat_app.identity_chain().active_devices().len();
        let connected_peers = chat_app.connected_peer_count();
        let contacts_len = chat_app.contacts().len();
        let channels_len = chat_app.channels().len();

        for ev in events {
            match ev {
                ToApp::PeerConnected(_pid) => {}
                ToApp::PeerDisconnected(_pid) => {}
                ToApp::IdentitySynced {
                    user_id,
                    device_count,
                } => {
                    self.status = format!(
                        "Synced identity {} ({device_count} device(s))",
                        user_id.short()
                    );
                }
                ToApp::DevicePaired {
                    user_id,
                    device_peer_id,
                } => {
                    self.status =
                        format!("Paired device {device_peer_id} under {}", user_id.short());
                }
                ToApp::ChannelInvited {
                    channel_name,
                    channel_kind,
                    inviter_user_id,
                    ..
                } => {
                    self.status = format!(
                        "Joined {}{channel_name} ({}) — invited by {}",
                        channel_kind.icon(),
                        channel_kind.label(),
                        inviter_user_id.short()
                    );
                }
                ToApp::CallParticipantsUpdated { conversation_id } => {
                    let count = chat_app.call_participants_for(conversation_id).len();
                    self.status =
                        format!("Call roster updated in {conversation_id} ({count} in call)");
                }
                ToApp::CallMediaUpdated { .. } | ToApp::AudioFrameReceived { .. } => {}
                ToApp::MessageReceived {
                    conversation_id, ..
                } => {
                    self.status = format!("New message in {conversation_id}");
                }
                ToApp::HistorySynced {
                    conversation_id,
                    added_blocks,
                } => {
                    self.status = format!("Synced {added_blocks} block(s) in {conversation_id}");
                }
                ToApp::Error(err) => {
                    self.status = format!("Error: {err}");
                }
                _ => {}
            }
        }

        self.active_call = chat_app.active_call_light().map(|(s, _, _)| s);
        let active_call_banner = format_active_call_banner(self.active_call.as_ref());
        self.nav_bar.update_counts(
            contacts_len,
            channels_len,
            connected_peers,
            active_call_banner,
        );
        self.home.update(
            display_name.clone(),
            user_id.clone(),
            linked_devices,
            connected_peers,
            contacts_len,
            channels_len,
        );
        self.direct_messages.refresh(chat_app);
        self.channels.refresh(chat_app);
        self.settings.update_info(
            display_name,
            user_id,
            linked_devices,
            connected_peers,
            chat_app.listen_addrs(),
            chat_app.media_settings(),
            chat_app.mic_test_status(),
            chat_app.camera_test_status(),
        );
    }

    fn mode_and_hints(&self) -> (&'static str, &'static str) {
        match self.active_tab {
            ActiveTab::Home => ("NORMAL", "1-5: Tabs   c: Copy Contact Ticket   q: Quit"),
            ActiveTab::DirectMessages => (
                self.direct_messages.mode_label(),
                self.direct_messages.hint_bar(),
            ),
            ActiveTab::Channels => (self.channels.mode_label(), self.channels.hint_bar()),
            ActiveTab::Settings => (self.settings.mode_label(), self.settings.hint_bar()),
            ActiveTab::Help => (
                "NORMAL",
                "1-5: Switch Tabs   Shift+Left/Right: Cycle   q: Quit",
            ),
        }
    }
}

fn format_active_call_banner(call: Option<&ActiveCallSnapshot>) -> Option<String> {
    let call = call?;
    Some(format!(
        "{}{} ({})",
        call.channel_kind.icon(),
        call.channel_name,
        call.participants.len()
    ))
}

fn render_global_active_call_bar(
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

    let meter = channels::format_vu_bar(call.local_audio_level, 8);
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

impl Widget for &State {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let (nav_area, call_bar_area, content_area, footer_area) = if self.active_call.is_some() {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Length(3),
                    Constraint::Min(5),
                    Constraint::Length(2),
                ])
                .split(area);
            (chunks[0], Some(chunks[1]), chunks[2], chunks[3])
        } else {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(3),
                    Constraint::Min(5),
                    Constraint::Length(2),
                ])
                .split(area);
            (chunks[0], None, chunks[1], chunks[2])
        };

        self.nav_bar.render(nav_area, buf);

        if let (Some(call), Some(bar_area)) = (&self.active_call, call_bar_area) {
            render_global_active_call_bar(call, self.call_window_open, bar_area, buf);
        }

        match self.active_tab {
            ActiveTab::Home => self.home.render(content_area, buf),
            ActiveTab::DirectMessages => self.direct_messages.render(content_area, buf),
            ActiveTab::Channels => self.channels.render(content_area, buf),
            ActiveTab::Settings => self.settings.render(content_area, buf),
            ActiveTab::Help => self.help.render(content_area, buf),
        }

        // Bottom 2-line status & keybind footer
        let (mode, hints) = self.mode_and_hints();
        let mode_style = match mode {
            "TYPING" => Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
            "MODAL" => Style::default()
                .fg(Color::Black)
                .bg(Color::Magenta)
                .add_modifier(Modifier::BOLD),
            _ => Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        };

        let footer_lines = vec![
            Line::from(vec![
                Span::styled(format!(" {mode} "), mode_style),
                Span::raw(" "),
                Span::styled(self.status.clone(), Style::default().fg(Color::White)),
            ]),
            Line::from(Span::styled(
                format!(" {hints}"),
                Style::default().fg(Color::DarkGray),
            )),
        ];
        Paragraph::new(footer_lines).render(footer_area, buf);
    }
}

impl Handler for State {
    fn handle(
        &mut self,
        event_sender: &mut EventSender,
        event: crate::event::Event,
    ) -> color_eyre::Result<()> {
        match event {
            crate::event::Event::Crossterm(CrosstermEvent::Key(key_event)) => {
                self.handle_key(event_sender, key_event)
            }
            _ => Ok(()),
        }
    }

    fn handle_key(
        &mut self,
        event_sender: &mut EventSender,
        key_event: KeyEvent,
    ) -> color_eyre::Result<()> {
        // Ctrl+C always quits cleanly
        if key_event.modifiers == KeyModifiers::CONTROL
            && matches!(key_event.code, KeyCode::Char('c' | 'C'))
        {
            return event_sender.send(AppEvent::Quit);
        }

        // Global call controls that work from ANYWHERE in the app (any tab, even while typing or in a modal!)
        if let Some(call) = &self.active_call {
            if key_event.modifiers == KeyModifiers::CONTROL {
                match key_event.code {
                    KeyCode::Char('u' | 'U') => return event_sender.send(AppEvent::ToggleMute),
                    KeyCode::Char('f' | 'F') => return event_sender.send(AppEvent::ToggleDeafen),
                    KeyCode::Char('v' | 'V') if call.channel_kind.supports_video() => {
                        return event_sender.send(AppEvent::ToggleVideo);
                    }
                    KeyCode::Char('o' | 'O') => return event_sender.send(AppEvent::PopOutCall),
                    KeyCode::Char('x' | 'X') => return event_sender.send(AppEvent::DropCall),
                    _ => {}
                }
            }
            // Quick single-key call controls work on ANY tab in Normal mode (not capturing text)
            if !self.is_capturing_text() {
                if key_event.modifiers.is_empty() {
                    match key_event.code {
                        KeyCode::Char('u') => return event_sender.send(AppEvent::ToggleMute),
                        KeyCode::Char('f') => return event_sender.send(AppEvent::ToggleDeafen),
                        KeyCode::Char('v') if call.channel_kind.supports_video() => {
                            return event_sender.send(AppEvent::ToggleVideo);
                        }
                        KeyCode::Char('o') => return event_sender.send(AppEvent::PopOutCall),
                        KeyCode::Char('x') => return event_sender.send(AppEvent::DropCall),
                        _ => {}
                    }
                } else if key_event.modifiers == KeyModifiers::SHIFT
                    && matches!(key_event.code, KeyCode::Char('O'))
                    && self.call_window_open
                {
                    return event_sender.send(AppEvent::DockCallWindow);
                }
            }
        }

        // Global tab switching (Shift+Left/Right, F1..F5, Alt+1..5) works even while typing
        // (unless a modal dialog is open)
        let modal_open = matches!(self.mode_and_hints().0, "MODAL");
        if !modal_open {
            if key_event.modifiers == KeyModifiers::SHIFT {
                match key_event.code {
                    KeyCode::Right => {
                        self.select_tab(ActiveTab::from_index(self.active_tab.index() + 1));
                        return Ok(());
                    }
                    KeyCode::Left => {
                        self.select_tab(ActiveTab::from_index(
                            self.active_tab.index() + TAB_COUNT - 1,
                        ));
                        return Ok(());
                    }
                    _ => {}
                }
            }
            if key_event.modifiers == KeyModifiers::ALT {
                if let KeyCode::Char(c @ '1'..='5') = key_event.code {
                    let idx = (c as u8 - b'1') as usize;
                    self.select_tab(ActiveTab::from_index(idx));
                    return Ok(());
                }
            }
            if let KeyCode::F(n @ 1..=5) = key_event.code {
                self.select_tab(ActiveTab::from_index((n - 1) as usize));
                return Ok(());
            }
        }

        // Quick 1-5 tab jumping when NOT typing in a composer or modal
        if !self.is_capturing_text() && key_event.modifiers.is_empty() {
            if let KeyCode::Char(c @ '1'..='5') = key_event.code {
                let idx = (c as u8 - b'1') as usize;
                self.select_tab(ActiveTab::from_index(idx));
                return Ok(());
            }
        }

        // Delegate to the active tab
        match self.active_tab {
            ActiveTab::Home => self.home.handle_key(event_sender, key_event),
            ActiveTab::DirectMessages => self.direct_messages.handle_key(event_sender, key_event),
            ActiveTab::Channels => self.channels.handle_key(event_sender, key_event),
            ActiveTab::Settings => self.settings.handle_key(event_sender, key_event),
            ActiveTab::Help => self.help.handle_key(event_sender, key_event),
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::{Terminal, backend::TestBackend};
    use streuen_chat::ChatApp;
    use streuen_storage::{MemoryStorage, UserId};

    use super::*;
    use crate::event::{AppEvent, Event, EventSender};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[tokio::test]
    async fn tui_dm_channel_creation_and_invite_workflows() {
        let mut chat_app =
            ChatApp::with_storage("Cody".into(), "CLI".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let (general_id, _) = chat_app.create_channel("general".into()).unwrap();

        let mut state = State::new(&chat_app);
        let (mut tx, mut rx) = EventSender::new_test_channel();

        // 1. Switch to Direct Messages tab with '2'.
        state.handle_key(&mut tx, key(KeyCode::Char('2'))).unwrap();
        assert_eq!(state.active_tab(), ActiveTab::DirectMessages);

        // 2. Press 'a' to open Add DM Contact modal, type UserId + Tab + Nickname + Enter.
        let friend_uid =
            UserId::from_root_keypair(&streuen_storage::SigningKeypair::generate_ed25519());
        state.handle_key(&mut tx, key(KeyCode::Char('a'))).unwrap();
        assert!(state.is_capturing_text());
        for c in friend_uid.as_str().chars() {
            state.handle_key(&mut tx, key(KeyCode::Char(c))).unwrap();
        }
        state.handle_key(&mut tx, key(KeyCode::Tab)).unwrap();
        for c in "Alice".chars() {
            state.handle_key(&mut tx, key(KeyCode::Char(c))).unwrap();
        }
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();

        let ev = rx.try_recv().unwrap();
        match ev {
            Event::App(AppEvent::AddDmContact { target, nickname }) => {
                assert_eq!(target, friend_uid.as_str());
                assert_eq!(nickname, "Alice");
            }
            other => panic!("expected AddDmContact, got {other:?}"),
        }

        // Apply contact to chat_app and refresh UI state.
        chat_app
            .add_manual_contact(friend_uid.clone(), "Alice".into(), vec![], None)
            .unwrap();
        state.sync_from_app(&chat_app, &[]);

        // 3. Invite Alice from Direct Messages tab using 'i' -> Enter.
        state.handle_key(&mut tx, key(KeyCode::Char('i'))).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::InviteUserToChannel {
                conversation_id,
                channel_name,
                invitee_user_id,
                invitee_nickname,
            }) => {
                assert_eq!(conversation_id, general_id);
                assert_eq!(channel_name, "general");
                assert_eq!(invitee_user_id, friend_uid);
                assert_eq!(invitee_nickname, "Alice");
            }
            other => panic!("expected InviteUserToChannel, got {other:?}"),
        }

        // 4. Switch to Channels tab with '3', press 'n' to create #rust.
        state.handle_key(&mut tx, key(KeyCode::Char('3'))).unwrap();
        assert_eq!(state.active_tab(), ActiveTab::Channels);
        state.handle_key(&mut tx, key(KeyCode::Char('n'))).unwrap();
        for c in "rust".chars() {
            state.handle_key(&mut tx, key(KeyCode::Char(c))).unwrap();
        }
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::CreateChannel { name, kind }) => {
                assert_eq!(name, "rust");
                assert_eq!(kind, streuen_storage::ChannelKind::Text);
            }
            other => panic!("expected CreateChannel, got {other:?}"),
        }

        let (rust_id, _) = chat_app.create_channel("rust".into()).unwrap();
        state.sync_from_app(&chat_app, &[]);
        state.select_channel(&rust_id);

        // 5. Invite DM user (Alice) from Channels tab using 'i' -> Enter.
        state.handle_key(&mut tx, key(KeyCode::Char('i'))).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::InviteUserToChannel {
                conversation_id,
                channel_name,
                invitee_user_id,
                invitee_nickname,
            }) => {
                assert_eq!(conversation_id, rust_id);
                assert_eq!(channel_name, "rust");
                assert_eq!(invitee_user_id, friend_uid);
                assert_eq!(invitee_nickname, "Alice");
            }
            other => panic!("expected InviteUserToChannel, got {other:?}"),
        }

        // 6. Enter Typing mode in Channels ('Enter'), type a message containing '1' and 'n'
        //    (verifying shortcuts don't hijack typing!), then press Enter to send.
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        assert!(state.is_capturing_text());
        for c in "1 new channel msg".chars() {
            state.handle_key(&mut tx, key(KeyCode::Char(c))).unwrap();
        }
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::SendMessage {
                conversation_id,
                text,
                recipient_user,
            }) => {
                assert_eq!(conversation_id, rust_id);
                assert_eq!(text, "1 new channel msg");
                assert!(recipient_user.is_none());
            }
            other => panic!("expected SendMessage, got {other:?}"),
        }
        // Exit typing mode with Esc.
        state.handle_key(&mut tx, key(KeyCode::Esc)).unwrap();
        assert!(!state.is_capturing_text());

        // 7. Render every tab onto a TestBackend (wide and narrow) to verify zero render panics.
        for (w, h) in [(120, 35), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            for tab in [
                ActiveTab::Home,
                ActiveTab::DirectMessages,
                ActiveTab::Channels,
                ActiveTab::Settings,
                ActiveTab::Help,
            ] {
                state.select_tab(tab);
                terminal
                    .draw(|f| f.render_widget(&state, f.area()))
                    .unwrap();
            }
        }
    }

    #[tokio::test]
    async fn tui_voice_video_channel_call_and_media_settings_workflows() {
        use streuen_storage::ChannelKind;

        let mut chat_app =
            ChatApp::with_storage("Cody".into(), "CLI".into(), Box::new(MemoryStorage::new()))
                .unwrap();
        let friend_uid =
            UserId::from_root_keypair(&streuen_storage::SigningKeypair::generate_ed25519());
        chat_app
            .add_manual_contact(friend_uid.clone(), "Alice".into(), vec![], None)
            .unwrap();

        let mut state = State::new(&chat_app);
        let (mut tx, mut rx) = EventSender::new_test_channel();

        // 1. Switch to Channels tab ('3'), open New Channel modal ('n'), type "standup",
        //    press Tab + Right + Right to pick Video, then Enter.
        state.handle_key(&mut tx, key(KeyCode::Char('3'))).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Char('n'))).unwrap();
        for c in "standup".chars() {
            state.handle_key(&mut tx, key(KeyCode::Char(c))).unwrap();
        }
        state.handle_key(&mut tx, key(KeyCode::Tab)).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Right)).unwrap(); // Voice
        state.handle_key(&mut tx, key(KeyCode::Right)).unwrap(); // Video
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();

        match rx.try_recv().unwrap() {
            Event::App(AppEvent::CreateChannel { name, kind }) => {
                assert_eq!(name, "standup");
                assert_eq!(kind, ChannelKind::Video);
            }
            other => panic!("expected Video CreateChannel, got {other:?}"),
        }

        // Apply video channel + voice channel and select video channel.
        let (video_id, _) = chat_app
            .create_channel_with_kind("standup".into(), ChannelKind::Video)
            .unwrap();
        let _ = chat_app
            .create_channel_with_kind("lounge".into(), ChannelKind::Voice)
            .unwrap();
        state.sync_from_app(&chat_app, &[]);
        state.select_channel(&video_id);

        // 2. Invite Alice to the video channel ('i' -> Enter).
        state.handle_key(&mut tx, key(KeyCode::Char('i'))).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::InviteUserToChannel {
                conversation_id,
                invitee_user_id,
                ..
            }) => {
                assert_eq!(conversation_id, video_id);
                assert_eq!(invitee_user_id, friend_uid);
            }
            other => panic!("expected InviteUserToChannel, got {other:?}"),
        }

        // 3. Join call ('c'), verify AppEvent::JoinCall, apply to chat_app, then test Mute/Deafen/Video/Drop.
        state.handle_key(&mut tx, key(KeyCode::Char('c'))).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::JoinCall(cid)) => assert_eq!(cid, video_id),
            other => panic!("expected JoinCall, got {other:?}"),
        }

        chat_app.join_call(video_id.clone()).unwrap();
        let frame = streuen_chat::media::generate_test_pattern_frame(32, 24, 2, 55, true);
        chat_app.push_external_video_frame(frame);
        state.sync_from_app(&chat_app, &[]);

        state.handle_key(&mut tx, key(KeyCode::Char('u'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleMute)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('f'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleDeafen)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('v'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleVideo)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('o'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::PopOutCall)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('x'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::DropCall)
        ));

        // 3b. Verify global call controls work from ANY OTHER tab (Home, Direct Messages while typing, Help)!
        state.handle_key(&mut tx, key(KeyCode::Char('1'))).unwrap();
        assert_eq!(state.active_tab(), ActiveTab::Home);
        state.handle_key(&mut tx, key(KeyCode::Char('u'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleMute)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('f'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleDeafen)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('v'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleVideo)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('o'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::PopOutCall)
        ));
        state.set_call_window_open(true);
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('O'), KeyModifiers::SHIFT),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::DockCallWindow)
        ));
        state.set_call_window_open(false);

        // Switch to Direct Messages, enter Typing mode, and confirm Ctrl+U / Ctrl+F / Ctrl+V / Ctrl+X work even while typing!
        state.handle_key(&mut tx, key(KeyCode::Char('2'))).unwrap();
        assert_eq!(state.active_tab(), ActiveTab::DirectMessages);
        state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
        assert!(state.is_capturing_text());
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleMute)
        ));
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleDeafen)
        ));
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('v'), KeyModifiers::CONTROL),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleVideo)
        ));
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::PopOutCall)
        ));
        state
            .handle_key(
                &mut tx,
                KeyEvent::new(KeyCode::Char('x'), KeyModifiers::CONTROL),
            )
            .unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::DropCall)
        ));
        state.handle_key(&mut tx, key(KeyCode::Esc)).unwrap();

        // 4. Render active Video call + global LIVE CALL bar on every tab onto TestBackend!
        //    Crucially, verify video frames are NEVER rendered as half-block pixels in the terminal.
        for (w, h) in [(120, 35), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            for tab in [
                ActiveTab::Home,
                ActiveTab::DirectMessages,
                ActiveTab::Channels,
                ActiveTab::Settings,
                ActiveTab::Help,
            ] {
                state.select_tab(tab);
                terminal
                    .draw(|f| f.render_widget(&state, f.area()))
                    .unwrap();
                if tab == ActiveTab::Channels {
                    let has_halfblock_video = terminal
                        .backend()
                        .buffer()
                        .content()
                        .iter()
                        .any(|cell| cell.symbol() == "▀");
                    assert!(
                        !has_halfblock_video,
                        "Call video must not be rendered inside the terminal window"
                    );
                }
            }
        }

        // 5. Switch to Settings ('4'), press Tab -> Audio & Video Devices, adjust volume, refresh, mic test!
        state.handle_key(&mut tx, key(KeyCode::Char('4'))).unwrap();
        assert_eq!(state.active_tab(), ActiveTab::Settings);
        state.handle_key(&mut tx, key(KeyCode::Tab)).unwrap();
        // Move down to Input Volume row (row 1) and press Right (+5%).
        state.handle_key(&mut tx, key(KeyCode::Char('j'))).unwrap();
        state.handle_key(&mut tx, key(KeyCode::Right)).unwrap();
        match rx.try_recv().unwrap() {
            Event::App(AppEvent::UpdateMediaSettings(ms)) => {
                assert_eq!(ms.input_volume, 105);
            }
            other => panic!("expected UpdateMediaSettings, got {other:?}"),
        }
        state.handle_key(&mut tx, key(KeyCode::Char('r'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::RefreshMediaDevices)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('t'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleMicTest)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('s'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::TestSpeaker)
        ));
        state.handle_key(&mut tx, key(KeyCode::Char('p'))).unwrap();
        assert!(matches!(
            rx.try_recv().unwrap(),
            Event::App(AppEvent::ToggleCameraTest)
        ));

        // Render Settings Audio & Video Devices panel cleanly!
        for (w, h) in [(120, 35), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal
                .draw(|f| f.render_widget(&state, f.area()))
                .unwrap();
        }

        chat_app.drop_call().unwrap();
    }
}
