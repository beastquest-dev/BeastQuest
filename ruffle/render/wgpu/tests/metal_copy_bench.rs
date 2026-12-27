//! AQW build: what a frame's texture copies cost as blit passes and drawn in render passes
//! (`wgpu_hal::metal::copy`), in encoding time, GPU time and memory:
//! cargo test --release -p ruffle_render_wgpu --test metal_copy_bench -- --ignored --nocapture --test-threads=1

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use std::time::{Duration, Instant};

const FRAMES: usize = 100;
/// Copies a frame, each between passes unless grouped: a quiet map, a town, about where the
/// memory of the two is equal, and a busy fight.
const COUNTS: [usize; 4] = [5, 50, 100, 250];
/// Copies a frame and how many follow each pass, as in battleon (20261224 log).
const GROUPED: (usize, usize) = (160, 4);
/// Passes a command buffer, as in `segments`: each of them is recorded in full by a thread of
/// its own.
const SEGMENT: usize = 48;
const DRAWS: usize = 4;
const STAGE: (u32, u32) = (1920, 1080);

#[derive(Clone, Copy, Debug)]
enum Kind {
    /// A blend's rectangle of the stage, to a texture of that size (`blend_region`).
    OwnTexture,
    /// The same, to its place in a texture of the stage's size (`blend_backdrop`).
    InPlace,
    /// The whole stage (`update_blend_buffer`).
    Whole,
}

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock: u32) -> u64;
}

/// CPU time of all of this process's threads, in ms.
fn cpu_ms() -> f64 {
    const CLOCK_PROCESS_CPUTIME_ID: u32 = 12;
    // SAFETY: only reads a clock.
    unsafe { clock_gettime_nsec_np(CLOCK_PROCESS_CPUTIME_ID) as f64 / 1e6 }
}

/// One device that draws or blits its copies.
struct Side {
    draw: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::RenderPipeline,
    stage: wgpu::Texture,
    view: wgpu::TextureView,
    backdrop: wgpu::Texture,
    layers: Vec<wgpu::Texture>,
}

impl Side {
    fn new(draw: bool) -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = futures::executor::block_on(instance.request_adapter(&Default::default()))
            .expect("Metal adapter");
        let (device, queue) =
            futures::executor::block_on(adapter.request_device(&Default::default())).unwrap();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(
                "@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
                    return vec4f(f32(i & 1u) * 0.1, f32(i >> 1u) * 0.1, 0.0, 1.0); }
                 @fragment fn fs() -> @location(0) vec4f { return vec4f(1.0); }"
                    .into(),
            ),
        });
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: None,
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: None,
                compilation_options: Default::default(),
                targets: &[Some(format.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let texture = |(width, height), usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let stage = texture(
            STAGE,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let side = Self {
            draw,
            view: stage.create_view(&Default::default()),
            stage,
            backdrop: texture(STAGE, wgpu::TextureUsages::COPY_DST),
            layers: (0..COUNTS[COUNTS.len() - 1])
                .map(|i| {
                    let (_, size) = rect(i);
                    texture(size, wgpu::TextureUsages::COPY_DST)
                })
                .collect(),
            device,
            queue,
            pipeline,
        };
        let draws = wgpu_core::aqw_metal_copy_draws();
        side.frame(Kind::OwnTexture, 1, 1);
        assert_eq!(wgpu_core::aqw_metal_copy_draws() - draws, u64::from(draw));
        side
    }

    fn name(&self) -> &'static str {
        if self.draw { "drawn" } else { "blit" }
    }

    /// Encoding (record and finish), then submit-to-done, then CPU time, in ms.
    fn frame(&self, kind: Kind, copies: usize, group: usize) -> [f64; 3] {
        // Read as the commands are recorded, which `finish` does.
        wgpu::hal::metal::aqw_set_draw_texture_copies(self.draw);
        let cpu = cpu_ms();
        let start = Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        let mut segments = Vec::new();
        for i in 0..copies {
            if i > 0 && i % SEGMENT == 0 {
                let next = self.device.create_command_encoder(&Default::default());
                segments.push(std::mem::replace(&mut encoder, next));
            }
            if i % group == 0 {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                pass.set_pipeline(&self.pipeline);
                for _ in 0..DRAWS {
                    pass.draw(0..3, 0..1);
                }
            }
            let ((x, y), (width, height)) = rect(i);
            let origin = wgpu::Origin3d { x, y, z: 0 };
            let part = wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            };
            let (from, target, to, size) = match kind {
                Kind::OwnTexture => (origin, &self.layers[i], wgpu::Origin3d::ZERO, part),
                Kind::InPlace => (origin, &self.backdrop, origin, part),
                Kind::Whole => (
                    wgpu::Origin3d::ZERO,
                    &self.backdrop,
                    wgpu::Origin3d::ZERO,
                    self.stage.size(),
                ),
            };
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    origin: from,
                    ..self.stage.as_image_copy()
                },
                wgpu::TexelCopyTextureInfo {
                    origin: to,
                    ..target.as_image_copy()
                },
                size,
            );
        }
        segments.push(encoder);
        let commands: Vec<_> = std::thread::scope(|scope| {
            let threads: Vec<_> = segments
                .into_iter()
                .map(|segment| scope.spawn(|| segment.finish()))
                .collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let encoding = start.elapsed();
        let submit = Instant::now();
        self.queue.submit(commands);
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        [
            encoding.as_secs_f64() * 1000.0,
            submit.elapsed().as_secs_f64() * 1000.0,
            cpu_ms() - cpu,
        ]
    }
}

/// The place and size of copy `i`: 40 to 300 pixels a side, all over the stage.
fn rect(i: usize) -> ((u32, u32), (u32, u32)) {
    let i = i as u32;
    let size = (40 + i * 37 % 260, 40 + i * 53 % 260);
    (
        (i * 211 % (STAGE.0 - size.0), i * 97 % (STAGE.1 - size.1)),
        size,
    )
}

#[test]
#[ignore = "a benchmark, about a minute"]
fn copies_drawn_and_blitted() {
    // The two take turns frame by frame, so whatever else the Mac does falls on both alike.
    let sides = [Side::new(false), Side::new(true)];
    for kind in [Kind::OwnTexture, Kind::InPlace, Kind::Whole] {
        for copies in COUNTS {
            // A frame has a few whole-stage copies at most.
            let copies = match kind {
                Kind::Whole => copies.div_ceil(10),
                _ => copies,
            };
            let mut times = [(); 2].map(|_| [(); 3].map(|_| Vec::new()));
            for _ in 0..FRAMES {
                for (side, times) in sides.iter().zip(&mut times) {
                    let start = Instant::now();
                    for (times, time) in times.iter_mut().zip(side.frame(kind, copies, 1)) {
                        times.push(time);
                    }
                    std::thread::sleep(Duration::from_millis(20).saturating_sub(start.elapsed()));
                }
            }
            for (side, times) in sides.iter().zip(times) {
                let [encoding, gpu, cpu] = times.map(|mut times| {
                    times.sort_by(f64::total_cmp);
                    let at = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
                    format!("{:.2} (p95 {:.2})", at(0.5), at(0.95))
                });
                eprintln!(
                    "{kind:?} x{copies}, {}: encoding {encoding}, submit to done {gpu}, CPU {cpu} ms",
                    side.name()
                );
            }
        }
    }
}

/// The driver's memory belongs to the process, so each setting gets its own, twice, at the
/// game's 24 frames a second.
#[test]
#[ignore = "a benchmark, about 90 seconds"]
fn memory_drawn_and_blitted() {
    const CHILD: &str = "AQW_COPY_BENCH_CHILD";
    let Ok(child) = std::env::var(CHILD) else {
        for child in COUNTS
            .map(|copies| (copies, 1))
            .into_iter()
            .chain([GROUPED])
            .flat_map(|(copies, group)| [0, 1, 0, 1].map(|draw| format!("{draw} {copies} {group}")))
        {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "memory_drawn_and_blitted"])
                .args(["--ignored", "--nocapture"])
                .env(CHILD, child)
                .status()
                .unwrap();
            assert!(status.success());
        }
        return;
    };
    let numbers: Vec<usize> = child.split(' ').map(|n| n.parse().unwrap()).collect();
    let [draw, copies, group] = numbers[..] else {
        panic!("{child}");
    };
    let side = Side::new(draw == 1);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(4) {
        let frame = Instant::now();
        side.frame(Kind::OwnTexture, copies, group);
        std::thread::sleep(Duration::from_millis(41).saturating_sub(frame.elapsed()));
    }
    let output = std::process::Command::new("/usr/bin/footprint")
        .arg(std::process::id().to_string())
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    let first = |end: &str| {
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
        "x{copies} in groups of {group}, {}: {total}, driver scratch {}, graphics {}",
        side.name(),
        first("Owned physical footprint (unmapped) (graphics)"),
        first("IOAccelerator (graphics)"),
    );
}
