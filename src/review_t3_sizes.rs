//! Test-only review driver (T-0003, R3-1/R3-3): scans the fixture folder named by
//! `DIRMAP_REVIEW_SIZES` with the real scanner under several scan rules and writes every node's
//! sizes, counts and dates, the File types list and the unit formatting to `<fixture>/../out.json`,
//! for an independent oracle (lstat and `du`) to compare. Writes nothing else. Run with
//! `cargo test review_t3_sizes -- --ignored --exact`.

use crate::scan::{self, Metric, Node, Options};
use serde_json::{Value, json};
use std::path::Path;

fn dump(n: &Node, path: &str, out: &mut Vec<Value>) {
    out.push(json!({
        "path": path, "dir": n.is_dir, "size": n.size, "logical": n.logical, "alloc": n.alloc,
        "files": n.files, "modified": n.modified, "linked": n.linked, "ext": n.ext(),
    }));
    for c in &n.children {
        dump(c, &if path.is_empty() { c.name.to_string() } else { format!("{path}/{}", c.name) }, out);
    }
}

fn run(root: &Path, opts: Options) -> Value {
    let progress = scan::Progress::default();
    let tree = scan::scan(root, &opts, &progress, &scan::new_live(root));
    let mut nodes = Vec::new();
    dump(&tree, "", &mut nodes);
    let exts: Vec<Value> =
        scan::ext_stats(&tree).iter().map(|e| json!({"ext": e.ext, "bytes": e.bytes, "files": e.files})).collect();
    use std::sync::atomic::Ordering::Relaxed;
    json!({
        "nodes": nodes, "exts": exts,
        "progress": {"files": progress.files.load(Relaxed), "dirs": progress.dirs.load(Relaxed), "errors": progress.errors.load(Relaxed)},
        "unreadable": progress.take_unreadable().iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    })
}

#[test]
#[ignore]
fn review_t3_sizes() {
    let Some(root) = std::env::var_os("DIRMAP_REVIEW_SIZES") else { panic!("set DIRMAP_REVIEW_SIZES") };
    let root = Path::new(&root);
    let base = || Options { one_file_system: true, ..Default::default() };
    let excl = root.join("excluded");
    let mut out = serde_json::Map::new();
    out.insert("disk".into(), run(root, base()));
    out.insert("logical".into(), run(root, Options { metric: Metric::Logical, ..base() }));
    out.insert("skip_hidden".into(), run(root, Options { skip_hidden: true, ..base() }));
    out.insert(
        "exclusions".into(),
        run(
            root,
            Options {
                exclude_folders: vec![excl.display().to_string()],
                exclude_files: vec!["*.LOG".into()],
                ..base()
            },
        ),
    );
    let samples = [0u64, 1, 1023, 1024, 1536, 1_000_000, 1_048_576, 1_000_000_000, 1_073_741_824];
    let typed = ["500", "500 MB", "1.5 GB", "200k", "10 MiB", "1 TB", "12 B", "3 xb"];
    let mut units = serde_json::Map::new();
    for decimal in [false, true] {
        scan::set_decimal_units(decimal);
        units.insert(
            if decimal { "decimal" } else { "binary" }.into(),
            json!({
                "human": samples.iter().map(|&b| json!([b, scan::human(b)])).collect::<Vec<_>>(),
                "parse": typed.iter().map(|t| json!([t, scan::parse_size(t)])).collect::<Vec<_>>(),
            }),
        );
    }
    scan::set_decimal_units(false);
    out.insert("units".into(), Value::Object(units));
    let names = ["movie.mp4", "archive.tar.gz", ".bashrc", "README", "PHOTO.JPG", "a.", ".x.y", "..z"];
    out.insert("ext_of".into(), json!(names.iter().map(|n| json!([n, scan::ext_of(n)])).collect::<Vec<_>>()));
    let dest = root.parent().unwrap().join("out.json");
    std::fs::write(&dest, serde_json::to_string_pretty(&Value::Object(out)).unwrap()).unwrap();
    println!("wrote {}", dest.display());
}
