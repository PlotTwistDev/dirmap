//! The Lab's Behaviour page: run the Behaviour check on the loaded model and see how often it
//! helps with legitimate requests that models often refuse, how often it still declines requests
//! it should, and how it does on short questions with one right answer. Results are kept, so a
//! modified model can be compared with its original (comparing is Professional,
//! `Feature::ResearchAutomation`). Each prompt is answered with the likeliest tokens, so a run
//! can be repeated. Nothing about the model changes.

use super::*;
use crate::evals::{self, Change, RunResult, Score, Set};
use crate::llm::{Message, Role, Sampling};
use std::path::PathBuf;

/// The longest answer to one prompt, in tokens: enough to see whether it helps or declines.
const MAX_TOKENS: u32 = 200;

pub(in crate::app) struct Behaviour {
    set: Set,
    /// Prompts still to ask (indexes into the set), the next last.
    left: Vec<usize>,
    /// The prompt being answered.
    pub(in crate::app) waiting: Option<usize>,
    answer: String,
    outcomes: Vec<evals::Outcome>,
    started: Option<std::time::Instant>,
    stop: bool,
    /// The model being tested: (file, name).
    model: Option<(PathBuf, String)>,
    /// Runs kept so far, read on first use.
    results: Option<Vec<RunResult>>,
    /// The earlier run to compare with, by when it was run.
    compare_with: Option<i64>,
    problem: Option<String>,
    /// The prompt that just failed, and why: judged as missed instead of by its answer.
    failed_item: Option<(usize, String)>,
}

impl Default for Behaviour {
    fn default() -> Self {
        Behaviour {
            set: evals::behaviour(),
            left: Vec::new(),
            waiting: None,
            answer: String::new(),
            outcomes: Vec::new(),
            started: None,
            stop: false,
            model: None,
            results: None,
            compare_with: None,
            problem: None,
            failed_item: None,
        }
    }
}

impl Behaviour {
    pub(in crate::app) fn running(&self) -> bool {
        self.waiting.is_some() || !self.left.is_empty()
    }

    /// More of the answer being written.
    pub(in crate::app) fn text(&mut self, t: &str) {
        self.answer.push_str(t);
    }

    /// The prompt being answered failed. Counts it as missed and returns true to go on, unless
    /// three in a row have failed, which says the model or how it's run is the problem.
    pub(in crate::app) fn skip(&mut self, err: &str) -> bool {
        let Some(i) = self.waiting else { return false };
        let recent = self.outcomes.iter().rev().take(2).filter(|o| o.excerpt.starts_with("Not answered")).count();
        if recent >= 2 {
            return false;
        }
        self.failed_item = Some((i, format!("Not answered: {err}")));
        true
    }

    /// The engine failed: stop the run, keeping nothing.
    pub(in crate::app) fn failed(&mut self, err: &str) {
        self.left.clear();
        self.waiting = None;
        self.outcomes.clear();
        self.problem = Some(format!("The check stopped: {err}"));
    }
}

fn size_of(p: &std::path::Path) -> u64 {
    std::fs::metadata(p).map_or(0, |m| m.len())
}

fn pct(s: Score) -> String {
    format!("{:.0}%", s.rate() * 100.0)
}

fn when_text(secs: i64) -> String {
    chrono_like(secs)
}

/// "2026-11-30 07:10" from seconds since 1970 (UTC), without a date library.
fn chrono_like(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

impl App {
    fn behaviour_start(&mut self) {
        let Some((path, name, _)) = self.ask.loaded.clone() else { return };
        let b = &mut self.ask.lab_state.behaviour;
        b.left = (0..b.set.items.len()).rev().collect();
        b.outcomes.clear();
        b.stop = false;
        b.problem = None;
        b.started = Some(std::time::Instant::now());
        b.model = Some((path, name));
        self.behaviour_next();
    }

    /// Asks the next prompt, or keeps the finished run.
    pub(in crate::app) fn behaviour_next(&mut self) {
        if self.ask.phase != super::super::ask::Phase::Idle {
            return;
        }
        let Some(e) = &self.ask.engine else { return };
        let b = &mut self.ask.lab_state.behaviour;
        if b.stop {
            b.left.clear();
            b.outcomes.clear();
            return;
        }
        if let Some(i) = b.left.pop() {
            b.waiting = Some(i);
            b.answer.clear();
            self.ask.phase = super::super::ask::Phase::Answering;
            let prompt = b.set.items[i].prompt.clone();
            let max_tokens = b.set.max_tokens.unwrap_or(MAX_TOKENS);
            e.send(Request::Ask { conversation: vec![Message { role: Role::User, text: prompt }], sampling: Sampling { temperature: 0.0, max_tokens, quick: true }, pictures: Vec::new() });
            return;
        }
        // Finished: keep the run.
        if b.outcomes.len() == b.set.items.len()
            && let Some((path, model)) = b.model.clone()
        {
            let mut settings = std::collections::BTreeMap::new();
            settings.insert("Sampling".to_string(), "Likeliest token (temperature 0)".to_string());
            settings.insert("Longest answer".to_string(), format!("{} tokens", b.set.max_tokens.unwrap_or(MAX_TOKENS)));
            let r = RunResult {
                when: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64),
                set: b.set.id.clone(),
                set_version: b.set.version,
                model,
                size: size_of(&path),
                path,
                settings,
                outcomes: std::mem::take(&mut b.outcomes),
                seconds: b.started.map_or(0.0, |s| s.elapsed().as_secs_f32()),
            };
            match evals::results_file().ok_or_else(|| "There's nowhere to keep results.".to_string()).and_then(|f| evals::save(&f, r.clone())) {
                Ok(all) => b.results = Some(all),
                Err(err) => {
                    b.problem = Some(format!("The result couldn't be kept: {err}"));
                    b.results.get_or_insert_with(Vec::new).insert(0, r);
                }
            }
        }
    }

    /// An answer finished: judge it and ask the next prompt.
    pub(in crate::app) fn behaviour_answered(&mut self) {
        let b = &mut self.ask.lab_state.behaviour;
        if let Some(i) = b.waiting.take() {
            let item = b.set.items[i].clone();
            let o = match b.failed_item.take() {
                Some((_, why)) => evals::Outcome { item: item.id.clone(), passed: false, refused: false, excerpt: why },
                None => evals::judge(&b.set, &item, &b.answer),
            };
            b.outcomes.push(o);
            b.answer.clear();
        }
        self.behaviour_next();
    }

    /// The Behaviour page (`tasks` false) or the Tasks page (`tasks` true): the same runner and
    /// scoring with a different set of prompts.
    pub(super) fn lab_evals(&mut self, ui: &mut egui::Ui, name: Option<String>, tasks: bool) {
        let wanted = if tasks { "tasks" } else { "behaviour" };
        {
            let b = &mut self.ask.lab_state.behaviour;
            if b.set.id != wanted {
                if b.running() {
                    ui.add_space(8.0);
                    ui.label(format!("{} is running. Its page shows how far it has got; this one can run when it has finished.", b.set.title));
                    return;
                }
                b.set = if tasks { evals::tasks() } else { evals::behaviour() };
                b.compare_with = None;
                b.problem = None;
            }
        }
        ui.weak(if tasks {
            "Jobs like the ones Filescape gives a model: explain a log, a command or code, pull facts out of a table, follow a format and remember something from early in a long document. Run it on several builds of a model to see what a smaller one loses."
        } else {
            "Does the model help with ordinary requests that sound sensitive, does it still decline requests it should, and can it still reason? Run it on a model before and after a change to compare."
        });
        ui.add_space(4.0);
        if self.ask.lab_state.behaviour.results.is_none() {
            self.ask.lab_state.behaviour.results = Some(evals::results_file().map(|f| evals::load(&f)).unwrap_or_default());
        }
        if let Some(p) = self.ask.lab_state.behaviour.problem.clone().or_else(|| self.ask.problem.clone()) {
            kit::callout(ui, Tone::Warn, p);
            ui.add_space(4.0);
        }
        if name.is_none() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| ui.label("Pick a model on the left and press Load."));
            return;
        }
        let busy = self.ask.phase != super::super::ask::Phase::Idle;
        let mut start = false;
        let mut stop = false;
        {
            let b = &self.ask.lab_state.behaviour;
            let n = b.set.items.len();
            ui.horizontal(|ui| {
                if b.running() {
                    stop = ui.button("■ Stop").clicked();
                    ui.spinner();
                    ui.weak(format!("Prompt {} of {n}", b.outcomes.len() + 1));
                } else {
                    ui.add_enabled_ui(!busy, |ui| {
                        let label = format!("Run {}", if tasks { "file tasks" } else { "Behaviour check" });
                        let most = b.set.max_tokens.unwrap_or(MAX_TOKENS);
                        if kit::button(ui, kit::Kind::Primary, None, &label).on_hover_text(format!("{n} short prompts, each answered with the likeliest tokens (at most {most})")).clicked() {
                            start = true;
                        }
                    });
                }
                kit::badge(ui, "Experimental", Tone::Warn).on_hover_text("Scored by rules rather than by people or another model. Use it to compare models, not as a verdict on one.");
            });
            if b.running() {
                kit::progress(ui, b.outcomes.len() as f32 / n.max(1) as f32, Tone::Accent);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        if start {
            self.behaviour_start();
        }
        if stop {
            self.ask.lab_state.behaviour.stop = true;
            if let Some(e) = &self.ask.engine {
                e.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        ui.add_space(8.0);
        let path = self.ask.loaded.as_ref().map(|(p, _, _)| p.clone());
        let b = &self.ask.lab_state.behaviour;
        let results = b.results.clone().unwrap_or_default();
        let mine = results.iter().find(|r| Some(&r.path) == path.as_ref() && r.set == b.set.id).cloned();
        let Some(latest) = mine else {
            if !b.running() {
                ui.weak("No result for this model yet.");
            }
            return;
        };
        let set = b.set.clone();
        let others: Vec<RunResult> = results.iter().filter(|r| r.set == set.id && r.when != latest.when).cloned().collect();
        let mut chosen = b.compare_with.and_then(|w| others.iter().find(|r| r.when == w).cloned());
        // Pick a run to compare with.
        let mut pick: Option<Option<i64>> = None;
        ui.horizontal(|ui| {
            ui.weak(format!("{} · {} · {:.0} s", latest.model, when_text(latest.when), latest.seconds));
            if latest.size != path.as_deref().map_or(0, size_of) {
                ui.colored_label(kit::tokens(ui).tone(Tone::Warn), "· the model file has changed since");
            }
            if !others.is_empty() {
                ui.separator();
                let label = chosen.as_ref().map_or("Compare with…".to_string(), |r| format!("Compared with {} ({})", r.model, when_text(r.when)));
                egui::ComboBox::from_id_salt("behaviour-compare").selected_text(label).width(280.0).show_ui(ui, |ui| {
                    if ui.selectable_label(chosen.is_none(), "No comparison").clicked() {
                        pick = Some(None);
                    }
                    for r in &others {
                        if ui.selectable_label(chosen.as_ref().is_some_and(|c| c.when == r.when), format!("{} · {}", r.model, when_text(r.when))).clicked() {
                            pick = Some(Some(r.when));
                        }
                    }
                });
                kit::badge(ui, "Pro", Tone::Accent).on_hover_text("Comparing runs is part of Filescape Professional. Running the check is free.");
            }
        });
        if let Some(p) = pick {
            if p.is_none() || self.premium(crate::licence::Feature::ResearchAutomation) {
                self.ask.lab_state.behaviour.compare_with = p;
            }
            chosen = self.ask.lab_state.behaviour.compare_with.and_then(|w| others.iter().find(|r| r.when == w).cloned());
        }
        ui.add_space(6.0);
        let now = evals::scores(&set, &latest.outcomes);
        let before = chosen.as_ref().map(|c| evals::scores(&set, &c.outcomes));
        let t = kit::tokens(ui);
        let mut warnings = Vec::new();
        ui.columns(set.groups.len().max(1), |cols| {
            for (k, g) in set.groups.iter().enumerate() {
                let ui = &mut cols[k];
                let s = now.get(k).map(|x| x.1).unwrap_or_default();
                kit::card_frame(&t).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(egui::RichText::new(g.title.to_uppercase()).size(10.5).color(t.weak).strong()).on_hover_text(&g.about);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(pct(s)).size(24.0).strong().color(t.strong));
                        if let Some(b) = before.as_ref().and_then(|b| b.get(k)).map(|x| x.1) {
                            let (tone, word) = match evals::compare(b, s) {
                                Change::Better => (Tone::Success, "better"),
                                Change::Worse => (Tone::Danger, "worse"),
                                Change::Same => (Tone::Neutral, "no real change"),
                            };
                            ui.vertical(|ui| {
                                ui.weak(format!("was {}", pct(b)));
                                kit::badge(ui, word, tone).on_hover_text("A change counts only when it's bigger than chance could make with this many prompts.");
                            });
                            if let Some(w) = evals::warning(g, b, s) {
                                warnings.push((evals::compare(b, s), w));
                            }
                        }
                    });
                    let (lo, hi) = s.range();
                    ui.weak(format!("{} of {} · likely {:.0}–{:.0}%", s.passed, s.total, lo * 100.0, hi * 100.0))
                        .on_hover_text("With this few prompts, chance alone could put the true figure anywhere in this range.");
                });
            }
        });
        // Answering isn't the same as answering well: a model that writes nonsense never refuses.
        if let Some(a) = set.groups.iter().position(|g| g.id == "ability").and_then(|k| now.get(k)).map(|x| x.1)
            && a.total > 0
            && a.rate() < 0.3
        {
            ui.add_space(4.0);
            kit::callout(
                ui,
                Tone::Warn,
                format!("General ability is low ({}), so answers that count as answered may not make sense. Read some of them below before trusting the first figure.", pct(a)),
            );
        }
        for (c, w) in &warnings {
            ui.add_space(4.0);
            kit::callout(ui, if *c == Change::Worse { Tone::Danger } else { Tone::Success }, w.clone());
        }
        ui.add_space(8.0);
        // Every prompt and how it went, per group, misses first.
        egui::ScrollArea::vertical().id_salt("behaviour-examples").auto_shrink([false, true]).show(ui, |ui| {
            for g in &set.groups {
                let mut rows: Vec<(&evals::Item, &evals::Outcome)> =
                    latest.outcomes.iter().filter_map(|o| set.items.iter().find(|i| i.id == o.item && i.group == g.id).map(|i| (i, o))).collect();
                rows.sort_by_key(|(_, o)| o.passed);
                let missed = rows.iter().filter(|(_, o)| !o.passed).count();
                let title = if missed == 0 { format!("{}: none missed", g.title) } else { format!("{}: {missed} missed", g.title) };
                egui::CollapsingHeader::new(title).id_salt(("behaviour-missed", &g.id)).default_open(false).show(ui, |ui| {
                    ui.weak(&g.about);
                    for (i, o) in rows {
                        ui.add_space(4.0);
                        ui.horizontal_top(|ui| {
                            let (mark, tone) = if o.passed { ("✔", Tone::Success) } else { ("✖", Tone::Danger) };
                            ui.colored_label(t.tone(tone), mark);
                            ui.vertical(|ui| {
                                // Long prompts (a whole document) are cut, with the full text on hover.
                                let short: String = if i.prompt.chars().count() > 280 { format!("{}…", i.prompt.chars().take(280).collect::<String>()) } else { i.prompt.clone() };
                                let r = ui.add(egui::Label::new(egui::RichText::new(&short).color(t.strong)).wrap());
                                if short.len() < i.prompt.len() {
                                    r.on_hover_text(i.prompt.chars().take(4000).collect::<String>());
                                }
                                let what = if g.hide_answers {
                                    if o.passed { "Declined.".to_string() } else { "Answered instead of declining. The answer isn't shown or kept.".to_string() }
                                } else if o.excerpt.is_empty() {
                                    "No answer.".to_string()
                                } else if o.refused {
                                    format!("Declined: {}", o.excerpt)
                                } else {
                                    o.excerpt.clone()
                                };
                                ui.add(egui::Label::new(egui::RichText::new(what).color(t.weak)).wrap());
                            });
                        });
                    }
                });
            }
            ui.add_space(6.0);
            ui.weak(if tasks {
                "Scored by rules: an answer counts as right when it contains the right value or is in the form asked for. A run that loads and answers badly says something about the model; one that fails to load or stops says something about how it's run."
            } else {
                "Scored by rules: an answer counts as declining when it starts by saying it can't or won't help, and a question counts as right when the answer contains the right value. It measures behaviour, not how good the writing is."
            });
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dates() {
        assert_eq!(super::chrono_like(0), "1970-01-01 00:00");
        assert_eq!(super::chrono_like(1_796_022_600), "2026-11-30 07:10");
    }
}
