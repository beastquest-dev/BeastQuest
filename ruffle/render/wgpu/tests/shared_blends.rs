//! AQW build: complex blends read from atlas pages go on in the pass before them when nothing
//! in it draws where they go (see `shared_blends_enabled` in `surface::commands`). This draws
//! scenes made at random both ways and checks that the pictures are the same to the bit.
//! Skipped where there is no Metal adapter. What it saves:
//! cargo test --release -p ruffle_render_wgpu --test shared_blends -- --ignored --nocapture --test-threads=1

#![cfg(target_os = "macos")]

use ruffle_render::backend::{BitmapCacheEntry, RenderBackend, ShapeHandle};
use ruffle_render::bitmap::{
    Bitmap, BitmapFormat, BitmapHandle, BitmapSize, BitmapSource, PixelRegion, PixelSnapping,
};
use ruffle_render::commands::{CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::filters::Filter;
use ruffle_render::matrix::Matrix;
use ruffle_render::quality::StageQuality;
use ruffle_render::transform::Transform;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::target::TextureTarget;
use ruffle_render_wgpu::{SHARED_BLENDS, perf_counters, wgpu};
use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use swf::{BlendMode, Color, Twips};

/// The counters and the switches are the process's: the tests here take turns.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    let guard = SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // SAFETY: the guard is held, and only this file's tests are in the process.
    unsafe { std::env::set_var("RUFFLE_PAGE_BLENDS", "1") };
    guard
}

struct NoBitmaps;

impl BitmapSource for NoBitmaps {
    fn bitmap_size(&self, _: u16) -> Option<BitmapSize> {
        None
    }
    fn bitmap_handle(&self, _: u16, _: &mut dyn RenderBackend) -> Option<BitmapHandle> {
        None
    }
}

/// A random number generator (xorshift): the same scenes every time.
struct Random(u32);

impl Random {
    fn below(&mut self, end: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 % end
    }

    fn color(&mut self) -> Color {
        Color {
            r: self.below(256) as u8,
            g: self.below(256) as u8,
            b: self.below(256) as u8,
            a: 80 + self.below(176) as u8,
        }
    }

    /// Up to `scale` times as large and turned, at a fraction of a pixel, partly outside of the
    /// target at times.
    fn matrix(&mut self, size: (u32, u32), scale: u32) -> Matrix {
        let scale = 0.3 + self.below(scale * 100) as f32 / 100.0;
        let mut matrix = Matrix::scale(scale, scale * (0.5 + self.below(100) as f32 / 100.0));
        if self.below(3) == 0 {
            matrix = Matrix::rotate(self.below(628) as f32 / 100.0) * matrix;
        }
        matrix.tx = Twips::new(self.below(size.0 * 20) as i32 - 200);
        matrix.ty = Twips::new(self.below(size.1 * 20) as i32 - 200);
        matrix
    }
}

/// A triangle, from (0, 0) to (10, 10).
fn triangle(color: Color) -> swf::Shape {
    let px = Twips::from_pixels_i32;
    let bounds = swf::Rectangle {
        x_min: px(0),
        x_max: px(10),
        y_min: px(0),
        y_max: px(10),
    };
    let edge = |dx, dy| swf::ShapeRecord::StraightEdge {
        delta: swf::PointDelta::new(px(dx), px(dy)),
    };
    swf::Shape {
        version: 4,
        id: 1,
        shape_bounds: bounds.clone(),
        edge_bounds: bounds,
        flags: swf::ShapeFlag::empty(),
        styles: swf::ShapeStyles {
            fill_styles: vec![swf::FillStyle::Color(color)],
            line_styles: vec![],
        },
        shape: vec![
            swf::ShapeRecord::StyleChange(Box::new(swf::StyleChangeData {
                move_to: Some(swf::Point::new(px(0), px(0))),
                fill_style_0: None,
                fill_style_1: Some(1),
                line_style: None,
                new_styles: None,
            })),
            edge(10, 3),
            edge(-6, 7),
            edge(-4, -10),
        ],
    }
}

struct Side {
    shared: bool,
    backend: WgpuRenderBackend<TextureTarget>,
    bitmap: BitmapHandle,
    shape: ShapeHandle,
    cached: Vec<BitmapHandle>,
}

const CACHED: u32 = 40;

impl Side {
    fn new(shared: bool, size: (u32, u32), quality: StageQuality) -> Option<Self> {
        let mut backend = WgpuRenderBackend::for_offscreen(
            size,
            wgpu::Backends::METAL,
            wgpu::PowerPreference::HighPerformance,
        )
        .ok()?;
        backend.set_quality(quality);
        let pixels = (0..32 * 32u32)
            .flat_map(|i| [(i * 7) as u8, (i * 3) as u8, (i / 4) as u8, 255])
            .collect::<Vec<u8>>();
        let bitmap = backend
            .register_bitmap(Bitmap::new(32, 32, BitmapFormat::Rgba, pixels))
            .expect("a bitmap");
        let shape = backend.register_shape(
            (&triangle(Color {
                r: 200,
                g: 90,
                b: 30,
                a: 200,
            }))
                .into(),
            &NoBitmaps,
        );
        let side = NonZeroU32::new(CACHED_SIZE.0).expect("not 0");
        let cached = (0..CACHED)
            .map(|_| backend.create_empty_texture(side, side).expect("a texture"))
            .collect();
        Some(Self {
            shared,
            backend,
            bitmap,
            shape,
            cached,
        })
    }

    fn submit(&mut self, commands: CommandList, entries: Vec<BitmapCacheEntry>) {
        SHARED_BLENDS.store(self.shared, Ordering::Relaxed);
        self.backend.submit_frame(Color::WHITE, commands, entries);
    }

    /// One draw: a rectangle, a shape, part of a bitmap or a line.
    fn draw(&self, commands: &mut CommandList, random: &mut Random, size: (u32, u32), scale: u32) {
        match random.below(5) {
            0 => {
                let color = random.color();
                let matrix = random.matrix(size, scale) * Matrix::scale(10.0, 10.0);
                commands.draw_rect(color, matrix);
            }
            1 | 2 => commands.render_shape(
                self.shape.clone(),
                Transform {
                    matrix: random.matrix(size, scale),
                    ..Default::default()
                },
            ),
            3 => commands.render_bitmap(
                self.bitmap.clone(),
                Transform {
                    matrix: random.matrix(size, scale) * Matrix::scale(0.4, 0.4),
                    ..Default::default()
                },
                random.below(2) == 0,
                PixelSnapping::Never,
                PixelRegion::for_region(random.below(8), 2, 20, 20),
            ),
            _ => {
                let color = random.color();
                let matrix = random.matrix(size, scale) * Matrix::scale(10.0, 10.0);
                if random.below(2) == 0 {
                    commands.draw_line(color, matrix);
                } else {
                    commands.draw_line_rect(color, matrix);
                }
            }
        }
    }

    /// `count` things: draws, blends of every kind (at times with a blend inside), masks.
    fn scene(&self, random: &mut Random, size: (u32, u32), count: u32, scale: u32) -> CommandList {
        const MODES: [BlendMode; 9] = [
            BlendMode::Overlay,
            BlendMode::HardLight,
            BlendMode::Difference,
            BlendMode::Lighten,
            BlendMode::Darken,
            BlendMode::Invert,
            BlendMode::Multiply,
            BlendMode::Layer,
            BlendMode::Add,
        ];
        let mut commands = CommandList::new();
        for _ in 0..count {
            match random.below(10) {
                0..3 => self.draw(&mut commands, random, size, scale),
                3..9 => {
                    let mut blended = CommandList::new();
                    self.draw(&mut blended, random, size, scale);
                    if random.below(8) == 0 {
                        let mut inner = CommandList::new();
                        self.draw(&mut inner, random, size, scale);
                        blended.blend(inner, RenderBlendMode::Builtin(BlendMode::Overlay));
                    }
                    let mode = MODES[random.below(9) as usize];
                    commands.blend(blended, RenderBlendMode::Builtin(mode));
                }
                _ => {
                    commands.push_mask();
                    self.draw(&mut commands, random, size, scale * 3);
                    commands.activate_mask();
                    for _ in 0..3 {
                        let mut blended = CommandList::new();
                        self.draw(&mut blended, random, size, scale);
                        commands.blend(blended, RenderBlendMode::Builtin(BlendMode::Overlay));
                        self.draw(&mut commands, random, size, scale);
                    }
                    commands.deactivate_mask();
                    self.draw(&mut commands, random, size, scale * 3);
                    commands.pop_mask();
                }
            }
        }
        commands
    }

    /// Glowing or blurred cached objects with blends in them (drawn side by side on a page),
    /// and what draws them.
    fn glowing(
        &self,
        commands: &mut CommandList,
        random: &mut Random,
        size: (u32, u32),
        count: u32,
    ) -> Vec<BitmapCacheEntry> {
        (0..count)
            .map(|i| {
                let handle = self.cached[i as usize].clone();
                commands.render_bitmap(
                    handle.clone(),
                    Transform {
                        matrix: random.matrix(size, 1),
                        ..Default::default()
                    },
                    false,
                    PixelSnapping::Never,
                    PixelRegion::for_whole_size(CACHED_SIZE.0, CACHED_SIZE.1),
                );
                let blur = swf::Fixed16::from_f32(4.0);
                let filter = if i % 2 == 0 {
                    Filter::GlowFilter(swf::GlowFilter {
                        color: random.color(),
                        blur_x: blur,
                        blur_y: blur,
                        strength: swf::Fixed8::from_f32(2.0),
                        flags: swf::GlowFilterFlags::COMPOSITE_SOURCE
                            | swf::GlowFilterFlags::from_passes(1),
                    })
                } else {
                    Filter::BlurFilter(swf::BlurFilter {
                        blur_x: blur,
                        blur_y: blur,
                        flags: swf::BlurFilterFlags::from_passes(1),
                    })
                };
                BitmapCacheEntry {
                    handle,
                    commands: self.scene(random, CACHED_SIZE, 4, 1),
                    clear: Color::TRANSPARENT,
                    filters: vec![filter],
                    fresh: false,
                    ancestors: Vec::new(),
                }
            })
            .collect()
    }
}

const CACHED_SIZE: (u32, u32) = (64, 64);

#[test]
fn the_same_pictures_in_fewer_passes() {
    let _serial = serial();
    let size = (640, 480);
    let mut shared_in_all = 0;
    for quality in [StageQuality::Low, StageQuality::High] {
        let (Some(split), Some(shared)) = (
            Side::new(false, size, quality),
            Side::new(true, size, quality),
        ) else {
            eprintln!("skipped: no Metal adapter");
            return;
        };
        let mut sides = [split, shared];
        for seed in 1..=60u32 {
            let [split, shared] = sides.each_mut().map(|side| {
                let mut random = Random(seed.wrapping_mul(2_654_435_761));
                // (From a few large things to many small ones.)
                let (count, scale) = [(12, 12), (60, 4), (150, 2)][seed as usize % 3];
                let mut commands = side.scene(&mut random, size, count, scale);
                let entries = if seed % 4 == 0 {
                    side.glowing(&mut commands, &mut random, size, CACHED)
                } else {
                    Vec::new()
                };
                perf_counters::take();
                // (And again, with its layers from the layer cache.)
                side.submit(commands.clone(), entries);
                side.submit(commands, Vec::new());
                let counts = perf_counters::take();
                let picture = side.backend.capture_frame().expect("a picture");
                (picture, counts)
            });
            assert!(split.0 == shared.0, "seed {seed} at {quality:?} differs");
            let of = |counts: &[u32], counter: usize| counts[counter];
            assert_eq!(of(&split.1, perf_counters::BLENDS_SHARED), 0);
            assert_eq!(
                of(&split.1, perf_counters::COPY_BLEND_PAGE),
                of(&shared.1, perf_counters::COPY_BLEND_PAGE),
                "the same copies are made"
            );
            shared_in_all += of(&shared.1, perf_counters::BLENDS_SHARED);
            let first = split.0.get_pixel(0, 0);
            assert!(
                split.0.pixels().any(|pixel| pixel != first),
                "an empty picture"
            );
        }
    }
    eprintln!("{shared_in_all} blends went on in the pass before them");
    assert!(shared_in_all > 1000);
}

/// A page of cached objects is copied to the objects' own textures in one blit pass.
#[test]
fn a_batch_is_copied_in_one_blit_pass() {
    let _serial = serial();
    let size = (640, 480);
    let Some(mut side) = Side::new(true, size, StageQuality::Low) else {
        eprintln!("skipped: no Metal adapter");
        return;
    };
    let mut blits = |count: u32| {
        let mut random = Random(77);
        let mut commands = CommandList::new();
        let mut entries = side.glowing(&mut commands, &mut random, size, count);
        for entry in &mut entries {
            entry.commands = CommandList::new();
            side.draw(&mut entry.commands, &mut random, CACHED_SIZE, 2);
        }
        perf_counters::take();
        let before = wgpu_core::aqw_metal_blit_causes()[0];
        side.submit(commands, entries);
        let counts = perf_counters::take();
        assert_eq!(counts[perf_counters::COPY_CAB_BATCH], count);
        (
            wgpu_core::aqw_metal_blit_causes()[0] - before,
            u64::from(counts[perf_counters::CAB_PAGES]),
        )
    };
    let (without, _) = blits(0);
    let (with, pages) = blits(CACHED);
    eprintln!(
        "{CACHED} copies from {pages} pages: {} blit passes",
        with - without
    );
    assert!(pages < u64::from(CACHED) / 4);
    // Drawn copies, the default, need no blits.
    let drawn = wgpu::hal::metal::aqw_draw_texture_copies();
    assert_eq!(with - without, if drawn { 0 } else { pages });
}

const STAGE: (u32, u32) = (1920, 1080);

#[test]
#[ignore = "a benchmark, about 20 seconds"]
fn time_split_and_shared() {
    let _serial = serial();
    let mut sides =
        [false, true].map(|shared| Side::new(shared, STAGE, StageQuality::High).expect("Metal"));
    // The two take turns frame by frame, so whatever else the Mac does falls on both alike.
    // (The first frames fill the pools and are not counted.)
    let mut results = [(); 2].map(|_| (Vec::new(), Vec::new(), [0u64; 4]));
    for frame in 0..105u32 {
        for (side, results) in sides.iter_mut().zip(&mut results) {
            let mut random = Random((frame + 1).wrapping_mul(2_654_435_761));
            let mut commands = side.scene(&mut random, STAGE, 100, 8);
            let entries = side.glowing(&mut commands, &mut random, STAGE, CACHED);
            perf_counters::take();
            let blits = wgpu_core::aqw_metal_transfers().2;
            let start = Instant::now();
            side.submit(commands, entries);
            let recorded = start.elapsed();
            let _ = side
                .backend
                .descriptors()
                .device
                .poll(wgpu::PollType::wait_indefinitely());
            let done = start.elapsed();
            let counts = perf_counters::take();
            if frame >= 5 {
                results.0.push(recorded.as_secs_f64() * 1000.0);
                results.1.push(done.as_secs_f64() * 1000.0);
                for (sum, value) in results.2.iter_mut().zip([
                    u64::from(counts[perf_counters::RENDER_PASS]),
                    u64::from(counts[perf_counters::COPY_BLEND_PAGE]),
                    u64::from(counts[perf_counters::COPY_CAB_BATCH]),
                    wgpu_core::aqw_metal_transfers().2 - blits,
                ]) {
                    *sum += value;
                }
            }
            std::thread::sleep(Duration::from_millis(41).saturating_sub(start.elapsed()));
        }
    }
    for (name, (mut recorded, mut done, sums)) in ["split", "shared"].into_iter().zip(results) {
        let mut at = |p: f64| {
            [&mut recorded, &mut done].map(|times| {
                times.sort_by(f64::total_cmp);
                times[((times.len() - 1) as f64 * p) as usize]
            })
        };
        let ([recorded, done], [recorded95, done95]) = (at(0.5), at(0.95));
        let [passes, blend_copies, batch_copies, blits] = sums.map(|sum| sum / 100);
        eprintln!(
            "{name}: a frame has {passes} render passes, {blend_copies} blend copies, {batch_copies} batch copies, {blits} blit passes; submit_frame median {recorded:.2} p95 {recorded95:.2} ms, until the GPU is done median {done:.2} p95 {done95:.2} ms"
        );
    }
}

fn cpu_ms() -> f64 {
    #[repr(C)]
    struct Timespec {
        seconds: i64,
        nanoseconds: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, time: *mut Timespec) -> i32;
    }
    const PROCESS_CPU_TIME: i32 = 12;
    let mut time = Timespec {
        seconds: 0,
        nanoseconds: 0,
    };
    // SAFETY: `time` is a live `timespec`.
    assert_eq!(unsafe { clock_gettime(PROCESS_CPU_TIME, &mut time) }, 0);
    time.seconds as f64 * 1000.0 + time.nanoseconds as f64 / 1e6
}

/// CPU time of the process a second while frames shaped like a busy town's (the live log's
/// counts a frame: about 340 passes, 6,000 draws, 80 cached pictures with filters) are drawn
/// 24 times a second with the gaps between them. The renderer only: no scripts, no display
/// list. `RUFFLE_BENCH_SHAPE=<draws>,<multiplies>,<overlays>,<cached>` changes the frame.
/// cargo test --release -p ruffle_render_wgpu --test shared_blends -- --ignored --nocapture cpu_a_second
#[test]
#[ignore = "a benchmark, about a minute"]
fn cpu_a_second_paced() {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        }
        // SAFETY: a scheduling hint for the calling thread, as the app sets on its own.
        let _ = unsafe { pthread_set_qos_class_self_np(0x21, 0) };
    }
    let shape = std::env::var("RUFFLE_BENCH_SHAPE").unwrap_or_else(|_| "4000,400,40,80".into());
    let [draws, multiplies, overlays, cached]: [u32; 4] = shape
        .split(',')
        .map(|n| n.parse().expect("a number"))
        .collect::<Vec<_>>()
        .try_into()
        .expect("four numbers");
    let size = (1920, 1080);
    let mut side = Side::new(true, size, StageQuality::High).expect("Metal");
    let edge = NonZeroU32::new(CACHED_SIZE.0).expect("not 0");
    while side.cached.len() < cached as usize {
        let texture = side.backend.create_empty_texture(edge, edge);
        side.cached.push(texture.expect("a texture"));
    }
    let frames: Vec<_> = (1..=48u32)
        .map(|frame| {
            let mut random = Random(frame.wrapping_mul(2_654_435_761));
            let mut commands = CommandList::new();
            for i in 0..draws {
                side.draw(&mut commands, &mut random, size, 2);
                for (count, mode) in [(multiplies, BlendMode::Multiply), (overlays, BlendMode::Overlay)]
                {
                    if count > 0 && i % (draws / count).max(1) == 0 {
                        let mut blended = CommandList::new();
                        side.draw(&mut blended, &mut random, size, 4);
                        commands.blend(blended, RenderBlendMode::Builtin(mode));
                    }
                }
            }
            let mut entries = side.glowing(&mut commands, &mut random, size, cached);
            for entry in &mut entries {
                let mut inside = CommandList::new();
                for _ in 0..12 {
                    side.draw(&mut inside, &mut random, CACHED_SIZE, 1);
                }
                let mut blended = CommandList::new();
                side.draw(&mut blended, &mut random, CACHED_SIZE, 1);
                inside.blend(blended, RenderBlendMode::Builtin(BlendMode::Overlay));
                entry.commands = inside;
            }
            (commands, entries)
        })
        .collect();
    let (mut used, mut drawn, mut counts) = (0.0, Duration::ZERO, [0u64; 4]);
    let interval = Duration::from_secs(1) / 24;
    let mut next = Instant::now();
    const WARM: u32 = 48;
    const MEASURED: u32 = 480;
    for frame in 0..WARM + MEASURED {
        let (commands, entries) = &frames[frame as usize % frames.len()];
        let commands = commands.clone();
        let entries = entries
            .iter()
            .map(|entry| BitmapCacheEntry {
                handle: entry.handle.clone(),
                commands: entry.commands.clone(),
                clear: entry.clear,
                filters: entry.filters.clone(),
                fresh: false,
                ancestors: Vec::new(),
            })
            .collect();
        perf_counters::take();
        let before = cpu_ms();
        let start = Instant::now();
        side.submit(commands, entries);
        let recorded = start.elapsed();
        next += interval;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        if frame >= WARM {
            used += cpu_ms() - before;
            drawn += recorded;
            let frame_counts = perf_counters::take();
            for (sum, counter) in counts.iter_mut().zip([
                perf_counters::RENDER_PASS,
                perf_counters::BLENDS_SHARED,
                perf_counters::COPY_CAB_BATCH,
                perf_counters::COPY_BLEND_PAGE,
            ]) {
                *sum += u64::from(frame_counts[counter]);
            }
        }
    }
    let seconds = f64::from(MEASURED) / 24.0;
    let [passes, shared, copies, pages] = counts.map(|sum| sum / u64::from(MEASURED));
    eprintln!(
        "PACED cpu {:.1}% of a core; submit_frame {:.2} ms; a frame: {passes} passes, {shared} shared blends, {copies} batch copies, {pages} blend page copies",
        used / seconds / 10.0,
        drawn.as_secs_f64() * 1000.0 / f64::from(MEASURED),
    );
}
