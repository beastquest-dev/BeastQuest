//! The owner's options come back after a run, and after a crash. Made-up scripts and folders.

use super::*;
use crate::Bot;

const SCRIPT: &str = r#"{"LagKiller": true, "HidePlayers": true, "WalkSpeedEnabled": true, "WalkSpeed": 20}"#;

fn loaded() -> std::sync::Arc<Bot> {
    let bot = Bot::new();
    bot.options.update(|o| {
        o.skip_cutscenes = true;
        o.fps = 25;
    });
    bot.load_gbot_str("made-up.gbot", SCRIPT).unwrap();
    bot
}

#[test]
fn whatever_a_run_changed_goes_back_when_it_ends_and_the_owners_change_stays() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    // Steps change more: the frame rate, provoke, and a second script's options.
    bot.options.update(|o| o.fps = 10);
    bot.change_options(|o| o.provoke_monsters = true);
    // The owner changes one by hand, one the script had set too.
    let mut by_hand = bot.options.get();
    by_hand.walk_speed = 33;
    bot.apply_owner_options(by_hand);
    bot.owner_picks(&[(OptionField::InfiniteRange, 1)]);
    bot.options.update(|o| o.walk_speed = 5);

    bot.script_options.end_run("run-1", &bot.options);
    let o = bot.options.get();
    assert!(!o.lag_killer && !o.hide_players && !o.walk_speed_enabled && !o.provoke_monsters);
    assert!(o.skip_cutscenes && o.infinite_range);
    assert_eq!((o.fps, o.walk_speed), (25, 33));
}

#[test]
fn a_second_start_brings_the_scripts_options_again() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    bot.script_options.end_run("run-1", &bot.options);
    // Between runs the owner changes one: the script keeps its others.
    let mut o = bot.options.get();
    o.hide_players = false;
    o.enemy_magnet = true;
    bot.apply_owner_options(o);

    bot.script_options.begin_run("run-2", &bot.options);
    bot.script_options.bring_out(&bot.runner.config(), &bot.options);
    let o = bot.options.get();
    assert!(o.lag_killer && o.hide_players && o.enemy_magnet);
    assert_eq!(o.walk_speed, 20);
    bot.script_options.end_run("run-2", &bot.options);
    let o = bot.options.get();
    assert!(!o.lag_killer && !o.hide_players && o.enemy_magnet);
}

#[test]
fn a_run_of_another_kind_after_a_script_keeps_nothing_it_changed() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    bot.script_options.end_run("run-1", &bot.options);
    let script = bot.runner.config();

    // A C# run: nothing brings the loaded script's options out.
    bot.script_options.begin_run("cs-1", &bot.options);
    bot.change_options(|o| {
        o.enemy_magnet = true;
        o.lag_killer = true;
    });
    // The owner changes one by hand meanwhile.
    let shown = bot.options.get();
    let mut after = shown.clone();
    after.infinite_range = true;
    bot.apply_owner_change(&shown, &after);
    bot.script_options.end_run("cs-1", &bot.options);
    let o = bot.options.get();
    assert!(!o.enemy_magnet && !o.lag_killer, "the run's own changes went back");
    assert!(o.infinite_range && o.skip_cutscenes, "the owner's stayed");
    assert_eq!(bot.runner.config().enemy_magnet, script.enemy_magnet, "and are not the script's");

    // The script still brings its own at its next start.
    bot.script_options.begin_run("run-2", &bot.options);
    bot.script_options.bring_out(&bot.runner.config(), &bot.options);
    assert!(bot.options.get().hide_players && bot.options.get().infinite_range);
}

#[test]
fn a_click_as_the_run_ends_brings_no_script_value_back() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    // The window reads the options, the run ends, and then the click is applied.
    let shown = bot.options.get();
    let mut after = shown.clone();
    after.enemy_magnet = true;
    bot.script_options.end_run("run-1", &bot.options);
    bot.apply_owner_change(&shown, &after);
    let o = bot.options.get();
    assert!(o.enemy_magnet && o.skip_cutscenes);
    assert!(!o.lag_killer && !o.hide_players && !o.walk_speed_enabled);
    assert_eq!(o.fps, 25);
}

#[test]
fn a_script_loaded_over_a_running_one_gets_its_options_at_its_start() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    bot.load_gbot_str("other.gbot", r#"{"DisableAnimations": true}"#).unwrap();
    bot.script_options.end_run("run-1", &bot.options);
    let o = bot.options.get();
    assert!(!o.disable_animations && o.skip_cutscenes && !o.lag_killer);
    bot.script_options.begin_run("run-2", &bot.options);
    bot.script_options.bring_out(&bot.runner.config(), &bot.options);
    assert!(bot.options.get().disable_animations && !bot.options.get().lag_killer);
    bot.script_options.end_run("run-2", &bot.options);
    assert!(!bot.options.get().disable_animations && bot.options.get().skip_cutscenes);
}

#[test]
fn a_script_loaded_during_a_cs_run_leaves_none_of_the_cs_options_behind() {
    let bot = Bot::new();
    bot.options.update(|o| o.fps = 25);
    bot.script_options.begin_run("cs-1", &bot.options);
    bot.change_options(|o| o.fps = 10);
    bot.load_gbot_str("made-up.gbot", SCRIPT).unwrap();
    // The C# script goes on changing options, and the owner changes one by hand.
    bot.change_options(|o| {
        o.fps = 12;
        o.walk_speed = 5;
    });
    bot.owner_picks(&[(OptionField::InfiniteRange, 1)]);

    bot.script_options.end_run("cs-1", &bot.options);
    let o = bot.options.get();
    assert_eq!(o.fps, 25, "the owner's frame rate is back");
    assert!(!o.lag_killer && !o.hide_players && !o.walk_speed_enabled && o.infinite_range);

    // The loaded script starts with its own options, not the C# script's.
    bot.script_options.begin_run("run-1", &bot.options);
    bot.script_options.bring_out(&bot.runner.config(), &bot.options);
    let o = bot.options.get();
    assert!(o.lag_killer && o.hide_players && o.walk_speed_enabled && o.infinite_range);
    assert_eq!(o.walk_speed, 20);
    bot.script_options.end_run("run-1", &bot.options);
    assert_eq!(bot.options.get().fps, 25);
}

#[test]
fn a_turn_in_that_outlives_the_run_does_not_leave_provoke_on() {
    let bot = loaded();
    bot.script_options.begin_run("run-1", &bot.options);
    bot.script_options.end_run("run-1", &bot.options);
    bot.options.update(|o| o.provoke_monsters = true);
    bot.script_options.turn_ins_done("run-1", &bot.options);
    assert!(!bot.options.get().provoke_monsters);
    // The owner turned it on after the run: it stays on.
    bot.owner_picks(&[(OptionField::ProvokeMonsters, 1)]);
    bot.script_options.turn_ins_done("run-1", &bot.options);
    assert!(bot.options.get().provoke_monsters);
    // A newer run has the say.
    bot.script_options.begin_run("run-2", &bot.options);
    bot.options.update(|o| o.provoke_monsters = false);
    bot.script_options.turn_ins_done("run-1", &bot.options);
    assert!(!bot.options.get().provoke_monsters);
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("bq-options-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn after_a_crash_the_owners_options_are_back_at_the_next_start() {
    let dir = folder("crash");
    let bot = loaded();
    bot.script_options.set_dir(Some(dir.clone()));
    assert!(!bot.script_options.game_loaded(&bot.options));
    bot.script_options.begin_run("run-1", &bot.options);
    let mut o = bot.options.get();
    o.anti_counter = false;
    bot.apply_owner_options(o);

    let file = dir.join(FILE);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains("made-up") && !text.contains("run-1"), "{text}");

    // The launch that wrote it still runs: nothing is taken from it.
    assert_eq!(take_left(&file, |_| true), None);
    // It crashed.
    let left = take_left(&file, |_| false).unwrap();
    assert_eq!((left["lag_killer"], left["skip_cutscenes"], left["fps"], left["anti_counter"]), (0, 1, 25, 0));
    assert!(!file.exists(), "taken once");

    // The next start's first tab: 4_000_000 is above every process number.
    let entry = Entry { process: 4_000_000, tab: 1, options: left };
    write_entries(&file, &[entry]).unwrap();
    let next = Bot::new();
    next.script_options.set_dir(Some(dir.clone()));
    assert!(next.script_options.game_loaded(&next.options));
    let o = next.options.get();
    assert!(o.skip_cutscenes && !o.lag_killer && !o.anti_counter);
    assert_eq!(o.fps, 25);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn an_ended_run_and_a_closed_tab_leave_no_file() {
    let dir = folder("clean");
    let bot = loaded();
    bot.script_options.set_dir(Some(dir.clone()));
    bot.script_options.game_loaded(&bot.options);
    assert!(dir.join(FILE).exists(), "a loaded script's options are in force");
    bot.script_options.begin_run("run-1", &bot.options);
    bot.script_options.end_run("run-1", &bot.options);
    assert!(!dir.join(FILE).exists());
    bot.script_options.begin_run("run-2", &bot.options);
    assert!(dir.join(FILE).exists());
    bot.shutdown();
    assert!(!dir.join(FILE).exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_damaged_file_changes_nothing() {
    let dir = folder("damaged");
    std::fs::write(dir.join(FILE), "{not json").unwrap();
    let bot = Bot::new();
    let before = bot.options.get();
    bot.script_options.set_dir(Some(dir.clone()));
    assert!(!bot.script_options.game_loaded(&bot.options));
    assert_eq!(bot.options.get(), before);
    std::fs::remove_dir_all(dir).unwrap();
}
