use gpui::{Context, FontWeight, ObjectFit, div, img, prelude::*, px};
use streuen_chat::MediaDeviceInfo;

use crate::app::StreuenApp;
use crate::theme::ThemePalette;
use crate::views::{card_container, pill_button, secondary_button, vu_meter_bar};

type SettingsAction = Box<dyn Fn(&mut StreuenApp, &mut Context<StreuenApp>)>;

fn media_action(f: impl Fn(&mut streuen_storage::MediaSettings) + 'static) -> SettingsAction {
    Box::new(move |this, cx| this.mutate_media_settings(&f, cx))
}

impl StreuenApp {
    pub(super) fn render_media_section(
        &self,
        palette: ThemePalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let s = self.media_settings.clone();

        let toggle_row = |id: &'static str,
                          label: &'static str,
                          value: bool,
                          on_toggle: SettingsAction,
                          cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(div().text_xs().text_color(palette.text_primary).child(label))
                .child(
                    pill_button(
                        id,
                        if value { "On" } else { "Off" },
                        if value {
                            palette.accent
                        } else {
                            palette.input_bg
                        },
                        if value {
                            palette.accent_fg
                        } else {
                            palette.text_muted
                        },
                        if value {
                            palette.accent
                        } else {
                            palette.border
                        },
                    )
                    .min_w(px(56.0))
                    .on_click(cx.listener(move |this, _, _, cx| on_toggle(this, cx))),
                )
        };

        let stepper_row = |id_prefix: &'static str,
                           label: &'static str,
                           display_value: String,
                           on_prev: SettingsAction,
                           on_next: SettingsAction,
                           cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .child(div().text_xs().text_color(palette.text_primary).child(label))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            secondary_button(
                                gpui::SharedString::from(format!("{id_prefix}-prev")),
                                "◀",
                                palette,
                            )
                            .px(px(8.0))
                            .py(px(4.0))
                            .on_click(cx.listener(move |this, _, _, cx| on_prev(this, cx))),
                        )
                        .child(
                            div()
                                .min_w(px(150.0))
                                .text_center()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(palette.accent)
                                .truncate()
                                .child(display_value),
                        )
                        .child(
                            secondary_button(
                                gpui::SharedString::from(format!("{id_prefix}-next")),
                                "▶",
                                palette,
                            )
                            .px(px(8.0))
                            .py(px(4.0))
                            .on_click(cx.listener(move |this, _, _, cx| on_next(this, cx))),
                        ),
                )
        };

        let camera_preview_card = self.camera_test_active.then(|| {
            let live_res = self
                .last_camera_dims
                .map(|(w, h)| format!("{w}×{h} · {} FPS", s.video_fps))
                .unwrap_or_else(|| format!("{} · {} FPS", s.video_resolution.label(), s.video_fps));

            let mut quick_res_row = div().flex().items_center().gap(px(6.0));
            for (idx, preset) in streuen_storage::VideoResolution::ALL
                .iter()
                .copied()
                .enumerate()
            {
                let active = s.video_resolution == preset;
                quick_res_row = quick_res_row.child(
                    pill_button(
                        ("preview-res", idx),
                        preset.label(),
                        if active {
                            palette.accent
                        } else {
                            palette.input_bg
                        },
                        if active {
                            palette.accent_fg
                        } else {
                            palette.text_secondary
                        },
                        if active {
                            palette.accent
                        } else {
                            palette.border
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mutate_media_settings(|next| next.video_resolution = preset, cx);
                    })),
                );
            }

            card_container(palette)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.text_primary)
                                        .child("Live Camera Preview"),
                                )
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded(px(999.0))
                                        .bg(palette.accent_soft)
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(palette.accent)
                                        .child(live_res),
                                ),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child(self.camera_test_status.clone()),
                        ),
                )
                .child(
                    div()
                        .w(px(512.0))
                        .h(px(288.0))
                        .rounded(px(10.0))
                        .bg(palette.rail_bg)
                        .border_1()
                        .border_color(palette.border)
                        .overflow_hidden()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(if let Some(ref preview_img) = self.camera_preview_image {
                            img(preview_img.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ObjectFit::Contain)
                                .into_any_element()
                        } else {
                            div()
                                .text_xs()
                                .text_color(palette.text_muted)
                                .child("Starting camera stream...")
                                .into_any_element()
                        }),
                )
                .child(quick_res_row)
        });

        div()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .max_w(px(860.0))
            // Hardware Overview & Live Tests
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(palette.text_primary)
                                            .child("Hardware Overview & Live Tests"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.text_muted)
                                            .child(format!(
                                                "Detected: {} mic(s) · {} speaker(s) · {} camera(s) · Per-packet PQ-E2EE",
                                                self.device_inventory.audio_inputs.len(),
                                                self.device_inventory.audio_outputs.len(),
                                                self.device_inventory.video_inputs.len()
                                            )),
                                    ),
                            )
                            .child(
                                secondary_button("media-refresh-btn", "Refresh Devices", palette)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_media_devices(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap(px(10.0))
                            .child(
                                pill_button(
                                    "media-mic-test",
                                    if self.mic_test_active {
                                        "Stop Mic + Loopback Test"
                                    } else {
                                        "🎙 Start Mic + Loopback Test"
                                    },
                                    if self.mic_test_active {
                                        palette.success
                                    } else {
                                        palette.accent
                                    },
                                    if self.mic_test_active {
                                        palette.success_fg
                                    } else {
                                        palette.accent_fg
                                    },
                                    gpui::transparent_black(),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_mic_test(cx);
                                })),
                            )
                            .child(vu_meter_bar(
                                self.mic_test_level,
                                self.mic_test_speaking,
                                !self.mic_test_active,
                                px(140.0),
                                palette,
                            ))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.text_secondary)
                                    .child(format!(
                                        "{}% · {}",
                                        self.mic_test_level, self.mic_test_status
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                secondary_button(
                                    "media-speaker-test",
                                    "🔊 Play Speaker Test Chime",
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.test_speaker(cx);
                                })),
                            )
                            .child(
                                secondary_button(
                                    "media-cam-test",
                                    if self.camera_test_active {
                                        "📹 Stop Camera Preview"
                                    } else {
                                        "📹 Live Camera Preview"
                                    },
                                    palette,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_camera_test(cx);
                                })),
                            ),
                    ),
            )
            .children(camera_preview_card)
            // Audio Input Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("🎙 Audio Input (Microphone)"),
                    )
                    .child(stepper_row(
                        "mic-dev",
                        "Input Device",
                        s.input_device
                            .clone()
                            .unwrap_or_else(|| "System Default".to_string()),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.audio_inputs);
                            this.mutate_media_settings(
                                |n| n.input_device = cycle_option(&opts, n.input_device.as_deref(), false),
                                cx,
                            );
                        }),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.audio_inputs);
                            this.mutate_media_settings(
                                |n| n.input_device = cycle_option(&opts, n.input_device.as_deref(), true),
                                cx,
                            );
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-vol",
                        "Input Volume / Gain",
                        format!("{}%", s.input_volume),
                        media_action(|n| n.input_volume = n.input_volume.saturating_sub(5)),
                        media_action(|n| n.input_volume = n.input_volume.saturating_add(5).min(200)),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-start-muted",
                        "Start Calls Muted",
                        s.input_muted,
                        media_action(|n| n.input_muted = !n.input_muted),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-ns",
                        "Noise Suppression",
                        s.noise_suppression,
                        media_action(|n| n.noise_suppression = !n.noise_suppression),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-aec",
                        "Echo Cancellation",
                        s.echo_cancellation,
                        media_action(|n| n.echo_cancellation = !n.echo_cancellation),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-agc",
                        "Auto Gain Control (AGC)",
                        s.auto_gain_control,
                        media_action(|n| n.auto_gain_control = !n.auto_gain_control),
                        cx,
                    ))
                    .child(toggle_row(
                        "mic-vad",
                        "Voice Activity Detection (VAD)",
                        s.voice_activity_detection,
                        media_action(|n| n.voice_activity_detection = !n.voice_activity_detection),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-vad-thresh",
                        "VAD Threshold",
                        format!("{} dBFS", s.vad_threshold_db),
                        media_action(|n| n.vad_threshold_db = (n.vad_threshold_db - 2).max(-60)),
                        media_action(|n| n.vad_threshold_db = (n.vad_threshold_db + 2).min(0)),
                        cx,
                    ))
                    .child(stepper_row(
                        "mic-rate",
                        "Audio Sample Rate",
                        format!("{} Hz ({} kHz)", s.sample_rate_hz, s.sample_rate_hz / 1000),
                        media_action(|n| n.prev_sample_rate()),
                        media_action(|n| n.next_sample_rate()),
                        cx,
                    )),
            )
            // Audio Output Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("🔊 Audio Output (Speakers / Headphones)"),
                    )
                    .child(stepper_row(
                        "spk-dev",
                        "Output Device",
                        s.output_device
                            .clone()
                            .unwrap_or_else(|| "System Default".to_string()),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.audio_outputs);
                            this.mutate_media_settings(
                                |n| n.output_device = cycle_option(&opts, n.output_device.as_deref(), false),
                                cx,
                            );
                        }),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.audio_outputs);
                            this.mutate_media_settings(
                                |n| n.output_device = cycle_option(&opts, n.output_device.as_deref(), true),
                                cx,
                            );
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "spk-vol",
                        "Output Volume",
                        format!("{}%", s.output_volume),
                        media_action(|n| n.output_volume = n.output_volume.saturating_sub(5)),
                        media_action(|n| n.output_volume = n.output_volume.saturating_add(5).min(200)),
                        cx,
                    ))
                    .child(toggle_row(
                        "spk-deaf",
                        "Start Calls Deafened",
                        s.output_deafened,
                        media_action(|n| n.output_deafened = !n.output_deafened),
                        cx,
                    )),
            )
            // Video Input Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .pb(px(6.0))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("📹 Video Input (Camera)"),
                    )
                    .child(stepper_row(
                        "cam-dev",
                        "Camera Device",
                        s.video_device
                            .clone()
                            .unwrap_or_else(|| "System Default / Virtual".to_string()),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.video_inputs);
                            this.mutate_media_settings(
                                |n| n.video_device = cycle_option(&opts, n.video_device.as_deref(), false),
                                cx,
                            );
                        }),
                        Box::new(|this, cx| {
                            let opts = device_cycle_options(&this.device_inventory.video_inputs);
                            this.mutate_media_settings(
                                |n| n.video_device = cycle_option(&opts, n.video_device.as_deref(), true),
                                cx,
                            );
                        }),
                        cx,
                    ))
                    .child(toggle_row(
                        "cam-join",
                        "Camera Enabled on Join",
                        s.camera_enabled_on_join,
                        media_action(|n| n.camera_enabled_on_join = !n.camera_enabled_on_join),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-res",
                        "Video Resolution",
                        s.video_resolution.label().to_string(),
                        media_action(|n| n.video_resolution = n.video_resolution.prev()),
                        media_action(|n| n.video_resolution = n.video_resolution.next()),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-fps",
                        "Video Frame Rate",
                        format!("{} FPS", s.video_fps),
                        media_action(|n| n.prev_video_fps()),
                        media_action(|n| n.next_video_fps()),
                        cx,
                    ))
                    .child(toggle_row(
                        "cam-mirror",
                        "Mirror Self-Preview",
                        s.video_mirror,
                        media_action(|n| n.video_mirror = !n.video_mirror),
                        cx,
                    ))
                    .child(stepper_row(
                        "cam-bitrate",
                        "Video Bitrate Target",
                        format!("{} kbps", s.video_bitrate_kbps),
                        media_action(|n| n.prev_video_bitrate()),
                        media_action(|n| n.next_video_bitrate()),
                        cx,
                    )),
            )
            // Screen Sharing Settings
            .child(
                card_container(palette)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_primary)
                            .child("Screen Sharing"),
                    )
                    .child(stepper_row(
                        "screen-res",
                        "Max Screen Resolution",
                        s.screen_share_resolution.label().to_string(),
                        media_action(|n| {
                            n.screen_share_resolution = n.screen_share_resolution.prev()
                        }),
                        media_action(|n| {
                            n.screen_share_resolution = n.screen_share_resolution.next()
                        }),
                        cx,
                    ))
                    .child(stepper_row(
                        "screen-fps",
                        "Screen Frame Rate",
                        format!("{} FPS", s.screen_share_fps),
                        media_action(|n| n.prev_screen_share_fps()),
                        media_action(|n| n.next_screen_share_fps()),
                        cx,
                    ))
                    .child(stepper_row(
                        "screen-bitrate",
                        "Screen Bitrate Target",
                        format!("{} kbps", s.screen_share_bitrate_kbps),
                        media_action(|n| n.prev_screen_share_bitrate()),
                        media_action(|n| n.next_screen_share_bitrate()),
                        cx,
                    ))
                    .child(toggle_row(
                        "screen-audio-default",
                        "Share Application Audio by Default",
                        s.screen_share_audio_default,
                        media_action(|n| {
                            n.screen_share_audio_default = !n.screen_share_audio_default
                        }),
                        cx,
                    )),
            )
    }
}

fn device_cycle_options(devices: &[MediaDeviceInfo]) -> Vec<Option<String>> {
    let mut out = vec![None];
    for d in devices {
        if !out.iter().any(|o| o.as_deref() == Some(d.name.as_str())) {
            out.push(Some(d.name.clone()));
        }
    }
    out
}

fn cycle_option(
    options: &[Option<String>],
    current: Option<&str>,
    forward: bool,
) -> Option<String> {
    if options.is_empty() {
        return None;
    }
    let idx = options
        .iter()
        .position(|o| o.as_deref() == current)
        .unwrap_or(0);
    let next = if forward {
        (idx + 1) % options.len()
    } else {
        (idx + options.len() - 1) % options.len()
    };
    options[next].clone()
}
