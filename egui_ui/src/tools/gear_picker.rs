//! Compare owned gear. Only a click on an inventory row can issue a game action.

use crate::theme::{self, Palette, Space, Type};
use egui::{Context, RichText, Ui};
use grimlite_bot::Bot;
use grimlite_bot::engine::boosts::{Goal, Location, Owned, Pick, SlotPicks, Wardrobe};
use grimlite_bot::guide;
use grimlite_bot::state::{PlayerSnapshot, SimpleItem, parse_simple_item};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

#[derive(Default)]
struct House {
    items: Vec<SimpleItem>,
    pending: Option<mpsc::Receiver<Vec<SimpleItem>>>,
    last: Option<Instant>,
}

impl House {
    // The state mirror knows house capacity only. Read the same list as InHouse,
    // off the UI thread, with at most one request in flight.
    fn refresh(&mut self, bot: &Arc<Bot>) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(items) => self.items = items,
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => self.items.clear(),
            }
            self.pending = None;
        }
        if self
            .last
            .is_some_and(|time| time.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        let Some(flash) = bot.flash() else { return };
        let bot = bot.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.last = Some(Instant::now());
        let _ = std::thread::Builder::new()
            .name("gear-house".into())
            .spawn(move || {
                // No game message says that the bank came, so an opened bank is looked for here.
                grimlite_bot::bank::read(&bot.state, &flash);
                if let Ok(items) = flash.get::<Vec<serde_json::Value>>("world.myAvatar.houseitems")
                {
                    let _ = tx.send(items.iter().filter_map(parse_simple_item).collect());
                }
            });
    }
}

pub struct GearPicker {
    pub open: bool,
    bot: Arc<Bot>,
    owner: String,
    house: House,
    goal: &'static str,
    target: Option<(i32, String)>,
    race: String,
}

const RACE: &str = "Target race";
const PAIR: &str = "All damage + race";
const GOALS: [&str; 7] = [
    "All damage",
    RACE,
    PAIR,
    "Gold",
    "Experience",
    "Reputation",
    "Class points",
];

impl GearPicker {
    pub fn new(bot: Arc<Bot>) -> Self {
        Self {
            open: false,
            bot,
            owner: String::new(),
            house: House::default(),
            goal: GOALS[0],
            target: None,
            race: String::new(),
        }
    }

    fn sync(&mut self, player: &PlayerSnapshot) {
        if !player.logged_in || self.owner != player.username {
            self.house = House::default();
            self.owner.clone_from(&player.username);
            self.target = None;
            self.race.clear();
        }
        if !player.logged_in {
            return;
        }
        self.house.refresh(&self.bot);
        let id = player.target_mon_map_id;
        let target = if id > 0 && !player.target_is_player {
            self.bot
                .state
                .monsters
                .read()
                .iter()
                .find(|m| m.mon_map_id == id)
                .map(|m| (id, m.race.trim().to_owned()))
        } else {
            None
        };
        // A manual race survives frames on the same target.
        if self.target != target {
            self.race = target
                .as_ref()
                .map(|(_, race)| race.clone())
                .unwrap_or_default();
            self.target = target;
        }
    }

    pub fn show(&mut self, ctx: &Context) {
        if !self.open {
            self.house = House::default();
            return;
        }
        let player = self.bot.player_snapshot();
        self.sync(&player);
        let mut open = self.open;
        crate::show_detached_window_sized(
            ctx,
            "beastquest_gear_picker",
            "Gear Picker",
            [340.0, 480.0],
            Some([260.0, 240.0]),
            &mut open,
            |ui| {
                theme::comfortable(ui);
                if !player.logged_in {
                    theme::empty_state(ui, "Log in to compare gear you own.");
                    return;
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.body(ui, &player));
            },
        );
        self.open = open;
    }

    fn body(&mut self, ui: &mut Ui, player: &PlayerSnapshot) {
        let label = ui.label("Goal");
        theme::dropdown(ui, "gear-goal", self.goal, ui.available_width(), |ui| {
            for goal in GOALS {
                ui.selectable_value(&mut self.goal, goal, goal);
            }
        })
        .response
        .labelled_by(label.id)
        .on_hover_text("Choose a boost to compare");
        if matches!(self.goal, RACE | PAIR) {
            let label = ui.label("Monster race");
            theme::text_input(
                ui,
                &mut self.race,
                "Target a monster or type a race",
                ui.available_width(),
            )
            .labelled_by(label.id)
            .on_hover_text("Follows the current monster. Type a race to compare another.");
        }
        let state = &self.bot.state;
        if !state.bank_loaded() {
            ui.label(RichText::new("bank not read yet").color(Palette::WARNING))
                .on_hover_text("Open the bank in the game to include its contents.");
        }
        ui.add_space(Space::XS);
        let race = self.race.trim();
        if matches!(self.goal, RACE | PAIR) && race.is_empty() {
            theme::empty_state(ui, "Target a monster or enter its race above.");
            return;
        }
        let inventory = state.inventory_list();
        // Bank lists can be large. Keep only tagged items in the frame snapshot.
        let bank: Vec<_> = state
            .bank
            .read()
            .iter()
            .filter(|item| !item.meta.is_empty())
            .cloned()
            .collect();
        let wardrobe = Wardrobe {
            inventory: &inventory,
            bank: &bank,
            house: &self.house.items,
            level: player.level,
            member: player.member,
        };
        let goal = match self.goal {
            RACE | PAIR => Goal::Race(race),
            "Gold" => Goal::Gold,
            "Experience" => Goal::Experience,
            "Reputation" => Goal::Reputation,
            "Class points" => Goal::ClassPoints,
            _ => Goal::AllDamage,
        };
        let result = wardrobe.suggest(goal);
        if self.goal == PAIR {
            ui.label(
                RichText::new("How these boosts combine is unconfirmed.").color(Palette::WARNING),
            );
            if let Some([all, target]) = wardrobe.all_and_race(race) {
                self.slot(ui, &all, "All damage", &inventory);
                self.slot(ui, &target, race, &inventory);
            } else {
                theme::empty_state(
                    ui,
                    "No matching pair yet. You need all damage and race damage in different slots.",
                );
            }
        } else if result.slots.is_empty() {
            theme::empty_state(
                ui,
                "No wearable match in the items read so far. Try another goal.",
            );
            checked(ui, &inventory);
        } else {
            for row in &result.slots {
                self.slot(ui, row, "", &inventory);
            }
        }
        for gear in result.unclear {
            ui.label(
                RichText::new(format!(
                    "{} · {} · unclear boost (Dmg or All)",
                    gear.item.name,
                    location(gear)
                ))
                .size(Type::NOTE)
                .color(Palette::TEXT_MUTED),
            );
        }
    }

    fn slot(&self, ui: &mut Ui, row: &SlotPicks<'_>, kind: &str, inventory: &[SimpleItem]) {
        let mut title = row.slot.to_owned();
        title[..1].make_ascii_uppercase();
        if !kind.is_empty() {
            title.push_str(" · ");
            title.push_str(kind);
        }
        theme::card(ui, &title, |ui| {
            self.item(ui, row.best, false, inventory);
            if let Some(second) = row.runner_up {
                ui.separator();
                self.item(ui, second, true, inventory);
            }
        });
    }

    fn item(&self, ui: &mut Ui, pick: Pick<'_>, second: bool, inventory: &[SimpleItem]) {
        let gear = pick.gear;
        let item = gear.item;
        let hits = guide::installed().lookup(guide::Kind::Item, Some(item.id), &item.name);
        if item_row(ui, pick, second, &hits, inventory) {
            self.bot
                .spawn_flash_action("equipItem", vec![item.name.as_str().into()]);
        }
    }
}

fn location(gear: Owned<'_>) -> &'static str {
    match gear.location {
        Location::Inventory if gear.equipped() => "Equipped",
        Location::Inventory => "Inventory",
        Location::Bank => "Bank",
        Location::House => "House",
    }
}

fn item_row(
    ui: &mut Ui,
    pick: Pick<'_>,
    second: bool,
    advice: &[guide::Advice<'_>],
    inventory: &[SimpleItem],
) -> bool {
    let gear = pick.gear;
    let name = &gear.item.name;
    let clicked = ui
        .horizontal_wrapped(|ui| {
            if second {
                ui.label(
                    RichText::new("Runner-up")
                        .size(Type::NOTE)
                        .color(Palette::TEXT_MUTED),
                );
            }
            ui.label(RichText::new(name).strong());
            let percent = format!("{:.2}", pick.percent);
            let percent = percent.trim_end_matches('0').trim_end_matches('.');
            ui.label(
                RichText::new(format!("+{percent}%"))
                    .strong()
                    .color(Palette::SUCCESS),
            );
            ui.label(location(gear));
            if gear.location != Location::Inventory || gear.equipped() {
                return false;
            }
            // The game's equipItem selects the first case-insensitive name match.
            let key = name.to_lowercase();
            if inventory
                .iter()
                .any(|other| other.id != gear.item.id && other.name.to_lowercase() == key)
            {
                ui.label(RichText::new("Shared name. Equip in game.").color(Palette::WARNING));
                return false;
            }
            ui.push_id((gear.item.id, gear.item.char_item_id), |ui| {
                let label = format!("Equip {name}");
                let response =
                    theme::secondary_button(ui, "Equip", [64.0, Space::CONTROL_H_COMPACT]);
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label)
                });
                response.on_hover_text(label).clicked()
            })
            .inner
        })
        .inner;
    for hit in advice {
        ui.label(
            RichText::new(hit.display_line())
                .size(Type::NOTE)
                .color(Palette::TEXT_MUTED),
        );
    }
    clicked
}

#[cfg(test)]
mod tests;

/// What was looked at when nothing matched: the owner's wearable items, worn ones first.
fn checked(ui: &mut Ui, inventory: &[SimpleItem]) {
    let mut gear: Vec<&SimpleItem> = inventory
        .iter()
        .filter(|item| !matches!(item.category.as_str(), "Item" | "Resource" | "Quest Item" | "Note"))
        .collect();
    gear.sort_by_key(|item| (!item.equipped, item.category.clone(), item.name.clone()));
    ui.add_space(Space::SM);
    ui.label(
        RichText::new(format!(
            "Checked {} inventory items. {} can be worn, and none has a boost for this goal.",
            inventory.len(),
            gear.len()
        ))
        .small()
        .color(Palette::TEXT_MUTED),
    );
    for item in gear {
        let worn = if item.equipped { "  ·  worn" } else { "" };
        ui.label(format!("{}  ·  {}{worn}", item.category, item.name));
    }
}
