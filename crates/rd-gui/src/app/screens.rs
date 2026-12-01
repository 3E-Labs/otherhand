//! The screens. The first run asks one thing per screen (name, first computer or joining, allow
//! access, done), with one primary button in a bar at the bottom so it is always on screen. The
//! home screen is about the devices; what is still to do shrinks to one banner that opens its own
//! screen. Settings puts everyday choices first and the technical part under "Advanced".
//!
//! Only drawing and button handling live here. The decisions come from `ready` (which permission
//! is next), `engine` (codes, check words, members) and the parent module (state changes).

use super::{show_plain, DeviceRow, MainApp, NodeState, Phase, Screen};
use crate::plain::{self, Plain};
use crate::ready::{Step, StepState, StepView};
use crate::theme::{self, OsKind, Status, Tone, T_BODY, T_SMALL, T_TITLE};
use egui::{Align, Frame, Layout, Margin, RichText, Vec2};
use rd_core::PublicKey;
use rd_net::mesh::Presence;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// The four first-run screens: name, first computer or joining, allow access, done.
const FIRST_RUN: usize = 4;

/// The bottom bar of a screen: the one primary action and what sits beside it. It is added before
/// the content, so it is on screen even in the smallest window.
fn action_bar(ui: &mut egui::Ui, id: &'static str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Panel::bottom(id).exact_size(68.0).frame(Frame::new().fill(theme::PAPER)).show(ui, |ui| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            add(ui);
        });
    });
}

/// The content of a screen. It scrolls if it is taller than the window, so nothing sits under the bar.
fn body(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::new(10.0, 12.0);
        add(ui);
        // Air under the last line, so it never sits on the bottom bar.
        ui.add_space(12.0);
    });
}

/// "Show me how": the long explanation, closed until asked for.
fn how(ui: &mut egui::Ui, id: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(theme::small("Show me how")).id_salt(id).default_open(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        add(ui);
    });
}

/// The four check words, large, for the two screens to compare.
fn words_box(ui: &mut egui::Ui, words: &str) {
    Frame::new().fill(theme::COBALT_50).corner_radius(theme::RADIUS_CARD).inner_margin(Margin::symmetric(18, 18)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(words.to_string()).size(26.0).family(egui::FontFamily::Monospace).color(theme::ACCENT));
        });
    });
}

/// The words question, the same on both computers. Returns the answer if one was pressed, and
/// whether Back was pressed.
fn words_question(ui: &mut egui::Ui, words: &str, other: Option<&str>, bar: &'static str) -> (Option<bool>, bool) {
    let (mut answer, mut back) = (None, false);
    action_bar(ui, bar, |ui| {
        if ui.add(theme::primary("They match")).clicked() {
            answer = Some(true);
        }
        if ui.add(theme::secondary("They differ")).clicked() {
            answer = Some(false);
        }
        if ui.add(theme::plain("Back")).clicked() {
            back = true;
        }
    });
    theme::header(ui, |_| {});
    body(ui, |ui| {
        ui.add_space(14.0);
        ui.label(theme::title("Do the four words match?", T_TITLE));
        let who = match other {
            Some(n) => format!("{n} shows the same four words. Look at both screens."),
            None => "The other computer shows the same four words. Look at both screens.".to_string(),
        };
        ui.label(theme::muted(who));
        ui.add_space(12.0);
        words_box(ui, words);
        ui.add_space(8.0);
        ui.label(theme::small("If they differ, someone may be in the middle. Press They differ."));
    });
    (answer, back)
}

fn device_status(p: Option<&Presence>) -> (Status, &'static str) {
    match p {
        None => (Status::Offline, "Checking…"),
        Some(p) if p.online => (Status::Online, "Online"),
        Some(p) if p.refused => (Status::Problem, "Not accepting this device"),
        Some(_) => (Status::Offline, "Not reachable"),
    }
}

/// The name of this kind of computer, for the words on screen.
fn machine_word(os: OsKind) -> &'static str {
    match os {
        OsKind::Mac => "Mac",
        OsKind::Windows => "PC",
        _ => "computer",
    }
}

impl MainApp {
    /// The steps still to do on this computer, in order. The system install is listed for every
    /// copy; the permissions only on a computer that can be controlled.
    pub(super) fn pending_steps(&self) -> Vec<StepView> {
        let host = self.me_host;
        self.ready
            .as_ref()
            .map(|r| r.steps().into_iter().filter(|s| s.state != StepState::Done && (s.step == Step::Install || host)).collect())
            .unwrap_or_default()
    }

    /// After the device exists: allow what is still needed, else the done screen.
    pub(super) fn after_setup(&mut self) {
        self.screen = if self.pending_steps().is_empty() { Screen::Ready } else { Screen::Access { first_run: true } };
    }

    /// Make a code for a new device (the first computer).
    pub(super) fn open_add(&mut self) {
        self.screen = Screen::Add { code: None, phase: Phase::Working };
        self.add_busy = false;
        self.copied_at = None;
        if let Some(e) = &self.engine {
            e.open_invite();
        }
    }

    // ---- first run ---------------------------------------------------------------------------

    /// Only shown when the app runs from a temporary place (the Downloads folder, a zip).
    pub(super) fn ui_install(&mut self, ui: &mut egui::Ui) {
        let Some(s) = self.pending_steps().into_iter().find(|s| s.step == Step::Install) else {
            self.screen = Screen::Name;
            return;
        };
        let mut choice: Option<bool> = None;
        action_bar(ui, "install-actions", |ui| {
            if let Some(b) = &s.button
                && ui.add(theme::primary(b)).clicked()
            {
                choice = Some(true);
            }
            if let Some(b) = &s.second
                && ui.add(theme::plain(b)).clicked()
            {
                choice = Some(false);
            }
        });
        theme::header(ui, |_| {});
        let err = self.ready.as_ref().and_then(|r| r.error(Step::Install)).map(str::to_string);
        body(ui, |ui| {
            ui.add_space(14.0);
            ui.label(theme::title(s.title, T_TITLE));
            ui.label(theme::muted(s.short));
            if let Some(e) = &err {
                ui.add_space(6.0);
                ui.label(RichText::new(e.clone()).size(T_SMALL).color(theme::ERROR));
            }
            ui.add_space(8.0);
            how(ui, "install-how", |ui| {
                ui.label(theme::small(s.what.clone()));
            });
        });
        match choice {
            Some(true) => self.apply_install(Some(true)),
            Some(false) => {
                self.apply_install(Some(false));
                self.screen = Screen::Name;
            }
            None => {}
        }
    }

    pub(super) fn ui_name(&mut self, ui: &mut egui::Ui) {
        let ok = !self.name_input.trim().is_empty();
        let mut next = false;
        action_bar(ui, "name-actions", |ui| {
            if ui.add_enabled(ok, theme::primary("Next")).clicked() {
                next = true;
            }
        });
        theme::header(ui, |_| {});
        let note = self.note.clone();
        let old = self.old_setup.clone();
        body(ui, |ui| {
            ui.add_space(14.0);
            theme::progress(ui, FIRST_RUN, 0);
            ui.add_space(12.0);
            ui.label(theme::title("What should your other devices call this computer?", T_TITLE));
            ui.label(theme::muted("This is the name you will see in your list of devices."));
            ui.add_space(8.0);
            ui.add(egui::TextEdit::singleline(&mut self.name_input).desired_width(360.0).margin(Margin::symmetric(12, 10)));
            if let Some(old) = &old {
                ui.add_space(8.0);
                ui.label(theme::small(format!("Your earlier setup was kept, not deleted: {}", old.display())));
            }
            if let Some(n) = &note {
                ui.add_space(8.0);
                show_plain(ui, n, Tone::Error);
            }
        });
        if next {
            self.screen = Screen::Choose;
        }
    }

    pub(super) fn ui_choose(&mut self, ui: &mut egui::Ui) {
        let mut chosen: Option<(bool, Option<String>)> = None;
        let mut back = false;
        let clip = self.clip_code.clone();
        // An invite code on the clipboard is offered in the bottom bar, so both choices still fit in
        // the smallest window.
        action_bar(ui, "choose-actions", |ui| {
            if let Some(code) = &clip
                && ui.add(theme::primary("Join with the code I copied")).clicked()
            {
                chosen = Some((false, Some(code.clone())));
            }
            if ui.add(theme::plain("Back")).clicked() {
                back = true;
            }
        });
        theme::header(ui, |_| {});
        let note = self.note.clone();
        body(ui, |ui| {
            theme::progress(ui, FIRST_RUN, 1);
            ui.add_space(8.0);
            ui.label(theme::title("Is this your first computer?", T_TITLE));
            ui.label(theme::muted("The first computer starts your network. The others join it with a code."));
            if theme::choice(ui, false, "Yes, start a new network", "Other computers join it with a code from here.") {
                chosen = Some((true, None));
            }
            if theme::choice(ui, false, "No, join my network", "Paste the code the first computer shows.") {
                chosen = Some((false, None));
            }
            if let Some(n) = &note {
                ui.add_space(8.0);
                show_plain(ui, n, Tone::Error);
            }
        });
        if back {
            self.screen = Screen::Name;
        }
        if let Some((owner, code)) = chosen {
            self.start_choice(owner, code);
        }
    }

    /// Allow what the system asks for, one step at a time. Used on the first run and from the
    /// home banner ("Finish setup").
    pub(super) fn ui_access(&mut self, ui: &mut egui::Ui, first_run: bool) {
        let host = self.me_host;
        let steps: Vec<StepView> = self.ready.as_ref().map(|r| r.steps()).unwrap_or_default().into_iter().filter(|s| s.step == Step::Install || host).collect();
        let total = steps.len();
        let done = steps.iter().filter(|s| s.state == StepState::Done).count();
        let left = total - done;
        let current = steps.iter().find(|s| s.state != StepState::Done).cloned();
        let err = current.as_ref().and_then(|s| self.ready.as_ref().and_then(|r| r.error(s.step)).map(str::to_string));

        let mut pressed: Option<(Step, bool)> = None;
        let mut leave = false;
        action_bar(ui, "access-actions", |ui| match &current {
            Some(s) => {
                if let Some(b) = &s.button
                    && ui.add(theme::primary(b)).clicked()
                {
                    pressed = Some((s.step, true));
                }
                if let Some(b) = &s.second
                    && ui.add(theme::secondary(b)).clicked()
                {
                    pressed = Some((s.step, false));
                }
                if ui.add(theme::plain("Later")).clicked() {
                    leave = true;
                }
            }
            None => {
                if ui.add(theme::primary("Continue")).clicked() {
                    leave = true;
                }
            }
        });
        theme::header(ui, |_| {});
        let mac = self.os == OsKind::Mac;
        body(ui, |ui| {
            ui.add_space(14.0);
            if first_run {
                theme::progress(ui, FIRST_RUN, 2);
                ui.add_space(12.0);
            }
            match &current {
                Some(s) => {
                    ui.label(theme::small(if left > 1 { format!("{left} steps left") } else { "Last step".to_string() }));
                    ui.label(theme::title(s.title, T_TITLE));
                    ui.label(theme::muted(s.short));
                    if let Some(e) = &err {
                        ui.add_space(6.0);
                        ui.label(RichText::new(e.clone()).size(T_SMALL).color(theme::ERROR));
                    }
                    ui.add_space(8.0);
                    how(ui, "access-how", |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.label(theme::small(s.what.clone()));
                        if !s.help.is_empty() {
                            ui.label(theme::small(s.help.clone()));
                        }
                        if mac {
                            ui.label(theme::small("Leave the switches of other apps as they are. Turning them off does not help otherhand."));
                        }
                    });
                }
                None => {
                    theme::notice(ui, Tone::Ok, |ui| {
                        ui.label(theme::strong(format!("This {} is ready.", machine_word(self.os))));
                        ui.label(theme::muted("Every step is done. Your other devices can reach this computer."));
                    });
                }
            }
        });
        if let Some((step, main)) = pressed {
            self.apply_poll(|r| if main { r.press(step) } else { r.press_second(step) });
        }
        if leave {
            self.screen = if first_run { Screen::Ready } else { Screen::Devices };
            self.reload();
        }
    }

    pub(super) fn ui_all_set(&mut self, ui: &mut egui::Ui) {
        let left = self.pending_steps().len();
        let mut open = false;
        action_bar(ui, "ready-actions", |ui| {
            if ui.add(theme::primary("Open my devices")).clicked() {
                open = true;
            }
        });
        theme::header(ui, |_| {});
        let owner = self.owner;
        body(ui, |ui| {
            ui.add_space(14.0);
            theme::progress(ui, FIRST_RUN, FIRST_RUN);
            ui.add_space(12.0);
            if left == 0 {
                ui.label(theme::title("This computer is set up.", T_TITLE));
                if owner {
                    ui.label(theme::muted("Add your other devices from the next screen. Keep this computer on while you do."));
                    ui.label(theme::small("Back up your network in Settings, so you can restore it if this computer is lost."));
                } else {
                    ui.label(theme::muted("Your devices show up in your list. Press Connect next to one to use it."));
                }
            } else {
                ui.label(theme::title("Almost set up.", T_TITLE));
                ui.label(theme::muted(if left == 1 { "One step is still open. Your devices will show it until you finish." } else { "Some steps are still open. Your devices will show them until you finish." }));
            }
        });
        if open {
            self.screen = Screen::Devices;
            self.reload();
        }
    }

    // ---- joining and adding -----------------------------------------------------------------

    pub(super) fn ui_add(&mut self, ui: &mut egui::Ui) {
        let Screen::Add { code, phase } = self.screen.clone() else { return };
        let left = self.engine.as_ref().and_then(|e| e.mesh.invite_left());
        // The code has run out when the engine has no time left on it, and no one is mid-check.
        let expired = code.is_some() && self.engine.is_some() && left.is_none() && !self.add_busy && matches!(phase, Phase::Working);
        let copied = self.copied_at.is_some_and(|t| t.elapsed() < Duration::from_secs(6));
        let mut next: Option<Screen> = None;
        let mut answer: Option<bool> = None;
        let mut cancel = false;
        let mut again = false;
        let mut copy: Option<String> = None;

        if let Phase::Check { words, other } = &phase {
            let (a, back) = words_question(ui, words, other.as_deref(), "add-actions");
            answer = a;
            cancel = back;
        } else {
            let failed = matches!(phase, Phase::Failed(_));
            action_bar(ui, "add-actions", |ui| match (&phase, &code) {
                (Phase::Done(_), _) => {
                    if ui.add(theme::primary("Done")).clicked() {
                        next = Some(Screen::Devices);
                    }
                }
                _ if failed || expired => {
                    if ui.add(theme::primary("Make a new code")).clicked() {
                        again = true;
                    }
                    if ui.add(theme::plain("Back")).clicked() {
                        cancel = true;
                    }
                }
                (_, Some(c)) => {
                    if ui.add(theme::primary("Copy code")).clicked() {
                        copy = Some(c.clone());
                    }
                    if ui.add(theme::plain("Back")).clicked() {
                        cancel = true;
                    }
                }
                _ => {
                    if ui.add(theme::plain("Back")).clicked() {
                        cancel = true;
                    }
                }
            });
            theme::header(ui, |_| {});
            body(ui, |ui| {
                ui.add_space(14.0);
                match &phase {
                    Phase::Done(t) => {
                        theme::notice(ui, Tone::Ok, |ui| {
                            ui.label(theme::strong(t.clone()));
                            ui.label(theme::muted("It is in your devices now. You can connect both ways."));
                        });
                    }
                    Phase::Failed(e) => show_plain(ui, e, Tone::Error),
                    _ => match &code {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(theme::muted("Making a code…"));
                            });
                        }
                        Some(_) if expired => {
                            theme::notice(ui, Tone::Todo, |ui| {
                                ui.label(theme::strong("This code has run out."));
                                ui.label(theme::muted("Make a new one to add a device."));
                            });
                        }
                        Some(c) => {
                            ui.label(theme::title("Copy this code to the other computer.", T_TITLE));
                            ui.label(theme::muted("It works once, for ten minutes. Do not post it anywhere public."));
                            ui.add_space(8.0);
                            Frame::new().fill(theme::PANEL).corner_radius(theme::RADIUS_CARD).inner_margin(Margin::same(14)).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let mut shown = c.as_str();
                                ui.add(egui::TextEdit::multiline(&mut shown).font(egui::TextStyle::Monospace).desired_rows(3).desired_width(ui.available_width()).frame(egui::Frame::NONE));
                            });
                            ui.add_space(6.0);
                            if copied {
                                ui.label(RichText::new("Copied. Now send it to the other computer.").size(T_BODY).color(theme::ACCENT));
                            }
                            ui.horizontal(|ui| {
                                ui.spinner();
                                let t = left.map(|d| format!(" About {} min left.", d.as_secs().div_ceil(60))).unwrap_or_default();
                                ui.label(theme::small(format!("Waiting for the other computer.{t}")));
                            });
                            ui.add_space(8.0);
                            how(ui, "add-how", |ui| {
                                ui.label(theme::small("1. Send the code in a way you trust: a message to yourself, AirDrop or a USB stick."));
                                ui.label(theme::small("2. On the other computer, open otherhand. It finds the code and offers to join."));
                                ui.label(theme::small("3. Both screens show four words. If they match, press They match on each."));
                            });
                        }
                    },
                }
            });
        }
        if let Some(t) = copy {
            self.clip_out = Some(t);
            self.copied_at = Some(Instant::now());
        }
        if let Some(a) = answer {
            if let Some(e) = &self.engine {
                e.answer_check(a);
            }
            if let Screen::Add { phase, .. } = &mut self.screen {
                *phase = Phase::Working;
            }
        }
        if again {
            self.open_add();
        }
        if cancel {
            if let Some(e) = &self.engine {
                e.answer_check(false);
                e.close_invite();
            }
            next = Some(Screen::Devices);
        }
        if let Some(n) = next {
            self.screen = n;
            self.add_busy = false;
            self.reload();
        }
    }

    pub(super) fn ui_join(&mut self, ui: &mut egui::Ui) {
        let Screen::Join { code: typed, phase } = self.screen.clone() else { return };
        let mut code = typed;
        let valid = plain::extract_code(&code);
        let mut phase_next = phase.clone();
        let (mut go, mut paste, mut cancel, mut retry, mut continue_, mut back) = (false, false, false, false, false, false);
        let mut answer: Option<bool> = None;
        let note = self.note.clone();

        match &phase {
            Phase::Input => {
                action_bar(ui, "join-actions", |ui| {
                    if ui.add_enabled(valid.is_some(), theme::primary("Join")).clicked() {
                        go = true;
                    }
                    if ui.add(theme::secondary("Paste")).clicked() {
                        paste = true;
                    }
                    // The way back to choosing: this is the first computer, or join another way.
                    if ui.add(theme::plain("Back")).clicked() {
                        back = true;
                    }
                });
                theme::header(ui, |_| {});
                body(ui, |ui| {
                    ui.add_space(14.0);
                    theme::progress(ui, FIRST_RUN, 1);
                    ui.add_space(12.0);
                    ui.label(theme::title("Paste the code from the first computer.", T_TITLE));
                    ui.label(theme::muted("On that computer, press Add a device, then Copy code."));
                    ui.add_space(8.0);
                    Frame::new().fill(theme::PANEL).corner_radius(theme::RADIUS_CARD).inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::TextEdit::multiline(&mut code).font(egui::FontId::monospace(T_SMALL)).desired_rows(3).desired_width(ui.available_width()).hint_text("Paste the code here").frame(egui::Frame::NONE));
                    });
                    if valid.is_some() {
                        ui.label(RichText::new("That is a whole code. Press Join.").size(T_SMALL).color(theme::ACCENT));
                    } else if !code.trim().is_empty() {
                        ui.label(RichText::new("This is not a whole code yet.").size(T_SMALL).color(theme::SIGNAL_INK));
                    }
                    if let Some(n) = &note {
                        ui.add_space(6.0);
                        show_plain(ui, n, Tone::Error);
                    }
                    ui.add_space(6.0);
                    how(ui, "join-how", |ui| {
                        ui.label(theme::small("The first computer must be on, with otherhand open."));
                        ui.label(theme::small("It must reach this computer: on the same network, over Tailscale, or at a public address. A helper server cannot be used to join."));
                    });
                });
            }
            Phase::Working => {
                action_bar(ui, "join-actions", |ui| {
                    if ui.add(theme::plain("Cancel")).clicked() {
                        cancel = true;
                    }
                });
                theme::header(ui, |_| {});
                body(ui, |ui| {
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(theme::muted("Connecting to the first computer…"));
                    });
                });
            }
            Phase::Check { words, other } => {
                let (a, back) = words_question(ui, words, other.as_deref(), "join-actions");
                answer = a;
                cancel = back;
            }
            Phase::Done(t) => {
                action_bar(ui, "join-actions", |ui| {
                    if ui.add(theme::primary("Continue")).clicked() {
                        continue_ = true;
                    }
                });
                theme::header(ui, |_| {});
                body(ui, |ui| {
                    ui.add_space(14.0);
                    theme::notice(ui, Tone::Ok, |ui| {
                        ui.label(theme::strong(t.clone()));
                        ui.label(theme::muted("This computer is on your network now."));
                    });
                });
            }
            Phase::Failed(e) => {
                action_bar(ui, "join-actions", |ui| {
                    if ui.add(theme::primary("Try again")).clicked() {
                        retry = true;
                    }
                    if ui.add(theme::plain("Back")).clicked() {
                        back = true;
                    }
                });
                theme::header(ui, |_| {});
                body(ui, |ui| {
                    ui.add_space(14.0);
                    show_plain(ui, e, Tone::Error);
                });
            }
        }

        if paste {
            self.paste_hint();
        }
        if go
            && let Some(c) = valid
        {
            self.note = None;
            if let Some(e) = &mut self.engine {
                e.join(c);
            }
            phase_next = Phase::Working;
        }
        if let Some(a) = answer {
            if let Some(e) = &self.engine {
                e.answer_check(a);
            }
            phase_next = Phase::Working;
        }
        if cancel {
            if let Some(e) = &mut self.engine {
                e.cancel_join();
            }
            phase_next = Phase::Input;
        }
        if retry {
            phase_next = Phase::Input;
        }
        // Keep what was typed, so a typo can be fixed after a failed try.
        self.screen = Screen::Join { code: std::mem::take(&mut code), phase: phase_next };
        if back {
            self.note = None;
            self.screen = Screen::Choose;
        }
        if continue_ {
            self.after_setup();
        }
    }

    /// The network is on this computer and its list of devices cannot be opened. Say so, say that
    /// nothing was lost, and offer to look again. It never asks for a code and never offers a new
    /// network: either would put this computer outside the network it belongs to.
    pub(super) fn ui_unreadable(&mut self, ui: &mut egui::Ui) {
        let mut again = false;
        action_bar(ui, "unreadable-actions", |ui| {
            if ui.add(theme::primary("Try again")).clicked() {
                again = true;
            }
        });
        theme::header(ui, |_| {});
        let problem = self.setup_problem.clone();
        body(ui, |ui| {
            ui.add_space(14.0);
            ui.label(theme::title("Your network did not open.", T_TITLE));
            ui.label(theme::muted("otherhand found it on this computer and left it as it is."));
            if let Some(p) = &problem {
                ui.add_space(4.0);
                show_plain(ui, p, Tone::Error);
            }
        });
        if again {
            self.retry_setup();
        }
    }

    // ---- home --------------------------------------------------------------------------------

    pub(super) fn ui_devices(&mut self, ui: &mut egui::Ui) {
        let pending = self.pending_steps();
        let pres = self.presence();
        let others: Vec<DeviceRow> = self.rows.iter().filter(|r| !r.is_me).cloned().collect();
        let can_control = self.can_control;
        let owner = self.owner;
        let confirming = self.confirm_remove.clone();
        let mut connect_to: Option<String> = None;
        let mut ask_remove: Option<PublicKey> = None;
        let mut do_remove: Option<PublicKey> = None;
        let mut cancel_remove = false;
        let mut add = false;
        let mut settings = false;
        let mut finish = false;

        action_bar(ui, "devices-actions", |ui| {
            if owner && ui.add(theme::primary("Add a device")).clicked() {
                add = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::plain("Settings")).clicked() {
                    settings = true;
                }
                theme::sliders_icon(ui, 16.0);
            });
        });
        theme::header(ui, |_| {});

        body(ui, |ui| {
            ui.add_space(4.0);
            ui.label(theme::title("Your devices", T_TITLE));
            if let NodeState::Down(p) = &self.node {
                show_plain(ui, p, Tone::Error);
            }
            if let Some(n) = &self.note {
                show_plain(ui, n, Tone::Error);
            }
            if let Some(n) = &self.info {
                theme::notice(ui, Tone::Info, |ui| {
                    ui.label(theme::strong(n.clone()));
                });
            }
            if !pending.is_empty() {
                let n = pending.len();
                let left = if n == 1 { "1 step left".to_string() } else { format!("{n} steps left") };
                theme::notice(ui, Tone::Todo, |ui| {
                    ui.label(theme::strong(format!("{left} to finish setting up this {}", machine_word(self.os))));
                    if ui.add(theme::secondary("Finish setup")).clicked() {
                        finish = true;
                    }
                });
            }

            // This computer, with its own system icon.
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    theme::icon_tile(ui, self.os);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.label(theme::strong(self.my_name.clone()));
                        match &self.node {
                            NodeState::Starting => {
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(theme::small("Getting ready…"));
                                });
                            }
                            NodeState::Up(_) => theme::status(ui, Status::Here, "This computer"),
                            NodeState::Down(_) => theme::status(ui, Status::Problem, "Not ready yet"),
                        }
                    });
                });
            });

            // Every other device refuses this one: say what that may mean.
            if !owner && !others.is_empty() && others.iter().all(|d| pres.get(&d.id).is_some_and(|p| p.refused)) {
                show_plain(
                    ui,
                    &Plain::new("Every other device refuses this one.", "This device was probably removed from your devices. Ask whoever set up the first device. To start over, join again with a new code."),
                    Tone::Error,
                );
            }

            if others.is_empty() {
                ui.add_space(4.0);
                ui.label(theme::muted("No other devices yet."));
                ui.label(theme::small(if owner { "Press Add a device to add one." } else { "They appear here once the first computer adds them." }));
            } else {
                ui.add_space(4.0);
                ui.label(theme::section("Other devices"));
            }
            for d in &others {
                let (status, line) = device_status(pres.get(&d.id));
                theme::card(ui, |ui| {
                    if confirming.as_ref() == Some(&d.id) {
                        ui.label(theme::strong(format!("Remove {}?", d.name)));
                        ui.label(theme::muted("It can no longer connect to your devices. You can add it again later."));
                        ui.horizontal(|ui| {
                            if ui.add(theme::danger("Yes, remove")).clicked() {
                                do_remove = Some(d.id.clone());
                            }
                            if ui.add(theme::plain("Keep it")).clicked() {
                                cancel_remove = true;
                            }
                        });
                        return;
                    }
                    ui.horizontal(|ui| {
                        theme::icon_tile(ui, OsKind::Computer);
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            ui.label(theme::strong(d.name.clone()));
                            theme::status(ui, status, line);
                            if owner && ui.add(egui::Button::new(theme::small("Remove")).frame(false)).clicked() {
                                ask_remove = Some(d.id.clone());
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let recent = self.opened.iter().any(|(n, t)| n == &d.name && t.elapsed() < Duration::from_secs(3));
                            if d.host && can_control {
                                let label = if recent { "Opening…" } else { "Connect" };
                                if ui.add_enabled(!recent, theme::secondary(label)).clicked() {
                                    connect_to = Some(d.name.clone());
                                }
                            }
                        });
                    });
                });
            }
            ui.add_space(6.0);
            ui.label(theme::small(if owner {
                "This is the first computer. It approves new devices and removals, so keep it on when you change your list."
            } else {
                "New devices and removals are approved on the first computer. It needs to be on for that."
            }));
        });

        if add {
            self.open_add();
        }
        if settings {
            self.relay_input = self.relay.clone().unwrap_or_default();
            self.screen = Screen::Settings;
            self.note = None;
            self.info = None;
        }
        if finish {
            self.screen = Screen::Access { first_run: false };
        }
        if let Some(n) = connect_to {
            self.open_viewer(&n);
        }
        if let Some(id) = ask_remove {
            self.confirm_remove = Some(id);
        }
        if cancel_remove {
            self.confirm_remove = None;
        }
        if let Some(id) = do_remove {
            self.confirm_remove = None;
            if let Some(e) = &self.engine {
                match e.remove_member(&id) {
                    Ok(t) => {
                        self.info = Some(t);
                        self.note = None;
                    }
                    Err(e) => self.note = Some(plain::explain(&format!("{e:#}"), plain::Where::Other, None)),
                }
            }
            self.reload();
        }
    }

    // ---- settings ----------------------------------------------------------------------------

    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui) {
        let mut back = false;
        let mut save_relay: Option<Option<String>> = None;
        let mut backup = false;
        let mut restore = false;
        let mut set_unattended: Option<bool> = None;
        action_bar(ui, "settings-actions", |ui| {
            if ui.add(theme::plain("Back")).clicked() {
                back = true;
            }
        });
        theme::header(ui, |_| {});
        let note = self.note.clone();
        let info = self.info.clone();
        body(ui, |ui| {
            ui.add_space(4.0);
            ui.label(theme::title("Settings", T_TITLE));
            ui.add_space(4.0);

            // Everyday choices first.
            if self.me_host {
                ui.label(theme::section("When a device connects"));
                if theme::choice(ui, self.unattended, "Connect straight away", "Your devices can reach this computer even when nobody is here. Only devices you added can connect.") && !self.unattended {
                    set_unattended = Some(true);
                }
                ui.add_space(4.0);
                if theme::choice(ui, !self.unattended, "Ask me first", "A box appears here each time. Nothing happens until someone clicks Allow.") && self.unattended {
                    set_unattended = Some(false);
                }
            }

            ui.add_space(8.0);
            ui.label(theme::section("Your network"));
            theme::card(ui, |ui| {
                ui.label(theme::strong(format!("Network name: {}", self.network_words)));
                ui.label(theme::small("Every device in it shows the same name."));
                ui.add_space(4.0);
                ui.label(theme::muted(format!("{} devices in your network.", self.rows.len())));
                ui.label(theme::small(if self.owner { "This is the first computer. It approves new devices and removals." } else { "The first computer approves new devices and removals." }));
            });

            if let Some(n) = &info {
                ui.add_space(8.0);
                theme::notice(ui, Tone::Info, |ui| {
                    ui.label(theme::strong(n.clone()));
                });
            }
            if let Some(n) = &note {
                ui.add_space(8.0);
                show_plain(ui, n, Tone::Error);
            }

            // Back up (the first computer) or restore (another one): closed until asked for.
            ui.add_space(8.0);
            let title = if self.owner { "Back up your network" } else { "Restore from a backup" };
            egui::CollapsingHeader::new(theme::section(title)).id_salt("settings-backup").default_open(false).show(ui, |ui| {
                theme::card(ui, |ui| {
                    if self.owner {
                        ui.label(theme::small("A password-protected file. Keep it and its password in different places."));
                        ui.add_space(4.0);
                        ui.add(egui::TextEdit::singleline(&mut self.backup_path).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)));
                        ui.add(egui::TextEdit::singleline(&mut self.pass).password(true).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)).hint_text("Password (at least 12 characters)"));
                        ui.add(egui::TextEdit::singleline(&mut self.pass2).password(true).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)).hint_text("Type the password again"));
                        let ok = self.pass.chars().count() >= 12 && self.pass == self.pass2;
                        if ui.add_enabled(ok, theme::secondary("Save the backup")).clicked() {
                            backup = true;
                        }
                        if !ok && !self.pass.is_empty() {
                            ui.label(RichText::new("The password needs at least 12 characters, typed the same twice.").size(T_SMALL).color(theme::SIGNAL_INK));
                        }
                    } else {
                        ui.label(theme::small("Only if the first computer is lost. This computer then approves new devices."));
                        ui.add_space(4.0);
                        ui.add(egui::TextEdit::singleline(&mut self.restore_path).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)));
                        ui.add(egui::TextEdit::singleline(&mut self.restore_pass).password(true).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)).hint_text("Password of the backup"));
                        if ui.add_enabled(!self.restore_pass.is_empty(), theme::secondary("Restore from backup")).clicked() {
                            restore = true;
                        }
                    }
                });
            });

            // The helper server, the log and the technical details: behind Advanced.
            ui.add_space(8.0);
            egui::CollapsingHeader::new(theme::section("Advanced")).id_salt("settings-advanced").default_open(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                theme::card(ui, |ui| {
                    ui.label(theme::strong("Helper server"));
                    ui.label(theme::small("Helps devices in different places find each other. It only passes on encrypted data."));
                    if self.owner {
                        ui.add_space(4.0);
                        ui.add(egui::TextEdit::singleline(&mut self.relay_input).desired_width(ui.available_width()).margin(Margin::symmetric(10, 8)).hint_text("https://helper.example.com"));
                        ui.horizontal(|ui| {
                            if ui.add(theme::secondary("Save")).clicked() {
                                save_relay = Some(Some(self.relay_input.trim().to_string()));
                            }
                            if self.relay.is_some() && ui.add(theme::secondary("Remove")).clicked() {
                                save_relay = Some(None);
                            }
                        });
                        ui.label(theme::small("Your other devices use it after they restart otherhand."));
                    } else {
                        ui.label(theme::muted(match &self.relay {
                            Some(u) => format!("Set to {u} by the first computer."),
                            None => "Not set. The first computer sets it.".to_string(),
                        }));
                    }
                });
                theme::card(ui, |ui| {
                    ui.label(theme::strong("If something goes wrong"));
                    ui.label(theme::small("Send the log file only if someone asks you to."));
                    if let Some(p) = &self.log_path {
                        ui.label(theme::small(format!("Log file: {p}")));
                    }
                });
                if let NodeState::Up(addrs) = &self.node
                    && !addrs.is_empty()
                {
                    egui::CollapsingHeader::new(theme::small("Technical details")).id_salt("settings-technical").default_open(false).show(ui, |ui| {
                        ui.label(theme::small(format!("Listening on {}", addrs.join(", "))));
                    });
                }
            });
        });

        if let Some(v) = set_unattended {
            self.set_unattended(v);
        }
        if let Some(r) = save_relay {
            if let Some(e) = &self.engine {
                let url = r.filter(|u| !u.is_empty());
                match e.set_relay(url.clone()) {
                    Ok(()) => {
                        self.info = Some(match url {
                            Some(u) => format!("Helper server set to {u}."),
                            None => "Helper server removed.".into(),
                        });
                        self.note = None;
                        self.node = NodeState::Starting;
                    }
                    Err(err) => self.note = Some(Plain::new("That address does not work.", "Use the full address, for example https://helper.example.com").with_detail(format!("{err:#}"))),
                }
                self.reload();
            }
        }
        if backup {
            if let Some(e) = &self.engine {
                e.key_backup(PathBuf::from(self.backup_path.trim()), self.pass.clone());
                self.info = Some("Saving the backup…".into());
                self.note = None;
            }
            self.pass.clear();
            self.pass2.clear();
        }
        if restore {
            if let Some(e) = &self.engine {
                e.key_restore(PathBuf::from(self.restore_path.trim()), self.restore_pass.clone());
                self.info = Some("Restoring from the backup…".into());
                self.note = None;
            }
            self.restore_pass.clear();
        }
        if back {
            self.screen = Screen::Devices;
            self.info = None;
            self.reload();
        }
    }
}
