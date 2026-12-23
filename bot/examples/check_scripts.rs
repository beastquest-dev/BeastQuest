//! Read-only desktop preflight. No script is run or approved.
//! cargo run -p grimlite_bot --example check_scripts -- /Applications/BeastQuest.app "<library>"
use grimlite_bot::script_library::{Library, ScriptFormat, chain, gate, risk, skua};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    anyhow::ensure!(
        args.len() == 3,
        "expected BeastQuest.app and library folder"
    );
    let contents = Path::new(&args[1]).canonicalize()?.join("Contents");
    let exe = contents.join("MacOS/beastquest");
    anyhow::ensure!(exe.is_file(), "missing BeastQuest binary");
    let env = skua::ProbeEnv {
        exe: Some(exe),
        runner_override: None,
        dotnet_override: None,
        path_var: Some("/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ..skua::ProbeEnv::from_process()
    };
    let paths = skua::probe(&env).map_err(anyhow::Error::msg)?;
    let cmd = paths.helper_command().map_err(anyhow::Error::msg)?;
    println!("Desktop helper {:?} via {:?}", paths.helper, cmd.program);
    let root = Path::new(&args[2]).canonicalize()?;
    let bundled = contents.join("Resources/bots");
    let lib = Library::read_only_from(&root, Some(&bundled))?;
    let lua = mlua::Lua::new();
    for format in ScriptFormat::ALL {
        let mut total = 0;
        let mut issues = 0;
        let mut unsupported = 0;
        let mut unknown = 0;
        let mut types = std::collections::BTreeMap::new();
        for item in lib.entries.iter().filter(|e| e.entry.format == format) {
            let path = lib.file_path(&item.entry);
            anyhow::ensure!(
                path.canonicalize()?.starts_with(&root)
                    || path.canonicalize()?.starts_with(&bundled)
            );
            total += 1;
            let bytes = gate::read_script_bytes(&path)?;
            let raw = String::from_utf8_lossy(&bytes);
            let report = match format {
                ScriptFormat::Lua => {
                    if lua
                        .load(bytes.as_slice())
                        .set_mode(mlua::ChunkMode::Text)
                        .into_function()
                        .is_err()
                    {
                        issues += 1;
                        println!("Lua syntax error {:?}", item.entry.path);
                    }
                    continue;
                }
                ScriptFormat::Gbot => risk::analyze_gbot_from(&raw, &path),
                ScriptFormat::Chain => chain::analyze_chain_text(&raw),
                ScriptFormat::SkuaCs => match skua::preview_cs(&path, &root) {
                    Ok((report, approval)) => {
                        let missing = approval.includes.iter().any(|(_, hash)| hash == "missing");
                        if path.ends_with("03Alpine.cs") {
                            println!(
                                "Alpine preview: {} includes, missing={missing}, blocked={}",
                                approval.includes.len(),
                                report.blocked_reason().is_some()
                            );
                        }
                        if missing {
                            println!("Missing include {:?}", item.entry.path);
                            issues += 1;
                            continue;
                        }
                        report
                    }
                    Err(_) => {
                        println!("Preview failed {:?}", item.entry.path);
                        issues += 1;
                        continue;
                    }
                },
            };
            if report.blocked_reason().is_some() {
                issues += 1;
                println!(
                    "Blocked {:?} parse_error={} {:?}",
                    item.entry.path,
                    report.parse_error.is_some(),
                    report
                        .flags
                        .iter()
                        .filter(|flag| flag.level == risk::RiskLevel::Blocked)
                        .map(|flag| flag.kind)
                        .collect::<Vec<_>>()
                );
            }
            if !report.unsupported.is_empty() {
                unsupported += 1;
                if report
                    .unsupported
                    .keys()
                    .any(|name| risk::skipped_on_purpose(name).is_none())
                {
                    let names: Vec<_> = report
                        .unsupported
                        .keys()
                        .filter(|k| risk::skipped_on_purpose(k).is_none())
                        .collect();
                    println!(
                        "Unsupported {}",
                        serde_json::json!([item.entry.path, names])
                    );
                    unknown += 1;
                }
                for key in report.unsupported.into_keys() {
                    *types.entry(key).or_insert(0usize) += 1;
                }
            }
        }
        println!("Unexpected skipped types in {unknown} scripts. All skipped types {types:?}");
        println!(
            "{format}: {total} checked, {issues} preview or syntax issues, {unsupported} with skipped steps"
        );
    }
    Ok(())
}
