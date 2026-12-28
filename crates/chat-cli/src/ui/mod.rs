mod call_bar;
pub mod channels;
mod chat_view;
pub mod direct_messages;
mod help;
mod home;
mod input;
mod nav;
mod settings;
pub mod widgets;

use crossterm::event::{Event as CrosstermEvent, KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Widget},
};
use streuen_chat::{
    ActiveCallSnapshot, AppAudioSource, DeviceInventory, ScreenShareSource, app::ToApp,
};
use streuen_storage::{ConversationId, UserId};

use crate::event::{self, AppEvent, EventSender};

use self::call_bar::{format_active_call_banner, render_global_active_call_bar};
use self::home::HomeSnapshot;
use self::settings::SettingsSnapshot;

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
            event::Event::Crossterm(CrosstermEvent::Key(key_event)) => {
                self.handle_key(event_sender, key_event)
            }
            _ => Ok(()),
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
        let contacts_len = chat_app.contacts().len();
        let channels_len = chat_app.channels().len();

        let active_call = chat_app.active_call_light().map(|l| l.snapshot);
        let active_call_banner = format_active_call_banner(active_call.as_ref());

        let mut nav_bar = nav::NavBar::default();
        nav_bar.update_counts(contacts_len, channels_len, connected_peers, active_call_banner);

        let home = home::Home::new(
            HomeSnapshot {
                display_name: display_name.clone(),
                user_id: user_id.clone(),
                linked_devices,
                connected_peers,
                dm_count: contacts_len,
                channel_count: channels_len,
            },
            device_peer_id,
        );

        let mut direct_messages = direct_messages::DirectMessages::new(user_id.clone());
        direct_messages.refresh(chat_app);

        let mut channels = channels::Channels::new(user_id.clone());
        channels.refresh(chat_app);

        let settings = settings::Settings::new(
            SettingsSnapshot {
                display_name,
                user_id,
                linked_devices,
                connected_peers,
                listen_addrs: chat_app.listen_addrs(),
                media_settings: chat_app.media_settings(),
                mic_test: (false, 0, false, "Mic test stopped".to_string()),
                camera_test: (false, None, "Camera preview stopped".to_string()),
            },
            device_peer_id,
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

    pub fn open_screen_share_picker(
        &mut self,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        default_audio: bool,
        error: Option<String>,
    ) {
        self.select_tab(ActiveTab::Channels);
        self.channels
            .open_screen_share_picker(sources, app_audio_sources, default_audio, error);
    }

    pub fn update_screen_share_picker_sources(
        &mut self,
        sources: Vec<ScreenShareSource>,
        app_audio_sources: Vec<AppAudioSource>,
        error: Option<String>,
    ) {
        self.channels
            .update_screen_share_picker_sources(sources, app_audio_sources, error);
    }

    pub fn open_watch_screen_share_picker(&mut self) -> Option<UserId> {
        self.select_tab(ActiveTab::Channels);
        self.channels.open_watch_screen_share_picker()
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
                ToApp::ScreenShareEnded { reason, .. } => {
                    self.status = format!("Screen share stopped: {reason}");
                }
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

        self.active_call = chat_app.active_call_light().map(|l| l.snapshot);
        let active_call_banner = format_active_call_banner(self.active_call.as_ref());
        self.nav_bar.update_counts(
            contacts_len,
            channels_len,
            connected_peers,
            active_call_banner,
        );
        self.home.update(HomeSnapshot {
            display_name: display_name.clone(),
            user_id: user_id.clone(),
            linked_devices,
            connected_peers,
            dm_count: contacts_len,
            channel_count: channels_len,
        });
        self.direct_messages.refresh(chat_app);
        self.channels.refresh(chat_app);
        self.settings.update_info(SettingsSnapshot {
            display_name,
            user_id,
            linked_devices,
            connected_peers,
            listen_addrs: chat_app.listen_addrs(),
            media_settings: chat_app.media_settings(),
            mic_test: chat_app.mic_test_status(),
            camera_test: chat_app.camera_test_status(),
        });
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

        // Global call controls work from anywhere in the app (any tab, even while typing or in a modal)
        if let Some(call) = &self.active_call {
            if key_event.modifiers == KeyModifiers::CONTROL {
                match key_event.code {
                    KeyCode::Char('u' | 'U') => return event_sender.send(AppEvent::ToggleMute),
                    KeyCode::Char('f' | 'F') => return event_sender.send(AppEvent::ToggleDeafen),
                    KeyCode::Char('v' | 'V') if call.channel_kind.supports_video() => {
                        return event_sender.send(AppEvent::ToggleVideo);
                    }
                    KeyCode::Char('e' | 'E') => {
                        if call.local_screen_sharing {
                            return event_sender.send(AppEvent::StopScreenShare);
                        }
                        return event_sender.send(AppEvent::OpenScreenSharePicker);
                    }
                    KeyCode::Char('o' | 'O') => return event_sender.send(AppEvent::PopOutCall),
                    KeyCode::Char('x' | 'X') => return event_sender.send(AppEvent::DropCall),
                    _ => {}
                }
            }
            // Quick single-key call controls work on any tab in Normal mode (not capturing text)
            if !self.is_capturing_text() {
                if key_event.modifiers.is_empty() {
                    match key_event.code {
                        KeyCode::Char('u') => return event_sender.send(AppEvent::ToggleMute),
                        KeyCode::Char('f') => return event_sender.send(AppEvent::ToggleDeafen),
                        KeyCode::Char('v') if call.channel_kind.supports_video() => {
                            return event_sender.send(AppEvent::ToggleVideo);
                        }
                        KeyCode::Char('s') if self.active_tab != ActiveTab::Settings => {
                            if call.local_screen_sharing {
                                return event_sender.send(AppEvent::StopScreenShare);
                            }
                            return event_sender.send(AppEvent::OpenScreenSharePicker);
                        }
                        KeyCode::Char('w') => {
                            return event_sender.send(AppEvent::OpenWatchScreenSharePicker);
                        }
                        KeyCode::Char('o') => return event_sender.send(AppEvent::PopOutCall),
                        KeyCode::Char('x') => return event_sender.send(AppEvent::DropCall),
                        _ => {}
                    }
                } else if key_event.modifiers == KeyModifiers::SHIFT {
                    if matches!(key_event.code, KeyCode::Char('O')) && self.call_window_open {
                        return event_sender.send(AppEvent::DockCallWindow);
                    }
                    if matches!(key_event.code, KeyCode::Char('W')) {
                        return event_sender.send(AppEvent::StopWatchingAllScreenShares);
                    }
                }
            }
        }

        // Global tab switching (Shift+Left/Right, F1..F5, Alt+1..5) works unless a modal is open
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
            if key_event.modifiers == KeyModifiers::ALT
                && let KeyCode::Char(c @ '1'..='5') = key_event.code
            {
                let idx = (c as u8 - b'1') as usize;
                self.select_tab(ActiveTab::from_index(idx));
                return Ok(());
            }
            if let KeyCode::F(n @ 1..=5) = key_event.code {
                self.select_tab(ActiveTab::from_index((n - 1) as usize));
                return Ok(());
            }
        }

        // Quick 1-5 tab jumping when NOT typing in a composer or modal
        if !self.is_capturing_text()
            && key_event.modifiers.is_empty()
            && let KeyCode::Char(c @ '1'..='5') = key_event.code
        {
            let idx = (c as u8 - b'1') as usize;
            self.select_tab(ActiveTab::from_index(idx));
            return Ok(());
        }

        match self.active_tab {
            ActiveTab::Home => self.home.handle_key(event_sender, key_event),
            ActiveTab::DirectMessages => self.direct_messages.handle_key(event_sender, key_event),
            ActiveTab::Channels => self.channels.handle_key(event_sender, key_event),
            ActiveTab::Settings => self.settings.handle_key(event_sender, key_event),
            ActiveTab::Help => self.help.handle_key(event_sender, key_event),
        }
    }
}
