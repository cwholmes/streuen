use gpui::{Context, Focusable, Window, prelude::*};
use streuen_chat::{ScreenPermissionStatus, ScreenShareConfig, ScreenShareTargetKind};
use streuen_storage::ChannelKind;

use crate::text_input::{TextInput, TextInputEvent};

use super::{ActiveModal, ActiveTab, StreuenApp};

impl StreuenApp {
    pub fn close_modal(&mut self, cx: &mut Context<Self>) {
        self.modal = None;
        self._modal_subscriptions.clear();
        cx.notify();
    }

    pub fn open_add_contact_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target_input =
            cx.new(|cx| TextInput::new(cx, "streuen://contact/..., PeerId, Multiaddr, or UserId"));
        let nickname_input = cx.new(|cx| TextInput::new(cx, "Optional nickname (e.g. Alice)"));
        let sub1 = cx.subscribe(&target_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_add_contact_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let sub2 = cx.subscribe(&nickname_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_add_contact_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = target_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub1, sub2];
        self.modal = Some(ActiveModal::AddContact {
            target_input,
            nickname_input,
        });
        cx.notify();
    }

    pub fn open_create_channel_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input =
            cx.new(|cx| TextInput::new(cx, "e.g. engineering, voice-lounge, standup-video"));
        let sub = cx.subscribe(&name_input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_create_channel_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = name_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::CreateChannel {
            name_input,
            kind: ChannelKind::Text,
        });
        cx.notify();
    }

    pub fn open_invite_contact_to_channel_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(contact) = self.selected_contact().cloned() {
            self._modal_subscriptions.clear();
            self.modal = Some(ActiveModal::InviteContactToChannel {
                contact_user_id: contact.user_id,
                contact_nickname: contact.nickname,
            });
            cx.notify();
        }
    }

    pub fn open_invite_dm_to_channel_modal(&mut self, cx: &mut Context<Self>) {
        if let Some(ch) = self.selected_channel().cloned() {
            self._modal_subscriptions.clear();
            self.modal = Some(ActiveModal::InviteDmToChannel {
                channel_id: ch.conversation_id,
                channel_name: ch.name,
                channel_kind: ch.kind,
            });
            cx.notify();
        }
    }

    pub fn open_connect_or_pair_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            TextInput::new(
                cx,
                "streuen://contact/..., streuen://pair/..., Multiaddr, or PeerId",
            )
        });
        let sub = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_connect_or_pair_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::ConnectOrPair { input });
        cx.notify();
    }

    pub fn open_change_display_name_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.display_name.clone();
        let input = cx.new(|cx| TextInput::with_value(cx, "Enter display name", current));
        let sub = cx.subscribe(&input, |this, _, ev: &TextInputEvent, cx| match ev {
            TextInputEvent::Submit(_) => this.submit_change_display_name_modal(cx),
            TextInputEvent::Cancel => this.close_modal(cx),
        });
        let focus = input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        self._modal_subscriptions = vec![sub];
        self.modal = Some(ActiveModal::ChangeDisplayName { input });
        cx.notify();
    }

    pub fn open_screen_share_modal(&mut self, cx: &mut Context<Self>) {
        if self.active_call.is_none() {
            self.status_message = "Join a voice or video call first to share your screen".to_string();
            cx.notify();
            return;
        }
        self._modal_subscriptions.clear();
        let default_audio = self.media_settings.screen_share_audio_default;
        let perm = self.chat_app.screen_permission_status();
        let permission_denied = perm == ScreenPermissionStatus::Denied;
        let app_audio_sources = self.chat_app.enumerate_app_audio_sources();
        let selected_audio_app_pid = app_audio_sources.first().map(|a| a.pid);

        match self.chat_app.enumerate_screen_share_sources() {
            Ok(sources) => {
                let has_apps = sources.iter().any(|s| s.kind.is_application());
                let active_tab = if has_apps { 0 } else { 1 };
                let selected_source_id = sources
                    .iter()
                    .find(|s| {
                        if active_tab == 0 {
                            s.kind.is_application()
                        } else {
                            s.kind.is_monitor()
                        }
                    })
                    .map(|s| s.id.clone());
                self.modal = Some(ActiveModal::StartScreenShare {
                    active_tab,
                    sources,
                    app_audio_sources,
                    selected_source_id,
                    share_audio: default_audio,
                    selected_audio_app_pid,
                    permission_denied: false,
                    error: None,
                });
            }
            Err(err) => {
                self.modal = Some(ActiveModal::StartScreenShare {
                    active_tab: 0,
                    sources: Vec::new(),
                    app_audio_sources,
                    selected_source_id: None,
                    share_audio: default_audio,
                    selected_audio_app_pid,
                    permission_denied,
                    error: Some(err.to_string()),
                });
            }
        }
        cx.notify();
    }

    pub fn refresh_screen_share_modal_sources(&mut self, cx: &mut Context<Self>) {
        let prev_tab = match &self.modal {
            Some(ActiveModal::StartScreenShare { active_tab, .. }) => *active_tab,
            _ => 0,
        };
        let prev_audio = match &self.modal {
            Some(ActiveModal::StartScreenShare { share_audio, .. }) => *share_audio,
            _ => self.media_settings.screen_share_audio_default,
        };
        let perm = self.chat_app.screen_permission_status();
        let permission_denied = perm == ScreenPermissionStatus::Denied;
        let app_audio_sources = self.chat_app.enumerate_app_audio_sources();
        let selected_audio_app_pid = app_audio_sources.first().map(|a| a.pid);

        match self.chat_app.enumerate_screen_share_sources() {
            Ok(sources) => {
                let selected_source_id = sources
                    .iter()
                    .find(|s| {
                        if prev_tab == 0 {
                            s.kind.is_application()
                        } else {
                            s.kind.is_monitor()
                        }
                    })
                    .map(|s| s.id.clone());
                self.modal = Some(ActiveModal::StartScreenShare {
                    active_tab: prev_tab,
                    sources,
                    app_audio_sources,
                    selected_source_id,
                    share_audio: prev_audio,
                    selected_audio_app_pid,
                    permission_denied: false,
                    error: None,
                });
            }
            Err(err) => {
                self.modal = Some(ActiveModal::StartScreenShare {
                    active_tab: prev_tab,
                    sources: Vec::new(),
                    app_audio_sources,
                    selected_source_id: None,
                    share_audio: prev_audio,
                    selected_audio_app_pid,
                    permission_denied,
                    error: Some(err.to_string()),
                });
            }
        }
        cx.notify();
    }

    pub fn request_screen_permission_and_refresh(&mut self, cx: &mut Context<Self>) {
        let _ = self.chat_app.request_screen_permission();
        self.refresh_screen_share_modal_sources(cx);
    }

    pub fn submit_screen_share_modal(&mut self, cx: &mut Context<Self>) {
        let cfg = match &self.modal {
            Some(ActiveModal::StartScreenShare {
                sources,
                app_audio_sources,
                selected_source_id,
                share_audio,
                selected_audio_app_pid,
                ..
            }) => {
                let Some(sel_id) = selected_source_id.as_deref() else {
                    return;
                };
                let Some(src) = sources.iter().find(|s| s.id == sel_id) else {
                    return;
                };
                let mut cfg = ScreenShareConfig::from_source(src, *share_audio);
                if matches!(cfg.target, ScreenShareTargetKind::PortalApplication { .. })
                    && cfg.share_audio
                    && let Some(pid) = *selected_audio_app_pid
                {
                    let app_name = app_audio_sources
                        .iter()
                        .find(|a| a.pid == pid)
                        .map(|a| a.app_name.clone());
                    cfg.target = ScreenShareTargetKind::PortalApplication {
                        audio_app_pid: Some(pid),
                        audio_app_name: app_name,
                    };
                }
                cfg
            }
            _ => return,
        };
        self.close_modal(cx);
        self.start_screen_share(cfg, cx);
    }

    pub fn submit_connect_or_pair_modal(&mut self, cx: &mut Context<Self>) {
        let raw = match &self.modal {
            Some(ActiveModal::ConnectOrPair { input }) => input.read(cx).text().trim().to_string(),
            _ => return,
        };
        if raw.is_empty() {
            return;
        }
        self.close_modal(cx);
        self.connect_input(&raw, cx);
    }

    pub fn submit_add_contact_modal(&mut self, cx: &mut Context<Self>) {
        let (target, nickname) = match &self.modal {
            Some(ActiveModal::AddContact {
                target_input,
                nickname_input,
            }) => (
                target_input.read(cx).text().trim().to_string(),
                nickname_input.read(cx).text().trim().to_string(),
            ),
            _ => return,
        };
        if target.is_empty() {
            return;
        }
        self.close_modal(cx);
        self.add_dm_contact(&target, &nickname, cx);
    }

    pub fn submit_create_channel_modal(&mut self, cx: &mut Context<Self>) {
        let (name, kind) = match &self.modal {
            Some(ActiveModal::CreateChannel { name_input, kind }) => {
                (name_input.read(cx).text().trim().to_string(), *kind)
            }
            _ => return,
        };
        if name.is_empty() {
            return;
        }
        self.close_modal(cx);
        match self.chat_app.create_channel_with_kind(name.clone(), kind) {
            Ok((conv_id, _)) => {
                self.refresh_snapshot(&[]);
                self.selected_channel_id = Some(conv_id);
                self.active_tab = ActiveTab::Channels;
                let clean = name.trim().trim_start_matches('#');
                self.status_message = format!(
                    "Created {} channel {}{clean}",
                    kind.label().to_lowercase(),
                    kind.icon()
                );
            }
            Err(e) => self.status_message = format!("Create channel failed: {e}"),
        }
        cx.notify();
    }

    pub fn submit_change_display_name_modal(&mut self, cx: &mut Context<Self>) {
        let name = match &self.modal {
            Some(ActiveModal::ChangeDisplayName { input }) => {
                input.read(cx).text().trim().to_string()
            }
            _ => return,
        };
        if name.is_empty() {
            return;
        }
        self.close_modal(cx);
        match self.chat_app.set_display_name(name.clone()) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = format!("Display name updated to \"{name}\"");
            }
            Err(e) => self.status_message = format!("Name update failed: {e}"),
        }
        cx.notify();
    }
}
