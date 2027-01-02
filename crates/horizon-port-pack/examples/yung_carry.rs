//! Carries the jars in a folder over into folder content mods (YUNG's Compendium work).
//!
//!     cargo run -p horizon-port-pack --example yung_carry -- <jars dir> <out dir>
//!
//! Each jar goes to `<out>/<mod id>/` and its report to `<out>/<mod id>.report.json`.
use horizon_port_pack::{carry, jar};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (jars, out) = match args.as_slice() {
        [a, b] => (PathBuf::from(a), PathBuf::from(b)),
        _ => {
            eprintln!("usage: yung_carry <jars dir> <out dir>");
            std::process::exit(2);
        }
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&jars)
        .expect("jars dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jar"))
        .collect();
    paths.sort();
    let mut infos = Vec::new();
    for p in &paths {
        match jar::read(p) {
            Ok(info) => infos.push((p.clone(), info)),
            Err(e) => eprintln!("{}: {e}", p.display()),
        }
    }
    let ids: Vec<String> = infos.iter().map(|(_, i)| i.mod_id.clone()).collect();
    // Every carried mod is loaded (they depend on each other's namespaces).
    let loaded = |m: &str| m == "minecraft" || ids.iter().any(|i| i == m);
    let mods = |m: &str| loaded(m);
    let pack = carry::Pack {
        loaded: &loaded,
        mods: &mods,
    };
    for (path, info) in &infos {
        let dir = out.join(&info.mod_id);
        let _ = std::fs::remove_dir_all(&dir);
        match carry::carry(path, info, &dir, None, &|_| true, &pack, &BTreeMap::new()) {
            Ok(report) => {
                let text = serde_json::to_string_pretty(&report).unwrap_or_default();
                std::fs::write(out.join(format!("{}.report.json", info.mod_id)), text)
                    .unwrap_or_default();
                println!(
                    "{}: copied {} worldgen {} outside {} unreadable {} unsupported {:?} dropped {:?} carried {:?}",
                    info.mod_id,
                    report.copied,
                    report.worldgen,
                    report.outside.len(),
                    report.unreadable.len(),
                    report.worldgen_types.unsupported,
                    report.worldgen_types.processors_dropped,
                    report.worldgen_types.processors_carried
                );
            }
            Err(e) => println!("{}: {e}", info.mod_id),
        }
    }
}
