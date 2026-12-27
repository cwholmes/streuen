use gpui::{Context, FontWeight, div, prelude::*, px};

use crate::app::StreuenApp;
use crate::theme::ThemePalette;
use crate::views::card_container;

impl StreuenApp {
    pub(crate) fn render_help(
        &self,
        palette: ThemePalette,
        _cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let shortcut_row = |keys: &'static str, desc: &'static str| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.text_secondary)
                        .child(desc),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(palette.input_bg)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.accent)
                        .flex_shrink_0()
                        .child(keys),
                )
        };

        div()
            .id("help-scroll")
            .size_full()
            .overflow_y_scroll()
            .p(px(28.0))
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.text_primary)
                            .child("Help & Keyboard Shortcuts"),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.text_secondary)
                            .child("Native GPUI client with full peer-to-peer parity with streuen-chat-cli."),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .gap(px(16.0))
                    // Left column: Navigation & Call Controls
                    .child(
                        card_container(palette)
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Navigation & Theme"),
                            )
                            .child(shortcut_row("Cmd/Ctrl + 1..5", "Switch between tabs"))
                            .child(shortcut_row("Cmd/Ctrl + Shift + T", "Toggle Light / Dark mode"))
                            .child(shortcut_row("Esc", "Close active modal dialog"))
                            .child(shortcut_row("Cmd/Ctrl + Q", "Quit Streuen"))
                            .child(
                                div()
                                    .pt(px(12.0))
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Global Active Call Controls"),
                            )
                            .child(shortcut_row("Ctrl + U", "Toggle Microphone Mute"))
                            .child(shortcut_row("Ctrl + F", "Toggle Speaker Deafen"))
                            .child(shortcut_row("Ctrl + Shift + V", "Toggle Camera (Video Calls)"))
                            .child(shortcut_row(
                                "Ctrl + O / Cmd + Shift + O",
                                "Pop Out Active Call to Window",
                            ))
                            .child(shortcut_row(
                                "Ctrl + Shift + O",
                                "Dock Popped-Out Call Window",
                            ))
                            .child(shortcut_row("Ctrl + X", "Drop / Leave Active Call")),
                    )
                    // Right column: Text Editing & Storage / Security
                    .child(
                        card_container(palette)
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Text Inputs & Messaging"),
                            )
                            .child(shortcut_row("Enter", "Send message / Submit modal"))
                            .child(shortcut_row("Cmd/Ctrl + C / X / V", "Copy / Cut / Paste"))
                            .child(shortcut_row("Cmd/Ctrl + A", "Select all text"))
                            .child(shortcut_row("Home / End", "Jump to start or end of input"))
                            .child(
                                div()
                                    .pt(px(12.0))
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_primary)
                                    .child("Environment Configuration"),
                            )
                            .child(shortcut_row(
                                "STREUEN_CHAT_DATA",
                                "Override local data directory (shared with CLI)",
                            ))
                            .child(shortcut_row(
                                "STREUEN_PASSPHRASE",
                                "Encrypt local state with Argon2id + AES-256-GCM",
                            ))
                            .child(shortcut_row("RUST_LOG", "Control log verbosity in streuen_chat_gui.log")),
                    ),
            )
    }
}
