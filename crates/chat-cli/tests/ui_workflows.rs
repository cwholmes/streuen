use std::sync::{Arc, atomic::Ordering};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};
use streuen_call_ui::{CallCommand, MockCallWindowBackend};
use streuen_chat::{
    ChatApp, MediaStreamSinks, NetworkBackend, NetworkConfig, NetworkError, NetworkHandle,
    StartedNetwork, TransportCommand,
};
use streuen_storage::{ChannelKind, MemoryStorage, SigningKeypair, UserId};

use streuen_chat_cli::{
    app::App,
    event::{AppEvent, Event, EventSender},
    ui::{ActiveTab, Handler, State},
};

struct NoopNetworkHandle;
impl NetworkHandle for NoopNetworkHandle {
    fn send(&self, _command: TransportCommand) {}
}

/// Minimal offline `NetworkBackend` for deterministic TUI workflow tests without OS sockets.
struct NoopNetworkBackend;

impl NetworkBackend for NoopNetworkBackend {
    fn name(&self) -> &'static str {
        "noop-test"
    }

    fn start(
        self: Box<Self>,
        _config: NetworkConfig,
        _media_sinks: MediaStreamSinks,
    ) -> Result<StartedNetwork, NetworkError> {
        let (_tx, rx) = futures::channel::mpsc::unbounded();
        Ok(StartedNetwork {
            handle: Arc::new(NoopNetworkHandle),
            events: rx,
        })
    }
}

fn new_offline_chat_app(name: &str) -> ChatApp {
    ChatApp::with_storage_and_backend(
        name.to_string(),
        "CLI-Test".to_string(),
        Box::new(MemoryStorage::new()),
        Box::new(NoopNetworkBackend),
    )
    .unwrap()
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[tokio::test]
async fn cli_pop_out_opens_window_serves_video_and_routes_commands() {
    let (backend, mock_state) = MockCallWindowBackend::new();
    let mut app = App::with_chat_app_and_call_window_backend(new_offline_chat_app("Me"), backend);

    // Pop out without an active call does not open a window.
    app.handle_app_event(AppEvent::PopOutCall);
    assert!(!app.call_window.is_open());
    assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 0);

    // Create & join a video channel, push a video frame, then pop out!
    let (video_id, _) = app
        .chat_app
        .create_channel_with_kind("standup".into(), ChannelKind::Video)
        .unwrap();
    app.handle_app_event(AppEvent::JoinCall(video_id));
    let frame = streuen_chat::media::generate_test_pattern_frame(32, 24, 1, 50, false);
    app.chat_app.push_external_video_frame(frame.clone());

    app.handle_app_event(AppEvent::PopOutCall);
    assert!(app.call_window.is_open());
    assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);

    // Video frame is visible through the popped-out call window's CallDataSource.
    let ds = mock_state.last_data_source.lock().unwrap().clone().unwrap();
    assert_eq!(ds.local_video_frame(), Some(frame));

    // Pressing PopOutCall again focuses the existing window rather than spawning a second one.
    app.handle_app_event(AppEvent::PopOutCall);
    assert_eq!(mock_state.open_count.load(Ordering::SeqCst), 1);
    assert_eq!(mock_state.focus_count.load(Ordering::SeqCst), 1);

    // Commands emitted by the call window arrive on the CLI event loop.
    mock_state.emit_command(CallCommand::ToggleMute);
    match app.events.next().await.unwrap() {
        Event::App(AppEvent::ToggleMute) => {}
        other => panic!("expected AppEvent::ToggleMute, got {other:?}"),
    }

    // Docking closes the window while keeping the call active.
    app.handle_app_event(AppEvent::DockCallWindow);
    assert!(!app.call_window.is_open());
    assert!(app.chat_app.active_call_light().is_some());

    // Re-pop out, then DropCall closes the popped-out window automatically.
    app.handle_app_event(AppEvent::PopOutCall);
    assert!(app.call_window.is_open());
    app.handle_app_event(AppEvent::DropCall);
    assert!(!app.call_window.is_open());
    assert!(app.chat_app.active_call_light().is_none());
}

#[tokio::test]
async fn tui_dm_channel_creation_and_invite_workflows() {
    let mut chat_app = new_offline_chat_app("Cody");
    let (general_id, _) = chat_app.create_channel("general".into()).unwrap();

    let mut state = State::new(&chat_app);
    let (mut tx, mut rx) = EventSender::new_test_channel();

    // 1. Switch to Direct Messages tab with '2'.
    state.handle_key(&mut tx, key(KeyCode::Char('2'))).unwrap();
    assert_eq!(state.active_tab(), ActiveTab::DirectMessages);

    // 2. Press 'a' to open Add DM Contact modal, type UserId + Tab + Nickname + Enter.
    let friend_uid = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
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

    match rx.try_recv().unwrap() {
        Event::App(AppEvent::AddDmContact { target, nickname }) => {
            assert_eq!(target, friend_uid.as_str());
            assert_eq!(nickname, "Alice");
        }
        other => panic!("expected AddDmContact, got {other:?}"),
    }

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
            assert_eq!(kind, ChannelKind::Text);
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

    // 6. Enter Typing mode in Channels ('Enter'), type a message containing '1' and 'n'.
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
    state.handle_key(&mut tx, key(KeyCode::Esc)).unwrap();
    assert!(!state.is_capturing_text());

    // 7. Render every tab onto a TestBackend (wide and narrow).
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
    let mut chat_app = new_offline_chat_app("Cody");
    let friend_uid = UserId::from_root_keypair(&SigningKeypair::generate_ed25519());
    chat_app
        .add_manual_contact(friend_uid.clone(), "Alice".into(), vec![], None)
        .unwrap();

    let mut state = State::new(&chat_app);
    let (mut tx, mut rx) = EventSender::new_test_channel();

    // 1. Switch to Channels tab ('3'), open New Channel modal ('n'), pick Video, submit.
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

    // 3. Join call ('c') and verify call controls.
    state.handle_key(&mut tx, key(KeyCode::Char('c'))).unwrap();
    match rx.try_recv().unwrap() {
        Event::App(AppEvent::JoinCall(cid)) => assert_eq!(cid, video_id),
        other => panic!("expected JoinCall, got {other:?}"),
    }

    chat_app.join_call(video_id.clone()).unwrap();
    let frame = streuen_chat::media::generate_test_pattern_frame(32, 24, 2, 55, true);
    chat_app.push_external_video_frame(frame);
    state.sync_from_app(&chat_app, &[]);

    for (ch, check) in [
        ('u', "ToggleMute"),
        ('f', "ToggleDeafen"),
        ('v', "ToggleVideo"),
        ('o', "PopOutCall"),
        ('x', "DropCall"),
    ] {
        state.handle_key(&mut tx, key(KeyCode::Char(ch))).unwrap();
        let ev = rx.try_recv().unwrap();
        assert!(format!("{ev:?}").contains(check), "got {ev:?}");
    }

    // Global call controls work from other tabs and while typing.
    state.handle_key(&mut tx, key(KeyCode::Char('1'))).unwrap();
    assert_eq!(state.active_tab(), ActiveTab::Home);
    state.handle_key(&mut tx, key(KeyCode::Char('u'))).unwrap();
    assert!(matches!(
        rx.try_recv().unwrap(),
        Event::App(AppEvent::ToggleMute)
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

    state.handle_key(&mut tx, key(KeyCode::Char('2'))).unwrap();
    state.handle_key(&mut tx, key(KeyCode::Enter)).unwrap();
    assert!(state.is_capturing_text());
    for (ch, check) in [
        ('u', "ToggleMute"),
        ('f', "ToggleDeafen"),
        ('v', "ToggleVideo"),
        ('o', "PopOutCall"),
        ('x', "DropCall"),
    ] {
        state
            .handle_key(&mut tx, KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL))
            .unwrap();
        let ev = rx.try_recv().unwrap();
        assert!(format!("{ev:?}").contains(check), "got {ev:?}");
    }
    state.handle_key(&mut tx, key(KeyCode::Esc)).unwrap();

    // 4. Render active Video call on every tab and verify video frames never render as half-blocks in terminal.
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

    // 5. Settings -> Audio & Video Devices adjustments and hardware test events.
    state.handle_key(&mut tx, key(KeyCode::Char('4'))).unwrap();
    assert_eq!(state.active_tab(), ActiveTab::Settings);
    state.handle_key(&mut tx, key(KeyCode::Tab)).unwrap();
    state.handle_key(&mut tx, key(KeyCode::Char('j'))).unwrap();
    state.handle_key(&mut tx, key(KeyCode::Right)).unwrap();
    match rx.try_recv().unwrap() {
        Event::App(AppEvent::UpdateMediaSettings(ms)) => assert_eq!(ms.input_volume, 105),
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

    for (w, h) in [(120, 35), (80, 24)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal
            .draw(|f| f.render_widget(&state, f.area()))
            .unwrap();
    }

    chat_app.drop_call().unwrap();
}

#[tokio::test]
async fn cli_screen_share_picker_and_voice_call_popout_flow() {
    use streuen_chat::{ScreenShareSource, ScreenShareTargetKind};

    let (backend, mock_state) = MockCallWindowBackend::new();
    let mut app = App::with_chat_app_and_call_window_backend(new_offline_chat_app("Me"), backend);

    // Join a Voice channel (screen sharing must work in Voice channels too!).
    let (voice_id, _) = app
        .chat_app
        .create_channel_with_kind("voice-demo".into(), ChannelKind::Voice)
        .unwrap();
    app.handle_app_event(AppEvent::JoinCall(voice_id));

    // Open the Screen Share Picker with mock monitor & app sources.
    let sources = vec![
        ScreenShareSource {
            id: "display:1".into(),
            label: "Display 1 (Primary, 2560x1440)".into(),
            kind: ScreenShareTargetKind::Display {
                display_id: "1".into(),
                width: 2560,
                height: 1440,
                is_primary: true,
            },
            supports_audio: false,
        },
        ScreenShareSource {
            id: "app:123".into(),
            label: "Firefox — Demo".into(),
            kind: ScreenShareTargetKind::Application {
                pid: 123,
                app_id: Some("org.mozilla.firefox".into()),
                app_name: "Firefox".into(),
                window_id: None,
                window_title: Some("Demo".into()),
            },
            supports_audio: true,
        },
    ];
    app.ui_state
        .open_screen_share_picker(sources, Vec::new(), false, None);

    let (mut tx, mut rx) = EventSender::new_test_channel();

    // Render picker cleanly on a standard terminal size.
    let mut terminal = Terminal::new(TestBackend::new(110, 32)).unwrap();
    terminal
        .draw(|f| f.render_widget(&app.ui_state, f.area()))
        .unwrap();

    // Switch to Applications tab with Tab, toggle Share Application Audio with Space, submit with Enter.
    app.ui_state.handle_key(&mut tx, key(KeyCode::Tab)).unwrap();
    app.ui_state
        .handle_key(&mut tx, key(KeyCode::Char(' ')))
        .unwrap();
    app.ui_state
        .handle_key(&mut tx, key(KeyCode::Enter))
        .unwrap();

    match rx.try_recv().unwrap() {
        Event::App(AppEvent::StartScreenShare(cfg)) => {
            assert_eq!(cfg.source_id, "app:123");
            assert!(cfg.effective_share_audio());
        }
        other => panic!("expected AppEvent::StartScreenShare, got {other:?}"),
    }

    // Pop out call window after starting external screen share and verify screen frame visibility.
    app.chat_app
        .start_external_screen_share("Firefox".into(), true)
        .unwrap();
    let frame = streuen_chat::media::generate_test_pattern_frame(48, 28, 3, 20, false);
    app.chat_app.push_external_screen_frame(frame.clone());
    app.handle_app_event(AppEvent::PopOutCall);
    assert!(app.call_window.is_open());
    let ds = mock_state.last_data_source.lock().unwrap().clone().unwrap();
    assert_eq!(ds.local_screen_frame(), Some(frame));

    // StopScreenShare command from call window routes cleanly to CLI event loop.
    mock_state.emit_command(CallCommand::StopScreenShare);
    match app.events.next().await.unwrap() {
        Event::App(AppEvent::StopScreenShare) => {}
        other => panic!("expected AppEvent::StopScreenShare, got {other:?}"),
    }
}
