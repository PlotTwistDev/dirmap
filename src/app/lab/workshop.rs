//! The Lab's Workshop page (experimental, shown when Settings › Files › Ask AI › Show the Model
//! Workshop is on): every way of making a changed copy of the loaded model, in one list. Each
//! operation makes a separate file and writes its history beside it (`crate::workshop`); the
//! original is never changed. Operations not built yet are listed, greyed, so the page shows
//! where it's going. Jobs a crash or forced quit left behind are listed here to clean up.

use super::*;
use crate::workshop::{self, Job};
use std::path::PathBuf;

#[derive(Default)]
pub(in crate::app) struct WorkshopPage {
    /// Interrupted jobs, read now and then rather than every frame: (when read, jobs).
    interrupted: Option<(std::time::Instant, Vec<Job>)>,
    /// What came of the last Discard or Start again.
    note: Option<(Tone, String)>,
}

/// What a row does when pressed.
#[derive(Clone, Copy, PartialEq)]
enum Go {
    Shrink,
    Behaviour,
    Tensors,
    History,
}

struct Op {
    title: &'static str,
    about: &'static str,
    /// None while it isn't built.
    go: Option<(Go, &'static str)>,
    /// "Free", "Professional" or "Experimental", shown as a badge.
    badge: Option<(&'static str, Tone)>,
}

const OPS: &[Op] = &[
    Op {
        title: "Behaviour analysis",
        about: "How often it helps with ordinary requests that sound sensitive, whether it still declines what it should, and whether it can still reason. Run it before and after any change.",
        go: Some((Go::Behaviour, "Open Behaviour")),
        badge: Some(("Free", Tone::Success)),
    },
    Op {
        title: "Weight inspection",
        about: "Every tensor's shape, precision and size, and the numbers inside it.",
        go: Some((Go::Tensors, "Open tensors")),
        badge: Some(("Free", Tone::Success)),
    },
    Op {
        title: "Modification history",
        about: "Where the model came from and every change Filescape made to it, on its page.",
        go: Some((Go::History, "Open history")),
        badge: Some(("Free", Tone::Success)),
    },
    Op {
        title: "Quantisation",
        about: "A smaller copy with less precise weights: it loads faster and needs less memory, and writes slightly worse.",
        go: Some((Go::Shrink, "Make a smaller copy…")),
        badge: Some(("Professional", Tone::Accent)),
    },
    Op { title: "LoRA adapters", about: "Apply an adapter to make a standalone model, or load one alongside it to try.", go: None, badge: None },
    Op { title: "Merging", about: "Blend two models of the same shape into one.", go: None, badge: None },
    Op { title: "Conversion", about: "Turn a Safetensors model into a GGUF file Filescape can run.", go: None, badge: None },
    Op { title: "Layer pruning", about: "Remove the layers that change its answers least, for a smaller, faster model.", go: None, badge: None },
    Op {
        title: "Targeted false-refusal reduction",
        about: "Fewer refusals of legitimate requests, checked so that it still declines what it should. It never removes safety behaviour wholesale.",
        go: None,
        badge: None,
    },
];

impl App {
    pub(super) fn lab_workshop(&mut self, ui: &mut egui::Ui, name: Option<String>) {
        let t = kit::tokens(ui);
        ui.horizontal(|ui| {
            ui.weak("Make changed copies of a model. Each one is a separate file with its history beside it.");
            kit::badge(ui, "Experimental", Tone::Warn).on_hover_text("The Workshop is new. Check every copy it makes before relying on it.");
        });
        ui.add_space(6.0);
        let path: Option<PathBuf> = self.ask.loaded.as_ref().map(|(p, _, _)| p.clone());
        let mut go = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(820.0);
            if name.is_none() {
                kit::callout(ui, Tone::Neutral, "Pick a model on the left and press Load to work on it.");
                ui.add_space(6.0);
            }
            kit::card_frame(&t).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for (i, op) in OPS.iter().enumerate() {
                    if i > 0 {
                        kit::divider(ui);
                    }
                    let ready = op.go.is_some();
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_max_width(560.0);
                            ui.horizontal(|ui| {
                                let title = egui::RichText::new(op.title).size(14.0).color(if ready { t.strong } else { t.weak });
                                ui.label(title);
                                if let Some((b, tone)) = op.badge {
                                    kit::badge(ui, b, tone);
                                }
                            });
                            ui.label(egui::RichText::new(op.about).size(12.5).color(t.weak));
                        });
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| match op.go {
                            Some((g, label)) => {
                                if ui.add_enabled(path.is_some(), egui::Button::new(label)).clicked() {
                                    go = Some(g);
                                }
                            }
                            None => {
                                ui.label(egui::RichText::new("Not available yet").size(12.0).color(t.weak));
                            }
                        });
                    });
                }
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
                crate::kit::icons::paint(ui.painter(), r, crate::kit::icons::Icon::Shield, t.success);
                ui.label(egui::RichText::new("Original model preserved. All modifications create a separate checkpoint.").size(12.5));
            });
            ui.add_space(10.0);
            self.workshop_interrupted(ui);
        });
        let Some(path) = path else { return };
        match go {
            Some(Go::Behaviour) => self.ask.lab_state.page = Page::Behaviour,
            Some(Go::Shrink) => {
                match self.models.list.as_ref().and_then(|l| l.iter().find(|m| m.files.iter().any(|f| f.path == path))).cloned() {
                    Some(m) => self.ask_shrink(&m),
                    None => self.ask.lab_state.workshop.note = Some((Tone::Neutral, "This model isn't in the AI Models list, so it can't be shrunk from here.".into())),
                }
            }
            Some(g @ (Go::Tensors | Go::History)) => {
                if !self.open_model_page(&path, g == Go::Tensors) {
                    self.ask.lab_state.workshop.note = Some((Tone::Neutral, "This model isn't in the AI Models list, so its page can't be opened.".into()));
                }
            }
            None => {}
        }
    }

    /// Jobs a crash or forced quit left behind, with what they left on disk.
    fn workshop_interrupted(&mut self, ui: &mut egui::Ui) {
        let Some(dir) = workshop::jobs_dir() else { return };
        let mine: Vec<String> = self.shrink_job().into_iter().collect();
        let w = &mut self.ask.lab_state.workshop;
        let stale = w.interrupted.as_ref().is_none_or(|(when, _)| when.elapsed() > std::time::Duration::from_secs(3));
        if stale {
            w.interrupted = Some((std::time::Instant::now(), workshop::interrupted(&dir, &mine)));
        }
        if let Some((tone, note)) = &w.note {
            kit::callout(ui, *tone, note.clone());
            ui.add_space(6.0);
        }
        let jobs = w.interrupted.as_ref().map(|(_, j)| j.clone()).unwrap_or_default();
        if jobs.is_empty() {
            return;
        }
        ui.label(egui::RichText::new("INTERRUPTED").size(11.0).color(kit::tokens(ui).weak));
        ui.weak("These stopped without finishing, probably because Filescape quit or the computer restarted. Their originals are untouched; discarding removes only the unfinished file each left behind.");
        ui.add_space(4.0);
        let mut discard = None;
        let mut again = None;
        for j in &jobs {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let what = if j.operation == "quantise" { "Shrinking".to_string() } else { crate::lineage::operation_label(&j.operation).to_string() };
                    let size = j.settings.get("Size").map(|s| format!(" to {s}")).unwrap_or_default();
                    ui.strong(format!("{what} {}{size}", j.source_name));
                    let left = j.temp_bytes();
                    let when = chrono::DateTime::from_timestamp(j.started, 0).map(|t| t.with_timezone(&chrono::Local).format("%-d %b %Y, %H:%M").to_string()).unwrap_or_default();
                    ui.weak(format!("Started {when}. {}", if left > 0 { format!("Left {} on disk.", scan::human(left)) } else { "Left nothing on disk.".into() }));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Discard").on_hover_text("Remove the unfinished file and forget this job").clicked() {
                        discard = Some(j.clone());
                    }
                    if j.operation == "quantise" && ui.button("Start again…").clicked() {
                        again = Some(j.clone());
                    }
                });
            });
        }
        if let Some(j) = discard {
            let problems = j.discard(&dir);
            let w = &mut self.ask.lab_state.workshop;
            w.interrupted = None;
            w.note = Some(if problems.is_empty() { (Tone::Success, "Discarded.".into()) } else { (Tone::Warn, format!("Some files couldn't be removed: {}", problems.join("; "))) });
        }
        if let Some(j) = again {
            // The old job's unfinished file goes first, so the new run starts clean.
            let _ = j.discard(&dir);
            self.ask.lab_state.workshop.interrupted = None;
            if !self.shrink_again(&j) {
                self.ask.lab_state.workshop.note = Some((Tone::Neutral, format!("{} isn't in the AI Models list any more, so it can't be started again. Its unfinished file was removed.", j.source_name)));
            }
        }
    }
}
