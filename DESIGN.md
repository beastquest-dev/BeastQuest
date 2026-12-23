# BeastQuest design system

Every window in BeastQuest follows this file. The values live in one place,
`egui_ui/src/theme.rs` (`Palette`, `Type`, `Space`, `Pad`, `Radius`, `Line`, `Motion`,
`Elevation`), and the components below are the functions in that file. Tool code names a token
or calls a component; it never writes a color, size, radius or margin of its own. A test holds
that line (see "How this is enforced").

The look: flat Apple dark gray, matte. No gradients, no glow, no gloss. System font. Corners
between 8 and 12 points on anything you can press or that holds content. Filled buttons are a
muted matte gold; the accent is a muted amber. Quiet surfaces, one gold action per view.

## Color roles

Hex values are what `theme.rs` holds today. Text pairs are held to WCAG 2.1 AA (4.5:1 for
text, 3:1 for control edges and meters) by `every_color_pair_in_use_meets_wcag_aa`, which
prints every pair it checks.

### Surfaces

| Token | Hex | Use |
|---|---|---|
| `BG_BASE` | `#1C1C1E` | Window and panel background, the sidebar |
| `BG_SURFACE` | `#242426` | Cards and group boxes inside a window |
| `BG_ROW_ALT` | `#2A2A2C` | Every other list row |
| `BG_ELEVATED` | `#2C2C2E` | Headers, popovers, the tour card |
| `BG_BUTTON` / `BG_DROPDOWN` | `#2C2C2E` | Secondary buttons and dropdowns at rest |
| `BG_BUTTON_HOVER` / `BG_DROPDOWN_HOVER` | `#3A3A3C` | Same, under the pointer |
| `BG_BUTTON_ACTIVE` | `#242426` | Secondary button while pressed |
| `BG_INPUT` | `#141416` | Text fields, meter tracks |
| `BG_PILL` | `#18181A` | Status chips |
| `SCRIM` | black at 150/255 | Behind modal dialogs and the tour |
| `SHADOW` | black at 110/255 | Window, popover and menu shadows only |

### Text

| Token | Hex | Use | Weakest pair |
|---|---|---|---|
| `TEXT_TITLE` | `#F2F2F7` | Window titles, headings, selected rows | 9.58:1 on `ACCENT_SELECT` |
| `TEXT_PRIMARY` | `#EBEBF0` | Body text, labels, button text | 9.00:1 on `ACCENT_SELECT` |
| `TEXT_MUTED` | `#A8A8AE` | Hints, secondary lines, idle tab labels | 4.52:1 on `ACCENT_SELECT` |
| `TEXT_FAINT` | `#939399` | Captions on plain surfaces only (never on a button or a selection) | 4.56:1 on `BG_ELEVATED` |
| `TEXT_DISABLED` | `#6C6C72` | Disabled labels (WCAG exempts disabled controls) | not checked |

### Accent and state

| Token | Hex | Use |
|---|---|---|
| `ACCENT_PRIMARY` | `#B08E52` | Fill of the one primary button |
| `ACCENT_PRIMARY_HOVER` | `#BE9C60` | Its hover |
| `ACCENT_PRIMARY_ACTIVE` | `#A4844C` | Its pressed state |
| `ON_ACCENT` | `#1C1812` | Text on any gold fill (5.03:1 at its weakest, on the pressed gold) |
| `ACCENT_BRAND` | `#C9A462` | Selection edge, the active nav row mark, tour highlight |
| `ACCENT_SELECT` | `#463D2C` | Selected row or tile fill |
| `BORDER_FOCUS` | `#C9A462` | The keyboard focus ring |
| `BORDER_SUBTLE` | `#343437` | Dividers inside a surface |
| `BORDER_STRONG` | `#444447` | Window and card edges (decorative) |
| `BORDER_CONTROL` | `#76767C` | Outline of anything you can press or type in (3.09:1 at its weakest, on `BG_ELEVATED`) |
| `BORDER_HOVER` | `#96969C` | That outline under the pointer |
| `SUCCESS` / `SUCCESS_BG` | `#62C47C` / `#223A2A` | Running, done, ticked |
| `WARNING` / `WARNING_BG` | `#E8C84C` / `#4E421A` | Needs a look, Medium risk, not available yet |
| `DANGER` / `DANGER_BG` / `DANGER_BORDER` | `#F4867E` / `#422222` / `#7A3836` | Destructive actions, High and Blocked risk, errors |
| `METER_OK` / `METER_PROGRESS` | `#4CA064` / `#4080D4` | Meter fills (3:1 on their track) |
| `HP_FILL` / `MP_FILL` / `TARGET_FILL` | `#C4403A` / `#4080D4` / `#D67638` | Game bars |
| `DATA_*` | see `theme.rs` | Item rarity and packet kinds in lists, each 4.5:1 on every list surface |

## Type

The system sans font, one scale. Weight, not size, makes most of the hierarchy.

| Token | Points | Use |
|---|---|---|
| `Type::CAPTION` | 12 | Step counters, chip text, small print |
| `Type::NOTE` | 13 | Secondary lines in tiles and lists |
| `Type::BODY` / `Type::BUTTON` | 14 | Everything else |
| `Type::TITLE` | 15 | Window header titles, question headings |
| `Type::BRAND` | 16 | The BeastQuest mark |
| `Type::SUBHEADING` | 17 | Card titles in the tour and course |
| `Type::HEADING` | 19 | Dialog and first-screen titles |
| `Type::MONO` | 13 | Packets, paths, code |

Text at 12 points uses `TEXT_MUTED` or brighter; `TEXT_FAINT` only at 12 points on a plain
surface, where it still clears 4.5:1.

## Spacing, size, radius, line

- `Space`: `XXS 2`, `XS 4`, `SM 6`, `MD 10`, `LG 14`, `XL 20`, `XXL 28`. Gaps come from this
  scale or from `ui.spacing().item_spacing`, never a bare number.
- Control heights: `Space::CONTROL_H 28` (buttons, fields), `Space::CONTROL_H_COMPACT 22` (row
  buttons, list rows, chips with a control).
- Padding (`Pad`): `WINDOW 14x12`, `CARD 12x10`, `DIALOG 22`, `POPOVER 18`, `BANNER 14x8`,
  `ROW 10x6`, `HEADER 12x7`, `MENU 6`, `CHIP 6x2`.
- Radius: `MARK 2` (meter fills), `CHIP 4`, `SMALL 6` (list rows), `CONTROL 8` (buttons,
  fields, tiles), `CARD 10`, `WINDOW 12`.
- Line: `HAIRLINE 1` (all edges), `ICON 1.5` (icon strokes), `FOCUS 1.5` (focus ring),
  `EMPHASIS 2` (the selected tile, the tour highlight).

## Elevation

Flat by default. Three shadows, all `SHADOW` black, no colored glow:
`Elevation::WINDOW` (offset 0,6, blur 18) for floating windows, `Elevation::POPOVER` (0,8,
blur 24) for the tour card, setup screen and dialogs, `Elevation::MENU` (0,4, blur 12) for
dropdowns. Docked tools have no shadow; an edge in `BORDER_STRONG` separates them.

## States

| State | Look |
|---|---|
| Rest | Secondary: `BG_BUTTON` fill, `BORDER_CONTROL` hairline. Primary: `ACCENT_PRIMARY` fill, `ON_ACCENT` bold label |
| Hover | Fill one step lighter (`*_HOVER`), outline `BORDER_HOVER` (gold edge on a primary) |
| Pressed | Fill one step darker (`*_ACTIVE`) |
| Focus | One gold ring (`BORDER_FOCUS`, 1.5 pt, 2 pt outside the control), drawn by `paint_focus_ring` on top of everything. Widgets never draw their own |
| Selected | `ACCENT_SELECT` fill, `ACCENT_BRAND` edge or bar, `TEXT_TITLE` label |
| Disabled | egui's faded look and `TEXT_DISABLED`; a disabled primary loses its gold and is not counted as the view's primary. Say why on hover (`on_disabled_hover_text`) |

## Icons

Line icons drawn in `shell/icons.rs` on a 16 point grid with `Line::ICON` strokes, square
ends, no fills except the status dot and the tick disc. One color per icon: `TEXT_MUTED` at
rest, `TEXT_PRIMARY` on hover, `ACCENT_BRAND` when its row is selected, `DANGER` for remove.
Icon-only buttons use `icons::icon_button` or `icons::row_icon_button` and always carry a spoken
name (`icons::spoken`) and a hover hint. No text glyphs (`x`, `v`, `^`, `↻`) as icons.

## Motion

One duration, `Motion::STANDARD` (0.12 s), for egui's own fades and the collapse of a header.
Nothing else moves. When macOS Reduce Motion is on (`system::prefers_reduced_motion`, read at
start), `apply_motion` sets every animation and scroll animation to zero. No looping or
attention-seeking animation anywhere.

## Components

### Window

`theme::window_frame` plus `theme::window_header`: flat `BG_ELEVATED` header with the title at
`Type::TITLE` bold, then the tool's own buttons, then ? (guide), pop out or dock, close. The
title is the same words as the tool's sidebar label (`every_tool_window_is_titled_with_its_sidebar_label`).
Body padding `Pad::WINDOW`. Esc closes the topmost window (`consume_esc_if_focused`).

### Buttons

- **Primary** (`primary_button`, `primary_btn`): the one main action of a view, filled gold.
  At most one per window or dialog (`primary_buttons_are_counted_per_window`, and every
  picture test fails a view with two).
- **Secondary** (`secondary_button`, `secondary_btn`): every other action.
- **Danger** (`danger_button`): removes or replaces something. Ask first when it cannot be
  undone (`confirm_dialog`).
- **Quiet** (frameless, `TEXT_MUTED`): the way out of a flow, such as Skip, Not now.
- **Row icon** (`icons::row_icon_button`): remove, move up, move down inside a list row.

### Inputs

`text_input`, `multiline_input`, `num_input`, `dropdown`: `BG_INPUT` fill, `BORDER_CONTROL`
hairline, `Radius::CONTROL`, height `Space::CONTROL_H`. Placeholder text in `TEXT_MUTED` says
what goes there. `checkbox` is the only checkbox.

### Lists

`list_box`, `list_row`, `list_text_row`, `reorderable_list_box`: alternate rows on `BG_ROW_ALT`,
selection `ACCENT_SELECT` with a `paint_row_accent_bar` mark, radius `SMALL`. Dense lists use
`comfortable_list`.

### Tabs

`segmented_options` and `segmented_switch` for in-window tabs. The selected tab is the only
gold in its group; idle tabs are `TEXT_MUTED` labels without a frame.

### Cards

`theme::card(ui, title, ..)`: `BG_SURFACE`, `Radius::CARD`, `Pad::CARD`, title in
`TEXT_TITLE` at `Type::TITLE`. A window's sections are cards in one column, or two columns that
stack below 230 points each (`bot_managers::two_columns`).

### Question pages

Farm asks one question per page, in one centered column 460 points wide. Each answer is a
`theme::choice_row`: `BG_SURFACE`, `Radius::CARD`, an optional note in `Type::CAPTION` and an
arrow at the right. The page has at most one gold `theme::wide_button`; quieter ways on are the
text links of `theme::link_row` below it. File names, formats and authors stay in Details. A row
with nothing to say has no second line, and why Run is off is said once, above the rows.

### Empty states

`theme::empty_state(ui, text)`: one muted, wrapped sentence that says what is missing and what
to do next ("Nothing is connected."). Never an empty box with no words.

### Risk labels

Farm and the course use the same four words, colored by level: Low in `TEXT_MUTED`, Medium
in `WARNING`, High and Blocked in `DANGER`. The word is always written out; color is never the
only signal.

### Status chips

`BG_PILL` fill, `Radius::CHIP`, `Pad::CHIP`, `Type::CAPTION` text in the state color
(`SUCCESS` done, `WARNING` not available yet, `TEXT_MUTED` skipped). `status_dot` for the
account tab state: gray logged out, green logged in, ring while a bot runs.

### Meters

`stat_bar`: label left and value right on one line in `Type::CAPTION`, a thin bar below on a
`BG_INPUT` track. Text never sits on the fill.

### Tour and course

The tour card is `BG_ELEVATED`, `Radius::WINDOW`, `Pad::POPOVER`, title at `Type::SUBHEADING`,
over a `SCRIM` that leaves the pointed-at area clear with an `EMPHASIS` gold edge. The course is
an ordinary window (header, close, collapse) that floats beside the game, never dims it and
never takes its clicks. Checklist ticks are a `SUCCESS` check on a `SUCCESS_BG` disc; an open
item is a `BORDER_CONTROL` ring.

## Keyboard

- Tab reaches every control; the gold focus ring shows where you are
  (`tab_focuses_a_control_and_the_ring_follows_it`, picture `tools/proxy-keyboard-focus-normal`).
- Esc closes the topmost window, dialog, setup screen or tour.
- Tour: Right or Enter for Next, Left for Back, Esc to skip. First screen: Tab between answers,
  Space or Enter to pick.
- Nothing a setting can hide removes the only way to undo it: the sidebar collapse button stays
  in the footer, a popped-out tool has a dock button, the tour and setup screen rerun from Help,
  Settings > Game Options and the `help.show` command.

## Do and do not

| Do | Do not |
|---|---|
| `theme::secondary_button(ui, "Copy", [w, Space::CONTROL_H_COMPACT])` | `ui.add_sized([w, 22.0], egui::Button::new("Copy").fill(Color32::from_rgb(..)))` |
| One gold Save; Cancel and Reset are secondary | Save, Load and Apply all gold |
| `icons::row_icon_button(ui, Icon::Close, size, true, true)` | A button labelled `x` |
| `ui.add_space(Space::MD)` | `ui.add_space(9.0)` |
| `RichText::new(hint).color(Palette::TEXT_MUTED)` | `TEXT_FAINT` text on a button or a selected row |
| Risk written as "High", in `DANGER` | A red dot with no word |
| "Nothing is connected." | An empty white box |
| Window title "Shop & Quest Loader" (the sidebar label) | Title "Loaders" in a tool called something else in the sidebar |
| Text in plain words, short sentences, no em dashes | Jargon with no explanation; the old project names |

## How this is enforced

All in `cargo test -p grimlite_egui --lib --release`:

- `theme::tests::every_color_pair_in_use_meets_wcag_aa`: every text and control pair in use.
- `theme::tests::no_raw_design_literals_outside_the_theme`: no raw color, font size, radius,
  margin, spacing, line width or control height in any UI file. Pinned counts, to clear after
  the rebase onto main: `lib.rs` 41 and `tools/scripts.rs` 30 (both are heavily changed on
  main). `mobile.rs` (Android) and the picture harness are skipped.
- `theme::tests::primary_buttons_are_counted_per_window` and the picture tests: one primary
  per view.
- `shell::tests::every_tool_window_is_titled_with_its_sidebar_label`.
- `shell::snapshots::tests::*`: every tool window, the shell, the setup screen, every tour
  step for both audiences, the tour's four first screens and every course chapter, rendered at
  1280x800 and at the 820x560 minimum to `docs/screenshots/design/`. Run with
  `UPDATE_SNAPSHOTS=1` after an intended change and look at the pictures before committing.
- Plain-words tests on the setup screen, the tour and the course: no em dashes, none of the
  old project names in user-visible text.
