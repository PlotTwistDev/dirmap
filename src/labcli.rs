//! `filescape --lab-report <out.json> [--cpu] [--context N] <model.gguf>…`: the Lab's speed test
//! and file tasks on several models in one go, without the window, for measuring builds side by
//! side (the ultra-low-bit study, for one). Each model is loaded, timed, given the file tasks and
//! unloaded in turn; the results go to `out.json` and a table is printed. Like testing several
//! models in the app, it's Professional (`Feature::ResearchAutomation`).

use crate::evals;
use crate::lab::BenchSettings;
use crate::llm::{Engine, Event, LoadRequest, Message, Request, Role, Sampling};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Debug, Default)]
pub struct ModelReport {
    pub file: PathBuf,
    pub size: u64,
    pub context: u32,
    pub on_graphics_chip: bool,
    pub load_seconds: f32,
    pub read_per_sec: f32,
    pub write_per_sec: f32,
    pub first_token_sec: f32,
    /// The most memory the copy testing it used, sampled as it ran: each model is tested in a
    /// fresh copy, so this is the model and a small app. Memory-mapped weights may not all count
    /// (on a Mac, the footprint leaves out file pages the system can drop).
    pub peak_memory: u64,
    /// Memory in use before the model loaded, to subtract.
    pub memory_before: u64,
    /// Per task group: (passed, of).
    pub tasks: Vec<(String, u32, u32)>,
    pub tasks_seconds: f32,
    /// How each task went, with the start of the answer, to see why one was missed.
    #[serde(default)]
    pub answers: Vec<evals::Outcome>,
    /// Why it stopped early, if it did.
    pub problem: Option<String>,
}

/// What `--lab-report` was asked.
pub struct Args {
    pub out: PathBuf,
    pub cpu: bool,
    pub context: u32,
    pub models: Vec<PathBuf>,
    /// This copy was started by another to test one model.
    pub child: bool,
}

pub fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let out = it.next().map(PathBuf::from).ok_or("--lab-report needs a file to write the results to")?;
    let mut a = Args { out, cpu: false, context: 4096, models: Vec::new(), child: false };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--cpu" => a.cpu = true,
            "--one" => a.child = true,
            "--context" => a.context = it.next().and_then(|n| n.parse().ok()).ok_or("--context needs a number of tokens")?,
            _ => a.models.push(PathBuf::from(x)),
        }
    }
    if a.models.is_empty() {
        return Err("--lab-report needs at least one .gguf file".into());
    }
    Ok(a)
}

pub fn run(a: &Args) -> Vec<ModelReport> {
    let set = evals::tasks();
    // A copy started for one model: test it and write its report.
    if a.child {
        let out: Vec<ModelReport> = a.models.iter().map(|p| one(p, a, &set)).collect();
        if let Ok(j) = serde_json::to_string(&out) {
            let _ = std::fs::write(&a.out, j);
        }
        return out;
    }
    let mut out = Vec::new();
    for path in &a.models {
        eprintln!("{}", path.display());
        // Each model in a copy of its own, so its memory starts from nothing and a crash only
        // loses that model.
        let r = in_child(path, a).unwrap_or_else(|why| ModelReport { file: path.clone(), problem: Some(why), ..Default::default() });
        if let Some(p) = &r.problem {
            eprintln!("  stopped: {p}");
        }
        out.push(r);
        // Results so far, in case a later model crashes the run.
        if let Ok(j) = serde_json::to_string_pretty(&out) {
            let _ = std::fs::write(&a.out, j);
        }
    }
    println!("{}", table(&out));
    out
}

fn in_child(path: &PathBuf, a: &Args) -> Result<ModelReport, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let tmp = std::env::temp_dir().join(format!("filescape-lab-{}-{}.json", std::process::id(), Instant::now().elapsed().as_nanos()));
    let mut c = std::process::Command::new(exe);
    c.arg("--lab-report").arg(&tmp).arg("--one").arg("--context").arg(a.context.to_string());
    if a.cpu {
        c.arg("--cpu");
    }
    let status = c.arg(path).status().map_err(|e| format!("couldn't start a copy to test it: {e}"))?;
    let read = std::fs::read(&tmp).ok().and_then(|b| serde_json::from_slice::<Vec<ModelReport>>(&b).ok());
    let _ = std::fs::remove_file(&tmp);
    match read.and_then(|v| v.into_iter().next()) {
        Some(r) => Ok(r),
        None => Err(format!("the copy testing it stopped ({status})")),
    }
}

/// Waits for the next event, keeping the highest memory seen. None after `limit`.
fn next(e: &Engine, peak: &mut u64, limit: Duration) -> Option<Event> {
    let start = Instant::now();
    loop {
        if let Some(m) = crate::fit::process_memory() {
            *peak = (*peak).max(m);
        }
        match e.rx.recv_timeout(Duration::from_millis(250)) {
            Ok(ev) => return Some(ev),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) if start.elapsed() < limit => continue,
            Err(_) => return None,
        }
    }
}

fn one(path: &PathBuf, a: &Args, set: &evals::Set) -> ModelReport {
    let gpu = !a.cpu && crate::fit::filescape_gpu();
    let mut r = ModelReport {
        file: path.clone(),
        size: std::fs::metadata(path).map_or(0, |m| m.len()),
        context: a.context,
        on_graphics_chip: gpu,
        memory_before: crate::fit::process_memory().unwrap_or(0),
        ..Default::default()
    };
    let e = Engine::start();
    let mut peak = 0u64;
    e.send(Request::Load(LoadRequest { path: path.clone(), context: a.context, gpu_layers: if gpu { u32::MAX } else { 0 }, projector: None }));
    loop {
        match next(&e, &mut peak, Duration::from_secs(600)) {
            Some(Event::Loaded { seconds, context, .. }) => {
                r.load_seconds = seconds;
                r.context = context;
                break;
            }
            Some(Event::Error(err)) => {
                r.problem = Some(format!("didn't load: {err}"));
                return r;
            }
            Some(_) => {}
            None => {
                r.problem = Some("didn't load within 10 minutes".into());
                return r;
            }
        }
    }
    e.send(Request::Bench(BenchSettings::default()));
    loop {
        match next(&e, &mut peak, Duration::from_secs(900)) {
            Some(Event::Benched { read_speed, write_speed, first_token, .. }) => {
                r.read_per_sec = read_speed;
                r.write_per_sec = write_speed;
                r.first_token_sec = first_token;
                break;
            }
            Some(Event::Error(err)) => {
                r.problem = Some(format!("speed test failed: {err}"));
                break;
            }
            Some(_) => {}
            None => {
                r.problem = Some("speed test took over 15 minutes".into());
                break;
            }
        }
    }
    let started = Instant::now();
    let mut outcomes = Vec::new();
    let mut failures = 0;
    for item in &set.items {
        e.send(Request::Ask {
            conversation: vec![Message { role: Role::User, text: item.prompt.clone() }],
            sampling: Sampling { temperature: 0.0, max_tokens: set.max_tokens.unwrap_or(300), quick: true },
            pictures: Vec::new(),
        });
        let mut answer = String::new();
        let o = loop {
            match next(&e, &mut peak, Duration::from_secs(600)) {
                Some(Event::Text(t)) => answer.push_str(&t),
                Some(Event::Done(_)) => break evals::judge(set, item, &answer),
                Some(Event::Error(err)) => {
                    eprintln!("  {}: {err}", item.id);
                    failures += 1;
                    break evals::Outcome { item: item.id.clone(), passed: false, refused: false, excerpt: format!("Not answered: {err}") };
                }
                Some(_) => {}
                None => {
                    failures += 1;
                    break evals::Outcome { item: item.id.clone(), passed: false, refused: false, excerpt: "Not answered within 10 minutes".into() };
                }
            }
        };
        if !o.excerpt.starts_with("Not answered") {
            failures = 0;
        }
        outcomes.push(o);
        // Three in a row: the model or how it's run is the problem, not one prompt.
        if failures >= 3 {
            r.problem = Some("three tasks in a row failed to run".into());
            break;
        }
    }
    r.tasks_seconds = started.elapsed().as_secs_f32();
    r.tasks = evals::scores(set, &outcomes).into_iter().map(|(g, s)| (g, s.passed, s.total)).collect();
    r.answers = outcomes;
    r.peak_memory = peak;
    e.send(Request::Unload);
    let _ = next(&e, &mut peak, Duration::from_secs(30));
    r
}

/// A Markdown table of the reports.
pub fn table(rs: &[ModelReport]) -> String {
    let mut s = String::from("| Model | Size | Load s | Read tok/s | Write tok/s | First token s | Peak memory | Tasks |\n|---|---|---|---|---|---|---|---|\n");
    for r in rs {
        let (p, n) = r.tasks.iter().fold((0, 0), |(p, n), t| (p + t.1, n + t.2));
        let groups: Vec<String> = r.tasks.iter().map(|(g, p, n)| format!("{g} {p}/{n}")).collect();
        s.push_str(&format!(
            "| {} | {} | {:.1} | {:.0} | {:.1} | {:.2} | {} | {p}/{n} ({}){} |\n",
            r.file.file_name().map_or_else(String::new, |f| f.to_string_lossy().into_owned()),
            crate::scan::human(r.size),
            r.load_seconds,
            r.read_per_sec,
            r.write_per_sec,
            r.first_token_sec,
            crate::scan::human(r.peak_memory),
            groups.join(", "),
            r.problem.as_ref().map_or(String::new(), |p| format!(" · {p}")),
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments() {
        let a = parse(["out.json", "--cpu", "--context", "2048", "a.gguf", "b.gguf"].into_iter().map(String::from)).unwrap();
        assert!(a.cpu && !a.child);
        assert!(parse(["o.json", "--one", "a.gguf"].into_iter().map(String::from)).unwrap().child);
        assert_eq!(a.context, 2048);
        assert_eq!(a.models.len(), 2);
        assert!(parse(["out.json"].into_iter().map(String::from)).is_err());
        assert!(parse(std::iter::empty()).is_err());
    }
}
