use super::*;
use crate::shell::{self, snapshots};
use egui::{Event, Pos2, RawInput, Rect};
use serde_json::{Value, json};

fn entry(kind: &str, name: &str, topic: &str, advice: &str) -> Value {
    json!({
        "kind":kind, "name":name, "topic":topic, "advice":advice,
        "source_file":"orchard.md", "source_date":"2025-03-04", "claim":"opinion"
    })
}

fn install(rows: Vec<Value>) {
    let pack = json!({
        "marker": (["BQ","PRIVATE","GUIDE","ae71c945"].join("::")),
        "version":1, "private_terms":["MistMeadow"], "entries":rows
    });
    let guide = Guide::from_bytes(pack.to_string().as_bytes()).unwrap();
    FIXTURE.with(|f| assert!(f.set(Box::leak(Box::new(guide))).is_ok()));
}

fn sample() {
    let mut fact = entry("class", "Arborist", "Pruning", "Trim the low branches.");
    fact["claim"] = json!("fact");
    install(vec![
        fact,
        entry(
            "class",
            "Weaver",
            "Thread",
            "Wind a second spool before you head out.",
        ),
        entry(
            "class",
            "Weaver",
            "Tools",
            "Bring a shuttle for the longer patterns.",
        ),
        entry(
            "item",
            "Rain Hood",
            "Cosmetics: Hats",
            "Pair with a blue cape.",
        ),
        entry("general", "Mist", "Cosmetics: Sets", "Helm: Rain Hood"),
        entry("general", "Storm", "Cosmetics: Sets", "Hat: Rain Hood"),
        entry(
            "general",
            "Wind",
            "Cosmetics: Sets",
            "Helm: Rain Hood (Rare)",
        ),
        entry("reputation", "Rainmakers", "Rewards", "Rank 3 for Mist."),
        entry("map", "orchard", "Fruit", "Find the old apple tree."),
        entry("map", "bad%map", "Fruit", "Do not travel."),
        entry("general", "Winter", "Weather", "Carry a coat."),
    ]);
}

fn pass(ctx: &Context, f: &mut snapshots::Fixture, events: Vec<Event>) -> egui::FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, snapshots::NORMAL)),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| {
        f.ui.show_desktop(ctx, ui, &f.tabs, 1);
    })
}

fn frame(ctx: &Context, f: &mut snapshots::Fixture, events: Vec<Event>) -> egui::FullOutput {
    let mut out = pass(ctx, f, events);
    out.textures_delta.clear();
    out
}

fn point(out: &egui::FullOutput, label: &str) -> Pos2 {
    out.shapes
        .iter()
        .find_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape
                && t.galley.text() == label
            {
                let r = Rect::from_min_size(t.pos, t.galley.size()).intersect(shape.clip_rect);
                if r.is_positive() {
                    return Some(r.center());
                }
            }
            None
        })
        .expect("visible label")
}

fn click(pos: Pos2, pressed: bool) -> Vec<Event> {
    vec![
        Event::PointerMoved(pos),
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

#[test]
fn sidebar_and_help_have_no_tips_without_a_nonempty_pack() {
    let _guard = snapshots::lock();
    snapshots::reset_layout();
    assert!(spec().is_none());
    install(vec![]);
    assert!(shell::spec_for_window("beastquest_tips").is_none());
    assert!(shell::help::guide_for("beastquest_tips").is_none());
    let ctx = Context::default();
    let mut f = snapshots::Fixture::new(false);
    for _ in 0..3 {
        let out = frame(&ctx, &mut f, vec![]);
        assert!(
            !snapshots::drawn_text(&out)
                .iter()
                .any(|s| s == "Tips" || s == "Search all sections")
        );
    }
}

#[test]
fn sidebar_opens_logged_out_with_dated_claims_and_global_search() {
    let _guard = snapshots::lock();
    snapshots::reset_layout();
    sample();
    let ctx = Context::default();
    let mut f = snapshots::Fixture::new(false);
    assert_eq!(
        Section::ALL.map(title),
        ["Classes", "Cosmetics", "Reputations", "Farming", "More"]
    );
    let mut out = frame(&ctx, &mut f, vec![]);
    for _ in 0..3 {
        out = frame(&ctx, &mut f, vec![]);
    }
    let at = point(&out, "Tips");
    frame(&ctx, &mut f, click(at, true));
    frame(&ctx, &mut f, click(at, false));
    for _ in 0..5 {
        out = frame(&ctx, &mut f, vec![]);
    }
    let texts = snapshots::drawn_text(&out);
    for label in ["Classes", "2025-03-04  ·  opinion", "2025-03-04  ·  fact"] {
        assert!(texts.iter().any(|t| t == label), "missing {label}");
    }
    assert!(!texts.iter().any(|t| t == "Your class"));
    let at = point(&out, "Search all sections");
    frame(&ctx, &mut f, click(at, true));
    frame(&ctx, &mut f, click(at, false));
    frame(&ctx, &mut f, vec![Event::Text("FRUIT".into())]);
    let texts = snapshots::drawn_text(&frame(&ctx, &mut f, vec![]));
    assert!(texts.iter().any(|t| t == "orchard"));
    assert!(!texts.iter().any(|t| t.starts_with("Travel to")));
    snapshots::reset_layout();
}

#[test]
fn equipped_first_and_cosmetics_match_whole_names_even_in_sets() {
    let _guard = snapshots::lock();
    sample();
    let bot = Bot::new();
    let mut b = Browser::default();
    b.filter(installed(), "weaver".into());
    assert!(b.rows[0].mine && b.rows[1].mine && !b.rows[2].mine);
    b.section = Section::Cosmetics;
    b.filter(installed(), String::new());
    let mut item = SimpleItem {
        name: "Rain Hood II".into(),
        ..Default::default()
    };
    assert!(owned(std::slice::from_ref(&item), "Rain Hood").is_none());
    item.name = " rain HOOD ".into();
    assert_eq!(
        owned(std::slice::from_ref(&item), "Rain Hood"),
        Some("Owned")
    );
    item.equipped = true;
    bot.state.inventory.write().push(item);
    assert_eq!(b.rows.len(), 4);
    assert!(b.rows[3].badge(&bot, &Ranks::new()).is_none());
    for row in &b.rows[..3] {
        assert_eq!(row.badge(&bot, &Ranks::new()).as_deref(), Some("Wearing"));
    }
}

#[test]
fn actual_rank_only_matches_explicit_numeric_game_data() {
    let _guard = snapshots::lock();
    sample();
    let bot = Bot::new();
    let e = installed().list(Section::Reputations).next().unwrap();
    let row = Row::new(e, "");
    assert_eq!(e.advice, "Rank 3 for Mist.");
    assert!(
        row.badge(&bot, &ranks(&[json!({"sName":"Rainmakers","iReqRep":99})]))
            .is_none()
    );
    assert_eq!(
        row.badge(&bot, &ranks(&[json!({"sName":"RAINMAKERS","iRank":2})]))
            .as_deref(),
        Some("Your rank 2")
    );
}

#[test]
fn only_a_click_on_a_valid_map_requests_travel() {
    sample();
    let mut maps = installed().list(Section::Farming);
    let row = Row::new(maps.next().unwrap(), "");
    assert!(destination(maps.next().unwrap()).is_none());
    let ctx = Context::default();
    let run = |events, logged_in| {
        let mut action = None;
        let mut out = ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                action = draw(ui, &row, true, None, logged_in);
            },
        );
        out.textures_delta.clear();
        (out, action)
    };
    assert!(run(vec![], false).1.is_none());
    let (out, action) = run(vec![], true);
    assert!(action.is_none());
    let at = point(&out, "Travel to /orchard");
    assert!(run(click(at, true), true).1.is_none());
    assert_eq!(run(click(at, false), true).1, Some("orchard"));
}

#[test]
fn thousands_of_entries_only_lay_out_the_viewport() {
    install(vec![
        entry("class", "Weaver", "Thread", "Make a spool.");
        3000
    ]);
    let mut b = Browser::default();
    b.filter(installed(), String::new());
    let ctx = Context::default();
    for offset in [0., 160000.] {
        let mut count = 0;
        let mut out = ctx.run_ui(RawInput::default(), |ui| {
            b.visible(
                ui,
                Rect::from_min_size(egui::pos2(0., offset), egui::vec2(320., 400.)),
                |ui, _, _| {
                    count += 1;
                    ui.label("Make a spool.");
                },
            );
        });
        out.textures_delta.clear();
        assert!((1..50).contains(&count));
        assert!(b.offsets.windows(2).all(|w| w[0] < w[1]));
    }
}

#[test]
#[ignore = "local preview under target"]
fn render_tips() {
    use egui_kittest::{TestRenderer, wgpu::WgpuTestRenderer};
    let _guard = snapshots::lock();
    snapshots::reset_layout();
    sample();
    let mut f = snapshots::Fixture::new(true);
    let mut player = f.bot.player_snapshot();
    player.class_name = "Weaver".into();
    f.bot.state.update_player(player);
    f.ui.tools.tips.open = true;
    let ctx = Context::default();
    let mut renderer = WgpuTestRenderer::new();
    for i in 0..8 {
        let mut out = pass(&ctx, &mut f, vec![]);
        renderer.handle_delta(&mut out.textures_delta);
        if i == 7 {
            assert!(
                snapshots::drawn_text(&out)
                    .iter()
                    .any(|s| s == "Your class")
            );
            renderer
                .render(&ctx, &out)
                .unwrap()
                .save(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/tips.png"))
                .unwrap();
        }
    }
    snapshots::reset_layout();
}
