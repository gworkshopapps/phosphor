//! Streaming and recording.

use super::*;

pub(crate) fn stream(ui: &mut egui::Ui, st: &mut State) {
    use crate::stream::Destination;
    let now = ui.ctx().input(|i| i.time);
    let (cw, ch) = (st.comp.width, st.comp.height);
    let mut choose_file = false;
    let mut toggle_now = false;
    // What can be recorded on its own: layers, groups and comps.
    let sources: Vec<(u64, String)> = st
        .comp
        .layers
        .iter()
        .map(|l| (l.id, l.name.clone()))
        .chain(st.comp.groups.iter().map(|g| (g.id, format!("Group: {}", g.name))))
        .chain(st.comp.comps.iter().filter(|_| st.comp.comps.len() > 1).map(|c| (c.id, format!("Comp: {}", c.name))))
        .collect();
    let waiting = st.stream_bar.is_some();
    more_recorders(ui, st, &sources, now);
    ui.add_space(8.0);
    crate::ui::heading(ui, "Stream");
    let State { stream, .. } = st;
    let running = stream.active();
    ui.add_enabled_ui(!running, |ui| {
        let s = &mut stream.settings;
        crate::ui::field(ui, "Destination", |ui| {
            crate::ui::dropdown(ui, "stream_dest", 160.0).selected_text(s.destination.name()).show_ui(ui, |ui| {
                for d in Destination::ALL {
                    crate::ui::pick_value(ui, &mut s.destination, d, d.name());
                }
            });
        });
        if !matches!(s.destination, Destination::File | Destination::Whip) {
            ui.horizontal(|ui| {
                crate::ui::toggle(ui, &mut s.second_enabled, "Also send to").on_hover_text("A second live destination from the same encode (YouTube + Twitch at once)");
                if s.second_enabled {
                    crate::ui::dropdown(ui, "stream_second", 130.0).selected_text(s.second_destination.name()).show_ui(ui, |ui| {
                        for d in [Destination::YouTube, Destination::Twitch, Destination::CustomRtmp] {
                            crate::ui::pick_value(ui, &mut s.second_destination, d, d.name());
                        }
                    });
                    if s.second_destination == Destination::CustomRtmp {
                        crate::ui::text_field(ui, &mut s.second_url, "rtmp://…", Some(160.0));
                    }
                    crate::ui::password_field(ui, &mut s.second_key, "stream key", 160.0);
                    // (With YouTube or Twitch as the main one, the switch is beside its key.)
                    if s.second_destination != Destination::CustomRtmp && !matches!(s.destination, Destination::YouTube | Destination::Twitch) {
                        secure_toggle(ui, &mut s.secure);
                    }
                }
            });
            ui.horizontal(|ui| {
                crate::ui::toggle(ui, &mut s.copy_enabled, "Also record a copy").on_hover_text("An H.264 .mp4 of the stream, written while it goes out");
                if s.copy_enabled {
                    crate::ui::text_field(ui, &mut s.copy_path, "…/stream-copy.mp4", Some(240.0));
                }
            });
        }
        match s.destination {
            Destination::YouTube | Destination::Twitch => {
                crate::ui::field(ui, "Stream key", |ui| {
                    // (Leaves room for the Secure toggle beside it.)
                    let w = (ui.available_width() - 136.0).clamp(120.0, 260.0);
                    crate::ui::password_field(ui, &mut s.stream_key, "", w);
                    secure_toggle(ui, &mut s.secure);
                });
            }
            Destination::CustomRtmp => {
                crate::ui::field(ui, "RTMP URL", |ui| {
                    crate::ui::text_field(ui, &mut s.rtmp_url, "", Some(260.0));
                });
                crate::ui::field(ui, "Stream key", |ui| {
                    crate::ui::password_field(ui, &mut s.stream_key, "", 260.0);
                });
            }
            Destination::Srt => {
                crate::ui::field(ui, "SRT URL", |ui| {
                    crate::ui::text_field(ui, &mut s.srt_url, "", Some(300.0));
                });
            }
            Destination::Whip => {
                crate::ui::field(ui, "WHIP URL", |ui| {
                    crate::ui::text_field(ui, &mut s.whip_url, "https://…/whip", Some(300.0));
                });
                crate::ui::field(ui, "Token", |ui| {
                    crate::ui::password_field(ui, &mut s.stream_key, "bearer token, if the service gives one", 260.0);
                });
                help(ui, "WebRTC: under a second of delay. H.264 Baseline video, Opus audio. Goes out on its own (no second destination or copy).");
            }
            Destination::File => {
                crate::ui::field(ui, "File", |ui| {
                    crate::ui::text_field(ui, &mut s.file_path, "…/recording.mp4 or .mov (ProRes)", Some(260.0));
                    #[cfg(not(target_arch = "wasm32"))]
                    if crate::ui::command(ui, "Choose…").clicked() {
                        choose_file = true;
                    }
                });
                crate::ui::field(ui, "Format", |ui| {
                    choice_combo(ui, "record_format", &mut s.file_format, 200.0, false);
                    if !s.uses_sound() {
                        help(ui, "Hap is encoded by Phosphor at the full canvas size, without sound; the movie plays back with almost no CPU in Phosphor, VDMX, Resolume and MadMapper.");
                    }
                });
            }
        }
        crate::ui::field(ui, "Size", |ui| {
            let sized = s.uses_size();
            let current = if s.height == 0 || !sized { format!("Canvas ({cw}×{ch})") } else { format!("{}p", s.height) };
            ui.add_enabled_ui(sized, |ui| {
                crate::ui::dropdown(ui, "stream_size", 120.0).selected_text(current).show_ui(ui, |ui| {
                    crate::ui::pick_value(ui, &mut s.height, 0, format!("Canvas ({cw}×{ch})"));
                    for h in [720, 1080, 1440, 2160] {
                        crate::ui::pick_value(ui, &mut s.height, h, format!("{h}p"));
                    }
                });
            });
            ui.label("fps");
            crate::ui::dropdown(ui, "stream_fps", 60.0).selected_text(s.fps.to_string()).show_ui(ui, |ui| {
                for f in [24, 25, 30, 50, 60] {
                    crate::ui::pick_value(ui, &mut s.fps, f, f.to_string());
                }
            });
        });
        let mut kbps = s.kbps as f32;
        let rated = s.uses_bitrate();
        ui.horizontal(|ui| {
            if ui.add_enabled_ui(rated, |ui| Level::range(&mut kbps, 1000.0, 30000.0, "Bitrate (kbps)").default(6000.0).log().width(320.0).show(ui)).inner.changed() {
                s.kbps = kbps.round() as u32;
            }
            if !rated {
                crate::ui::hint(ui, "set by the format");
            } else if s.destination == Destination::File && s.file_format == crate::stream::FileFormat::Hevc {
                help(ui, "HEVC is written at 60% of this: it looks the same in a smaller file.");
            }
        });
        let sound = s.uses_sound();
        #[cfg(target_os = "macos")]
        ui.add_enabled_ui(sound, |ui| crate::ui::field(ui, "Audio", |ui| {
            let devices = crate::stream::AUDIO_DEVICES.get();
            let current = if s.audio_device < 0 {
                "None".to_string()
            } else {
                devices.iter().find(|(i, _)| *i == s.audio_device).map(|(_, n)| n.clone()).unwrap_or_else(|| format!("Device {}", s.audio_device))
            };
            crate::ui::dropdown(ui, "stream_audio", 220.0).selected_text(current).show_ui(ui, |ui| {
                crate::ui::pick_value(ui, &mut s.audio_device, -1, "None");
                for (i, name) in &devices {
                    crate::ui::pick_value(ui, &mut s.audio_device, *i, name);
                }
            });
            if crate::ui::command(ui, icon::ARROWS_CLOCKWISE).on_hover_text("Scan audio devices (mic, interface, BlackHole loopback)").clicked() {
                crate::stream::AUDIO_DEVICES.refresh();
            }
        }));
        crate::ui::toolbar(ui, |ui| {
            #[cfg(not(target_arch = "wasm32"))]
            ui.add_enabled_ui(sound, |ui| toggle(ui, &mut s.program_sound, label(icon::FILM_STRIP, "Movie sound")).on_hover_text("Phosphor's own sound (the movies playing) in the stream or recording, mixed with the audio device above when one is chosen"));
            #[cfg(target_os = "macos")]
            help(ui, "Hardware H.264 via VideoToolbox. For the DJ's music in the stream, pick a loopback device (BlackHole) or your interface as Audio. Movie sound adds the sound of the movies playing in Phosphor (both mix together).");
            // Elsewhere: what this computer encodes with, and the sound there is (a capture device is the Mac's only).
            #[cfg(all(not(target_arch = "wasm32"), not(target_os = "macos")))]
            help(ui, &format!("{}. Sound from an audio device is Mac only for now; Movie sound adds the sound of the movies playing in Phosphor.", crate::video_encoders::describe(crate::video_encoders::Codec::H264)));
        });
    });
    ui.add_space(4.0);
    crate::ui::toolbar(ui, |ui| {
        if running {
            let (later, stop_now) = (label(icon::STOP, "Stopping on the bar…"), label(icon::STOP, "Stop"));
            if steady_button(ui, if waiting { later.clone() } else { stop_now.clone() }, &[&later, &stop_now]).clicked() {
                toggle_now = true;
            }
            ui.colored_label(accent(), format!("{} LIVE {:02}:{:02}", icon::RECORD, (stream.elapsed(now) / 60.0) as u32, stream.elapsed(now) as u32 % 60));
            stream_health(ui, stream);
        } else if crate::ui::command(ui, label(icon::BROADCAST, if waiting { "Starting on the bar…" } else { "Start" })).on_hover_text(if waiting { "Press again to cancel" } else { "Start now (or on the next bar, if that's on)" }).clicked() {
            toggle_now = true;
        }
        ui.add_enabled_ui(!running, |ui| {
            crate::ui::toggle(ui, &mut stream.settings.on_bar, "On the bar").on_hover_text("Start and stop on the next bar of the clock (4 beats)");
            let s = &mut stream.settings;
            let current = if s.source == 0 { "Program".to_string() } else { sources.iter().find(|(id, _)| *id == s.source).map_or("(gone)".into(), |x| x.1.clone()) };
            crate::ui::dropdown(ui, "stream_source", 150.0).selected_text(current).show_ui(ui, |ui| {
                crate::ui::pick_value(ui, &mut s.source, 0, "Program (what the output shows)");
                for (id, name) in &sources {
                    crate::ui::pick_value(ui, &mut s.source, *id, name);
                }
            })
            .response
            .on_hover_text("What's sent: the program, or one layer, group or comp on its own");
        });
    });
    let (status, error, sent, dropped, log) = stream.status();
    if !status.is_empty() {
        ui.colored_label(if error { crate::theme::warn_words() } else { crate::theme::weak() }, status);
    }
    if running || sent > 0 {
        ui.monospace(format!("frames sent {sent} · dropped {dropped}"));
    }
    for line in log {
        ui.colored_label(crate::theme::warn_words(), line);
    }
    ui.add_space(6.0);
    #[cfg(not(target_arch = "wasm32"))]
    if choose_file {
        st.dialogs.save_file(crate::dialogs::Purpose::StreamFile, ("Video", &["mp4", "mov"]), "Phosphor recording.mp4");
    }
    #[cfg(target_arch = "wasm32")]
    let _ = choose_file;
    if toggle_now {
        st.stream_toggle(now);
    }
}

fn secure_toggle(ui: &mut egui::Ui, secure: &mut bool) {
    crate::ui::toggle(ui, secure, "Secure (RTMPS)").on_hover_text("Encrypted ingest (rtmps://, port 443): what YouTube and Twitch recommend; turn off only if a network blocks it");
}

/// Recording to a file, first thing in the panel: each recorder records its own source (the program, a layer, group or comp) to its own file, all at once.
fn more_recorders(ui: &mut egui::Ui, st: &mut State, sources: &[(u64, String)], now: f64) {
    use crate::app::recorders::MAX;
    crate::ui::toolbar(ui, |ui| {
        crate::ui::heading(ui, "Record to a file");
        // (None yet: one button that makes the recorder, asks where, and records.)
        if st.recorders.is_empty() {
            if action_button(ui, Act::Record, label(icon::RECORD, "Record")).on_hover_text("Record what the output shows to a movie file: pick a name and it starts").clicked() {
                st.recorder_add();
                st.recorder_toggle(0, now);
            }
        } else if st.recorders.len() < MAX && crate::ui::command(ui, label(icon::PLUS, "Recorder")).on_hover_text("Record another picture to its own file at the same time (a layer on its own, a comp, the program)").clicked() {
            st.recorder_add();
        }
    });
    let (mut toggle, mut remove, mut choose) = (None, None, None);
    for (i, r) in st.recorders.iter_mut().enumerate() {
        let running = r.running();
        card_frame(ui, false).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                let s = &mut r.settings;
                ui.add_enabled_ui(!running, |ui| {
                    let current = if s.source == 0 { "Program".to_string() } else { sources.iter().find(|(id, _)| *id == s.source).map_or("(gone)".into(), |x| x.1.clone()) };
                    crate::ui::dropdown(ui, ("rec_source", i), 130.0).selected_text(current).show_ui(ui, |ui| {
                        crate::ui::pick_value(ui, &mut s.source, 0, "Program (the mix)");
                        for (id, name) in sources {
                            crate::ui::pick_value(ui, &mut s.source, *id, name);
                        }
                    });
                    crate::ui::text_field(ui, &mut s.file_path, "…/take.mp4 or .mov", Some(180.0));
                    #[cfg(not(target_arch = "wasm32"))]
                    if crate::ui::command(ui, "Choose…").clicked() {
                        choose = Some(i);
                    }
                    choice_combo(ui, ("rec_format", i), &mut s.file_format, 150.0, false);
                    crate::ui::dropdown(ui, ("rec_fps", i), 50.0).selected_text(format!("{} fps", s.fps)).show_ui(ui, |ui| {
                        for f in [24, 25, 30, 50, 60] {
                            crate::ui::pick_value(ui, &mut s.fps, f, f.to_string());
                        }
                    });
                });
                if running {
                    if action_button(ui, Act::Record, label(icon::STOP, "Stop")).clicked() {
                        toggle = Some(i);
                    }
                    ui.colored_label(accent(), format!("{} {:02}:{:02}", icon::RECORD, (r.elapsed(now) / 60.0) as u32, r.elapsed(now) as u32 % 60));
                } else {
                    if action_button(ui, Act::Record, label(icon::RECORD, "Record")).clicked() {
                        toggle = Some(i);
                    }
                    if crate::ui::small_danger(ui, icon::TRASH).on_hover_text("Remove this recorder").clicked() {
                        remove = Some(i);
                    }
                }
            });
            let (status, error, ..) = r.status();
            if (running || error) && !status.is_empty() {
                ui.colored_label(if error { crate::theme::warn_words() } else { crate::theme::weak() }, status);
            }
        });
    }
    if let Some(i) = toggle {
        st.recorder_toggle(i, now);
    }
    if let Some(i) = remove {
        st.recorders.remove(i);
    }
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(i) = choose {
        st.record_when_named = None;
        st.dialogs.save_file(crate::dialogs::Purpose::RecorderFile(i), ("Video", &["mp4", "mov"]), "Phosphor take.mp4");
    }
    #[cfg(target_arch = "wasm32")]
    let _: Option<usize> = choose;
}

/// Beside LIVE: the last two minutes (bitrate line, red where frames were dropped) and a short verdict.
fn stream_health(ui: &mut egui::Ui, stream: &crate::stream::Streamer) {
    use crate::stream::Health;
    let history = stream.history();
    if history.is_empty() {
        return;
    }
    let kbps: Vec<f32> = history.iter().map(|s| s.kbps).collect();
    let mut prev = history.front().map_or(0, |s| s.dropped);
    let marks: Vec<bool> = history
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let bad = s.dropped > prev || (i >= crate::stream::WARM_UP && s.speed < 0.95);
            prev = s.dropped;
            bad
        })
        .collect();
    let last = history.back().copied().unwrap_or_default();
    crate::ui::history_graph(ui, egui::vec2(160.0, 20.0), &kbps, &marks, crate::stream::HISTORY)
        .on_hover_text("Last two minutes: bitrate (line); red = frames dropped or falling behind real time");
    let (color, text) = match stream.health() {
        Health::Starting => (crate::theme::weak(), "Measuring…".to_string()),
        Health::Good => (crate::theme::weak(), format!("{} Healthy · {:.1} Mbit/s", icon::CHECK_CIRCLE, last.kbps / 1000.0)),
        Health::Struggling { dropped, speed } => (
            WARN,
            if dropped > 0 {
                format!("{} {dropped} frames dropped (10 s)", icon::WARNING)
            } else {
                format!("{} Falling behind ({speed:.2}x)", icon::WARNING)
            },
        ),
    };
    let r = ui.colored_label(color, text);
    if !matches!(stream.health(), Health::Good | Health::Starting) {
        r.on_hover_text("The connection or the computer can't keep up: lower the bitrate, frame rate or size, or check the network");
    }
}
