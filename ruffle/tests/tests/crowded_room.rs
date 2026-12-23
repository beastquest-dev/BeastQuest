//! AQW build: a crowded room that runs offline, to tell whether a change makes the game faster.
//!
//! The room is a movie made here (no game file, login or server): 54 animated characters of 12
//! kinds, built like the game's (nested clips for limbs, glowing weapons, blended capes and
//! highlights, some only breathing, some with an aura), skill effects, a background with gradients, and a script
//! that leaves garbage behind every frame. It is the same movie, frame by frame, every time.
//! The player and renderer run it with the switches the app turns on, at 1920x1100, as fast as
//! they can, drawing into a texture.
//!
//! ```text
//! cargo test --release -p tests --features imgtests --test crowded_room -- --ignored --nocapture
//! ```
//!
//! That runs two settings in turns, each time in a process of its own, and reports for both
//! the median frame, the slowest 1% of frames (their mean) and the peak memory, and how the
//! second compares with the first. These come from the real times of each run, stalls and
//! all, and the middle one of the runs is shown. Below them, "quietest" counts each frame with
//! the least it took in any run: steadier on a busy computer, but blind to stalls that don't
//! come back at the same frame. What the second one is:
//! - `AQW_ROOM_AGAINST=NAME=VALUE,...`: the same program with these environment variables;
//! - `AQW_ROOM_OTHER=PATH`: another build of this test (the program `--no-run` prints);
//! - `AQW_ROOM_SLOWER=5`: the same, with every frame counted as 5% longer, to see that such a
//!   change shows;
//! - none of them: the same again, which shows how far apart two equal runs come out.
//!
//! How far to trust it (M3 Max with other programs busy, 20261221, five times equal against
//! equal): the change came out between -1.4% and +2.2% for the median, -3.1% and +2.5% for the
//! slowest 1%, and within 0.3% for memory; frames counted as 5% longer gave +4.4% and +6.4%. So
//! repeat it before believing less than 3% on the median or 5% on the slowest 1%. Go by the
//! change only: the times themselves were up to 13% apart (median) from one time to the next.
//!
//! Last it says how many render passes and copies a frame took, to compare with the game's.
//!
//! `AQW_ROOM_ROUNDS` (8) and `AQW_ROOM_FRAMES` (500) make it longer or shorter, and
//! `AQW_ROOM_PICTURE=PATH` saves the last frame as a PNG.

#![cfg(feature = "imgtests")]

use ruffle_core::backend::log::LogBackend;
use ruffle_core::limits::ExecutionLimit;
use ruffle_core::swf::avm2::types as abc;
use ruffle_core::swf::{self, Fixed8, Fixed16, Twips};
use ruffle_core::tag_utils::SwfMovieData;
use ruffle_core::{LoadBehavior, Player, PlayerBuilder};
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::target::TextureTarget;
use ruffle_render_wgpu::wgpu;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const CHILD: &str = "AQW_ROOM_CHILD";
/// What the app turns on when AQW is played (`DEFAULT_ON` in the app's `mugetsu.rs`), and its
/// edge smoothing.
const APP_SWITCHES: [&str; 9] = [
    "RUFFLE_LEAN_SCRIPTS",
    "RUFFLE_LEAN_FRAMES",
    "RUFFLE_LEAN_RENDER",
    "RUFFLE_PAGE_BLENDS",
    "RUFFLE_SHAPE_UPLOADS",
    "RUFFLE_PICK_BOUNDS",
    "RUFFLE_SHARP_SNAPSHOTS",
    "RUFFLE_EARLY_SCRIPTS",
    "RUFFLE_FLASH_AA",
];

const STAGE: (i32, i32) = (960, 550);
const KINDS: u16 = 12;
const CHARACTERS: u16 = 54;
/// How many characters have a glow around all of them, which takes render passes of its own.
const AURAS: u16 = 4;
/// Objects and arrays the script makes and drops in a frame, in pairs (at most 32767).
const GARBAGE: i16 = 8000;
/// Frames before the measured ones: shapes are prepared and pools fill up.
const WARM_UP: usize = 60;

// --- The movie ------------------------------------------------------------------------------

/// A random number generator (xorshift): the same room every time.
struct Random(u32);

impl Random {
    fn below(&mut self, end: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % end
    }

    fn between(&mut self, least: f64, most: f64) -> f64 {
        least + (most - least) * f64::from(self.below(10_000)) / 10_000.0
    }

    fn color(&mut self, alpha: u8) -> swf::Color {
        swf::Color {
            r: 40 + self.below(200) as u8,
            g: 40 + self.below(200) as u8,
            b: 40 + self.below(200) as u8,
            a: alpha,
        }
    }
}

fn px(pixels: f64) -> Twips {
    Twips::new((pixels * 20.0).round() as i32)
}

/// Scaled, turned (in degrees) and moved.
fn matrix(x: f64, y: f64, scale: (f64, f64), degrees: f64) -> swf::Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    swf::Matrix {
        a: Fixed16::from_f64(cos * scale.0),
        b: Fixed16::from_f64(sin * scale.0),
        c: Fixed16::from_f64(-sin * scale.1),
        d: Fixed16::from_f64(cos * scale.1),
        tx: px(x),
        ty: px(y),
    }
}

/// An uneven closed curve around the middle, `width` x `height` pixels.
fn blob(id: u16, random: &mut Random, width: f64, height: f64, fill: swf::FillStyle) -> swf::Shape {
    let corners = 6 + random.below(9);
    let points: Vec<(i32, i32)> = (0..corners * 2)
        .map(|i| {
            let angle = f64::from(i) * std::f64::consts::PI / f64::from(corners);
            let reach = if i % 2 == 0 {
                random.between(0.6, 0.8)
            } else {
                random.between(0.8, 1.0)
            };
            (
                (angle.cos() * reach * width * 10.0) as i32,
                (angle.sin() * reach * height * 10.0) as i32,
            )
        })
        .collect();
    let bounds = swf::Rectangle {
        x_min: px(-width / 2.0),
        x_max: px(width / 2.0),
        y_min: px(-height / 2.0),
        y_max: px(height / 2.0),
    };
    let start = points[0];
    let mut shape = vec![swf::ShapeRecord::StyleChange(Box::new(
        swf::StyleChangeData {
            move_to: Some(swf::Point::new(Twips::new(start.0), Twips::new(start.1))),
            fill_style_0: None,
            fill_style_1: Some(1),
            line_style: None,
            new_styles: None,
        },
    ))];
    let step = |from: (i32, i32), to: (i32, i32)| {
        swf::PointDelta::new(Twips::new(to.0 - from.0), Twips::new(to.1 - from.1))
    };
    for i in (0..points.len()).step_by(2) {
        let (from, control) = (points[i], points[i + 1]);
        let to = points[(i + 2) % points.len()];
        shape.push(swf::ShapeRecord::CurvedEdge {
            control_delta: step(from, control),
            anchor_delta: step(control, to),
        });
    }
    swf::Shape {
        version: 4,
        id,
        shape_bounds: bounds.clone(),
        edge_bounds: bounds,
        flags: swf::ShapeFlag::empty(),
        styles: swf::ShapeStyles {
            fill_styles: vec![fill],
            line_styles: vec![],
        },
        shape,
    }
}

fn gradient(random: &mut Random, size: f64, alpha: u8) -> swf::FillStyle {
    let scale = Fixed16::from_f64(size * 20.0 / 32768.0);
    let gradient = swf::Gradient {
        matrix: swf::Matrix::scale(scale, scale),
        spread: swf::GradientSpread::Pad,
        interpolation: swf::GradientInterpolation::Rgb,
        records: [0, 128, 255]
            .map(|ratio| swf::GradientRecord {
                ratio,
                color: random.color(alpha),
            })
            .to_vec(),
    };
    if random.below(2) == 0 {
        swf::FillStyle::LinearGradient(gradient)
    } else {
        swf::FillStyle::RadialGradient(gradient)
    }
}

fn place(
    id: Option<u16>,
    depth: u16,
    matrix: swf::Matrix,
    blend_mode: Option<swf::BlendMode>,
    filters: Option<Vec<swf::Filter>>,
) -> swf::Tag<'static> {
    swf::Tag::PlaceObject(Box::new(swf::PlaceObject {
        version: 3,
        action: id.map_or(
            swf::PlaceObjectAction::Modify,
            swf::PlaceObjectAction::Place,
        ),
        depth,
        matrix: Some(matrix),
        color_transform: None,
        ratio: None,
        name: None,
        clip_depth: None,
        class_name: None,
        filters,
        background_color: None,
        blend_mode,
        clip_actions: None,
        has_image: false,
        is_bitmap_cached: None,
        is_visible: None,
        amf_data: None,
    }))
}

fn glow(random: &mut Random) -> swf::Filter {
    let blur = Fixed16::from_f64(random.between(4.0, 10.0));
    swf::Filter::GlowFilter(Box::new(swf::GlowFilter {
        color: random.color(255),
        blur_x: blur,
        blur_y: blur,
        strength: Fixed8::from_f64(1.5),
        flags: swf::GlowFilterFlags::COMPOSITE_SOURCE | swf::GlowFilterFlags::from_passes(1),
    }))
}

fn blur(size: f64) -> swf::Filter {
    swf::Filter::BlurFilter(Box::new(swf::BlurFilter {
        blur_x: Fixed16::from_f64(size),
        blur_y: Fixed16::from_f64(size),
        flags: swf::BlurFilterFlags::from_passes(1),
    }))
}

struct Movie {
    random: Random,
    next_id: u16,
    tags: Vec<swf::Tag<'static>>,
}

impl Movie {
    fn id(&mut self) -> u16 {
        self.next_id += 1;
        self.next_id
    }

    fn shape(&mut self, width: f64, height: f64, alpha: u8) -> u16 {
        let id = self.id();
        let fill = if self.random.below(3) == 0 {
            gradient(&mut self.random, width.max(height), alpha)
        } else {
            swf::FillStyle::Color(self.random.color(alpha))
        };
        let shape = blob(id, &mut self.random, width, height, fill);
        self.tags.push(swf::Tag::DefineShape(Box::new(shape)));
        id
    }

    fn sprite(&mut self, frames: Vec<Vec<swf::Tag<'static>>>) -> u16 {
        let id = self.id();
        let num_frames = frames.len() as u16;
        let mut tags = Vec::new();
        for frame in frames {
            tags.extend(frame);
            tags.push(swf::Tag::ShowFrame);
        }
        self.tags.push(swf::Tag::DefineSprite(swf::Sprite {
            id,
            num_frames,
            tags,
        }));
        id
    }

    /// A clip of a few shapes on top of each other: one piece of gear.
    fn part(&mut self, width: f64, height: f64, alpha: u8) -> u16 {
        let shapes = 2 + self.random.below(4) as u16;
        let frame = (0..shapes)
            .map(|i| {
                let size = 1.0 - f64::from(i) * 0.18;
                let shape = self.shape(width * size, height * size, alpha);
                let (x, y) = (
                    self.random.between(-0.1, 0.1) * width,
                    self.random.between(-0.1, 0.1) * height,
                );
                place(
                    Some(shape),
                    i + 1,
                    matrix(x, y, (1.0, 1.0), 0.0),
                    None,
                    None,
                )
            })
            .collect();
        self.sprite(vec![frame])
    }

    /// A character. `kind` decides how it moves: a third fight or run, a third stand and
    /// breathe (tiny changes of scale), a third do something in between.
    fn character(&mut self, kind: u16) -> u16 {
        use swf::BlendMode;
        // (Where, how large, how far it swings, its blend mode, whether it glows.)
        let glows = kind % 3 != 1;
        let parts = [
            (
                (0.0, 52.0),
                (60.0, 14.0),
                0.0,
                Some(BlendMode::Multiply),
                false,
            ), // shadow
            ((-14.0, -4.0), (44.0, 78.0), 5.0, None, false), // cape
            (
                (-14.0, -4.0),
                (40.0, 70.0),
                5.0,
                Some(BlendMode::Overlay),
                false,
            ),
            ((-8.0, 34.0), (14.0, 34.0), 22.0, None, false), // legs
            ((8.0, 34.0), (14.0, 34.0), -22.0, None, false),
            ((0.0, 0.0), (32.0, 44.0), 3.0, None, false), // body
            (
                (0.0, 2.0),
                (26.0, 34.0),
                3.0,
                Some(BlendMode::HardLight),
                false,
            ),
            // Highlights on the same spot, as the game's characters have them: each lies on
            // what was drawn just before, so hardly any can share a render pass.
            (
                (0.0, -2.0),
                (24.0, 30.0),
                3.0,
                Some(BlendMode::Screen),
                false,
            ),
            (
                (0.0, 0.0),
                (22.0, 28.0),
                3.0,
                Some(BlendMode::Overlay),
                false,
            ),
            ((-18.0, 0.0), (12.0, 36.0), 30.0, None, false), // arms
            ((18.0, 0.0), (12.0, 36.0), -30.0, None, false),
            ((0.0, -36.0), (26.0, 28.0), 4.0, None, false), // head
            ((0.0, -42.0), (30.0, 22.0), 4.0, None, kind % 4 == 0), // helm
            ((26.0, -6.0), (14.0, 84.0), 40.0, None, glows), // weapon
            (
                (26.0, -6.0),
                (18.0, 90.0),
                40.0,
                Some(BlendMode::Add),
                false,
            ),
        ];
        let clips: Vec<u16> = parts
            .iter()
            .map(|(_, (width, height), _, blend, _)| {
                let alpha = if blend.is_some() { 150 } else { 255 };
                self.part(*width, *height, alpha)
            })
            .collect();
        let filters: Vec<_> = parts
            .iter()
            .map(|part| part.4.then(|| vec![glow(&mut self.random)]))
            .collect();
        let frames = 16 + kind * 2;
        let swing = [1.0, 0.0, 0.3][usize::from(kind % 3)];
        let timeline = (0..frames)
            .map(|frame| {
                let turn = f64::from(frame) / f64::from(frames) * std::f64::consts::TAU;
                (0..parts.len())
                    .map(|i| {
                        let ((x, y), _, reach, blend, _) = parts[i];
                        let phase = (turn + i as f64 * 0.4).sin();
                        // (About one part in 500, as when a clip breathes.)
                        let breath = 1.0 + 0.002 * phase;
                        let first = frame == 0;
                        place(
                            first.then_some(clips[i]),
                            i as u16 + 1,
                            matrix(
                                x,
                                y + phase * swing * 3.0,
                                (breath, breath),
                                phase * swing * reach,
                            ),
                            blend.filter(|_| first),
                            filters[i].clone().filter(|_| first),
                        )
                    })
                    .collect()
            })
            .collect();
        self.sprite(timeline)
    }

    /// A skill effect: blurred and brightening pieces that turn and grow on top of each other,
    /// over and over.
    fn effect(&mut self) -> u16 {
        const PIECES: u16 = 10;
        let clips: Vec<u16> = (0..PIECES).map(|_| self.part(34.0, 34.0, 170)).collect();
        let timeline = (0..20u16)
            .map(|frame| {
                let out = 4.0 + f64::from(frame) * 0.4;
                (0..PIECES)
                    .map(|i| {
                        let angle = f64::from(i) * std::f64::consts::TAU / f64::from(PIECES);
                        let size = 0.6 + f64::from(frame) * 0.05;
                        let first = frame == 0;
                        let blend = [
                            swf::BlendMode::Add,
                            swf::BlendMode::Screen,
                            swf::BlendMode::Overlay,
                        ][usize::from(i % 3)];
                        place(
                            first.then_some(clips[usize::from(i)]),
                            i + 1,
                            matrix(
                                angle.cos() * out,
                                angle.sin() * out,
                                (size, size),
                                f64::from(frame) * 18.0,
                            ),
                            first.then_some(blend),
                            (first && i % 2 == 0).then(|| vec![blur(6.0)]),
                        )
                    })
                    .collect()
            })
            .collect();
        self.sprite(timeline)
    }
}

/// The movie's class: every frame its `tick` makes `GARBAGE` objects and as many arrays that
/// nothing keeps, and says "tick" to the log.
fn script() -> Vec<u8> {
    use abc::{Index, Op};
    use swf::avm2::write::Writer;

    let strings = [
        "",
        "flash.display",
        "MovieClip",
        "Room",
        "tick",
        "addEventListener",
        "enterFrame",
        "trace",
        "x",
        "y",
    ];
    let string = |text: &str| -> u32 {
        strings.iter().position(|s| *s == text).expect("a string") as u32 + 1
    };
    // (Namespaces: 1 is the unnamed package, 2 is flash.display.)
    let names = [
        (2, "MovieClip"),
        (1, "Room"),
        (1, "tick"),
        (1, "addEventListener"),
        (1, "trace"),
    ];
    let name = |text: &str| -> Index<abc::Multiname> {
        Index::new(names.iter().position(|(_, n)| *n == text).expect("a name") as u32 + 1)
    };
    let code = |ops: &[Op]| {
        let mut bytes = Vec::new();
        let mut writer = Writer::new(&mut bytes);
        for op in ops {
            writer.write_op(op).expect("an instruction");
        }
        bytes
    };

    let script_init = code(&[
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::GetScopeObject { index: 0 },
        Op::GetLex {
            index: name("MovieClip"),
        },
        Op::PushScope,
        Op::GetLex {
            index: name("MovieClip"),
        },
        Op::NewClass {
            index: Index::new(0),
        },
        Op::PopScope,
        Op::InitProperty {
            index: name("Room"),
        },
        Op::ReturnVoid,
    ]);
    let class_init = code(&[Op::ReturnVoid]);
    let constructor = code(&[
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::GetLocal { index: 0 },
        Op::ConstructSuper { num_args: 0 },
        Op::GetLocal { index: 0 },
        Op::PushString {
            value: Index::new(string("enterFrame")),
        },
        Op::GetLocal { index: 0 },
        Op::GetProperty {
            index: name("tick"),
        },
        Op::CallPropVoid {
            index: name("addEventListener"),
            num_args: 2,
        },
        Op::ReturnVoid,
    ]);
    let start = code(&[
        Op::GetLocal { index: 0 },
        Op::PushScope,
        Op::FindPropStrict {
            index: name("trace"),
        },
        Op::PushString {
            value: Index::new(string("tick")),
        },
        Op::CallPropVoid {
            index: name("trace"),
            num_args: 1,
        },
        Op::PushByte { value: 0 },
        Op::SetLocal { index: 2 },
    ]);
    // { x: i, y: [i, i] }
    let body = code(&[
        Op::Label,
        Op::PushString {
            value: Index::new(string("x")),
        },
        Op::GetLocal { index: 2 },
        Op::PushString {
            value: Index::new(string("y")),
        },
        Op::GetLocal { index: 2 },
        Op::GetLocal { index: 2 },
        Op::NewArray { num_args: 2 },
        Op::NewObject { num_args: 2 },
        Op::Pop,
        Op::IncLocalI { index: 2 },
    ]);
    let test = code(&[Op::GetLocal { index: 2 }, Op::PushShort { value: GARBAGE }]);
    // (An offset counts from the end of its instruction, which is always 4 bytes long.)
    let jump = code(&[Op::Jump {
        offset: body.len() as i32,
    }]);
    let again = code(&[Op::IfLt {
        offset: -((body.len() + test.len() + 4) as i32),
    }]);
    let tick = [start, jump, body, test, again, code(&[Op::ReturnVoid])].concat();

    let any = Index::new(0);
    let method = |params: usize| abc::Method {
        name: Index::new(0),
        params: vec![
            abc::MethodParam {
                name: None,
                kind: any,
                default_value: None,
            };
            params
        ],
        return_type: any,
        flags: abc::MethodFlags::empty(),
        body: None,
    };
    let bodies = [script_init, class_init, constructor, tick];
    let file = abc::AbcFile {
        major_version: 46,
        minor_version: 16,
        constant_pool: abc::ConstantPool {
            ints: vec![],
            uints: vec![],
            doubles: vec![],
            strings: strings.iter().map(|s| s.as_bytes().to_vec()).collect(),
            namespaces: ["", "flash.display"]
                .map(|package| abc::Namespace::Package(Index::new(string(package))))
                .to_vec(),
            namespace_sets: vec![],
            multinames: names
                .iter()
                .map(|(namespace, name)| abc::Multiname::QName {
                    namespace: Index::new(*namespace),
                    name: Index::new(string(name)),
                })
                .collect(),
        },
        methods: vec![method(0), method(0), method(0), method(1)],
        metadata: vec![],
        instances: vec![abc::Instance {
            name: name("Room"),
            super_name: name("MovieClip"),
            is_sealed: false,
            is_final: false,
            is_interface: false,
            protected_namespace: None,
            interfaces: vec![],
            init_method: Index::new(2),
            traits: vec![abc::Trait {
                name: name("tick"),
                kind: abc::TraitKind::Method {
                    disp_id: 0,
                    method: Index::new(3),
                },
                metadata: vec![],
                is_final: false,
                is_override: false,
            }],
        }],
        classes: vec![abc::Class {
            init_method: Index::new(1),
            traits: vec![],
        }],
        scripts: vec![abc::Script {
            init_method: Index::new(0),
            traits: vec![abc::Trait {
                name: name("Room"),
                kind: abc::TraitKind::Class {
                    slot_id: 0,
                    class: Index::new(0),
                },
                metadata: vec![],
                is_final: false,
                is_override: false,
            }],
        }],
        method_bodies: bodies
            .into_iter()
            .enumerate()
            .map(|(i, code)| abc::MethodBody {
                method: Index::new(i as u32),
                max_stack: 8,
                num_locals: 4,
                init_scope_depth: 0,
                max_scope_depth: 8,
                code,
                exceptions: vec![],
                traits: vec![],
            })
            .collect(),
    };
    let mut bytes = Vec::new();
    Writer::new(&mut bytes).write(file).expect("the script");
    bytes
}

fn room() -> SwfMovieData {
    let mut movie = Movie {
        random: Random(20_261_222),
        next_id: 0,
        tags: Vec::new(),
    };
    let (width, height) = (f64::from(STAGE.0), f64::from(STAGE.1));
    let mut stage = Vec::new();
    // The map: large pieces that don't move.
    for depth in 1..=24u16 {
        let shape = movie.shape(420.0, 300.0, 255);
        let (x, y) = (
            movie.random.between(0.0, width),
            movie.random.between(0.0, height),
        );
        stage.push(place(
            Some(shape),
            depth,
            matrix(x, y, (1.0, 1.0), 0.0),
            None,
            None,
        ));
    }
    let kinds: Vec<u16> = (0..KINDS).map(|kind| movie.character(kind)).collect();
    for i in 0..CHARACTERS {
        let (column, row) = (i % 14, i / 14);
        let size = movie.random.between(0.8, 1.3);
        // (Half of them look the other way.)
        let side = if movie.random.below(2) == 0 {
            size
        } else {
            -size
        };
        let x = 50.0 + f64::from(column) * 66.0 + movie.random.between(-16.0, 16.0);
        let aura = (i % 4 == 0 && i / 4 < AURAS).then(|| vec![glow(&mut movie.random)]);
        let y = 130.0 + f64::from(row) * 105.0 + movie.random.between(-12.0, 12.0);
        stage.push(place(
            Some(kinds[usize::from(i % KINDS)]),
            100 + i,
            matrix(x, y, (side, size), 0.0),
            None,
            aura,
        ));
    }
    for i in 0..6u16 {
        let effect = movie.effect();
        let x = 120.0 + f64::from(i) * 145.0;
        let y = movie.random.between(150.0, 450.0);
        stage.push(place(
            Some(effect),
            200 + i,
            matrix(x, y, (1.0, 1.0), 0.0),
            None,
            None,
        ));
    }

    let script = script();
    let mut tags = vec![swf::Tag::FileAttributes(
        swf::FileAttributes::IS_ACTION_SCRIPT_3,
    )];
    tags.extend(movie.tags);
    tags.push(swf::Tag::DoAbc2(swf::DoAbc2 {
        flags: swf::DoAbc2Flag::empty(),
        name: swf::SwfStr::from_utf8_str("room"),
        data: &script,
    }));
    tags.push(swf::Tag::SymbolClass(vec![swf::SymbolClassLink {
        id: 0,
        class_name: swf::SwfStr::from_utf8_str("Room"),
    }]));
    tags.extend(stage);
    tags.push(swf::Tag::ShowFrame);

    let header = swf::Header {
        compression: swf::Compression::None,
        version: 32,
        stage_size: swf::Rectangle {
            x_min: Twips::ZERO,
            x_max: px(width),
            y_min: Twips::ZERO,
            y_max: px(height),
        },
        frame_rate: Fixed8::from_f32(24.0),
        num_frames: 1,
    };
    let mut bytes = Vec::new();
    swf::write_swf(&header, &tags, &mut bytes).expect("the movie");
    SwfMovieData::from_data(&bytes, "file:///crowded_room.swf".to_string(), None, None)
        .expect("the movie")
}

// --- Running it -----------------------------------------------------------------------------

struct Ticks(Arc<AtomicU32>);

impl LogBackend for Ticks {
    fn avm_trace(&self, message: &str) {
        assert_eq!(message, "tick");
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    fn avm_warning(&self, _: &str) {}
}

struct Room {
    player: Arc<Mutex<Player>>,
    device: wgpu::Device,
    ticks: Arc<AtomicU32>,
}

/// One frame, in ms: scripts and timelines, recording the picture, until the GPU is done.
struct Frame {
    game: f64,
    picture: f64,
    whole: f64,
}

impl Room {
    fn new() -> Option<Self> {
        const SCALE: u32 = 2;
        let size = (STAGE.0 as u32 * SCALE, STAGE.1 as u32 * SCALE);
        let renderer = WgpuRenderBackend::<TextureTarget>::for_offscreen(
            size,
            wgpu::Backends::PRIMARY,
            wgpu::PowerPreference::HighPerformance,
        )
        .inspect_err(|error| eprintln!("skipped: no graphics ({error})"))
        .ok()?;
        let device = renderer.descriptors().device.clone();
        let ticks = Arc::new(AtomicU32::new(0));
        let player = PlayerBuilder::new()
            .with_renderer(renderer)
            .with_log(Ticks(ticks.clone()))
            .with_movie(room())
            .with_load_behavior(LoadBehavior::Blocking)
            .with_viewport_dimensions(size.0, size.1, f64::from(SCALE))
            .with_autoplay(true)
            .build();
        player
            .lock()
            .expect("the player")
            .preload(&mut ExecutionLimit::none());
        Some(Self {
            player,
            device,
            ticks,
        })
    }

    fn frame(&self) -> Frame {
        let mut player = self.player.lock().expect("the player");
        let start = Instant::now();
        let ms = || start.elapsed().as_secs_f64() * 1000.0;
        player.run_frame();
        let game = ms();
        player.render();
        let picture = ms() - game;
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU finishes");
        Frame {
            game,
            picture,
            whole: ms(),
        }
    }

    fn picture(&self) -> image::RgbaImage {
        let mut player = self.player.lock().expect("the player");
        let renderer: &mut dyn std::any::Any = player.renderer_mut();
        renderer
            .downcast_mut::<WgpuRenderBackend<TextureTarget>>()
            .expect("the renderer made above")
            .capture_frame()
            .expect("a picture")
    }
}

/// The room draws something, its script runs once a frame, and it is the same every time
/// (otherwise two runs couldn't be compared).
#[test]
fn the_room_is_the_same_every_time() {
    let pictures = [(); 2].map(|_| {
        let room = Room::new()?;
        for _ in 0..12 {
            room.frame();
        }
        // (The first frame makes the movie's object, which hears `enterFrame` from then on.)
        assert_eq!(room.ticks.load(Ordering::Relaxed), 11);
        Some(room.picture())
    });
    let [Some(first), Some(second)] = pictures else {
        return;
    };
    let colors: std::collections::HashSet<_> = first.pixels().map(|pixel| pixel.0).collect();
    assert!(colors.len() > 1000, "only {} colors", colors.len());
    assert!(first == second, "two runs drew different pictures");
}

fn number(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// The most memory this process ever had, in MB (0 where that isn't known).
fn peak_memory() -> f64 {
    let Ok(output) = Command::new("/usr/bin/footprint")
        .args(["-f", "bytes", &std::process::id().to_string()])
        .output()
    else {
        return 0.0;
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .find_map(|line| line.trim().strip_prefix("phys_footprint_peak:"))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<f64>().ok())
        .map_or(0.0, |bytes| bytes / f64::from(1 << 20))
}

fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 0 {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn slowest_1_percent(mut values: Vec<f64>) -> f64 {
    values.sort_by(|a, b| b.total_cmp(a));
    values.truncate(values.len().div_ceil(100));
    values.iter().sum::<f64>() / values.len() as f64
}

/// Counters of the renderer that tell how much this room is like the game's.
/// In a real town with 10 players (20261221): 231 passes, 171, 84, 4.1 and 0.8.
const COUNTED: [&str; 5] = [
    "passes",
    "copy_blend_page",
    "copy_cab_batch",
    "copy_blend_full",
    "blends_shared",
];

/// Runs the room in this process and prints every frame, for `Run::parse`.
fn measure() {
    use ruffle_render_wgpu::perf_counters;

    let room = Room::new().expect("graphics");
    for _ in 0..WARM_UP {
        room.frame();
    }
    perf_counters::take();
    let slower = 1.0 + number("AQW_ROOM_SLOWER", 0) as f64 / 100.0;
    let frames: Vec<Frame> = (0..number("AQW_ROOM_FRAMES", 500).max(10))
        .map(|_| {
            // (Counted, not waited for: while the program waits the GPU rests and clocks down,
            // which made every frame about 10% longer instead of 5%.)
            let mut frame = room.frame();
            frame.whole *= slower;
            frame
        })
        .collect();
    let counts = perf_counters::take();
    if let Ok(path) = std::env::var("AQW_ROOM_PICTURE") {
        room.picture().save(path).expect("the picture is saved");
    }
    let frame_count = frames.len() as f64;
    for frame in frames {
        println!("frame {} {} {}", frame.whole, frame.game, frame.picture);
    }
    let per_frame = COUNTED.map(|name| {
        let counter = perf_counters::NAMES.iter().position(|n| *n == name);
        f64::from(counts[counter.expect("a counter")]) / frame_count
    });
    println!(
        "counts {}",
        per_frame.map(|count| count.to_string()).join(" ")
    );
    println!("peak {}", peak_memory());
}

/// What one process measured.
struct Run {
    /// The times of each frame: whole, game part, picture part.
    frames: Vec<[f64; 3]>,
    peak: f64,
    /// `COUNTED`, per frame.
    counts: [f64; COUNTED.len()],
}

impl Run {
    fn parse(text: &str) -> Option<Self> {
        fn numbers<const N: usize>(line: &str) -> Option<[f64; N]> {
            let numbers: Vec<f64> = line.split(' ').filter_map(|t| t.parse().ok()).collect();
            numbers.try_into().ok()
        }
        let frames: Vec<[f64; 3]> = text
            .lines()
            .filter_map(|line| line.strip_prefix("frame "))
            .map(numbers)
            .collect::<Option<_>>()?;
        let counts = text.lines().find_map(|line| line.strip_prefix("counts "))?;
        let peak = text.lines().find_map(|line| line.strip_prefix("peak "))?;
        (!frames.is_empty()).then_some(Self {
            frames,
            peak: peak.parse().ok()?,
            counts: numbers(counts)?,
        })
    }

    fn part(&self, part: usize) -> Vec<f64> {
        self.frames.iter().map(|frame| frame[part]).collect()
    }
}

const MEASURES: [&str; 7] = [
    "median frame ms",
    "slowest 1% ms",
    "game part ms",
    "picture part ms",
    "peak memory MB",
    "quietest median",
    "quietest 1%",
];

/// The measures of several runs: the middle one of what each run came to by itself, and the
/// "quietest" two. Frame 100 is the same work in every run, so for those it counts with the
/// least it took in any of them: whatever else the computer was doing only adds to it.
fn sum_up(runs: &[&Run]) -> [f64; MEASURES.len()] {
    let own = |measure: &dyn Fn(&Run) -> f64| median(runs.iter().map(|run| measure(run)).collect());
    let least: Vec<f64> = (0..runs[0].frames.len())
        .map(|frame| {
            runs.iter()
                .map(|run| run.frames[frame][0])
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    [
        own(&|run| median(run.part(0))),
        own(&|run| slowest_1_percent(run.part(0))),
        own(&|run| median(run.part(1))),
        own(&|run| median(run.part(2))),
        own(&|run| run.peak),
        median(least.clone()),
        slowest_1_percent(least),
    ]
}

/// A stall that hits another frame in every run is in the slowest 1%, though not in the
/// quietest one.
#[test]
fn stalls_count() {
    let runs = [3, 50, 120].map(|stalled| Run {
        frames: (0..200)
            .map(|frame| [if frame == stalled { 90.0 } else { 10.0 }, 4.0, 5.0])
            .collect(),
        peak: 100.0,
        counts: [0.0; COUNTED.len()],
    });
    let sums = sum_up(&runs.each_ref());
    // (1% of 200 frames is two: the stalled one and another.)
    assert_eq!(sums, [10.0, 50.0, 4.0, 5.0, 100.0, 10.0, 10.0]);
}

#[test]
#[ignore = "a benchmark, about three minutes"]
fn crowded_room() {
    if std::env::var_os(CHILD).is_some() {
        measure();
        return;
    }
    let this = std::env::current_exe().expect("this program");
    let other = std::env::var_os("AQW_ROOM_OTHER").map_or(this.clone(), Into::into);
    let against = std::env::var("AQW_ROOM_AGAINST").unwrap_or_default();
    let variables: Vec<(&str, &str)> = against
        .split(',')
        .filter(|entry| !entry.is_empty())
        .map(|entry| entry.split_once('=').expect("NAME=VALUE"))
        .collect();
    let run = |second: bool| -> Run {
        let mut command = Command::new(if second { &other } else { &this });
        command.args(["--exact", "crowded_room", "--ignored", "--nocapture"]);
        command.env(CHILD, "1");
        for switch in APP_SWITCHES {
            command.env(switch, "1");
        }
        if second {
            command.envs(variables.iter().copied());
        } else {
            command.env_remove("AQW_ROOM_SLOWER");
        }
        let output = command.output().expect("the room runs");
        Run::parse(&String::from_utf8_lossy(&output.stdout))
            .unwrap_or_else(|| panic!("no result:\n{}", String::from_utf8_lossy(&output.stderr)))
    };

    // In turns, and the one that goes first changes, so that whatever else the computer does
    // falls on both alike.
    let rounds = number("AQW_ROOM_ROUNDS", 8).max(2);
    let mut runs = [Vec::new(), Vec::new()];
    for round in 0..rounds {
        for turn in [round % 2, 1 - round % 2] {
            runs[turn].push(run(turn == 1));
        }
    }
    let change = |[first, second]: [f64; 2]| (second / first - 1.0) * 100.0;
    // Every other round alone, twice: how far apart they come out is how far to trust the whole.
    let sums = |rounds: &dyn Fn(usize) -> bool| {
        runs.each_ref().map(|runs| {
            let chosen: Vec<&Run> = (0..runs.len())
                .filter(|round| rounds(*round))
                .map(|round| &runs[round])
                .collect();
            sum_up(&chosen)
        })
    };
    let all = sums(&|_| true);
    let halves = [sums(&|round| round % 4 < 2), sums(&|round| round % 4 >= 2)];
    eprintln!(
        "\n{rounds} rounds of {} frames\n{:<18}{:>10}{:>10}{:>9}   by halves of the rounds",
        runs[0][0].frames.len(),
        "",
        "first",
        "second",
        "change"
    );
    for (i, name) in MEASURES.iter().enumerate() {
        let of = |[first, second]: &[[f64; MEASURES.len()]; 2]| [first[i], second[i]];
        let [first, second] = of(&all);
        eprintln!(
            "{name:<18}{first:>10.2}{second:>10.2}{:>+8.1}%   {:+.1}% {:+.1}%",
            change([first, second]),
            change(of(&halves[0])),
            change(of(&halves[1])),
        );
    }
    let counts = runs[0][0].counts;
    eprintln!("in a frame:");
    for (name, count) in COUNTED.iter().zip(counts) {
        eprintln!("{name:<18}{count:>10.1}");
    }
}
