use super::*;
use crate::shell::snapshots::{self, drawn_text};
use egui_kittest::{Harness, kittest::Queryable};
use grimlite_bot::host::{BotError, FlashArg, FlashHost};
use grimlite_bot::state::RoomMonster;
use serde_json::json;

fn fixture() -> GearPicker {
    let bot = Bot::new();
    bot.state.update_player(PlayerSnapshot {
        logged_in: true,
        username: "Testhero".into(),
        level: 50,
        max_hp: 200,
        target_mon_map_id: 4,
        ..Default::default()
    });
    bot.state.monsters.write().push(RoomMonster {
        mon_map_id: 4,
        race: "Undead".into(),
        ..Default::default()
    });
    *bot.state.inventory.write() = vec![
        parse_simple_item(
            &json!({"ItemID":1,"sType":"Sword","sName":"Sunblade","sMeta":"dmgAll:1.51"}),
        )
        .unwrap(),
        parse_simple_item(
            &json!({"ItemID":2,"sType":"Bow","sName":"Dawn Bow","sMeta":"dmgAll:1.35","bEquip":1}),
        )
        .unwrap(),
        parse_simple_item(
            &json!({"ItemID":3,"sType":"Cape","sName":"Nightfall","sMeta":"Undead:1.75"}),
        )
        .unwrap(),
        parse_simple_item(&json!({"ItemID":4,"sType":"Pet","sName":"Fox","sMeta":"Dmg: 1.05"}))
            .unwrap(),
    ];
    let mut picker = GearPicker::new(bot);
    picker.open = true;
    picker.goal = PAIR;
    picker
}

struct Host(mpsc::Sender<String>);

const BANK: &[u8] = br#"{"t":"xt","b":{"o":{"cmd":"loadBank","items":[
    {"ItemID":5,"sName":"Star Axe","sType":"Axe","sMeta":"dmgAll:1.4"}
]}}}"#;

fn house_item() -> serde_json::Value {
    json!({"ItemID":6,"sName":"Oak Mantle","sType":"Cape","sMeta":"Undead:1.35"})
}

impl FlashHost for Host {
    fn call(&self, name: &str, args: &[FlashArg]) -> Result<String, BotError> {
        if let [FlashArg::String(arg)] = args
            && name == "getGameObject"
            && arg == "world.myAvatar.houseitems"
        {
            return Ok(json!([house_item()]).to_string());
        }
        if name.starts_with("equip") || name.starts_with("transfer") || name == "testBarrier" {
            let [FlashArg::String(arg)] = args else {
                panic!("unexpected action {name}")
            };
            self.0.send(format!("{name} {arg}")).unwrap();
        }
        Ok("true".into())
    }
}

#[test]
fn only_explicit_click_or_keyboard_activation_equips_inventory() {
    let _home = snapshots::lock();
    let picker = fixture();
    let (tx, rx) = mpsc::channel();
    picker.bot.set_host(Arc::new(Host(tx)));
    let mut h = Harness::builder()
        .with_size(snapshots::NORMAL)
        .build_ui_state(|ui, p: &mut GearPicker| p.show(ui.ctx()), picker);
    h.run_steps(5);
    h.get_by_label("bank not read yet");
    assert_eq!(h.state().race, "Undead");
    h.state().bot.state.monsters.write()[0].race = "Chaos".into();
    h.run_steps(2);
    assert_eq!(h.state().race, "Chaos");
    h.state().bot.state.monsters.write()[0].race = "Undead".into();
    h.state().bot.capture.process(BANK, false);
    let start = Instant::now();
    while h.state().house.items.is_empty() && start.elapsed() < Duration::from_secs(1) {
        h.run_steps(1);
    }
    h.run_steps(3);
    assert!(h.query_by_label("bank not read yet").is_none());
    for label in [
        "Bank",
        "Star Axe",
        "House",
        "Oak Mantle",
        "+51%",
        "+75%",
        "How these boosts combine is unconfirmed.",
    ] {
        h.get_by_label(label);
    }
    assert!(h.query_by_label("Equip Star Axe").is_none());
    assert!(h.query_by_label("Equip Oak Mantle").is_none());
    // Wait for the FIFO action worker to complete all preceding actions.
    let check_idle = |bot: &Arc<Bot>| {
        bot.spawn_flash_action("testBarrier", vec!["done".into()]);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            "testBarrier done"
        );
    };
    check_idle(&h.state().bot);
    h.get_by_label("Equip Sunblade").click();
    h.run_steps(3);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        "equipItem Sunblade"
    );
    h.get_by_label("Equip Nightfall").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        "equipItem Nightfall"
    );
    check_idle(&h.state().bot);
    h.state().bot.shutdown();
}

#[test]
fn duplicate_names_and_equipped_gear_have_no_equip_action() {
    let _home = snapshots::lock();
    let mut picker = fixture();
    picker.goal = GOALS[0];
    picker.bot.state.inventory.write()[0].name = "Écho".into();
    picker
        .bot
        .state
        .inventory
        .write()
        .push(parse_simple_item(&json!({"ItemID":42,"sName":"écho","sType":"Sword"})).unwrap());
    let mut h = Harness::builder()
        .with_size(snapshots::NORMAL)
        .build_ui_state(|ui, p: &mut GearPicker| p.show(ui.ctx()), picker);
    h.run_steps(4);
    h.get_by_label("Shared name. Equip in game.");
    h.get_by_label("Equipped");
    assert!(h.query_by_label("Equip Écho").is_none());
    assert!(h.query_by_label("Equip Dawn Bow").is_none());
    h.get_by_value("All damage").click();
    h.run_steps(3);
    h.get_by_label("Gold").click();
    h.run_steps(3);
    assert_eq!(h.state().goal, "Gold");
    h.get_by_label("No wearable match in the items read so far. Try another goal.");
}

#[test]
fn advice_is_optional_and_cannot_override_game_percent() {
    let _home = snapshots::lock();
    let item = parse_simple_item(&json!({
        "ItemID":7,"sName":"Bloom","sType":"Pet","sMeta":"gold:1.25","metaValues":{"gold":1}
    }))
    .unwrap();
    let wardrobe = Wardrobe {
        inventory: std::slice::from_ref(&item),
        bank: &[],
        house: &[],
        level: 50,
        member: false,
    };
    let pick = wardrobe.suggest(Goal::Gold).slots[0].best;
    let entry = serde_json::from_value(json!({
        "kind":"item","name":"Bloom","topic":"Gold","claim":"opinion",
        "source_file":"items.md","source_date":"2025-01-02","advice":"Try this for +90%."
    }))
    .unwrap();
    let hit = guide::Advice {
        entry: &entry,
        matched_by: guide::MatchBy::Id,
    };
    let draw = |advice: &[guide::Advice<'_>]| {
        let mut out = Context::default().run_ui(Default::default(), |ui| {
            assert!(!item_row(ui, pick, false, advice, wardrobe.inventory));
        });
        out.textures_delta.clear();
        drawn_text(&out)
    };
    let mut expected = draw(&[]);
    assert_eq!(expected, ["Bloom", "+25%", "Inventory", "Equip"]);
    expected.push(hit.display_line());
    assert_eq!(draw(&[hit]), expected);
}

#[test]
fn offscreen_pair_shows_separate_values_and_no_total() {
    let _home = snapshots::lock();
    let mut picker = fixture();
    picker.bot.capture.process(BANK, false);
    picker.sync(&picker.bot.player_snapshot());
    picker
        .house
        .items
        .push(parse_simple_item(&house_item()).unwrap());
    let ctx = Context::default();
    theme::apply(&ctx);
    ctx.all_styles_mut(|s| s.animation_time = 0.);
    let mut renderer = std::env::var_os("BQ_CAPTURE_DIR").map(|path| {
        (
            std::path::PathBuf::from(path),
            egui_kittest::wgpu::WgpuTestRenderer::new(),
        )
    });
    use egui_kittest::TestRenderer as _;
    for size in [snapshots::NORMAL, snapshots::MINIMUM] {
        for frame in 0..6 {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                },
                |ui| picker.show(ui.ctx()),
            );
            if let Some((_, r)) = &mut renderer {
                r.handle_delta(&mut out.textures_delta);
            }
            out.textures_delta.clear();
            if frame == 5 {
                let text = drawn_text(&out);
                let percentages: Vec<_> = text
                    .iter()
                    .filter(|s| s.contains('%'))
                    .map(String::as_str)
                    .collect();
                assert_eq!(percentages, ["+51%", "+40%", "+75%", "+35%"], "{text:?}");
                assert!(text.iter().any(|s| s.contains("unconfirmed")));
                assert!(text.iter().any(|s| s.contains("unclear boost")));
                assert!(text.iter().all(|s| !s.to_lowercase().contains("guide")));
                assert!(snapshots::leaks(&out).is_empty());
                if let Some((dir, r)) = &mut renderer {
                    r.render(&ctx, &out)
                        .unwrap()
                        .save(dir.join(format!("gear-picker-{}.png", snapshots::size_tag(size))))
                        .unwrap();
                }
            }
        }
    }
}
