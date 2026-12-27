//! AQW build: drawn, blitted and mixed texture copies must match the CPU byte for byte.

#![cfg(target_os = "macos")]

use futures::executor::block_on;
use wgpu::hal::metal::{aqw_draw_texture_copies, aqw_set_draw_texture_copies};
use wgpu::{TextureFormat as F, util::DeviceExt};

/// Level 0 of the textures; the copies also use level 1, half of it.
const SIZE: u32 = 64;
const LAYERS: u32 = 3;
const LEVELS: u32 = 2;

/// Every texel of every layer and level of a texture, rows packed.
#[derive(Clone)]
struct Pixels(Vec<Vec<u8>>);

impl Pixels {
    fn random(layers: u32, seed: &mut u32) -> Self {
        Self(
            (0..layers * LEVELS)
                .map(|image| {
                    let size = SIZE >> (image % LEVELS);
                    (0..size * size * 4)
                        .map(|_| {
                            *seed ^= *seed << 13;
                            *seed ^= *seed >> 17;
                            *seed ^= *seed << 5;
                            *seed as u8
                        })
                        .collect()
                })
                .collect(),
        )
    }
}

/// Mip level, layer, x, y.
type At = (u32, u32, u32, u32);

fn copy_on_cpu(src: &Pixels, dst: &mut Pixels, from: At, to: At, size: (u32, u32, u32)) {
    for layer in 0..size.2 {
        for row in 0..size.1 {
            let place = |at: At| {
                let start = ((at.3 + row) * (SIZE >> at.0) + at.2) as usize * 4;
                let image = ((at.1 + layer) * LEVELS + at.0) as usize;
                (image, start..start + size.0 as usize * 4)
            };
            let ((si, s), (di, d)) = (place(from), place(to));
            dst.0[di][d].copy_from_slice(&src.0[si][s]);
        }
    }
}

fn info(texture: &wgpu::Texture, at: At) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        mip_level: at.0,
        origin: wgpu::Origin3d {
            x: at.2,
            y: at.3,
            z: at.1,
        },
        ..texture.as_image_copy()
    }
}

fn texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    format: F,
    layers: u32,
    usage: wgpu::TextureUsages,
    pixels: &Pixels,
) -> wgpu::Texture {
    device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: layers,
            },
            mip_level_count: LEVELS,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: usage | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &pixels.0.concat(),
    )
}

fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Pixels {
    Pixels(
        (0..texture.depth_or_array_layers() * LEVELS)
            .map(|image| {
                let size = SIZE >> (image % LEVELS);
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: None,
                    size: 256 * u64::from(size),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut encoder = device.create_command_encoder(&Default::default());
                encoder.copy_texture_to_buffer(
                    info(texture, (image % LEVELS, image / LEVELS, 0, 0)),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(256),
                            rows_per_image: None,
                        },
                    },
                    wgpu::Extent3d {
                        width: size,
                        height: size,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit([encoder.finish()]);
                buffer
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, |r| r.unwrap());
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
                bytes
                    .chunks(256)
                    .flat_map(|row| row[..size as usize * 4].to_vec())
                    .collect()
            })
            .collect(),
    )
}

#[test]
fn texture_copies_match_the_cpu() {
    const SWITCH: &str = "RUFFLE_METAL_DRAW_TEXTURE_COPIES";
    // A process per setting: the override and counters are process-wide.
    if std::env::var_os("AQW_COPY_TEST_CHILD").is_none() {
        for (copies, uploads) in [
            (Some("1"), "0"),
            (Some("0"), "0"),
            (Some("1"), "1"),
            (None, "0"),
        ] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            if let Some(value) = copies {
                child.env(SWITCH, value);
            } else {
                child.env_remove(SWITCH);
            }
            let status = child
                .args(["--exact", "texture_copies_match_the_cpu", "--nocapture"])
                .env("AQW_COPY_TEST_CHILD", "1")
                .env("RUFFLE_METAL_BLIT_TEXTURES", uploads)
                .status()
                .unwrap();
            assert!(
                status.success(),
                "drawn copies {copies:?}, uploads {uploads}"
            );
        }
        return;
    }
    let forced = std::env::var(SWITCH).ok().map(|v| v == "1");
    assert_eq!(aqw_draw_texture_copies(), forced.unwrap_or(true));
    for draw in [true, false, true] {
        aqw_set_draw_texture_copies(draw);
        assert_eq!(aqw_draw_texture_copies(), forced.unwrap_or(draw));
    }
    let on =
        aqw_draw_texture_copies() && std::env::var("RUFFLE_METAL_BLIT_TEXTURES").unwrap() == "0";
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("texture copy test skipped: no Metal adapter");
        return;
    };
    // SAFETY: reads a cached capability without taking ownership of any resource.
    let apple7 = unsafe { adapter.as_hal::<wgpu_core::api::Metal>() }
        .expect("Metal adapter")
        .aqw_apple7_or_later();
    let drawn = apple7 && on;
    let (device, queue) = block_on(adapter.request_device(&Default::default())).unwrap();
    let mut seed = 0x1234_5678;
    for (from_format, to_format) in [
        (F::Rgba8Unorm, F::Rgba8Unorm),
        (F::Rgba8UnormSrgb, F::Rgba8UnormSrgb),
        (F::Rgba8Unorm, F::Rgba8UnormSrgb),
        (F::Rgba8UnormSrgb, F::Rgba8Unorm),
        (F::Bgra8Unorm, F::Bgra8Unorm),
        (F::Bgra8UnormSrgb, F::Bgra8UnormSrgb),
        (F::Bgra8Unorm, F::Bgra8UnormSrgb),
        (F::Bgra8UnormSrgb, F::Bgra8Unorm),
        // Not drawn: always blits.
        (F::Rgba8Snorm, F::Rgba8Snorm),
    ] {
        for (src_layers, dst_layers) in [(1, 1), (1, LAYERS), (LAYERS, 1), (LAYERS, LAYERS)] {
            check(
                &device,
                &queue,
                (from_format, src_layers),
                (to_format, dst_layers),
                drawn && from_format != F::Rgba8Snorm,
                forced.is_none(),
                &mut seed,
            );
        }
    }
    aqw_set_draw_texture_copies(true);
    check_fallbacks(&device, &queue, drawn, &mut seed);
    check_runs(&device, &queue, &mut seed);
    // SAFETY: reads only cached adapter state and process counters.
    let report = unsafe { adapter.as_hal::<wgpu_core::api::Metal>() }
        .unwrap()
        .aqw_texture_copy_report();
    if drawn {
        assert!(report.contains("mode draw"), "{report}");
        // Four Snorm layer combinations, plus the two cases in check_fallbacks.
        let snorm = if forced.is_none() {
            4 * 3
        } else {
            3 * 9 + 8 + LAYERS
        };
        assert!(
            report.contains(&format!("{} blit fallbacks,", snorm + 2)),
            "{report}"
        );
        assert!(
            report.contains(&format!("no upload target {snorm},")),
            "{report}"
        );
        assert!(report.contains("no ShaderRead 1"), "{report}");
        assert!(report.contains("same texture 1"), "{report}");
    } else if forced == Some(false) {
        assert!(report.ends_with(", 0 blit fallbacks"), "{report}");
    }
}

/// The switch between drawing and blitting counts runs of copies, the same way for both.
fn check_runs(device: &wgpu::Device, queue: &wgpu::Queue, seed: &mut u32) {
    let binding = wgpu::TextureUsages::TEXTURE_BINDING;
    let pixels = Pixels::random(1, seed);
    let [src, dst] = [(); 2].map(|()| texture(device, queue, F::Rgba8Unorm, 1, binding, &pixels));
    for draw in [true, false] {
        aqw_set_draw_texture_copies(draw);
        let before = wgpu::hal::metal::aqw_texture_copy_runs();
        let mut encoder = device.create_command_encoder(&Default::default());
        for copies in [1, 4, 2] {
            encoder.begin_compute_pass(&Default::default());
            for _ in 0..copies {
                encoder.copy_texture_to_texture(
                    info(&src, (0, 0, 0, 0)),
                    info(&dst, (0, 0, 0, 0)),
                    wgpu::Extent3d {
                        width: 4,
                        height: 4,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        queue.submit([encoder.finish()]);
        let runs = wgpu::hal::metal::aqw_texture_copy_runs() - before;
        assert_eq!(runs, 3, "drawing asked for: {draw}");
    }
    aqw_set_draw_texture_copies(true);
}

fn check(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    from: (F, u32),
    to: (F, u32),
    drawn: bool,
    switching: bool,
    seed: &mut u32,
) {
    let binding = wgpu::TextureUsages::TEXTURE_BINDING;
    let src_pixels = Pixels::random(from.1, seed);
    let mut expected = Pixels::random(to.1, seed);
    let src = texture(device, queue, from.0, from.1, binding, &src_pixels);
    let dst = texture(device, queue, to.0, to.1, binding, &expected);
    // Later copies overlap earlier ones, and texels around each must survive.
    let (sl, dl) = (from.1 - 1, to.1 - 1);
    let half = SIZE / 2;
    let copies: [(At, At, (u32, u32, u32)); 9] = [
        ((0, 0, 0, 0), (0, dl, 0, 0), (SIZE, SIZE, 1)),
        ((0, sl, 5, 9), (0, 0, 0, 0), (33, 17, 1)),
        ((0, sl, 0, 0), (0, 0, 21, 3), (40, 31, 1)),
        ((0, 0, 63, 63), (0, dl, 0, 63), (1, 1, 1)),
        ((0, sl, 1, 0), (0, dl, 0, 1), (SIZE - 1, SIZE - 1, 1)),
        ((1, sl, 0, 0), (1, dl, 0, 0), (half, half, 1)),
        ((1, 0, 3, 7), (0, dl, 40, 50), (20, 14, 1)),
        ((0, sl, 30, 2), (1, 0, 4, 11), (28, 21, 1)),
        ((0, 0, 7, 6), (0, 0, 2, 8), (30, 20, from.1.min(to.1))),
    ];
    queue.submit([]);
    let draws = wgpu_core::aqw_metal_copy_draws();
    let blits = wgpu_core::aqw_metal_blit_causes()[0];
    let mut encoder = device.create_command_encoder(&Default::default());
    for (i, (at, onto, size)) in copies.into_iter().enumerate() {
        if switching && i % 3 == 0 {
            // wgpu can defer encoding. Finish and submit each group before changing mode.
            if i != 0 {
                queue.submit([encoder.finish()]);
                encoder = device.create_command_encoder(&Default::default());
            }
            aqw_set_draw_texture_copies(i == 3);
        }
        encoder.copy_texture_to_texture(
            info(&src, at),
            info(&dst, onto),
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: size.2,
            },
        );
        copy_on_cpu(&src_pixels, &mut expected, at, onto, size);
    }
    queue.submit([encoder.finish()]);
    let regions = if switching {
        3
    } else {
        8 + u64::from(from.1.min(to.1))
    };
    assert_eq!(
        wgpu_core::aqw_metal_copy_draws() - draws,
        if drawn { regions } else { 0 },
        "{from:?} to {to:?}"
    );
    assert_eq!(
        wgpu_core::aqw_metal_blit_causes()[0] > blits,
        switching || !drawn,
        "{from:?} to {to:?}"
    );
    let got = read(device, queue, &dst);
    for (image, (got, expected)) in got.0.iter().zip(&expected.0).enumerate() {
        assert!(
            got == expected,
            "{from:?} to {to:?}, drawn={drawn}: level {}, layer {} differs",
            image as u32 % LEVELS,
            image as u32 / LEVELS,
        );
    }
}

/// Copies that can't be drawn, between ones that can, in one encoder: a source shaders can't
/// read, and a copy inside one texture.
fn check_fallbacks(device: &wgpu::Device, queue: &wgpu::Queue, drawn: bool, seed: &mut u32) {
    let binding = wgpu::TextureUsages::TEXTURE_BINDING;
    let none = wgpu::TextureUsages::empty();
    let [a, b, c] = std::array::from_fn(|_| Pixels::random(LAYERS, seed));
    let readable = texture(device, queue, F::Rgba8Unorm, LAYERS, binding, &a);
    let unreadable = texture(device, queue, F::Rgba8Unorm, LAYERS, none, &b);
    let dst = texture(device, queue, F::Rgba8Unorm, LAYERS, binding, &c);
    let mut expected = c;
    let mut encoder = device.create_command_encoder(&Default::default());
    let size = |w, h| wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let draws = wgpu_core::aqw_metal_copy_draws();
    encoder.copy_texture_to_texture(
        info(&readable, (0, 1, 3, 3)),
        info(&dst, (0, 0, 10, 10)),
        size(40, 40),
    );
    copy_on_cpu(&a, &mut expected, (0, 1, 3, 3), (0, 0, 10, 10), (40, 40, 1));
    encoder.copy_texture_to_texture(
        info(&unreadable, (0, 2, 0, 0)),
        info(&dst, (0, 0, 20, 20)),
        size(20, 30),
    );
    copy_on_cpu(&b, &mut expected, (0, 2, 0, 0), (0, 0, 20, 20), (20, 30, 1));
    encoder.copy_texture_to_texture(
        info(&dst, (0, 0, 5, 5)),
        info(&dst, (0, 1, 0, 0)),
        size(50, 50),
    );
    let before = expected.clone();
    copy_on_cpu(
        &before,
        &mut expected,
        (0, 0, 5, 5),
        (0, 1, 0, 0),
        (50, 50, 1),
    );
    encoder.copy_texture_to_texture(
        info(&readable, (1, 0, 0, 0)),
        info(&dst, (0, 1, 7, 7)),
        size(32, 32),
    );
    copy_on_cpu(&a, &mut expected, (1, 0, 0, 0), (0, 1, 7, 7), (32, 32, 1));
    queue.submit([encoder.finish()]);
    assert_eq!(
        wgpu_core::aqw_metal_copy_draws() - draws,
        if drawn { 2 } else { 0 }
    );
    assert!(read(device, queue, &dst).0 == expected.0, "drawn={drawn}");
}
