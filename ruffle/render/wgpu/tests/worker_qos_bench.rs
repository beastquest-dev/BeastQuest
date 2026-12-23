//! AQW build: how long a frame waits for its parallel `finish()` calls, with the global pool
//! and with a frame crew (`segments::finish_with_crew`), alone and next to background work:
//! cargo test --release -p ruffle_render_wgpu --test worker_qos_bench -- --ignored --nocapture

#![cfg(all(target_os = "macos", target_arch = "aarch64"))]

use rayon::prelude::*;
use ruffle_render_wgpu::segments;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const FRAMES: usize = 100;
const SEGMENTS: usize = 8;
const PASSES: usize = 34;
const DRAWS: usize = 4;
const UTILITY: u32 = 0x11;

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
}

fn set_qos(class: u32) {
    // SAFETY: a libSystem scheduling hint for the calling thread.
    assert_eq!(unsafe { pthread_set_qos_class_self_np(class, 0) }, 0);
}

#[test]
#[ignore = "a benchmark, about a minute"]
fn finish_wait_by_worker_class() {
    set_qos(0x21);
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
                return vec4f(f32(i & 1u) * 0.01, f32(i >> 1u) * 0.01, 0.0, 1.0); }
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
    // As in a busy fight (20261222 log): per frame about 270 texture copies and 540 buffer copies.
    let texture = |usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 64,
                height: 64,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let buffer = || {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4096,
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let views: Vec<_> = (0..SEGMENTS)
        .map(|_| {
            let target =
                texture(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
            let view = target.create_view(&Default::default());
            (
                target,
                view,
                texture(wgpu::TextureUsages::COPY_DST),
                buffer(),
                buffer(),
            )
        })
        .collect();

    // The global pool as the app sets it up, then frame crews with that many helpers. They
    // take turns frame by frame, so whatever else the Mac does falls on all of them alike.
    let global = rayon::ThreadPoolBuilder::new()
        .num_threads(std::thread::available_parallelism().map_or(8, |n| n.get()))
        .start_handler(|_| set_qos(UTILITY))
        .build()
        .unwrap();
    let crews: Vec<_> = [2, 3, 5, 7]
        .into_iter()
        .map(|helpers| segments::build_crew(helpers).unwrap())
        .collect();
    for busy in [0, 8] {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Like Spotlight or a storage scan, which macOS keeps on the efficiency cores.
            for _ in 0..busy {
                scope.spawn(|| {
                    set_qos(UTILITY);
                    while !stop.load(Ordering::Relaxed) {
                        std::hint::black_box((0..10_000u64).sum::<u64>());
                    }
                });
            }
            let mut waits = vec![Vec::new(); 1 + crews.len()];
            for frame in 0..FRAMES * waits.len() {
                let turn = frame % waits.len();
                let start = Instant::now();
                let encoders: Vec<_> = views
                    .iter()
                    .map(|(target, view, copy, from, to)| {
                        let mut encoder = device.create_command_encoder(&Default::default());
                        for _ in 0..PASSES {
                            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                    view,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: Default::default(),
                                })],
                                ..Default::default()
                            });
                            pass.set_pipeline(&pipeline);
                            for _ in 0..DRAWS {
                                pass.draw(0..3, 0..1);
                            }
                            drop(pass);
                            encoder.copy_texture_to_texture(
                                target.as_image_copy(),
                                copy.as_image_copy(),
                                wgpu::Extent3d {
                                    width: 32,
                                    height: 32,
                                    depth_or_array_layers: 1,
                                },
                            );
                            for at in [0, 512] {
                                encoder.copy_buffer_to_buffer(from, at, to, at, 256);
                            }
                        }
                        encoder
                    })
                    .collect();
                let finish = Instant::now();
                let buffers: Vec<wgpu::CommandBuffer> = match turn {
                    0 => global.install(|| encoders.into_par_iter().map(|e| e.finish()).collect()),
                    n => segments::finish_with_crew(&crews[n - 1], encoders),
                };
                waits[turn].push(finish.elapsed().as_secs_f64() * 1000.0);
                queue.submit(buffers);
                std::thread::sleep(Duration::from_millis(41).saturating_sub(start.elapsed()));
            }
            stop.store(true, Ordering::Relaxed);
            for (turn, waits) in waits.iter_mut().enumerate() {
                waits.sort_by(f64::total_cmp);
                let at = |p: f64| waits[((waits.len() - 1) as f64 * p) as usize];
                let name = match turn {
                    0 => "global pool".to_owned(),
                    n => format!("crew of {}", crews[n - 1].current_num_threads()),
                };
                eprintln!(
                    "background threads {busy}, {name}: median {:.2} p95 {:.2} max {:.2} ms",
                    at(0.5),
                    at(0.95),
                    at(1.0)
                );
            }
        });
    }
}
