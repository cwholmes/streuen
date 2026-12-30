use std::str::FromStr;

use gpui::{ClipboardItem, Context, prelude::*};
use streuen_call_ui::CallWindowTheme;
use streuen_chat::{ContactTicket, NetworkAddr, PairingTicket, app::ToChat};
use streuen_storage::{ConversationId, PeerId, UserId};

use crate::theme::{AccentPreset, SurfaceTint, ThemeConfig, ThemeMode};

use super::{ActiveTab, StreuenApp};

impl StreuenApp {
    // -----------------------------------------------------------------------
    // Theme & Navigation Controls
    // -----------------------------------------------------------------------

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme_config.mode = mode;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Switched to {} theme", mode.label());
    }

    pub fn toggle_theme_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.theme_config.mode.toggle();
        self.set_theme_mode(next, cx);
    }

    pub fn set_accent_preset(&mut self, accent: AccentPreset, cx: &mut Context<Self>) {
        self.theme_config.accent = accent;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Accent color set to {}", accent.label());
    }

    pub fn set_surface_tint(&mut self, surface: SurfaceTint, cx: &mut Context<Self>) {
        self.theme_config.surface = surface;
        self.apply_and_save_theme(cx);
        self.status_message = format!("Surface palette set to {}", surface.label());
    }

    pub fn reset_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_config = ThemeConfig::default();
        self.apply_and_save_theme(cx);
        self.status_message = "Theme reset to default Dark / Ocean / Neutral".to_string();
    }

    fn apply_and_save_theme(&self, cx: &mut Context<Self>) {
        let palette = self.theme_config.palette();
        cx.set_global(palette);
        let call_theme = CallWindowTheme::from(palette);
        self.call_window.set_theme(call_theme);
        #[cfg(not(target_arch = "wasm32"))]
        self.screen_share_windows.set_theme(call_theme);
        #[cfg(not(target_arch = "wasm32"))]
        self.theme_config.save(&self.theme_path);
        #[cfg(target_arch = "wasm32")]
        self.theme_config.save_web();
        cx.notify();
    }

    pub fn select_tab(&mut self, tab: ActiveTab, cx: &mut Context<Self>) {
        self.active_tab = tab;
        self.show_channel_menu = false;
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Identity, Contacts, Channels & Messaging
    // -----------------------------------------------------------------------

    pub fn copy_contact_ticket(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.create_contact_ticket() {
            Ok(ticket) => match ticket.encode() {
                Ok(encoded) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(encoded.clone()));
                    self.status_message = format!(
                        "Copied Contact Ticket ({} chars) to clipboard",
                        encoded.len()
                    );
                }
                Err(e) => self.status_message = format!("Ticket encode failed: {e}"),
            },
            Err(e) => self.status_message = format!("Ticket creation failed: {e}"),
        }
        cx.notify();
    }

    pub fn copy_device_peer_id(&mut self, cx: &mut Context<Self>) {
        let pid = self.chat_app.device_peer_id().to_base58();
        cx.write_to_clipboard(ClipboardItem::new_string(pid.clone()));
        self.status_message = format!("Copied Device PeerId: {pid}");
        cx.notify();
    }

    pub fn copy_user_id(&mut self, cx: &mut Context<Self>) {
        let uid = self.local_user_id.to_string();
        cx.write_to_clipboard(ClipboardItem::new_string(uid));
        self.status_message = format!("Copied Root UserId: {}", self.local_user_id.short());
        cx.notify();
    }

    pub fn create_and_copy_pairing_ticket(&mut self, cx: &mut Context<Self>) {
        match self.chat_app.create_pairing_ticket() {
            Ok(ticket) => match ticket.encode() {
                Ok(encoded) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(encoded));
                    self.status_message =
                        "Copied Device Pairing Ticket to clipboard (valid 5 min)".to_string();
                }
                Err(e) => self.status_message = format!("Pairing encode failed: {e}"),
            },
            Err(e) => self.status_message = format!("Pairing ticket failed: {e}"),
        }
        cx.notify();
    }

    pub fn connect_input(&mut self, raw: &str, cx: &mut Context<Self>) {
        let input = raw.trim();
        if input.is_empty() {
            return;
        }
        if let Ok(contact_ticket) = ContactTicket::decode(input) {
            let name = contact_ticket.display_name.clone();
            let uid = contact_ticket.user_id.clone();
            match self.chat_app.add_contact_ticket(contact_ticket) {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added & dialing contact @{name}");
                }
                Err(e) => self.status_message = format!("Contact error: {e}"),
            }
        } else if let Ok(pairing_ticket) = PairingTicket::decode(input) {
            self.chat_app.pair_with_ticket(pairing_ticket);
            self.status_message = "Redeeming pairing ticket & syncing account...".to_string();
        } else if let Ok(addr) = NetworkAddr::from_str(input) {
            self.chat_app.chat_dispatch(ToChat::DialAddr(addr.clone()));
            self.status_message = format!("Dialing {addr}");
        } else if let Ok(peer_id) = PeerId::from_str(input) {
            self.chat_app.chat_dispatch(ToChat::Connect(peer_id));
            self.status_message = format!("Connecting to {peer_id}");
        } else {
            self.status_message =
                "Invalid input: expected Contact Ticket, Pairing Ticket, Multiaddr, or PeerId"
                    .to_string();
        }
        cx.notify();
    }

    pub fn add_dm_contact(
        &mut self,
        target_trimmed: &str,
        nick_trimmed: &str,
        cx: &mut Context<Self>,
    ) {
        if let Ok(mut ticket) = ContactTicket::decode(target_trimmed) {
            if !nick_trimmed.is_empty() {
                ticket.display_name = nick_trimmed.to_string();
            }
            let name = ticket.display_name.clone();
            let uid = ticket.user_id.clone();
            match self.chat_app.add_contact_ticket(ticket) {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added @{name} to Direct Messages & dialing");
                }
                Err(e) => self.status_message = format!("Add contact failed: {e}"),
            }
        } else if let Ok(addr) = NetworkAddr::from_str(target_trimmed) {
            let peer_id = addr.embedded_peer_id();
            let uid_str = peer_id
                .map(|p| p.to_base58())
                .unwrap_or_else(|| target_trimmed.to_string());
            self.add_manual_contact_by_str(
                &uid_str,
                nick_trimmed,
                vec![addr],
                peer_id,
                "address",
                "Invalid address",
            );
        } else if let Ok(peer_id) = PeerId::from_str(target_trimmed) {
            self.add_manual_contact_by_str(
                &peer_id.to_base58(),
                nick_trimmed,
                Vec::new(),
                Some(peer_id),
                "peer",
                "Invalid PeerId",
            );
        } else if let Ok(uid) = UserId::from_str(target_trimmed) {
            let name = if nick_trimmed.is_empty() {
                uid.short()
            } else {
                nick_trimmed.to_string()
            };
            match self
                .chat_app
                .add_manual_contact(uid.clone(), name.clone(), Vec::new(), None)
            {
                Ok(_) => {
                    self.refresh_snapshot(&[]);
                    self.selected_dm_user = Some(uid);
                    self.active_tab = ActiveTab::DirectMessages;
                    self.status_message = format!("Added @{name} to Direct Messages");
                }
                Err(e) => self.status_message = format!("Add contact failed: {e}"),
            }
        } else {
            self.status_message = "Could not parse contact identifier".to_string();
        }
        cx.notify();
    }

    fn add_manual_contact_by_str(
        &mut self,
        uid_str: &str,
        nick_trimmed: &str,
        addrs: Vec<NetworkAddr>,
        peer_id: Option<PeerId>,
        kind_label: &str,
        err_prefix: &str,
    ) {
        match UserId::from_str(uid_str) {
            Ok(uid) => {
                let name = if nick_trimmed.is_empty() {
                    uid.short()
                } else {
                    nick_trimmed.to_string()
                };
                match self
                    .chat_app
                    .add_manual_contact(uid.clone(), name.clone(), addrs, peer_id)
                {
                    Ok(_) => {
                        self.refresh_snapshot(&[]);
                        self.selected_dm_user = Some(uid);
                        self.active_tab = ActiveTab::DirectMessages;
                        self.status_message = format!("Added @{name} & connecting to {kind_label}");
                    }
                    Err(e) => self.status_message = format!("Add contact failed: {e}"),
                }
            }
            Err(e) => self.status_message = format!("{err_prefix}: {e}"),
        }
    }

    pub fn remove_contact(&mut self, user_id: UserId, cx: &mut Context<Self>) {
        match self.chat_app.remove_contact(user_id) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Removed contact from Direct Messages".to_string();
            }
            Err(e) => self.status_message = format!("Remove failed: {e}"),
        }
        cx.notify();
    }

    pub fn leave_channel(&mut self, conv_id: ConversationId, cx: &mut Context<Self>) {
        self.show_channel_menu = false;
        match self.chat_app.leave_channel(conv_id) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                self.status_message = "Left channel".to_string();
            }
            Err(e) => self.status_message = format!("Leave channel failed: {e}"),
        }
        cx.notify();
    }

    pub fn invite_user_to_channel(
        &mut self,
        conversation_id: ConversationId,
        channel_name: String,
        invitee_user_id: UserId,
        invitee_nickname: String,
        cx: &mut Context<Self>,
    ) {
        let online = self.chat_app.is_user_online(&invitee_user_id);
        match self.chat_app.invite_user_to_channel(
            conversation_id,
            channel_name.clone(),
            invitee_user_id,
        ) {
            Ok(_) => {
                self.refresh_snapshot(&[]);
                let delivery = if online {
                    "invite sent over P2P"
                } else {
                    "recorded in DAG; will sync when online"
                };
                self.status_message =
                    format!("Invited @{invitee_nickname} to #{channel_name} ({delivery})");
            }
            Err(e) => self.status_message = format!("Invite failed: {e}"),
        }
        self.close_modal(cx);
    }

    pub fn send_dm_composer(&mut self, cx: &mut Context<Self>) {
        let text = self.dm_composer.update(cx, |inp, cx| inp.take_trimmed(cx));
        if text.is_empty() {
            return;
        }
        if let Some(contact_uid) = self.selected_dm_user.clone() {
            let dm_id = ConversationId::direct(&self.local_user_id, &contact_uid);
            match self
                .chat_app
                .send_text_message(dm_id, text, Some(contact_uid))
            {
                Ok(_) => self.refresh_snapshot(&[]),
                Err(e) => self.status_message = format!("Send failed: {e}"),
            }
        }
        cx.notify();
    }

    pub fn send_channel_composer(&mut self, cx: &mut Context<Self>) {
        let text = self
            .channel_composer
            .update(cx, |inp, cx| inp.take_trimmed(cx));
        if text.is_empty() {
            return;
        }
        if let Some(cid) = self.selected_channel_id.clone() {
            match self.chat_app.send_text_message(cid, text, None) {
                Ok(_) => self.refresh_snapshot(&[]),
                Err(e) => self.status_message = format!("Send failed: {e}"),
            }
        }
        cx.notify();
    }
}
