//! Record negative results from the local helper's --sweep JSON. No script runs,
//! source edits or approvals. See docs/SCRIPT-DISCOVERY.md for the CLI.
use anyhow::{Context, Result, ensure};
use grimlite_bot::script_library::{
    Library, ScriptFormat, discovery::checks::CompileIssues, sha256_hex, skua,
};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, io::Write, path::PathBuf, time::Duration};

#[derive(Deserialize)]
struct Sweep {
    root: PathBuf,
    seconds: u64,
    results: Vec<Row>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    file: String,
    script_main: bool,
    compiles: bool,
}

fn main() -> Result<()> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [library, helper, report] = &args[..] else {
        anyhow::bail!(
            "Expected a library folder, the skua-runner.dll used and its --sweep JSON report"
        );
    };
    let lib = Library::read_only_from(&library.canonicalize()?, None)?;
    let sweep: Sweep = serde_json::from_slice(&fs::read(report)?)?;
    let start = report
        .metadata()?
        .modified()?
        .checked_sub(Duration::from_secs(sweep.seconds))
        .context("invalid report time")?;
    ensure!(
        helper.metadata()?.modified()? <= start,
        "helper changed since the sweep"
    );
    ensure!(
        helper
            .with_file_name("BeastQuest.ScriptApi.dll")
            .metadata()?
            .modified()?
            <= start,
        "script library changed since the sweep"
    );
    // Never open a path supplied by the report. Match it against this library only.
    let mut files = BTreeMap::new();
    for item in &lib.entries {
        let e = &item.entry;
        if e.format != ScriptFormat::SkuaCs {
            continue;
        }
        let path = lib.file_path(e).canonicalize()?;
        ensure!(path.starts_with(&lib.root), "file outside the library");
        let Ok(rel) = path.strip_prefix(&sweep.root) else {
            continue;
        };
        ensure!(
            path.metadata()?.modified()? <= start && sha256_hex(&fs::read(&path)?) == e.sha256,
            "source changed since indexing or the compile check"
        );
        ensure!(
            files.insert(rel.to_owned(), path).is_none(),
            "duplicate source file"
        );
    }
    ensure!(
        !files.is_empty() && files.len() == sweep.results.len(),
        "report does not match the library"
    );
    let mut issues = CompileIssues::default();
    let mut count = 0;
    for row in sweep.results {
        let path = files
            .remove(&PathBuf::from(row.file))
            .context("unrecognized or repeated entry")?;
        if row.script_main && !row.compiles {
            let checked = skua::cs_approval(&path, &lib.root).map_err(anyhow::Error::msg)?;
            issues.record(&checked);
            count += 1;
        }
    }
    let file = CompileIssues::cache_path(helper).context("cannot identify the Skua helper")?;
    let dir = file.parent().context("no cache directory")?;
    fs::create_dir_all(dir)?;
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "expected a cache directory"
    );
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    let mut handle = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&tmp)?;
    handle.write_all(&serde_json::to_vec(&issues)?)?;
    handle.sync_all()?;
    fs::rename(tmp, file)?;
    println!(
        "Recorded {count} compile failures for this helper, keyed by main and included file contents."
    );
    Ok(())
}
