//! AQW build: the transforms and quads of a frame's draw chunks are written once, ahead of the
//! frame, instead of one copy pass ahead of each render pass (see
//! `ruffle_render_wgpu::dynamic_transforms`). This checks that the pictures are the same to
//! the bit, and that the copy passes are gone. Skipped where there is no Metal adapter.
//! What it saves:
//! cargo test --release -p ruffle_render_wgpu --test chunk_data -- --ignored --nocapture --test-threads=1

#![cfg(target_os = "macos")]

use ruffle_render::backend::{BitmapCacheEntry, RenderBackend};
use ruffle_render::bitmap::{Bitmap, BitmapFormat, BitmapHandle, PixelRegion, PixelSnapping};
use ruffle_render::commands::{CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::matrix::Matrix;
use ruffle_render::quality::StageQuality;
use ruffle_render::transform::Transform;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::target::TextureTarget;
use ruffle_render_wgpu::wgpu;
use std::num::NonZeroU32;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use swf::{BlendMode, Color, Twips};

const SWITCH: &str = "RUFFLE_CHUNK_COPIES";

/// The pass counters and the environment are the process's: the tests here take turns.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Side {
    backend: WgpuRenderBackend<TextureTarget>,
    bitmap: BitmapHandle,
    cached: Vec<BitmapHandle>,
}

impl Side {
    fn new(copies: bool, size: (u32, u32)) -> Option<Self> {
        // SAFETY: `serial` is held, and only this file's tests are in the process.
        unsafe { std::env::set_var(SWITCH, if copies { "1" } else { "0" }) };
        let mut backend = WgpuRenderBackend::for_offscreen(
            size,
            wgpu::Backends::METAL,
            wgpu::PowerPreference::HighPerformance,
        )
        .ok()?;
        let pixels = (0..32 * 32u32)
            .flat_map(|i| [(i * 7) as u8, (i * 3) as u8, (i / 4) as u8, 255])
            .collect::<Vec<u8>>();
        let bitmap = backend
            .register_bitmap(Bitmap::new(32, 32, BitmapFormat::Rgba, pixels))
            .expect("a bitmap");
        let side = NonZeroU32::new(24).expect("not 0");
        let cached = (0..130)
            .map(|_| backend.create_empty_texture(side, side).expect("a texture"))
            .collect();
        Some(Self {
            backend,
            bitmap,
            cached,
        })
    }

    /// Copy passes opened by `work`: drawn ones and blits.
    fn passes(&mut self, work: impl FnOnce(&mut Self)) -> (u64, u64) {
        let (_, drawn, blits) = wgpu_core::aqw_metal_transfers();
        work(self);
        let (_, drawn_after, blits_after) = wgpu_core::aqw_metal_transfers();
        (drawn_after - drawn, blits_after - blits)
    }
}

fn color(i: u32) -> Color {
    Color {
        r: (i * 37) as u8,
        g: (i * 91) as u8,
        b: (i * 53) as u8,
        a: 120 + (i * 11 % 136) as u8,
    }
}

fn place(i: u32, size: (u32, u32), scale: f32) -> Matrix {
    let mut matrix = Matrix::create_box(
        scale,
        scale * (1.0 + (i % 5) as f32 * 0.2),
        Twips::ZERO,
        Twips::ZERO,
    );
    matrix.tx = Twips::from_pixels(f64::from(i * 211 % size.0));
    matrix.ty = Twips::from_pixels(f64::from(i * 97 % size.1));
    matrix
}

/// `layers` blend layers, each after `draws` rectangles and part of a bitmap (whose quad is
/// made for it).
fn picture(side: &Side, size: (u32, u32), layers: u32, draws: u32, seed: u32) -> CommandList {
    let part = |commands: &mut CommandList, i: u32| {
        commands.render_bitmap(
            side.bitmap.clone(),
            Transform {
                matrix: place(i, size, 1.5),
                ..Default::default()
            },
            i % 2 == 0,
            PixelSnapping::Never,
            PixelRegion::for_region(i % 8, i % 5, 16, 20),
        );
    };
    let mut commands = CommandList::new();
    for layer in 0..layers {
        let i = seed + layer * 13;
        for draw in 0..draws {
            commands.draw_rect(color(i + draw), place(i + draw * 3, size, 20.0));
        }
        part(&mut commands, i);
        let mut blended = CommandList::new();
        blended.draw_rect(color(i + 5), place(i + 1, size, 45.0));
        part(&mut blended, i + 1);
        let mode = [
            BlendMode::Difference,
            BlendMode::Overlay,
            BlendMode::HardLight,
            BlendMode::Layer,
            BlendMode::Invert,
        ][layer as usize % 5];
        commands.blend(blended, RenderBlendMode::Builtin(mode));
    }
    commands
}

/// Draws `count` cached objects at the end of `commands`: what redraws them first.
fn cached_objects(
    side: &Side,
    commands: &mut CommandList,
    size: (u32, u32),
    count: u32,
    seed: u32,
) -> Vec<BitmapCacheEntry> {
    (0..count)
        .map(|i| {
            let handle = side.cached[i as usize].clone();
            commands.render_bitmap(
                handle.clone(),
                Transform {
                    matrix: place(i * 7 + seed, size, 1.0),
                    ..Default::default()
                },
                false,
                PixelSnapping::Never,
                PixelRegion::for_whole_size(24, 24),
            );
            BitmapCacheEntry {
                handle,
                commands: picture(side, (24, 24), i % 3, 2, seed + i),
                clear: Color::TRANSPARENT,
                filters: Vec::new(),
                fresh: false,
                ancestors: Vec::new(),
            }
        })
        .collect()
}

#[test]
fn the_same_pictures_without_the_copies() {
    let _serial = serial();
    let size = (320, 240);
    let (Some(mut copied), Some(mut gathered)) = (Side::new(true, size), Side::new(false, size))
    else {
        eprintln!("skipped: no Metal adapter");
        return;
    };
    // (Layers, draws before each, cached objects.) Among them: chunks at the limit of 200
    // draws, more data than one buffer holds, enough cached objects that part of the frame is
    // submitted early, and small frames after large ones.
    let frames = [
        (0, 0, 0),
        (1, 1, 0),
        (40, 3, 0),
        (2, 450, 3),
        (6, 2500, 0),
        (12, 2, 130),
        (3, 2, 0),
        (40, 3, 5),
    ];
    for (number, (layers, draws, cached)) in frames.into_iter().enumerate() {
        let seed = number as u32 * 17;
        let mut pictures = [&mut copied, &mut gathered].map(|side| {
            let mut commands = picture(side, size, layers, draws, seed);
            let entries = cached_objects(side, &mut commands, size, cached, seed);
            let passes = side.passes(|side| {
                side.backend.submit_frame(Color::WHITE, commands, entries);
            });
            let picture = side.backend.capture_frame().expect("a picture");
            (picture, passes)
        });
        let (gathered, gathered_passes) = std::mem::take(&mut pictures[1]);
        let (copied, copied_passes) = std::mem::take(&mut pictures[0]);
        eprintln!("frame {number}: copied {copied_passes:?}, gathered {gathered_passes:?}");
        assert!(copied == gathered, "frame {number} differs");
        if layers > 0 {
            assert!(
                copied
                    .pixels()
                    .any(|p| *p != copied.pixels().next().copied().unwrap())
            );
        }
        // (A blend's own copy of its backdrop opens a blit pass that a chunk's copies may
        // join; a cached object's drawing has none.)
        if cached == 130 {
            assert!(
                gathered_passes.0 + 100 < copied_passes.0,
                "frame {number}: {gathered_passes:?} copy passes, {copied_passes:?} before"
            );
        }
    }

    // Drawn into a texture outside of a frame, and read back.
    let offscreen = [&mut copied, &mut gathered].map(|side| {
        let commands = picture(side, (24, 24), 5, 4, 3);
        let target = side.cached[0].clone();
        let region = PixelRegion::for_whole_size(24, 24);
        let sync = side
            .backend
            .render_offscreen(target, commands, StageQuality::High, region)
            .expect("drawn");
        let mut pixels = Vec::new();
        side.backend
            .resolve_sync_handle(
                sync,
                Box::new(|data, stride| {
                    for row in data.chunks(stride as usize) {
                        pixels.extend_from_slice(&row[..24 * 4]);
                    }
                }),
            )
            .expect("read back");
        pixels
    });
    assert!(offscreen[0].iter().any(|byte| *byte != 0));
    assert!(
        offscreen[0] == offscreen[1],
        "the offscreen drawing differs"
    );
}

const STAGE: (u32, u32) = (1920, 1080);
/// Blend layers and cached objects redrawn in a frame: about as many copy passes and blits as
/// in a busy fight (280 and 240, 20261222).
const LAYERS: u32 = 140;
const CACHED: u32 = 130;

fn frame(side: &mut Side, seed: u32) -> (f64, f64) {
    let mut commands = picture(side, STAGE, LAYERS, 4, seed);
    let entries = cached_objects(side, &mut commands, STAGE, CACHED, seed);
    let start = Instant::now();
    side.backend.submit_frame(Color::WHITE, commands, entries);
    let recorded = start.elapsed();
    let _ = side
        .backend
        .descriptors()
        .device
        .poll(wgpu::PollType::wait_indefinitely());
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    (ms(recorded), ms(start.elapsed()))
}

#[test]
#[ignore = "a benchmark, about 20 seconds"]
fn time_copied_and_gathered() {
    let _serial = serial();
    // The two take turns frame by frame, so whatever else the Mac does falls on both alike.
    let mut sides = [true, false].map(|copies| Side::new(copies, STAGE).expect("Metal adapter"));
    for side in &mut sides {
        for seed in 0..5 {
            frame(side, seed);
        }
    }
    let mut times = [(); 2].map(|_| (Vec::new(), Vec::new()));
    for seed in 0..100 {
        for (side, times) in sides.iter_mut().zip(&mut times) {
            let start = Instant::now();
            let (recorded, done) = frame(side, seed);
            times.0.push(recorded);
            times.1.push(done);
            std::thread::sleep(Duration::from_millis(41).saturating_sub(start.elapsed()));
        }
    }
    for (name, (mut recorded, mut done)) in ["copied", "gathered"].into_iter().zip(times) {
        let mut at = |p: f64| {
            [&mut recorded, &mut done].map(|times| {
                times.sort_by(f64::total_cmp);
                times[((times.len() - 1) as f64 * p) as usize]
            })
        };
        let ([recorded, done], [recorded95, done95]) = (at(0.5), at(0.95));
        eprintln!(
            "{name}: submit_frame median {recorded:.2} p95 {recorded95:.2} ms, until the GPU is done median {done:.2} p95 {done95:.2} ms"
        );
    }
}

/// The driver's memory belongs to the process, so each setting gets its own, three times, at
/// the game's 24 frames a second.
#[test]
#[ignore = "a benchmark, about 40 seconds"]
fn memory_copied_and_gathered() {
    const CHILD: &str = "AQW_CHUNK_BENCH_CHILD";
    let _serial = serial();
    let Ok(child) = std::env::var(CHILD) else {
        for child in ["1", "0", "1", "0", "1", "0"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "memory_copied_and_gathered"])
                .args(["--ignored", "--nocapture"])
                .env(CHILD, child)
                .status()
                .unwrap();
            assert!(status.success());
        }
        return;
    };
    let mut side = Side::new(child == "1", STAGE).expect("Metal adapter");
    let start = Instant::now();
    let mut frames = 0;
    let mut passes = (0, 0);
    while start.elapsed() < Duration::from_secs(5) {
        let began = Instant::now();
        passes = side.passes(|side| {
            frame(side, frames);
        });
        frames += 1;
        std::thread::sleep(Duration::from_millis(41).saturating_sub(began.elapsed()));
    }
    let output = std::process::Command::new("/usr/bin/footprint")
        .arg(std::process::id().to_string())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    let line = |end: &str| {
        report
            .lines()
            .find(|line| line.trim_end().ends_with(end))
            .map(|line| {
                line.split_whitespace()
                    .take(2)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    };
    let total = report
        .lines()
        .find(|line| line.trim_start().starts_with("phys_footprint:"))
        .unwrap_or_default()
        .trim();
    eprintln!(
        "{}: {frames} frames, copy passes a frame {} drawn and {} blits; {total}, driver scratch {}, graphics {}",
        if child == "1" { "copied" } else { "gathered" },
        passes.0,
        passes.1,
        line("Owned physical footprint (unmapped) (graphics)"),
        line("IOAccelerator (graphics)"),
    );
}
