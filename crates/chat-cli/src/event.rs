use color_eyre::eyre::{Context, OptionExt};
use futures::{FutureExt, StreamExt};
use ratatui::crossterm::event::Event as CrosstermEvent;
use std::time::Duration;
use streuen_chat::ScreenShareConfig;
use streuen_storage::{ChannelKind, ConversationId, MediaSettings, UserId};
use tokio::sync::mpsc;

/// The frequency at which tick events are emitted.
const TICK_FPS: f64 = 30.0;

/// Representation of all possible events.
#[derive(Clone, Debug)]
pub enum Event {
    /// Emitted on a regular schedule for polling swarm events and redrawing.
    Tick,
    /// Crossterm terminal input events.
    Crossterm(CrosstermEvent),
    /// Application-level commands emitted by UI widgets.
    App(AppEvent),
}

impl Event {
    pub(crate) fn should_quit(&self) -> bool {
        matches!(self, Event::App(AppEvent::Quit))
    }
}

/// Application events emitted by UI components and handled by `App`.
#[derive(Clone, Debug)]
pub enum AppEvent {
    Quit,
    CopyContactTicket,
    CopyDevicePeerId,
    CreateAndCopyPairingTicket,
    ConnectInput(String),
    AddDmContact {
        target: String,
        nickname: String,
    },
    RemoveContact(UserId),
    CreateChannel {
        name: String,
        kind: ChannelKind,
    },
    LeaveChannel(ConversationId),
    InviteUserToChannel {
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
        invitee_nickname: String,
    },
    JoinCall(ConversationId),
    DropCall,
    ToggleMute,
    ToggleDeafen,
    ToggleVideo,
    OpenScreenSharePicker,
    RefreshScreenShareSources,
    StartScreenShare(ScreenShareConfig),
    StopScreenShare,
    OpenWatchScreenSharePicker,
    WatchScreenShare(UserId),
    StopWatchingScreenShare(UserId),
    StopWatchingAllScreenShares,
    ToggleScreenAudioMute(UserId),
    PopOutCall,
    DockCallWindow,
    CallWindowClosed,
    UpdateMediaSettings(MediaSettings),
    RefreshMediaDevices,
    ToggleMicTest,
    TestSpeaker,
    ToggleCameraTest,
    SetDisplayName(String),
    SendMessage {
        conversation_id: ConversationId,
        text: String,
        recipient_user: Option<UserId>,
    },
}

#[derive(Debug, Clone)]
pub struct EventSender {
    sender: mpsc::UnboundedSender<Event>,
}

impl EventSender {
    pub fn send(&mut self, app_event: AppEvent) -> color_eyre::Result<()> {
        self.sender
            .send(Event::App(app_event))
            .wrap_err("Failed to send app event.")
    }

    /// Create an isolated `EventSender` + receiver pair for unit tests.
    pub fn new_test_channel() -> (Self, mpsc::UnboundedReceiver<Event>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }
}

/// Terminal event handler.
#[derive(Debug)]
pub struct EventHandler {
    sender: EventSender,
    receiver: mpsc::UnboundedReceiver<Event>,
}

impl Default for EventHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl EventHandler {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::unbounded_channel();
        let actor = EventTask::new(sender.clone());
        tokio::spawn(async { actor.run().await });
        Self {
            sender: EventSender { sender },
            receiver,
        }
    }

    pub async fn next(&mut self) -> color_eyre::Result<Event> {
        self.receiver
            .recv()
            .await
            .ok_or_eyre("Failed to receive event")
    }

    pub fn send(&mut self, app_event: AppEvent) {
        let _ = self.sender.send(app_event);
    }

    pub fn sender(&self) -> EventSender {
        self.sender.clone()
    }
}

struct EventTask {
    sender: mpsc::UnboundedSender<Event>,
}

impl EventTask {
    fn new(sender: mpsc::UnboundedSender<Event>) -> Self {
        Self { sender }
    }

    async fn run(self) -> color_eyre::Result<()> {
        let tick_rate = Duration::from_secs_f64(1.0 / TICK_FPS);
        let mut reader = crossterm::event::EventStream::new();
        let mut tick = tokio::time::interval(tick_rate);
        loop {
            let tick_delay = tick.tick();
            let crossterm_event = reader.next().fuse();
            tokio::select! {
              _ = self.sender.closed() => {
                break;
              }
              _ = tick_delay => {
                self.send(Event::Tick);
              }
              Some(Ok(evt)) = crossterm_event => {
                self.send(Event::Crossterm(evt));
              }
            };
        }
        Ok(())
    }

    fn send(&self, event: Event) {
        let _ = self.sender.send(event);
    }
}
