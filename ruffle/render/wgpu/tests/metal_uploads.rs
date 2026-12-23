//! AQW build: exercise Metal buffer-to-texture uploads with both settings of the
//! switch. Each run compares every texel against the same deterministic byte image.
//! Keep readback blits out of the upload pass counts.

#![cfg(target_os = "macos")]

use futures::executor::block_on;
use wgpu::{TextureFormat as F, util::DeviceExt};

const WIDTH: u32 = 37;
const HEIGHT: u32 = 13;
const PITCH: u32 = 256;
const ROWS: u32 = HEIGHT + 4;
const IMAGE: u32 = PITCH * ROWS;

#[test]
fn texture_uploads_match_blits() {
    // Separate processes avoid mutating the environment of a multithreaded test
    // and give each setting a fresh adapter, pipeline cache and counters.
    if std::env::var_os("AQW_UPLOAD_TEST_CHILD").is_none() {
        for switch in ["1", "0"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "texture_uploads_match_blits", "--nocapture"])
                .env("AQW_UPLOAD_TEST_CHILD", "1")
                .env("RUFFLE_METAL_BLIT_TEXTURES", switch)
                .env("RUFFLE_METAL_BLIT_COPIES", "0")
                .status()
                .unwrap();
            assert!(status.success(), "RUFFLE_METAL_BLIT_TEXTURES={switch}");
        }
        return;
    }
    let blit = std::env::var("RUFFLE_METAL_BLIT_TEXTURES").unwrap() == "1";
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter = match block_on(instance.request_adapter(&Default::default())) {
        Ok(adapter) => adapter,
        Err(reason) => {
            eprintln!("Metal upload test skipped (blit={blit}): no Metal adapter: {reason}");
            return;
        }
    };
    let name = adapter.get_info().name;
    // SAFETY: read a cached capability without taking ownership of any resource.
    let apple7 = unsafe { adapter.as_hal::<wgpu_core::api::Metal>() }
        .expect("Metal adapter")
        .aqw_apple7_or_later();
    if !apple7 {
        eprintln!("Metal upload test skipped: {name} does not support Apple7");
        return;
    }
    let (device, queue) = block_on(adapter.request_device(&Default::default())).unwrap();
    check_mixed_uploads(&device, &queue, blit);
    for format in [
        F::Rgba8Unorm,
        F::Rgba8UnormSrgb,
        F::Bgra8Unorm,
        F::Bgra8UnormSrgb,
    ] {
        check_uploads(&device, &queue, format, blit);
        eprintln!("{name}: {format:?}, blit={blit}, readback and sampling matched");
    }
}

// An ineligible upload leaves a blit encoder open. Follow it with an eligible
// single-layer sRGB texture without asking wgpu for any view formats.
fn check_mixed_uploads(device: &wgpu::Device, queue: &wgpu::Queue, blit: bool) {
    let data: Vec<u8> = (0..=255).collect();
    let src = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &data,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    let out = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 512,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let textures = [(256, F::R8Unorm), (64, F::Rgba8UnormSrgb)].map(|(width, format)| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            format,
            size: wgpu::Extent3d {
                width,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    });
    queue.submit([]);
    let draws = wgpu_core::aqw_metal_texture_draws();
    let blits = wgpu_core::aqw_metal_transfers().2;
    let mut encoder = device.create_command_encoder(&Default::default());
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(256),
        rows_per_image: None,
    };
    for texture in &textures {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &src,
                layout,
            },
            texture.as_image_copy(),
            texture.size(),
        );
    }
    queue.submit([encoder.finish()]);
    assert_eq!(wgpu_core::aqw_metal_transfers().2 - blits, 1);
    assert_eq!(
        wgpu_core::aqw_metal_texture_draws() - draws,
        u64::from(!blit)
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    for (i, texture) in textures.iter().enumerate() {
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &out,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: i as u64 * 256,
                    ..layout
                },
            },
            texture.size(),
        );
    }
    queue.submit([encoder.finish()]);
    let bytes = read_back(device, &out);
    assert_eq!(&bytes[..256], data);
    assert_eq!(&bytes[256..], data);
}

fn read_back(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Vec<u8> {
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |result| result.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = slice.get_mapped_range().unwrap().to_vec();
    buffer.unmap();
    bytes
}

fn check_uploads(device: &wgpu::Device, queue: &wgpu::Queue, format: F, blit: bool) {
    let linear = format.remove_srgb_suffix();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("uploaded array"),
        size: wgpu::Extent3d {
            width: WIDTH * 2,
            height: HEIGHT * 2,
            depth_or_array_layers: 3,
        },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[linear],
    });
    let mut seed = 0x12345678u32;
    let data: Vec<u8> = (0..4 * IMAGE + 64)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    let source = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("random bytes"),
        contents: &data,
        usage: wgpu::BufferUsages::COPY_SRC,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("GPU-written staging"),
        size: data.len() as u64,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.submit([]);
    let layout = |offset: u32| wgpu::TexelCopyBufferLayout {
        offset: offset.into(),
        bytes_per_row: Some(PITCH),
        rows_per_image: Some(ROWS),
    };
    let extent = wgpu::Extent3d {
        width: WIDTH,
        height: HEIGHT,
        depth_or_array_layers: 1,
    };
    let destination = |x, y, z| wgpu::TexelCopyTextureInfo {
        mip_level: 1,
        origin: wgpu::Origin3d { x, y, z },
        ..texture.as_image_copy()
    };
    let mut expected = vec![0; (2 * IMAGE) as usize];
    let mut encoder = device.create_command_encoder(&Default::default());
    let (copies, _, blits) = wgpu_core::aqw_metal_transfers();
    let draws = wgpu_core::aqw_metal_texture_draws();
    encoder.copy_buffer_to_buffer(&source, 0, &staging, 0, data.len() as u64);
    // Initialize two layers together, then overwrite overlapping rectangles of the
    // second. Nonzero bytes outside both rectangles must survive the load/store.
    for (offset, x, y, z, width, height, count) in [
        (12, 0, 0, 1, WIDTH, HEIGHT, 2),
        (2 * IMAGE + 4, 3, 1, 2, 21, 9, 1),
        (3 * IMAGE + 20, 13, 5, 2, 24, 8, 1),
    ] {
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: layout(offset),
            },
            destination(x, y, z),
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: count,
            },
        );
        for layer in 0..count {
            for row in 0..height {
                let from = (offset + layer * IMAGE + row * PITCH) as usize;
                let to = ((z - 1 + layer) * IMAGE + (y + row) * PITCH + x * 4) as usize;
                expected[to..to + width as usize * 4]
                    .copy_from_slice(&data[from..from + width as usize * 4]);
            }
        }
    }
    let sampled = sample_last_layer(device, &mut encoder, &texture, linear, extent);
    queue.submit([encoder.finish()]);
    let (copies_after, _, blits_after) = wgpu_core::aqw_metal_transfers();
    assert!(copies_after > copies, "staging copy did not draw");
    assert_eq!(
        wgpu_core::aqw_metal_texture_draws() - draws,
        if blit { 0 } else { 4 },
        "{format:?}"
    );
    assert_eq!(blits_after > blits, blit, "{format:?}");

    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("readback"),
        size: (3 * IMAGE).into(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    for (i, src) in [
        destination(0, 0, 1),
        destination(0, 0, 2),
        sampled.as_image_copy(),
    ]
    .into_iter()
    .enumerate()
    {
        encoder.copy_texture_to_buffer(
            src,
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: layout(i as u32 * IMAGE),
            },
            extent,
        );
    }
    queue.submit([encoder.finish()]);
    let bytes = read_back(device, &readback);
    for (i, image) in [0, 1, 1].into_iter().enumerate() {
        for row in 0..HEIGHT {
            let from = (i as u32 * IMAGE + row * PITCH) as usize;
            let to = (image * IMAGE + row * PITCH) as usize;
            assert_eq!(
                &bytes[from..from + WIDTH as usize * 4],
                &expected[to..to + WIDTH as usize * 4],
                "{format:?}, blit={blit}, image {i}, row {row}"
            );
        }
    }
}

const SAMPLE_SHADER: &str = r"
    @group(0) @binding(0) var image: texture_2d<f32>;
    @vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
        let p = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
        return vec4f(p[i], 0, 1);
    }
    @fragment fn fs(@builtin(position) p: vec4f) -> @location(0) vec4f {
        return textureLoad(image, vec2i(p.xy), 0);
    }
";

#[test]
fn sample_shader_validates_without_a_device() {
    let module = naga::front::wgsl::parse_str(SAMPLE_SHADER).unwrap();
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    )
    .validate(&module)
    .unwrap();
}

// Read the just-uploaded mip through a linear view. A texel fetch and a matching
// color target let us compare the sampled bytes even for sRGB and BGRA textures.
fn sample_last_layer(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    linear: F,
    size: wgpu::Extent3d,
) -> wgpu::Texture {
    let source = texture.create_view(&wgpu::TextureViewDescriptor {
        format: Some(linear),
        dimension: Some(wgpu::TextureViewDimension::D2),
        base_mip_level: 1,
        mip_level_count: Some(1),
        base_array_layer: 2,
        array_layer_count: Some(1),
        ..Default::default()
    });
    let result = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sampled pixels"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: linear,
        usage: wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(SAMPLE_SHADER.into()),
    });
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs"),
            buffers: &[],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs"),
            targets: &[Some(linear.into())],
            compilation_options: Default::default(),
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview_mask: None,
        cache: None,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&source),
        }],
    });
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &result.create_view(&Default::default()),
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    });
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &group, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    result
}
