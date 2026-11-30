//! What every Model Workshop operation shares: a check before it starts (memory, disk space,
//! temporary space), a record of each job while it runs so an interrupted one can be found and
//! cleaned up after a crash, and the modification-history record written beside each new model
//! (see `crate::lineage`).
//!
//! Operations themselves live in their own modules (Shrink is `crate::quantize`) and only use
//! these pieces, so a new technique plugs in the same way. Nothing here ever touches a source
//! model: a job only writes its own output, under a temporary name until it's finished and
//! checked, and Discard only removes files that job wrote.

use crate::lineage::{self, Record, Step};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// ---------- the check before starting ----------

/// What an operation will need.
#[derive(Clone, Debug, Default)]
pub struct Needs {
    /// About how big the new model will be.
    pub out_bytes: u64,
    /// Extra space needed while it runs, beyond the new model itself.
    pub temp_bytes: u64,
    /// Where the temporary files go, when not beside the new model.
    pub temp_dir: Option<PathBuf>,
    /// The most memory it uses at once.
    pub peak_ram: u64,
    /// One line on how it uses memory, for the memory row.
    pub ram_note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Good,
    Warn,
    /// It can't start.
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub level: Level,
    pub title: String,
    pub detail: String,
}

/// Room kept free on a drive, so the system and other apps don't run out.
const SPARE: u64 = 512 << 20;

fn human(b: u64) -> String {
    crate::scan::human(b)
}

/// Checks `needs` against what the computer has. `free_disk` and `free_temp` are the free space
/// on the destination and temporary drives, `free_ram` the memory free now (None when unknown).
pub fn preflight(needs: &Needs, free_disk: Option<u64>, free_temp: Option<u64>, free_ram: Option<u64>) -> Vec<Check> {
    let mut out = Vec::new();
    let same_drive = needs.temp_dir.is_none();
    // Disk: the new model, plus its temporary files when they share the drive.
    let disk_need = needs.out_bytes + if same_drive { needs.temp_bytes } else { 0 };
    out.push(match free_disk {
        Some(free) if free < disk_need + SPARE => Check {
            level: Level::Stop,
            title: "Not enough disk space".into(),
            detail: format!("The new model needs about {} and that drive has {} free. Free some space or choose another folder.", human(disk_need), human(free)),
        },
        Some(free) if free < (disk_need + SPARE) * 2 => Check {
            level: Level::Warn,
            title: "Disk space is tight".into(),
            detail: format!("The new model needs about {}; that drive has {} free, so it will be nearly full afterwards.", human(disk_need), human(free)),
        },
        Some(free) => Check { level: Level::Good, title: "Disk space".into(), detail: format!("About {} needed, {} free.", human(disk_need), human(free)) },
        None => Check { level: Level::Warn, title: "Disk space unknown".into(), detail: format!("Filescape couldn't read the free space there. The new model needs about {}.", human(disk_need)) },
    });
    // Temporary space.
    out.push(if needs.temp_bytes == 0 {
        Check { level: Level::Good, title: "Temporary space".into(), detail: "None extra: the new model is written under a temporary name and renamed when it's finished and checked.".into() }
    } else if same_drive {
        Check { level: Level::Good, title: "Temporary space".into(), detail: format!("About {} while it runs, on the same drive (counted above), removed afterwards.", human(needs.temp_bytes)) }
    } else {
        match free_temp {
            Some(free) if free < needs.temp_bytes + SPARE => Check {
                level: Level::Stop,
                title: "Not enough temporary space".into(),
                detail: format!("It needs about {} of temporary space and that drive has {} free.", human(needs.temp_bytes), human(free)),
            },
            _ => Check { level: Level::Good, title: "Temporary space".into(), detail: format!("About {} while it runs, removed afterwards.", human(needs.temp_bytes)) },
        }
    });
    // Memory.
    let note = if needs.ram_note.is_empty() { String::new() } else { format!(" {}", needs.ram_note) };
    out.push(match free_ram {
        Some(free) if needs.peak_ram > free => Check {
            level: Level::Warn,
            title: "Memory is short".into(),
            detail: format!("It may use up to {} at once and about {} is free now, so the computer may slow down while it runs. Closing other apps helps.{note}", human(needs.peak_ram), human(free)),
        },
        Some(free) => Check { level: Level::Good, title: "Memory".into(), detail: format!("Up to about {} at once; {} is free.{note}", human(needs.peak_ram), human(free)) },
        None => Check { level: Level::Good, title: "Memory".into(), detail: format!("Up to about {} at once.{note}", human(needs.peak_ram)) },
    });
    out
}

/// Whether the checks let it start.
pub fn can_start(checks: &[Check]) -> bool {
    checks.iter().all(|c| c.level != Level::Stop)
}

/// Free memory now, when the platform says.
pub fn free_ram() -> Option<u64> {
    crate::fit::free_ram()
}

// ---------- jobs ----------

/// A job while it runs, kept on disk so an interrupted one can be found after a crash.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    /// What it does, as `lineage::operation_label` names it ("quantise").
    pub operation: String,
    /// When it started, as seconds since 1970.
    pub started: i64,
    pub source: PathBuf,
    pub source_name: String,
    /// The new model it's making.
    pub output: PathBuf,
    /// Files only this job writes, removed if it's discarded.
    pub temp: Vec<PathBuf>,
    /// What's needed to start it again, as shown to the user.
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

/// Where running jobs are recorded.
pub fn jobs_dir() -> Option<PathBuf> {
    Some(crate::templates::app_folder()?.join("workshop-jobs"))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Job {
    pub fn new(operation: &str, source: &Path, source_name: &str, output: &Path, temp: Vec<PathBuf>, settings: BTreeMap<String, String>) -> Job {
        let started = now();
        let id = format!("{operation}-{started}-{}", std::process::id());
        Job { id, operation: operation.into(), started, source: source.into(), source_name: source_name.into(), output: output.into(), temp, settings }
    }

    fn file(&self, dir: &Path) -> PathBuf {
        dir.join(format!("{}.json", self.id))
    }

    /// Records the job as running. A job that can't be recorded still runs; it just can't be
    /// found after a crash.
    pub fn begin(&self, dir: &Path) {
        if std::fs::create_dir_all(dir).is_ok()
            && let Ok(b) = serde_json::to_vec_pretty(self)
        {
            let _ = std::fs::write(self.file(dir), b);
        }
    }

    /// The job is over (finished, failed or stopped, its own clean-up done): forget it.
    pub fn end(&self, dir: &Path) {
        let _ = std::fs::remove_file(self.file(dir));
    }

    /// Removes what this job wrote and forgets it. Only its temporary files, never its source
    /// and never a finished output.
    pub fn discard(&self, dir: &Path) -> Vec<String> {
        let mut problems = Vec::new();
        for t in &self.temp {
            if t == &self.source || t == &self.output {
                continue;
            }
            match std::fs::remove_file(t) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => problems.push(format!("{}: {e}", t.display())),
            }
        }
        self.end(dir);
        problems
    }

    /// Bytes its temporary files take now.
    pub fn temp_bytes(&self) -> u64 {
        self.temp.iter().filter_map(|t| std::fs::metadata(t).ok()).map(|m| m.len()).sum()
    }
}

/// Jobs recorded as running that this run of Filescape didn't start: left by a crash or a
/// forced quit. Oldest first.
pub fn interrupted(dir: &Path, mine: &[String]) -> Vec<Job> {
    let mut out: Vec<Job> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_slice::<Job>(&std::fs::read(e.path()).ok()?).ok())
        .filter(|j| !mine.contains(&j.id))
        .collect();
    out.sort_by_key(|j| j.started);
    out
}

// ---------- history ----------

/// Writes the history record for a new model made from `source`: the source's own steps (if
/// Filescape made it too) and this one.
pub fn record(source: &Path, source_name: &str, licence: Option<&str>, output: &Path, operation: &str, settings: BTreeMap<String, String>, results: BTreeMap<String, String>, experimental: bool) -> std::io::Result<PathBuf> {
    let before = lineage::read_record(source);
    let step = Step {
        operation: operation.into(),
        date: rfc3339(now()),
        app: format!("Filescape {}", env!("CARGO_PKG_VERSION")),
        source: lineage::Source { name: source_name.into(), path: source.to_string_lossy().into_owned(), sha256: String::new(), licence: licence.unwrap_or_default().into() },
        settings,
        results,
    };
    Record::derived(before.as_ref(), step, experimental).write(output)
}

/// "2026-11-30T07:10:00Z".
pub fn rfc3339(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    fn needs(out: u64, temp: u64, ram: u64) -> Needs {
        Needs { out_bytes: out, temp_bytes: temp, temp_dir: None, peak_ram: ram, ram_note: String::new() }
    }

    #[test]
    fn preflight_stops_only_on_space() {
        let c = preflight(&needs(4 * GB, 0, GB), Some(3 * GB), None, Some(8 * GB));
        assert_eq!(c[0].level, Level::Stop);
        assert!(c[0].detail.contains("free"));
        assert!(!can_start(&c));
        let c = preflight(&needs(4 * GB, 0, GB), Some(6 * GB), None, Some(8 * GB));
        assert_eq!(c[0].level, Level::Warn);
        assert!(can_start(&c));
        // Short memory warns but doesn't stop: it only makes the computer slow.
        let c = preflight(&needs(4 * GB, 0, 16 * GB), Some(100 * GB), None, Some(8 * GB));
        assert_eq!(c[2].level, Level::Warn);
        assert!(can_start(&c));
        // Temporary files on the same drive count towards its space.
        let c = preflight(&needs(4 * GB, 4 * GB, GB), Some(8 * GB), None, None);
        assert_eq!(c[0].level, Level::Stop);
        // ...and on another drive, against that drive.
        let mut n = needs(4 * GB, 4 * GB, GB);
        n.temp_dir = Some("/tmp".into());
        let c = preflight(&n, Some(100 * GB), Some(GB), None);
        assert_eq!(c[1].level, Level::Stop);
    }

    #[test]
    fn jobs_are_found_after_a_crash_and_discard_only_their_own_files() {
        let dir = std::env::temp_dir().join(format!("filescape-jobs-{}", std::process::id()));
        let jobs = dir.join("jobs");
        let src = dir.join("model.gguf");
        let out = dir.join("model-Q4_K_M.gguf");
        let partial = dir.join(".model-Q4_K_M.gguf.filescape-partial");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&src, b"source").unwrap();
        std::fs::write(&partial, b"half written").unwrap();
        // A job whose temp list wrongly names the source never removes it.
        let j = Job::new("quantise", &src, "Model", &out, vec![partial.clone(), src.clone()], BTreeMap::new());
        j.begin(&jobs);
        assert!(interrupted(&jobs, std::slice::from_ref(&j.id)).is_empty(), "this run's own jobs aren't interrupted");
        let found = interrupted(&jobs, &[]);
        assert_eq!(found, vec![j.clone()]);
        assert_eq!(found[0].temp_bytes(), 12 + 6);
        assert!(found[0].discard(&jobs).is_empty());
        assert!(!partial.exists());
        assert!(src.exists());
        assert!(interrupted(&jobs, &[]).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_is_written_beside_the_new_model() {
        let dir = std::env::temp_dir().join(format!("filescape-hist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.gguf");
        let mid = dir.join("b.gguf");
        let out = dir.join("c.gguf");
        for p in [&src, &mid, &out] {
            std::fs::write(p, b"x").unwrap();
        }
        let s = |k: &str, v: &str| BTreeMap::from([(k.to_string(), v.to_string())]);
        record(&src, "A", Some("apache-2.0"), &mid, "quantise", s("Size", "Q8_0"), BTreeMap::new(), false).unwrap();
        record(&mid, "B", None, &out, "quantise", s("Size", "Q4_K_M"), s("Size on disk", "1 GB to 0.5 GB"), true).unwrap();
        let r = lineage::read_record(&out).unwrap();
        assert_eq!(r.steps.len(), 2);
        assert_eq!(r.steps[0].source.name, "A");
        assert_eq!(r.steps[0].source.licence, "apache-2.0");
        assert_eq!(r.steps[1].settings["Size"], "Q4_K_M");
        assert!(r.experimental);
        assert_eq!(r.size, 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dates() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(1_796_022_600), "2026-11-30T07:10:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
    }
}
