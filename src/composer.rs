//! Chat composer: multiline input, attach menu + chips, model/reasoning chips, mic,
//! slash autocomplete, busy queue/steer/stop, approval + clarify cards.
//! WORKER-OWNED FILE (see WORKERS.md). Everything in the parent module is reachable via `super::*`.

use super::*;

// Composer-only state lives beside the app because `src/lib.rs` is owned by another worker.
// One process hosts one HermesApp, so a process-global guarded cell is enough.
static STATE: std::sync::LazyLock<std::sync::Mutex<Comp>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(Comp::default()));

#[derive(Default)]
struct Comp {
    /// Session the composer state belongs to: switching chats drops chips/cards/pickers.
    sid_seen: Option<String>,
    chips: Vec<Chip>,
    attach_open: bool,
    path_open: bool,
    path_input: String,
    attach_rx: Option<Answer>,
    attach_label: String,
    attach_queued: bool,
    detach_rx: Option<Answer>,
    models: Option<Models>,
    models_rx: Option<Answer>,
    models_tried: bool,
    models_open: bool,
    model_q: String,
    pending_model: Option<PendingModel>,
    model_confirm: Option<String>,
    set_model_rx: Option<Answer>,
    reasoning: String,
    reasoning_display: String,
    reasoning_loaded: bool,
    reasoning_get_rx: Option<Answer>,
    reasoning_set_rx: Option<Answer>,
    reasoning_open: bool,
    slash: Vec<SlashItem>,
    slash_rx: Option<Answer>,
    slash_for: String,
    slash_replace_from: Option<usize>,
    slash_sel: usize,
    queue_rx: Option<Answer>,
    pending_queue_text: Option<String>,
    steer_rx: Option<Answer>,
    pending_steer_text: Option<String>,
    interrupt_rx: Option<Answer>,
    clarify: Option<Clarify>,
    clarify_done: Option<String>,
    clarify_answers: Vec<String>,
    clarify_multi: Vec<Vec<String>>,
    clarify_poll_rx: Option<Answer>,
    clarify_poll_at: Option<std::time::Instant>,
    clarify_locks: Vec<Answer>,
}

#[derive(Clone)]
struct Chip {
    label: String,
    /// Gateway-side path (used by `image.detach`); empty for non-media refs.
    path: String,
    /// True when the gateway queued the file in attached_images/attached_media.
    queued: bool,
    /// Exact text inserted into the input; removed again when the chip is detached.
    token: String,
}

#[derive(Clone, Default)]
struct Models {
    model: String,
    provider: String,
    providers: Vec<ProviderRow>,
}

#[derive(Clone)]
struct ProviderRow {
    slug: String,
    name: String,
    models: Vec<String>,
}

#[derive(Clone)]
struct PendingModel {
    model: String,
    provider: String,
    confirmed: bool,
}

#[derive(Clone)]
struct SlashItem {
    display: String,
    meta: String,
    text: String,
    kind: String,
}

#[derive(Clone)]
struct Clarify {
    id: String,
    questions: Vec<CQ>,
}

#[derive(Clone)]
struct CQ {
    qid: String,
    question: String,
    choices: Vec<String>,
    multi: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum AKind {
    Image,
    Media,
    Pdf,
    File,
}

impl HermesApp {
    /// Bottom panel of the chat screen. Must be called BEFORE `transcript_ui` so the transcript takes the remaining height.
    pub(crate) fn composer_ui(&mut self, ui: &mut egui::Ui) {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        sync_session(self, &mut st);
        poll_composer(self, &mut st);

        let mut approval_choice: Option<String> = None;
        let mut do_send = false;
        let mut do_queue = false;
        let mut do_steer = false;
        let mut do_stop = false;
        let mut do_voice = false;
        let mut attach_phone = false;
        let mut attach_desktop = false;
        let mut attach_path_submit = false;
        let mut detach_idx: Option<usize> = None;
        let mut model_pick: Option<(String, String)> = None;
        let mut model_confirm_yes = false;
        let mut model_confirm_no = false;
        let mut reasoning_pick: Option<String> = None;
        let mut clarify_confirm = false;
        let mut clarify_skip = false;
        let mut want_slash: Option<String> = None;
        let mut slash_changed = false;

        let wide = self.wide;
        let phone = !wide;
        egui::Panel::bottom("composer")
            .show_separator_line(false)
            .show(ui, |ui| {
                // ── approval card ────────────────────────────────────────────────────────────────
                if let Some(a) = self.approval.as_ref() {
                    let amber = Color32::from_rgb(0xd2, 0x99, 0x22);
                    let (bg, fg) = if wide {
                        (D_CARD, D_FG)
                    } else {
                        (CARD, Color32::from_rgb(236, 236, 238))
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, amber))
                        .corner_radius(if wide { 12 } else { 18 })
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("●").color(amber).size(13.0));
                                ui.label(
                                    RichText::new("Hermes asks permission")
                                        .font(FontId::new(15.0, bold()))
                                        .color(amber),
                                );
                            });
                            ui.add(
                                egui::Label::new(RichText::new(&a.text).size(if wide {
                                    15.0
                                } else {
                                    17.0
                                }))
                                .wrap()
                                .selectable(true),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                for c in &a.choices {
                                    let deny = choice_is_deny(c);
                                    let label = choice_label(c);
                                    let color = if deny {
                                        Color32::from_rgb(0xf8, 0x51, 0x49)
                                    } else {
                                        fg
                                    };
                                    let b = egui::Button::new(
                                        RichText::new(label).size(15.0).color(color),
                                    )
                                    .fill(if deny {
                                        bg
                                    } else if wide {
                                        D_ACTIVE
                                    } else {
                                        BUBBLE
                                    })
                                    .stroke(Stroke::new(
                                        1.0,
                                        if deny {
                                            Color32::from_rgb(0x5a, 0x22, 0x22)
                                        } else {
                                            if wide {
                                                D_BORDER
                                            } else {
                                                Color32::from_gray(58)
                                            }
                                        },
                                    ))
                                    .corner_radius(8)
                                    .min_size(egui::vec2(
                                        if phone { 96.0 } else { 0.0 },
                                        if phone { 44.0 } else { 34.0 },
                                    ));
                                    if ui.add(b).clicked() {
                                        approval_choice = Some(c.clone());
                                    }
                                }
                            });
                        });
                    ui.add_space(8.0);
                }

                // ── clarify card ────────────────────────────────────────────────────────────────
                if let Some(cl) = st.clarify.clone() {
                    let accent = if wide { D_PRIMARY } else { ACCENT };
                    let (bg, fg, sub) = if wide {
                        (D_CARD, D_FG, D_SUB)
                    } else {
                        (CARD, Color32::WHITE, MUTED)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, accent))
                        .corner_radius(if wide { 12 } else { 18 })
                        .inner_margin(14)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Hermes needs your answer")
                                    .font(FontId::new(15.0, bold()))
                                    .color(if wide { D_HEAD } else { Color32::WHITE }),
                            );
                            for (i, q) in cl.questions.iter().enumerate() {
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&q.question).size(if wide {
                                        15.0
                                    } else {
                                        17.0
                                    }))
                                    .wrap(),
                                );
                                if q.choices.is_empty() {
                                    if i < st.clarify_answers.len() {
                                        ui.add(
                                            egui::TextEdit::singleline(&mut st.clarify_answers[i])
                                                .hint_text("Type your answer")
                                                .desired_width(f32::INFINITY),
                                        );
                                    }
                                } else if q.multi {
                                    if i >= st.clarify_multi.len() {
                                        st.clarify_multi.resize_with(cl.questions.len(), Vec::new);
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        for ch in &q.choices {
                                            let on = st.clarify_multi[i].iter().any(|s| s == ch);
                                            let b = egui::Button::new(
                                                RichText::new(ch.as_str()).size(14.0).color(
                                                    if on {
                                                        if wide {
                                                            D_HEAD
                                                        } else {
                                                            Color32::WHITE
                                                        }
                                                    } else {
                                                        sub
                                                    },
                                                ),
                                            )
                                            .fill(if on {
                                                if wide {
                                                    D_ACTIVE
                                                } else {
                                                    BUBBLE
                                                }
                                            } else {
                                                bg
                                            })
                                            .corner_radius(14)
                                            .min_size(egui::vec2(
                                                0.0,
                                                if phone { 44.0 } else { 32.0 },
                                            ));
                                            if ui.add(b).clicked() {
                                                let v = &mut st.clarify_multi[i];
                                                if let Some(pos) = v.iter().position(|s| s == ch) {
                                                    v.remove(pos);
                                                } else {
                                                    v.push(ch.clone());
                                                }
                                            }
                                        }
                                    });
                                } else {
                                    ui.horizontal_wrapped(|ui| {
                                        for ch in &q.choices {
                                            let on =
                                                st.clarify_answers.get(i).is_some_and(|a| a == ch);
                                            let b = egui::Button::new(
                                                RichText::new(ch.as_str()).size(14.0).color(
                                                    if on {
                                                        if wide {
                                                            D_HEAD
                                                        } else {
                                                            Color32::WHITE
                                                        }
                                                    } else {
                                                        fg
                                                    },
                                                ),
                                            )
                                            .fill(if on {
                                                if wide {
                                                    D_ACTIVE
                                                } else {
                                                    BUBBLE
                                                }
                                            } else {
                                                bg
                                            })
                                            .stroke(Stroke::new(
                                                1.0,
                                                if on {
                                                    accent
                                                } else {
                                                    if wide {
                                                        D_BORDER
                                                    } else {
                                                        Color32::from_gray(52)
                                                    }
                                                },
                                            ))
                                            .corner_radius(14)
                                            .min_size(egui::vec2(
                                                0.0,
                                                if phone { 44.0 } else { 32.0 },
                                            ));
                                            if ui.add(b).clicked() && i < st.clarify_answers.len() {
                                                st.clarify_answers[i] = ch.clone();
                                            }
                                        }
                                    });
                                }
                            }
                            ui.add_space(8.0);
                            let ready = (0..cl.questions.len()).all(|i| {
                                let q = &cl.questions[i];
                                if q.choices.is_empty() {
                                    st.clarify_answers
                                        .get(i)
                                        .is_some_and(|a| !a.trim().is_empty())
                                } else if q.multi {
                                    st.clarify_multi.get(i).is_some_and(|v| !v.is_empty())
                                } else {
                                    st.clarify_answers
                                        .get(i)
                                        .is_some_and(|a| !a.trim().is_empty())
                                }
                            });
                            ui.horizontal(|ui| {
                                let yes = egui::Button::new(
                                    RichText::new("Answer").size(15.0).color(Color32::WHITE),
                                )
                                .fill(accent)
                                .corner_radius(8)
                                .min_size(egui::vec2(
                                    if phone { 96.0 } else { 0.0 },
                                    if phone { 44.0 } else { 34.0 },
                                ));
                                if ui.add_enabled(ready, yes).clicked() {
                                    clarify_confirm = true;
                                }
                                let skip =
                                    egui::Button::new(RichText::new("Skip").size(15.0).color(sub))
                                        .fill(bg)
                                        .corner_radius(8)
                                        .min_size(egui::vec2(
                                            if phone { 80.0 } else { 0.0 },
                                            if phone { 44.0 } else { 34.0 },
                                        ));
                                if ui.add(skip).clicked() {
                                    clarify_skip = true;
                                }
                            });
                        });
                    ui.add_space(8.0);
                }

                // ── model picker ────────────────────────────────────────────────────────────────
                if st.models_open {
                    let (bg, border, fg, sub, accent) = if wide {
                        (D_PANEL, D_BORDER, D_FG, D_SUB, D_PRIMARY)
                    } else {
                        (CARD, Color32::from_gray(48), Color32::WHITE, MUTED, ACCENT)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(if wide { 12 } else { 18 })
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Model")
                                        .font(FontId::new(16.0, bold()))
                                        .color(fg),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Close").size(14.0).color(sub),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        st.models_open = false;
                                    }
                                });
                            });
                            ui.add(
                                egui::TextEdit::singleline(&mut st.model_q)
                                    .hint_text("Search models")
                                    .frame(egui::Frame::new().fill(if wide {
                                        D_BG
                                    } else {
                                        Color32::from_rgb(12, 12, 14)
                                    }))
                                    .desired_width(f32::INFINITY),
                            );
                            if let Some(msg) = st.model_confirm.clone() {
                                ui.add_space(4.0);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(msg)
                                            .size(14.0)
                                            .color(Color32::from_rgb(0xd2, 0x99, 0x22)),
                                    )
                                    .wrap(),
                                );
                                ui.horizontal(|ui| {
                                    let yes = egui::Button::new(
                                        RichText::new("Confirm").size(15.0).color(Color32::WHITE),
                                    )
                                    .fill(accent)
                                    .corner_radius(8);
                                    if ui.add(yes).clicked() {
                                        model_confirm_yes = true;
                                    }
                                    let no = egui::Button::new(
                                        RichText::new("Cancel").size(15.0).color(sub),
                                    )
                                    .fill(bg)
                                    .corner_radius(8);
                                    if ui.add(no).clicked() {
                                        model_confirm_no = true;
                                    }
                                });
                            }
                            let q = st.model_q.trim().to_lowercase();
                            if let Some(m) = st.models.clone() {
                                let mut shown = 0usize;
                                egui::ScrollArea::vertical()
                                    .id_salt("composer_models")
                                    .max_height(if phone { 200.0 } else { 240.0 })
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for p in &m.providers {
                                            let hit: Vec<&String> = p
                                                .models
                                                .iter()
                                                .filter(|s| {
                                                    q.is_empty()
                                                        || s.to_lowercase().contains(&q)
                                                        || p.name.to_lowercase().contains(&q)
                                                })
                                                .collect();
                                            if hit.is_empty() {
                                                continue;
                                            }
                                            ui.add_space(4.0);
                                            ui.label(RichText::new(&p.name).size(13.0).color(sub));
                                            for model in hit {
                                                shown += 1;
                                                let selected = m.model == *model
                                                    && (m.provider == p.slug
                                                        || m.provider.is_empty());
                                                if pick_row(
                                                    ui,
                                                    &format!("{}  ·  {}", model, p.slug),
                                                    selected,
                                                    phone,
                                                )
                                                .clicked()
                                                {
                                                    model_pick =
                                                        Some((model.clone(), p.slug.clone()));
                                                }
                                            }
                                        }
                                    });
                                if shown == 0 {
                                    ui.label(
                                        RichText::new("No models match.").size(14.0).color(sub),
                                    );
                                }
                            } else {
                                let msg = if st.models_rx.is_some() {
                                    "Loading models…"
                                } else {
                                    "No model list loaded."
                                };
                                ui.label(RichText::new(msg).size(14.0).color(sub));
                            }
                        });
                    ui.add_space(8.0);
                }

                // ── reasoning picker ────────────────────────────────────────────────────────────
                if st.reasoning_open {
                    let (bg, border, fg, _sub, accent) = if wide {
                        (D_PANEL, D_BORDER, D_FG, D_SUB, D_PRIMARY)
                    } else {
                        (CARD, Color32::from_gray(48), Color32::WHITE, MUTED, ACCENT)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(if wide { 12 } else { 18 })
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                RichText::new("Reasoning effort")
                                    .font(FontId::new(16.0, bold()))
                                    .color(fg),
                            );
                            for lvl in REASONING_LEVELS {
                                if pick_row(
                                    ui,
                                    &reasoning_label(lvl),
                                    st.reasoning.eq_ignore_ascii_case(lvl),
                                    phone,
                                )
                                .clicked()
                                {
                                    reasoning_pick = Some((*lvl).to_string());
                                }
                            }
                            ui.add_space(4.0);
                            let showing = st.reasoning_display != "hide";
                            let label = if showing {
                                "Hide thinking"
                            } else {
                                "Show thinking"
                            };
                            if pick_row(ui, label, false, phone).clicked() {
                                reasoning_pick = Some(if showing {
                                    "hide".into()
                                } else {
                                    "show".into()
                                });
                            }
                            let _ = accent;
                        });
                    ui.add_space(8.0);
                }

                // ── attach menu ─────────────────────────────────────────────────────────────────
                if st.attach_open {
                    let (bg, border, sub, accent) = if wide {
                        (D_PANEL, D_BORDER, D_SUB, D_PRIMARY)
                    } else {
                        (CARD, Color32::from_gray(48), MUTED, ACCENT)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(if wide { 12 } else { 18 })
                        .inner_margin(10)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal_wrapped(|ui| {
                                let h = if phone { 44.0 } else { 34.0 };
                                let pick_label = if phone {
                                    "Attach file"
                                } else {
                                    "Attach file…"
                                };
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new(pick_label).size(15.0))
                                            .fill(if wide { D_CARD } else { BUBBLE })
                                            .corner_radius(8)
                                            .min_size(egui::vec2(0.0, h)),
                                    )
                                    .clicked()
                                {
                                    if phone {
                                        attach_phone = true;
                                    } else {
                                        attach_desktop = true;
                                    }
                                }
                                if ui
                                    .add(
                                        egui::Button::new(RichText::new("Attach path…").size(15.0))
                                            .fill(if wide { D_CARD } else { BUBBLE })
                                            .corner_radius(8)
                                            .min_size(egui::vec2(0.0, h)),
                                    )
                                    .clicked()
                                {
                                    st.path_open = !st.path_open;
                                }
                            });
                            if st.path_open {
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut st.path_input)
                                            .hint_text("Path on the gateway")
                                            .desired_width(ui.available_width() - 90.0),
                                    );
                                    let h = if phone { 44.0 } else { 34.0 };
                                    let ok = !st.path_input.trim().is_empty();
                                    if ui
                                        .add_enabled(
                                            ok,
                                            egui::Button::new(
                                                RichText::new("Attach")
                                                    .size(15.0)
                                                    .color(Color32::WHITE),
                                            )
                                            .fill(accent)
                                            .corner_radius(8)
                                            .min_size(egui::vec2(0.0, h)),
                                        )
                                        .clicked()
                                    {
                                        attach_path_submit = true;
                                    }
                                });
                            }
                            let _ = sub;
                        });
                    ui.add_space(6.0);
                }

                // ── attachment chips ────────────────────────────────────────────────────────────
                if !st.chips.is_empty() {
                    let mut del = None;
                    ui.horizontal_wrapped(|ui| {
                        for (i, c) in st.chips.iter().enumerate() {
                            let (bg, border, fg) = if wide {
                                (D_CARD, D_BORDER, D_FG)
                            } else {
                                (CARD, Color32::from_gray(52), Color32::WHITE)
                            };
                            egui::Frame::new()
                                .fill(bg)
                                .stroke(Stroke::new(1.0, border))
                                .corner_radius(14)
                                .inner_margin(egui::Margin::symmetric(10, 4))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(&c.label).size(13.0).color(fg));
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×").size(15.0).color(MUTED),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            del = Some(i);
                                        }
                                    });
                                });
                        }
                    });
                    if del.is_some() {
                        detach_idx = del;
                    }
                    ui.add_space(4.0);
                }

                // ── slash completion state (RPC result wins when it matches the typed text) ──────
                let input_now = self.input.clone();
                let slash_typing = slash_typing(&input_now);
                let rpc_fresh = !st.slash_for.is_empty() && st.slash_for == input_now;
                let mut items: Vec<SlashItem> = if slash_typing {
                    if rpc_fresh && !st.slash.is_empty() {
                        st.slash.clone()
                    } else {
                        local_slash(&self.cmds, &input_now)
                    }
                } else {
                    Vec::new()
                };
                if !slash_typing {
                    if !st.slash_for.is_empty() || !st.slash.is_empty() {
                        st.slash_for.clear();
                        st.slash.clear();
                        slash_changed = true;
                    }
                    st.slash_sel = 0;
                }
                if slash_typing
                    && self.client.is_some()
                    && st.slash_rx.is_none()
                    && st.slash_for != input_now
                {
                    want_slash = Some(input_now.clone());
                }
                if items.len() > 12 {
                    items.truncate(12);
                }
                let slash_open = slash_typing && !items.is_empty();
                if st.slash_sel >= items.len() {
                    st.slash_sel = 0;
                }

                let input_id = egui::Id::unique("composer_input");
                let input_focused = ui.memory(|m| m.has_focus(input_id));
                let mut apply_slash: Option<SlashItem> = None;
                let mut slash_key_enter = false;

                if input_focused && slash_open {
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown))
                    {
                        st.slash_sel = (st.slash_sel + 1) % items.len();
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                        st.slash_sel = (st.slash_sel + items.len() - 1) % items.len();
                    }
                    if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)) {
                        apply_slash = items.get(st.slash_sel).cloned();
                    }
                    if wide
                        && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
                    {
                        slash_key_enter = true;
                        apply_slash = items.get(st.slash_sel).cloned();
                    }
                }

                if slash_open {
                    let (bg, border, accent) = if wide {
                        (D_PANEL, D_BORDER, D_PRIMARY)
                    } else {
                        (CARD, Color32::from_gray(48), ACCENT)
                    };
                    egui::Frame::new()
                        .fill(bg)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(if wide { 10 } else { 16 })
                        .inner_margin(8)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .id_salt("composer_slash")
                                .max_height(if phone { 180.0 } else { 220.0 })
                                .show(ui, |ui| {
                                    for (i, it) in items.iter().enumerate() {
                                        let tag = if it.kind.is_empty() { "" } else { &it.kind };
                                        let label = if it.meta.is_empty() {
                                            it.display.clone()
                                        } else if it.meta.chars().count() > 64 {
                                            format!(
                                                "{}  {}",
                                                it.display,
                                                it.meta.chars().take(64).collect::<String>()
                                            )
                                        } else {
                                            format!("{}  {}", it.display, it.meta)
                                        };
                                        let label = if tag.is_empty() {
                                            label
                                        } else {
                                            format!("{label}  [{tag}]")
                                        };
                                        if pick_row(ui, &label, i == st.slash_sel, phone).clicked()
                                        {
                                            apply_slash = Some(it.clone());
                                        }
                                    }
                                });
                            let _ = accent;
                        });
                    ui.add_space(6.0);
                }

                if let Some(it) = apply_slash.clone() {
                    apply_slash_item(&mut self.input, &it, st.slash_replace_from);
                    st.slash.clear();
                    st.slash_for.clear();
                    st.slash_rx = None;
                    st.slash_sel = 0;
                    slash_changed = true;
                    ui.memory_mut(|m| m.request_focus(input_id));
                }
                let suppress_send = slash_key_enter && apply_slash.is_some();

                // ── input + controls ────────────────────────────────────────────────────────────
                let (card_bg, card_border, fg, sub) = if wide {
                    (D_COMPOSER, D_BORDER, D_FG, D_SUB)
                } else {
                    (
                        Color32::from_rgb(16, 16, 18),
                        Color32::from_gray(48),
                        Color32::WHITE,
                        MUTED,
                    )
                };
                let ready_conn = self.conn == Conn::On && self.sid.is_some();
                let has_text = !self.input.trim().is_empty();
                let mut enter_send = false;
                let mut enter_cmd = false;
                if input_focused && !slash_key_enter {
                    enter_cmd =
                        ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
                    if wide {
                        enter_send = ui
                            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                    }
                }

                egui::Frame::new()
                    .fill(card_bg)
                    .stroke(Stroke::new(1.0, card_border))
                    .corner_radius(if wide { 14 } else { 28 })
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let hint =
                            format!("Message {}…", self.profile.as_deref().unwrap_or("Hermes"));
                        egui::ScrollArea::vertical()
                            .id_salt("composer_scroll")
                            .max_height(if phone { 140.0 } else { 180.0 })
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.input)
                                        .id(input_id)
                                        .desired_rows(1)
                                        .desired_width(f32::INFINITY)
                                        .frame(egui::Frame::NONE)
                                        .hint_text(hint)
                                        .text_color(fg),
                                );
                            });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let sz = if phone { 44.0 } else { 34.0 };
                            if plus_btn(ui, sz).clicked() {
                                st.attach_open = !st.attach_open;
                                if !st.attach_open {
                                    st.path_open = false;
                                }
                            }
                            if phone && mic_btn(ui, sz).clicked() {
                                do_voice = true;
                            }
                            // model chip
                            let model_label = model_chip_label(self, &st, phone);
                            if chip_btn(ui, &model_label, wide, st.models_open).clicked() {
                                st.models_open = !st.models_open;
                                st.reasoning_open = false;
                                st.attach_open = false;
                                if st.models_open && st.models.is_none() {
                                    st.models_tried = false;
                                }
                            }
                            // reasoning chip
                            let r_label = reasoning_label(&st.reasoning);
                            if chip_btn(ui, &r_label, wide, st.reasoning_open).clicked() {
                                st.reasoning_open = !st.reasoning_open;
                                st.models_open = false;
                                st.attach_open = false;
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self.busy {
                                    let stop = egui::Button::new(
                                        RichText::new("Stop")
                                            .size(14.0)
                                            .color(Color32::from_rgb(0xf8, 0x51, 0x49)),
                                    )
                                    .fill(card_bg)
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x5a, 0x22, 0x22)))
                                    .corner_radius(16)
                                    .min_size(egui::vec2(
                                        if phone { 68.0 } else { 0.0 },
                                        if phone { 44.0 } else { 34.0 },
                                    ));
                                    if ui.add(stop).clicked() {
                                        do_stop = true;
                                    }
                                    let h = if phone { 44.0 } else { 34.0 };
                                    let queue = egui::Button::new(
                                        RichText::new("Queue").size(14.0).color(fg),
                                    )
                                    .fill(if wide { D_CARD } else { BUBBLE })
                                    .corner_radius(16)
                                    .min_size(egui::vec2(if phone { 72.0 } else { 0.0 }, h));
                                    if ui.add_enabled(has_text && ready_conn, queue).clicked() {
                                        do_queue = true;
                                    }
                                    let steer = egui::Button::new(
                                        RichText::new("Steer").size(14.0).color(fg),
                                    )
                                    .fill(if wide { D_CARD } else { BUBBLE })
                                    .corner_radius(16)
                                    .min_size(egui::vec2(if phone { 68.0 } else { 0.0 }, h));
                                    if ui.add_enabled(has_text && ready_conn, steer).clicked() {
                                        do_steer = true;
                                    }
                                } else {
                                    let ready = ready_conn && has_text;
                                    if send_btn(ui, ready, wide).clicked() && ready {
                                        do_send = true;
                                    }
                                    if !phone && mic_btn(ui, sz).clicked() {
                                        do_voice = true;
                                    }
                                }
                            });
                            let _ = sub;
                        });
                    });

                if (enter_cmd || enter_send) && !suppress_send && ready_conn {
                    if has_text && enter_cmd {
                        enter_send = true;
                    }
                    if enter_send && has_text {
                        if self.busy {
                            // Desktop Enter while busy queues behind the live turn (same default as
                            // the gateway's busy_input_mode="interrupt"? No: explicit queue is safe).
                            do_queue = true;
                        } else {
                            do_send = true;
                        }
                    }
                }
                if slash_changed {
                    ui.ctx().request_repaint();
                }
            });

        // ── actions ────────────────────────────────────────────────────────────────────────
        if let Some(c) = approval_choice {
            self.answer_approval(&c);
        }
        if clarify_confirm {
            submit_clarify(self, &mut st, false);
        } else if clarify_skip {
            submit_clarify(self, &mut st, true);
        }
        if model_confirm_no {
            st.model_confirm = None;
            st.pending_model = None;
        }
        if model_confirm_yes {
            if let Some(p) = st.pending_model.clone() {
                set_model(self, &mut st, p.model, p.provider, true);
            }
        }
        if let Some((m, p)) = model_pick {
            st.models_open = false;
            st.model_confirm = None;
            set_model(self, &mut st, m, p, false);
        }
        if let Some(val) = reasoning_pick {
            st.reasoning_open = false;
            set_reasoning(self, &mut st, val);
        }
        if attach_phone {
            st.attach_open = false;
            if let Some((name, bytes)) = android::pick_file() {
                attach_bytes(self, &mut st, name, bytes)
            }
        }
        if attach_desktop {
            st.attach_open = false;
            if let Some(path) = pick_desktop_file() {
                attach_path(self, &mut st, path);
            }
        }
        if attach_path_submit {
            let p = st.path_input.trim().to_string();
            st.path_input.clear();
            st.path_open = false;
            if !p.is_empty() {
                attach_path(self, &mut st, p);
            }
        }
        if let Some(i) = detach_idx {
            detach_chip(self, &mut st, i);
        }
        if do_voice {
            self.voice_toggle();
        }
        if do_stop {
            stop_turn(self, &mut st);
        } else if do_steer {
            steer_prompt(self, &mut st);
        } else if do_queue {
            queue_prompt(self, &mut st);
        } else if do_send {
            let had_chips = !st.chips.is_empty();
            self.send();
            if had_chips && !self.busy && self.input.is_empty() && self.status.is_empty() {
                // self.send() clears the input and flips busy on success; chips are consumed by
                // the gateway on prompt.submit, so drop the local chips to match.
            }
            if self.busy {
                st.chips.clear();
            }
        }
        if let Some(text) = want_slash {
            if let Some(c) = self.client.as_ref() {
                let mut params = json!({"text": text});
                if let Some(sid) = self.sid.clone() {
                    params["session_id"] = json!(sid);
                }
                st.slash_for = text;
                st.slash_rx = Some(c.call("complete.slash", params));
            }
        }
    }
}

// ── state helpers ────────────────────────────────────────────────────────────────────────────

fn sync_session(app: &HermesApp, st: &mut Comp) {
    if st.sid_seen == app.sid {
        return;
    }
    st.sid_seen = app.sid.clone();
    st.chips.clear();
    st.attach_rx = None;
    st.attach_open = false;
    st.path_open = false;
    st.models = None;
    st.models_tried = false;
    st.models_rx = None;
    st.models_open = false;
    st.model_confirm = None;
    st.pending_model = None;
    st.reasoning = "medium".into();
    st.reasoning_display.clear();
    st.reasoning_loaded = false;
    st.reasoning_get_rx = None;
    st.reasoning_set_rx = None;
    st.reasoning_open = false;
    st.slash.clear();
    st.slash_rx = None;
    st.slash_for.clear();
    st.clarify = None;
    st.clarify_done = None;
    st.clarify_answers.clear();
    st.clarify_multi.clear();
    st.clarify_poll_rx = None;
    st.clarify_poll_at = None;
    st.clarify_locks.clear();
    st.queue_rx = None;
    st.pending_queue_text = None;
    st.steer_rx = None;
    st.pending_steer_text = None;
    st.interrupt_rx = None;
}

fn poll_composer(app: &mut HermesApp, st: &mut Comp) {
    // start loading models / reasoning for the open chat
    if app.conn == Conn::On && app.sid.is_some() {
        if st.models.is_none() && !st.models_tried && st.models_rx.is_none() {
            if let Some(c) = app.client.as_ref() {
                let mut params = json!({});
                if let Some(sid) = app.sid.clone() {
                    params["session_id"] = json!(sid);
                }
                st.models_tried = true;
                st.models_rx = Some(c.call("model.options", params));
            }
        }
        if !st.reasoning_loaded && st.reasoning_get_rx.is_none() {
            if let Some(c) = app.client.as_ref() {
                let mut params = json!({"key": "reasoning"});
                if let Some(sid) = app.sid.clone() {
                    params["session_id"] = json!(sid);
                }
                st.reasoning_get_rx = Some(c.call("config.get", params));
            }
        }
    }

    if let Some(rx) = &st.attach_rx {
        if let Ok(r) = rx.try_recv() {
            st.attach_rx = None;
            match r {
                Ok(v) => {
                    if v["attached"].as_bool() == Some(false) {
                        let why = {
                            let m = text_of(&v["message"]);
                            if m.is_empty() {
                                "gateway refused the attachment".into()
                            } else {
                                m
                            }
                        };
                        app.status = format!("Failed: attach: {why}");
                    } else {
                        let token = {
                            let a = text_of(&v["ref_text"]);
                            if a.is_empty() {
                                text_of(&v["text"])
                            } else {
                                a
                            }
                        };
                        let path = text_of(&v["path"]);
                        let label = {
                            let n = text_of(&v["name"]);
                            if !n.is_empty() {
                                n
                            } else {
                                let p = text_of(&v["path"]);
                                if !p.is_empty() {
                                    basename(&p)
                                } else if !st.attach_label.is_empty() {
                                    st.attach_label.clone()
                                } else {
                                    "attachment".into()
                                }
                            }
                        };
                        if !token.is_empty() {
                            append_token(&mut app.input, &token);
                        }
                        st.chips.push(Chip {
                            label: label.clone(),
                            path,
                            queued: st.attach_queued,
                            token,
                        });
                        app.status = format!("Attached {label}.");
                    }
                }
                Err(e) => app.status = format!("Failed: attach: {e}"),
            }
        }
    }
    if let Some(rx) = &st.detach_rx {
        if let Ok(r) = rx.try_recv() {
            st.detach_rx = None;
            if let Err(e) = r {
                app.status = format!("Failed: detach: {e}");
            }
        }
    }
    if let Some(rx) = &st.models_rx {
        if let Ok(r) = rx.try_recv() {
            st.models_rx = None;
            match r {
                Ok(v) => {
                    let m = parse_models(&v);
                    if !m.model.is_empty() {
                        app.model_line = if m.provider.is_empty() {
                            m.model.clone()
                        } else {
                            format!("{} via {}", m.model, m.provider)
                        };
                    }
                    st.models = Some(m);
                }
                Err(e) => {
                    app.status = format!("Failed: model list: {e}");
                    st.models_tried = true;
                }
            }
        }
    }
    if let Some(rx) = &st.set_model_rx {
        if let Ok(r) = rx.try_recv() {
            st.set_model_rx = None;
            match r {
                Ok(v) => {
                    let confirm_required = v["confirm_required"].as_bool() == Some(true);
                    let already_confirmed = st.pending_model.as_ref().is_some_and(|p| p.confirmed);
                    if confirm_required && !already_confirmed {
                        let msg = {
                            let a = text_of(&v["confirm_message"]);
                            if a.is_empty() {
                                text_of(&v["warning"])
                            } else {
                                a
                            }
                        };
                        st.model_confirm = Some(if msg.is_empty() {
                            "Confirm this model switch?".into()
                        } else {
                            msg
                        });
                        app.status.clear();
                    } else {
                        let deferred = v["deferred"].as_bool() == Some(true)
                            || v["status"].as_str() == Some("deferred");
                        if let Some(p) = st.pending_model.take() {
                            app.model_line = if p.provider.is_empty() {
                                p.model.clone()
                            } else {
                                format!("{} via {}", p.model, p.provider)
                            };
                            let warning = text_of(&v["warning"]);
                            app.status = if deferred {
                                format!("Model {} applies next turn.", p.model)
                            } else if !warning.is_empty() && warning != "Failed" {
                                warning
                            } else {
                                format!("Model: {}", p.model)
                            };
                        }
                        st.model_confirm = None;
                        st.models = None;
                        st.models_tried = false;
                    }
                }
                Err(e) => {
                    app.status = format!("Failed: model switch: {e}");
                    st.pending_model = None;
                    st.model_confirm = None;
                }
            }
        }
    }
    if let Some(rx) = &st.reasoning_get_rx {
        if let Ok(r) = rx.try_recv() {
            st.reasoning_get_rx = None;
            st.reasoning_loaded = true;
            if let Ok(v) = r {
                let val = text_of(&v["value"]);
                if !val.is_empty() {
                    st.reasoning = val;
                }
                st.reasoning_display = text_of(&v["display"]);
            }
        }
    }
    if let Some(rx) = &st.reasoning_set_rx {
        if let Ok(r) = rx.try_recv() {
            st.reasoning_set_rx = None;
            match r {
                Ok(v) => {
                    let val = {
                        let x = text_of(&v["value"]);
                        if x.is_empty() {
                            text_of(&v["display"])
                        } else {
                            x
                        }
                    };
                    if is_display_word(&val) {
                        st.reasoning_display = val;
                        app.status = format!(
                            "Thinking: {}.",
                            if st.reasoning_display == "hide" {
                                "hidden"
                            } else {
                                "shown"
                            }
                        );
                    } else if !val.is_empty() {
                        st.reasoning = val.clone();
                        app.status = format!("Reasoning: {}", reasoning_label(&val));
                    }
                    st.reasoning_loaded = true;
                }
                Err(e) => app.status = format!("Failed: reasoning: {e}"),
            }
        }
    }
    if let Some(rx) = &st.slash_rx {
        if let Ok(r) = rx.try_recv() {
            st.slash_rx = None;
            if let Ok(v) = r {
                st.slash = parse_slash(&v);
                st.slash_replace_from = v["replace_from"].as_u64().map(|n| n as usize);
                st.slash_sel = 0;
            }
        }
    }

    // clarify discovery: the gateway sends clarify as a server->client request; the open
    // request is readable through session.events.since (last_seen past the ring = no replay).
    poll_clarify(app, st);
    if let Some(rx) = &st.clarify_poll_rx {
        if let Ok(r) = rx.try_recv() {
            st.clarify_poll_rx = None;
            if let Ok(v) = r {
                let found = v["open_requests"]
                    .as_array()
                    .and_then(|arr| arr.iter().find(|q| q["method"].as_str() == Some("clarify")))
                    .and_then(parse_clarify);
                match found {
                    Some(cl) => {
                        if st.clarify_done.as_deref() == Some(cl.id.as_str()) {
                            // still listed for a beat after our locks; never re-open the card
                        } else {
                            let same = st.clarify.as_ref().is_some_and(|old| old.id == cl.id);
                            if !same {
                                let n = cl.questions.len();
                                st.clarify = Some(cl);
                                st.clarify_answers = vec![String::new(); n];
                                st.clarify_multi = vec![Vec::new(); n];
                            }
                            if app.status.contains("cannot answer yet: clarify") {
                                app.status.clear();
                            }
                        }
                    }
                    None => {
                        st.clarify_done = None;
                        // request settled/timed out without us
                        if st.clarify.as_ref().is_some_and(|cl| !cl.id.is_empty()) {
                            st.clarify = None;
                            st.clarify_answers.clear();
                            st.clarify_multi.clear();
                        }
                    }
                }
            }
        }
    }
    if !st.clarify_locks.is_empty() {
        let mut keep = Vec::new();
        for rx in st.clarify_locks.drain(..) {
            match rx.try_recv() {
                Ok(Ok(v)) => {
                    if text_of(&v["status"]) == "expired" {
                        app.status.clear();
                    }
                }
                Ok(Err(e)) => app.status = format!("Failed: clarify: {e}"),
                Err(std::sync::mpsc::TryRecvError::Empty) => keep.push(rx),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
            }
        }
        st.clarify_locks = keep;
    }
    if let Some(rx) = &st.interrupt_rx {
        if let Ok(r) = rx.try_recv() {
            st.interrupt_rx = None;
            match r {
                Ok(v) => {
                    app.busy = false;
                    app.status = match v["status"].as_str() {
                        Some("not_interrupted") => "The turn already ended.".into(),
                        _ => "Stopped.".into(),
                    };
                }
                Err(e) => app.status = format!("Failed: stop: {e}"),
            }
        }
    }
    if let Some(rx) = &st.queue_rx {
        if let Ok(r) = rx.try_recv() {
            st.queue_rx = None;
            let text = st.pending_queue_text.take().unwrap_or_default();
            match r {
                Ok(v) => {
                    app.status = if v["status"].as_str() == Some("streaming") {
                        app.busy = true;
                        "Hermes is working…".into()
                    } else {
                        "Queued for after this turn.".into()
                    };
                }
                Err(e) => {
                    if app.input.trim().is_empty() && !text.is_empty() {
                        app.input = text.clone();
                    }
                    if app
                        .messages
                        .last()
                        .is_some_and(|m| m.role == "user" && m.content == text)
                    {
                        app.messages.pop();
                    }
                    app.status = format!("Failed: queue: {e}");
                }
            }
        }
    }
    if let Some(rx) = &st.steer_rx {
        if let Ok(r) = rx.try_recv() {
            st.steer_rx = None;
            let text = st.pending_steer_text.take().unwrap_or_default();
            match r {
                Ok(v) => {
                    if v["status"].as_str() == Some("rejected") {
                        // Agent went idle: the correction becomes a normal next turn.
                        send_from_text(app, st, text, false);
                    } else if v["voice_stopped"].as_bool() == Some(true) {
                        app.status.clear();
                    } else {
                        if !text.is_empty() {
                            app.messages.push(Msg {
                                role: "user".into(),
                                content: text,
                            });
                        }
                        app.status = "Steered into the running turn.".into();
                    }
                }
                Err(e) => {
                    if app.input.trim().is_empty() && !text.is_empty() {
                        app.input = text;
                    }
                    app.status = format!("Failed: steer: {e}");
                }
            }
        }
    }
}

fn poll_clarify(app: &mut HermesApp, st: &mut Comp) {
    if !app.busy || st.clarify_poll_rx.is_some() {
        return;
    }
    let (Some(_), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        return;
    };
    let now = std::time::Instant::now();
    if let Some(t) = st.clarify_poll_at {
        if now.duration_since(t).as_secs_f64() < 1.5 {
            return;
        }
    }
    st.clarify_poll_at = Some(now);
    if let Some(c) = app.client.as_ref() {
        st.clarify_poll_rx = Some(c.call(
            "session.events.since",
            json!({"session_id": sid, "last_seen": 9007199254740991i64}),
        ));
    }
}

// ── actions ──────────────────────────────────────────────────────────────────────────────────

fn set_model(app: &mut HermesApp, st: &mut Comp, model: String, provider: String, confirm: bool) {
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: open a chat before switching models.".into();
        return;
    };
    let value = if provider.is_empty() {
        model.clone()
    } else {
        format!("{model} --provider {provider}")
    };
    let mut params = json!({"session_id": sid, "key": "model", "value": value});
    if confirm {
        params["confirm_expensive_model"] = json!(true);
    }
    st.pending_model = Some(PendingModel {
        model,
        provider,
        confirmed: confirm,
    });
    st.set_model_rx = Some(c.call("config.set", params));
    app.status = "Switching model…".into();
}

fn set_reasoning(app: &mut HermesApp, st: &mut Comp, value: String) {
    let Some(c) = app.client.as_ref() else {
        app.status = "Failed: not connected.".into();
        return;
    };
    let mut params = json!({"key": "reasoning", "value": value});
    if let Some(sid) = app.sid.clone() {
        params["session_id"] = json!(sid);
    }
    st.reasoning_set_rx = Some(c.call("config.set", params));
    app.status = "Setting reasoning…".into();
}

fn attach_bytes(app: &mut HermesApp, st: &mut Comp, name: String, bytes: Vec<u8>) {
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: open a chat before attaching files.".into();
        return;
    };
    if bytes.is_empty() {
        app.status = "Failed: attach: the file is empty.".into();
        return;
    }
    let b64 = b64_encode(&bytes);
    let ext = ext_of(&name);
    let params = match attach_kind(&name) {
        AKind::Image => {
            json!({"session_id": sid, "content_base64": b64, "filename": name, "ext": ext})
        }
        AKind::Media => {
            json!({"session_id": sid, "content_base64": b64, "filename": name, "ext": ext})
        }
        AKind::Pdf => json!({"session_id": sid, "content_base64": b64, "filename": name}),
        AKind::File => {
            json!({"session_id": sid, "data_url": format!("data:application/octet-stream;base64,{b64}"), "name": name})
        }
    };
    let method = attach_method_for(&name);
    st.attach_queued = method != "file.attach";
    st.attach_label = name;
    st.attach_rx = Some(c.call(method, params));
}

fn attach_path(app: &mut HermesApp, st: &mut Comp, path: String) {
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: open a chat before attaching files.".into();
        return;
    };
    let name = basename(&path);
    let params = match attach_kind(&path) {
        AKind::Image => json!({"session_id": sid, "path": path}),
        AKind::Media => json!({"session_id": sid, "path": path}),
        AKind::Pdf => json!({"session_id": sid, "path": path}),
        AKind::File => json!({"session_id": sid, "path": path, "name": name}),
    };
    let method = attach_method_for_path(&path);
    st.attach_queued = method != "file.attach";
    st.attach_label = name;
    st.attach_rx = Some(c.call(method, params));
}

fn detach_chip(app: &mut HermesApp, st: &mut Comp, idx: usize) {
    if idx >= st.chips.len() {
        return;
    }
    let chip = st.chips.remove(idx);
    if !chip.token.is_empty() {
        app.input = app.input.replace(&chip.token, "");
        app.input = app.input.trim().to_string();
    }
    if chip.queued && !chip.path.is_empty() {
        if let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) {
            st.detach_rx = Some(c.call(
                "image.detach",
                json!({"session_id": sid, "path": chip.path}),
            ));
        }
    }
}

fn stop_turn(app: &mut HermesApp, st: &mut Comp) {
    if let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) {
        st.interrupt_rx = Some(c.call("session.interrupt", json!({"session_id": sid})));
        app.status = "Stopping…".into();
    }
}

fn queue_prompt(app: &mut HermesApp, st: &mut Comp) {
    let text = app.input.trim().to_string();
    if text.is_empty() {
        return;
    }
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: not connected.".into();
        return;
    };
    app.input.clear();
    app.messages.push(Msg {
        role: "user".into(),
        content: text.clone(),
    });
    st.pending_queue_text = Some(text.clone());
    let params = json!({"session_id": sid, "text": text, "submission_id": format!("composer-{}", nanos()), "queued": true});
    st.queue_rx = Some(c.call("prompt.submit", params));
    st.chips.clear();
    app.status = "Queuing…".into();
}

/// Normal next turn for a text that is already out of `input` (a rejected steer).
fn send_from_text(app: &mut HermesApp, st: &mut Comp, text: String, queued: bool) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: not connected.".into();
        return;
    };
    app.messages.push(Msg {
        role: "user".into(),
        content: text.clone(),
    });
    let _ = queued; // queued=true on an idle session still starts the turn; the gateway ignores it there
    st.pending_queue_text = Some(text.clone());
    let params = json!({"session_id": sid, "text": text, "submission_id": format!("composer-{}", nanos()), "queued": true});
    st.queue_rx = Some(c.call("prompt.submit", params));
    app.status = "Hermes is working…".into();
}

fn steer_prompt(app: &mut HermesApp, st: &mut Comp) {
    let text = app.input.trim().to_string();
    if text.is_empty() {
        return;
    }
    let (Some(c), Some(sid)) = (app.client.as_ref(), app.sid.clone()) else {
        app.status = "Failed: not connected.".into();
        return;
    };
    app.input.clear();
    st.pending_steer_text = Some(text.clone());
    st.steer_rx = Some(c.call("session.steer", json!({"session_id": sid, "text": text})));
    app.status = "Steering…".into();
}

fn submit_clarify(app: &mut HermesApp, st: &mut Comp, skip: bool) {
    let Some(cl) = st.clarify.take() else { return };
    st.clarify_done = Some(cl.id.clone());
    let Some(c) = app.client.as_ref() else {
        st.clarify = Some(cl);
        app.status = "Failed: not connected.".into();
        return;
    };
    let mut calls = Vec::new();
    for (i, q) in cl.questions.iter().enumerate() {
        let answer = if skip {
            Value::Null
        } else if q.multi {
            let sel = st.clarify_multi.get(i).cloned().unwrap_or_default();
            if sel.is_empty() {
                Value::Null
            } else {
                Value::String(serde_json::to_string(&sel).unwrap_or_default())
            }
        } else {
            let t = st.clarify_answers.get(i).cloned().unwrap_or_default();
            if t.trim().is_empty() {
                Value::Null
            } else {
                Value::String(t.trim().to_string())
            }
        };
        calls.push(c.call(
            "clarify.lock",
            json!({"request_id": cl.id, "question_id": q.qid, "answer": answer}),
        ));
    }
    st.clarify_locks = calls;
    st.clarify_answers.clear();
    st.clarify_multi.clear();
    app.status = if skip {
        "Skipped the question.".into()
    } else {
        "Answer sent.".into()
    };
}

// ── parsing (pure, unit-tested) ──────────────────────────────────────────────────────────────

fn parse_models(v: &Value) -> Models {
    let mut providers = Vec::new();
    for p in v["providers"].as_array().into_iter().flatten() {
        let slug = text_of(&p["slug"]);
        let name = {
            let n = text_of(&p["name"]);
            if n.is_empty() {
                slug.clone()
            } else {
                n
            }
        };
        let mut models: Vec<String> = Vec::new();
        for m in p["models"].as_array().into_iter().flatten() {
            if let Some(s) = m.as_str() {
                if !s.is_empty() && !models.iter().any(|x| x == s) {
                    models.push(s.to_string());
                }
            }
        }
        if models.is_empty() {
            continue;
        }
        providers.push(ProviderRow { slug, name, models });
    }
    Models {
        model: text_of(&v["model"]),
        provider: text_of(&v["provider"]),
        providers,
    }
}

fn parse_slash(v: &Value) -> Vec<SlashItem> {
    let mut out = Vec::new();
    for it in v["items"].as_array().into_iter().flatten() {
        let display = {
            let d = text_of(&it["display"]);
            let t = text_of(&it["text"]);
            if !d.is_empty() {
                d
            } else if !t.is_empty() {
                format!("/{t}")
            } else {
                continue;
            }
        };
        out.push(SlashItem {
            display,
            meta: text_of(&it["meta"]),
            text: text_of(&it["text"]),
            kind: text_of(&it["kind"]),
        });
        if out.len() >= 12 {
            break;
        }
    }
    out
}

fn parse_clarify(v: &Value) -> Option<Clarify> {
    let id = text_of(&v["id"]);
    if id.is_empty() {
        return None;
    }
    let p = &v["params"];
    let mut questions = Vec::new();
    for q in p["questions"].as_array()? {
        let qid = text_of(&q["qid"]);
        let question = text_of(&q["question"]);
        if qid.is_empty() || question.is_empty() {
            continue;
        }
        let choices: Vec<String> = q["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        let multi = q["multi_select"].as_bool() == Some(true) && !choices.is_empty();
        questions.push(CQ {
            qid,
            question,
            choices,
            multi,
        });
    }
    if questions.is_empty() {
        return None;
    }
    Some(Clarify { id, questions })
}

fn slash_typing(input: &str) -> bool {
    input.starts_with('/') && !input.contains('\n')
}

fn local_slash(cmds: &[commands::Cmd], input: &str) -> Vec<SlashItem> {
    if !slash_typing(input) || input.contains(' ') {
        return Vec::new();
    }
    let q = input.to_lowercase();
    let mut out = Vec::new();
    for c in cmds {
        if !c.name.starts_with('/') {
            continue;
        }
        if c.name.to_lowercase().starts_with(&q) {
            out.push(SlashItem {
                display: c.name.clone(),
                meta: c.desc.clone(),
                text: c.name.trim_start_matches('/').to_string(),
                kind: c.kind.tag().to_string(),
            });
            if out.len() >= 12 {
                break;
            }
        }
    }
    out
}

fn apply_slash_item(input: &mut String, item: &SlashItem, replace_from: Option<usize>) {
    let display = if item.display.starts_with('/') {
        item.display.clone()
    } else if !item.display.is_empty() {
        format!("/{}", item.display)
    } else {
        format!("/{}", item.text)
    };
    let cut = replace_from.unwrap_or(0).min(input.len());
    if replace_from.is_some() {
        input.truncate(cut);
        input.push_str(&display);
        input.push(' ');
        return;
    }
    if let Some(sp) = input.rfind(' ') {
        input.truncate(sp + 1);
        input.push_str(&display);
        input.push(' ');
    } else {
        *input = format!("{display} ");
    }
}

fn model_chip_label(app: &HermesApp, st: &Comp, phone: bool) -> String {
    let raw = if let Some(m) = st.models.as_ref() {
        if m.model.is_empty() {
            String::new()
        } else {
            m.model.clone()
        }
    } else {
        app.model_line
            .split(" via ")
            .next()
            .unwrap_or("")
            .to_string()
    };
    if raw.is_empty() {
        return "Model".into();
    }
    short_model_n(&raw, if phone { 14 } else { 22 })
}

fn short_model_n(model: &str, max: usize) -> String {
    let name = model.rsplit('/').next().unwrap_or(model).trim();
    let mut out: String = name.chars().take(max).collect();
    if name.chars().count() > max {
        out.push('…');
    }
    out
}

const REASONING_LEVELS: &[&str] = &[
    "none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra",
];

fn reasoning_label(v: &str) -> String {
    match v.trim().to_lowercase().as_str() {
        "none" | "off" | "disabled" => "Off".into(),
        "minimal" => "Min".into(),
        "low" => "Low".into(),
        "medium" | "med" => "Med".into(),
        "high" => "High".into(),
        "xhigh" => "XHigh".into(),
        "max" => "Max".into(),
        "ultra" => "Ultra".into(),
        "persistent" => "Persistent".into(),
        "" => "Med".into(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(f) => format!("{}{}", f.to_uppercase(), c.as_str()),
                None => String::new(),
            }
        }
    }
}

fn is_display_word(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "show" | "hide" | "full" | "clamp" | "on" | "off" | "all" | "short" | "collapse"
    )
}

fn choice_label(c: &str) -> String {
    match c.trim().to_lowercase().as_str() {
        "once" => "Allow once".into(),
        "session" => "Allow for session".into(),
        "always" => "Always allow".into(),
        "deny" => "Deny".into(),
        _ => c.to_string(),
    }
}

fn choice_is_deny(c: &str) -> bool {
    matches!(c.trim().to_lowercase().as_str(), "deny" | "reject" | "no")
}

fn attach_kind(name: &str) -> AKind {
    match ext_of(name)
        .trim_start_matches('.')
        .to_ascii_lowercase()
        .as_str()
    {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic" | "heif"
        | "ico" | "avif" => AKind::Image,
        "mp3" | "wav" | "ogg" | "m4a" | "flac" | "aac" | "opus" | "wma" | "mp4" | "webm"
        | "mov" | "mkv" | "avi" | "m4v" | "3gp" => AKind::Media,
        "pdf" => AKind::Pdf,
        _ => AKind::File,
    }
}

fn attach_method_for(name: &str) -> &'static str {
    match attach_kind(name) {
        AKind::Image => "image.attach_bytes",
        AKind::Media => "media.attach_bytes",
        AKind::Pdf => "pdf.attach",
        AKind::File => "file.attach",
    }
}

fn attach_method_for_path(path: &str) -> &'static str {
    match attach_kind(path) {
        AKind::Image => "image.attach",
        AKind::Media => "media.attach",
        AKind::Pdf => "pdf.attach",
        AKind::File => "file.attach",
    }
}

fn ext_of(name: &str) -> String {
    let base = basename(name).to_ascii_lowercase();
    match base.rsplit_once('.') {
        Some((_, e)) if !e.is_empty() && e.len() <= 8 => format!(".{e}"),
        _ => String::new(),
    }
}

fn basename(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn append_token(input: &mut String, token: &str) {
    if input.trim().is_empty() {
        *input = token.to_string();
    } else if input.ends_with(' ') || input.ends_with('\n') {
        input.push_str(token);
    } else {
        input.push(' ');
        input.push_str(token);
    }
}

fn b64_encode(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

// ── widgets ──────────────────────────────────────────────────────────────────────────────────

fn pick_row(ui: &mut egui::Ui, label: &str, selected: bool, phone: bool) -> egui::Response {
    let h = if phone { 44.0 } else { 32.0 };
    let (r, p) = ui.allocate_painter(egui::vec2(ui.available_width(), h), Sense::click());
    let fill = if selected {
        if phone {
            BUBBLE
        } else {
            D_ACTIVE
        }
    } else if r.hovered() {
        if phone {
            Color32::from_gray(24)
        } else {
            D_CARD
        }
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        p.rect_filled(r.rect, 8.0, fill);
    }
    let color = if phone { Color32::WHITE } else { D_FG };
    let w = (r.rect.width() - 34.0).max(20.0);
    let mut job = egui::text::LayoutJob::simple(
        label.to_string(),
        FontId::new(if phone { 16.0 } else { 14.0 }, FontFamily::Proportional),
        color,
        w,
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let g = p.layout_job(job);
    p.galley(
        egui::pos2(r.rect.left() + 10.0, r.rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    if selected {
        let accent = if phone { ACCENT } else { D_PRIMARY };
        p.text(
            egui::pos2(r.rect.right() - 12.0, r.rect.center().y),
            Align2::RIGHT_CENTER,
            "✓",
            FontId::new(16.0, FontFamily::Proportional),
            accent,
        );
    }
    r
}

fn chip_btn(ui: &mut egui::Ui, label: &str, wide: bool, active: bool) -> egui::Response {
    let (fill, text, stroke) = if wide {
        (
            if active { D_ACTIVE } else { D_CARD },
            if active { D_HEAD } else { D_SUB },
            if active { D_PRIMARY } else { D_BORDER },
        )
    } else {
        (
            if active { BUBBLE } else { CARD },
            if active {
                Color32::WHITE
            } else {
                Color32::from_rgb(210, 210, 214)
            },
            if active {
                ACCENT
            } else {
                Color32::from_gray(52)
            },
        )
    };
    let h = if wide { 34.0 } else { 44.0 };
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(if wide { 14.0 } else { 15.0 })
                .color(text),
        )
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(17)
        .min_size(egui::vec2(0.0, h)),
    )
}

fn plus_btn(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(size, size), Sense::click());
    let center = r.rect.center();
    let rad = size / 2.0 - 2.0;
    let (fill, stroke, color) = if r.is_pointer_button_down_on() {
        (
            Color32::from_gray(44),
            Color32::from_gray(60),
            Color32::WHITE,
        )
    } else if ui.is_enabled() {
        (
            Color32::from_gray(20),
            Color32::from_gray(58),
            Color32::WHITE,
        )
    } else {
        (
            Color32::from_gray(14),
            Color32::from_gray(44),
            Color32::from_gray(90),
        )
    };
    p.circle(center, rad, fill, Stroke::new(1.0, stroke));
    let l = rad * 0.42;
    let st = Stroke::new(2.0, color);
    p.line_segment(
        [
            egui::pos2(center.x - l, center.y),
            egui::pos2(center.x + l, center.y),
        ],
        st,
    );
    p.line_segment(
        [
            egui::pos2(center.x, center.y - l),
            egui::pos2(center.x, center.y + l),
        ],
        st,
    );
    r
}

fn mic_btn(ui: &mut egui::Ui, size: f32) -> egui::Response {
    let (r, p) = ui.allocate_painter(egui::vec2(size, size), Sense::click());
    let center = r.rect.center();
    let rad = size / 2.0 - 2.0;
    let (fill, stroke, color) = if r.is_pointer_button_down_on() {
        (
            Color32::from_gray(44),
            Color32::from_gray(60),
            Color32::WHITE,
        )
    } else if ui.is_enabled() {
        (
            Color32::from_gray(20),
            Color32::from_gray(58),
            Color32::WHITE,
        )
    } else {
        (
            Color32::from_gray(14),
            Color32::from_gray(44),
            Color32::from_gray(90),
        )
    };
    p.circle(center, rad, fill, Stroke::new(1.0, stroke));
    let s = rad / 22.0;
    let pt = |dx: f32, dy: f32| egui::pos2(center.x + dx * s, center.y + dy * s);
    let st = Stroke::new(2.0, color);
    p.line_segment([pt(-4.0, -6.0), pt(-4.0, 2.0)], st);
    p.line_segment([pt(4.0, -6.0), pt(4.0, 2.0)], st);
    p.add(egui::Shape::line(
        vec![pt(-4.0, -6.0), pt(0.0, -10.0), pt(4.0, -6.0)],
        st,
    ));
    p.add(egui::Shape::line(
        vec![pt(-4.0, 2.0), pt(0.0, 6.0), pt(4.0, 2.0)],
        st,
    ));
    p.add(egui::Shape::line(
        vec![
            pt(-7.0, -2.0),
            pt(-7.0, 4.0),
            pt(-4.0, 8.0),
            pt(0.0, 9.0),
            pt(4.0, 8.0),
            pt(7.0, 4.0),
            pt(7.0, -2.0),
        ],
        st,
    ));
    p.line_segment([pt(0.0, 9.0), pt(0.0, 12.0)], st);
    p.line_segment([pt(-5.0, 12.0), pt(5.0, 12.0)], st);
    r
}

fn send_btn(ui: &mut egui::Ui, enabled: bool, wide: bool) -> egui::Response {
    let size = if wide { 36.0 } else { 44.0 };
    let (r, p) = ui.allocate_painter(egui::vec2(size, size), Sense::click());
    let center = r.rect.center();
    let rad = size / 2.0 - 1.0;
    let (fill, color) = if !enabled {
        (
            if wide { D_CARD } else { Color32::from_gray(24) },
            if wide { D_SUB } else { Color32::from_gray(90) },
        )
    } else if r.is_pointer_button_down_on() {
        (
            if wide {
                D_PRIMARY.gamma_multiply(0.8)
            } else {
                ACCENT.gamma_multiply(0.8)
            },
            Color32::WHITE,
        )
    } else {
        (if wide { D_PRIMARY } else { ACCENT }, Color32::WHITE)
    };
    p.circle_filled(center, rad, fill);
    if wide {
        let st = Stroke::new(2.0, color);
        let pt = |dx: f32, dy: f32| egui::pos2(center.x + dx, center.y + dy);
        p.line_segment([pt(0.0, 8.0), pt(0.0, -8.0)], st);
        p.add(egui::Shape::line(
            vec![pt(-6.0, -2.0), pt(0.0, -8.0), pt(6.0, -2.0)],
            st,
        ));
    } else {
        paint_icon(&p, center, Icon::Send, color);
    }
    r
}

// rfd has no iOS backend, so the picker is desktop-only.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn pick_desktop_file() -> Option<String> {
    rfd::FileDialog::new()
        .pick_file()
        .map(|p| p.to_string_lossy().to_string())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn pick_desktop_file() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(b64_encode(b""), "");
        assert_eq!(b64_encode(b"f"), "Zg==");
        assert_eq!(b64_encode(b"fo"), "Zm8=");
        assert_eq!(b64_encode(b"foo"), "Zm9v");
        assert_eq!(b64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64_encode(&[0xff, 0x00, 0x10]), "/wAQ");
    }

    #[test]
    fn attachment_kinds_and_methods() {
        assert!(matches!(attach_kind("photo.PNG"), AKind::Image));
        assert!(matches!(attach_kind("/tmp/clip.webp"), AKind::Image));
        assert!(matches!(attach_kind("voice.mp3"), AKind::Media));
        assert!(matches!(attach_kind("demo.mp4"), AKind::Media));
        assert!(matches!(attach_kind("doc.pdf"), AKind::Pdf));
        assert!(matches!(attach_kind("notes.md"), AKind::File));
        assert_eq!(attach_method_for("a.png"), "image.attach_bytes");
        assert_eq!(attach_method_for("a.ogg"), "media.attach_bytes");
        assert_eq!(attach_method_for("a.pdf"), "pdf.attach");
        assert_eq!(attach_method_for("a.txt"), "file.attach");
        assert_eq!(attach_method_for_path("/x/a.jpg"), "image.attach");
        assert_eq!(attach_method_for_path("/x/a.bin"), "file.attach");
        assert_eq!(ext_of("/x/Photo.JPEG"), ".jpeg");
        assert_eq!(basename("/a/b/c.txt"), "c.txt");
    }

    #[test]
    fn model_options_shape_parses_and_dedupes() {
        let v = json!({
            "model": "deepseek/deepseek-v4.1-flash-1214",
            "provider": "openrouter",
            "providers": [
                {"slug": "nous", "name": "Nous Portal", "models": ["a/one", "a/two", "a/one"]},
                {"slug": "openrouter", "name": "OpenRouter", "models": ["b/three"], "is_current": true},
                {"slug": "empty", "name": "Empty", "models": []}
            ]
        });
        let m = parse_models(&v);
        assert_eq!(m.model, "deepseek/deepseek-v4.1-flash-1214");
        assert_eq!(m.provider, "openrouter");
        assert_eq!(m.providers.len(), 2);
        assert_eq!(
            m.providers[0].models,
            vec!["a/one".to_string(), "a/two".to_string()]
        );
        assert_eq!(m.providers[1].slug, "openrouter");
        assert_eq!(
            short_model_n("deepseek/deepseek-v4.1-flash-1214", 22),
            "deepseek-v4.1-flash-12…"
        );
        assert_eq!(short_model_n("openai/gpt-6", 22), "gpt-6");
    }

    #[test]
    fn slash_completion_shapes() {
        // shape measured live from complete.slash
        let v = json!({"items": [
            {"display": "/reset", "kind": "command", "meta": "Start a new session", "text": "reset"},
            {"display": "/reasoning", "kind": "command", "meta": "Manage reasoning effort", "text": "reasoning"},
            {"display": "/skill-x", "kind": "skill", "meta": "", "text": "skill-x"}
        ]});
        let items = parse_slash(&v);
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].display, "/reset");
        assert_eq!(items[0].text, "reset");
        assert_eq!(items[2].kind, "skill");
        assert!(slash_typing("/re"));
        assert!(!slash_typing("hi /re"));
        assert!(!slash_typing("/re\nmore"));
    }

    #[test]
    fn slash_apply_replaces_command_token() {
        let item = SlashItem {
            display: "/reasoning".into(),
            meta: String::new(),
            text: "reasoning".into(),
            kind: "command".into(),
        };
        let mut input = "/rea".to_string();
        apply_slash_item(&mut input, &item, None);
        assert_eq!(input, "/reasoning ");
        let mut input = "/model gpt".to_string();
        apply_slash_item(&mut input, &item, None);
        assert_eq!(input, "/model /reasoning ");
        let mut input = "abc /rea".to_string();
        apply_slash_item(&mut input, &item, Some(4));
        assert_eq!(input, "abc /reasoning ");
    }

    #[test]
    fn local_slash_filters_by_prefix() {
        let mk = |name: &str, kind: commands::Kind| commands::Cmd {
            name: name.into(),
            desc: format!("{name} desc"),
            group: "g".into(),
            kind,
            slash_exec: true,
            subs: vec![],
        };
        let cmds = vec![
            mk("/reasoning", commands::Kind::Slash),
            mk("/reset", commands::Kind::Slash),
            mk("/model", commands::Kind::Slash),
            mk("skill-no-slash", commands::Kind::Skill),
        ];
        let got = local_slash(&cmds, "/re");
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].display, "/reasoning");
        assert_eq!(got[1].display, "/reset");
        assert!(local_slash(&cmds, "/re ").is_empty());
    }

    #[test]
    fn reasoning_and_choice_labels() {
        assert_eq!(reasoning_label("medium"), "Med");
        assert_eq!(reasoning_label("low"), "Low");
        assert_eq!(reasoning_label("high"), "High");
        assert_eq!(reasoning_label("ultra"), "Ultra");
        assert_eq!(reasoning_label("none"), "Off");
        assert_eq!(reasoning_label(""), "Med");
        assert_eq!(choice_label("once"), "Allow once");
        assert_eq!(choice_label("session"), "Allow for session");
        assert_eq!(choice_label("always"), "Always allow");
        assert_eq!(choice_label("deny"), "Deny");
        assert_eq!(choice_label("custom"), "custom");
        assert!(choice_is_deny("deny"));
        assert!(!choice_is_deny("always"));
        assert!(is_display_word("show"));
        assert!(!is_display_word("high"));
    }

    #[test]
    fn clarify_open_request_parses() {
        // shape from session.events.since open_requests + server_requests.ClarifyRequestParams
        let v = json!({
            "id": "srq-abc123",
            "method": "clarify",
            "params": {
                "session_id": "s1",
                "questions": [
                    {"qid": "q1", "question": "Pick a colour", "choices": ["Red", "Blue"], "multi_select": false},
                    {"qid": "q2", "question": "Why?", "choices": null, "multi_select": false},
                    {"qid": "q3", "question": "Extras", "choices": ["A", "B"], "multi_select": true}
                ]
            }
        });
        let cl = parse_clarify(&v).expect("clarify parses");
        assert_eq!(cl.id, "srq-abc123");
        assert_eq!(cl.questions.len(), 3);
        assert_eq!(
            cl.questions[0].choices,
            vec!["Red".to_string(), "Blue".to_string()]
        );
        assert!(!cl.questions[0].multi);
        assert!(cl.questions[1].choices.is_empty());
        assert!(cl.questions[2].multi);
        assert!(parse_clarify(
            &json!({"id": "x", "method": "clarify", "params": {"questions": []}})
        )
        .is_none());
    }

    #[test]
    fn tokens_append_with_space() {
        let mut s = String::new();
        append_token(&mut s, "[User attached image: a.png]");
        assert_eq!(s, "[User attached image: a.png]");
        append_token(&mut s, "@file:b.txt");
        assert_eq!(s, "[User attached image: a.png] @file:b.txt");
    }
}
