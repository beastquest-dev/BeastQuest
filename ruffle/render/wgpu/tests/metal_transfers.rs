//! AQW build: buffer copies and clears on Metal are drawn in render passes instead of blit
//! passes (see `wgpu_hal::metal::transfer`). This checks their results against a model of the
//! buffers, including copies that depend on earlier ones in the same encoder, and that no blit
//! pass was opened for them. Skipped where there is no Metal adapter.

#![cfg(target_os = "macos")]

use std::sync::{Mutex, MutexGuard};

/// The blit-pass counter is process-wide, so the tests here take turns.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn metal_device() -> Option<(wgpu::Device, wgpu::Queue)> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        futures::executor::block_on(instance.request_adapter(&Default::default())).ok()?;
    futures::executor::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).ok()
}

const SIZE: u64 = 64 * 1024;

/// The buffers' expected contents.
struct Model {
    buffers: Vec<Vec<u8>>,
}

impl Model {
    fn copy(&mut self, src: usize, src_offset: u64, dst: usize, dst_offset: u64, size: u64) {
        let data =
            self.buffers[src][src_offset as usize..(src_offset + size) as usize].to_vec();
        self.buffers[dst][dst_offset as usize..(dst_offset + size) as usize]
            .copy_from_slice(&data);
    }

    fn clear(&mut self, buffer: usize, start: u64, end: u64) {
        self.buffers[buffer][start as usize..end as usize].fill(0);
    }
}

fn read_back(device: &wgpu::Device, queue: &wgpu::Queue, buffer: &wgpu::Buffer) -> Vec<u8> {
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: SIZE,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(buffer, 0, &readback, 0, SIZE);
    queue.submit([encoder.finish()]);
    let slice = readback.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.expect("map"));
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let data = slice.get_mapped_range().expect("mapped range").to_vec();
    readback.unmap();
    data
}

#[test]
fn copies_and_clears_match_the_model_without_blit_passes() {
    let _serial = serial();
    let Some((device, queue)) = metal_device() else {
        eprintln!("no Metal adapter; skipped");
        return;
    };
    let (_, _, blits_before) = wgpu_core::aqw_metal_transfers();

    let usage = wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST;
    let buffers: Vec<wgpu::Buffer> = (0..3)
        .map(|i| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(["a", "b", "c"][i]),
                size: SIZE,
                usage,
                mapped_at_creation: false,
            })
        })
        .collect();
    // New buffers read as zeros (wgpu clears them lazily, which is a clear_buffer too).
    let mut model = Model {
        buffers: vec![vec![0; SIZE as usize]; 3],
    };

    // Distinct bytes everywhere, through queue.write_buffer (a staged copy).
    for (index, buffer) in buffers.iter().enumerate() {
        let pattern: Vec<u8> = (0..SIZE)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 7) as u8 ^ (index as u8 * 85))
            .collect();
        queue.write_buffer(buffer, 0, &pattern);
        model.buffers[index].copy_from_slice(&pattern);
    }
    // A partial write into the middle, at a 4-byte (not 16-byte) offset.
    let partial: Vec<u8> = (0..36u8).collect();
    queue.write_buffer(&buffers[1], 20_004, &partial);
    model.buffers[1][20_004..20_040].copy_from_slice(&partial);

    let (a, b, c) = (0, 1, 2);
    let ops: &[(&str, usize, u64, usize, u64, u64)] = &[
        // (what, src, src offset, dst, dst offset, size); "clear" uses dst and the range.
        ("copy", a, 16, b, 0, 4096),          // 16-byte elements
        ("copy", a, 4, b, 8000, 40),          // words
        ("clear", 0, 0, b, 400, 800),         // part of what the first copy wrote
        ("copy", b, 0, c, 0, 16_384),         // reads what the copies and the clear wrote
        ("copy", c, 0, a, 32_768, 1024),      // reads c, written just before
        ("copy", a, 32_768, c, 4096, 1024),   // reads a, written just before
        ("copy", c, 0, a, 1024, 256),         // reads c, last written two copies ago
        ("copy", b, 20_000, a, 60_000, 44),   // the partial write
        ("clear", 0, 0, c, 60_000, 60_004),   // one word
        ("copy", c, 8, b, 12, 4),             // one word, then
        ("copy", b, 12, c, 9_000, 4),         // read straight back
    ];
    let mut encoder = device.create_command_encoder(&Default::default());
    for &(what, src, src_offset, dst, dst_offset, size) in ops {
        if what == "clear" {
            encoder.clear_buffer(&buffers[dst], dst_offset, Some(size - dst_offset));
            model.clear(dst, dst_offset, size);
        } else {
            encoder.copy_buffer_to_buffer(
                &buffers[src],
                src_offset,
                &buffers[dst],
                dst_offset,
                size,
            );
            model.copy(src, src_offset, dst, dst_offset, size);
        }
    }
    let (draws_before, passes_before, _) = wgpu_core::aqw_metal_transfers();
    let commands = encoder.finish();
    let (draws_after, passes_after, _) = wgpu_core::aqw_metal_transfers();
    // One draw per operation. Passes: the first two copies; the clear (it overwrites what the
    // first copy wrote); b -> c (reads the clear); c -> a; a -> c; the next four, which touch
    // only bytes no draw of their pass touched; the last copy (reads the one before).
    assert_eq!(draws_after - draws_before, ops.len() as u64);
    assert_eq!(passes_after - passes_before, 6);
    queue.submit([commands]);

    for (index, buffer) in buffers.iter().enumerate() {
        let got = read_back(&device, &queue, buffer);
        let first_bad = got
            .iter()
            .zip(&model.buffers[index])
            .position(|(got, want)| got != want);
        assert_eq!(first_bad, None, "buffer {index} differs from the model");
    }

    let (_, _, blits_after) = wgpu_core::aqw_metal_transfers();
    assert_eq!(
        blits_after, blits_before,
        "buffer copies and clears opened blit passes"
    );
}

#[test]
fn texture_uploads_still_work_next_to_drawn_copies() {
    let _serial = serial();
    let Some((device, queue)) = metal_device() else {
        eprintln!("no Metal adapter; skipped");
        return;
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("upload"),
        size: wgpu::Extent3d {
            width: 64,
            height: 4,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let pixels: Vec<u8> = (0..64 * 4 * 4).map(|i| (i * 7 % 251) as u8).collect();
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("staging"),
        size: SIZE,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("out"),
        size: SIZE,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let source = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("source"),
        size: SIZE,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    // Buffer copy, texture upload, copy out of the texture (blit), then a buffer
    // copy of what the blit wrote: the passes must stay in order.
    queue.write_buffer(&source, 256, &pixels);
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(&source, 256, &staging, 8192, pixels.len() as u64);
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 8192,
        bytes_per_row: Some(256),
        rows_per_image: Some(4),
    };
    let extent = wgpu::Extent3d {
        width: 64,
        height: 4,
        depth_or_array_layers: 1,
    };
    encoder.copy_buffer_to_texture(
        wgpu::TexelCopyBufferInfo {
            buffer: &staging,
            layout,
        },
        texture.as_image_copy(),
        extent,
    );
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &out,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(4),
            },
        },
        extent,
    );
    encoder.copy_buffer_to_buffer(&out, 0, &staging, 32_768, pixels.len() as u64);
    queue.submit([encoder.finish()]);

    let got = read_back(&device, &queue, &staging);
    assert_eq!(&got[8192..8192 + pixels.len()], &pixels[..]);
    assert_eq!(&got[32_768..32_768 + pixels.len()], &pixels[..]);
}
