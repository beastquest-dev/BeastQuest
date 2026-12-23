//! BeastQuest: the GPU device is lost and the renderer goes on with a new one: the picture is
//! the same as before, twice in a row, directly and behind a render thread, with one device
//! for several renderers, and nothing of the old device stays in memory. Skipped where there
//! is no Metal adapter.

#![cfg(target_os = "macos")]

use ruffle_render::backend::{BitmapCacheEntry, RenderBackend, ShapeHandle, ViewportDimensions};
use ruffle_render::bitmap::{
    Bitmap, BitmapFormat, BitmapHandle, BitmapSize, BitmapSource, PixelRegion, PixelSnapping,
};
use ruffle_render::commands::{CommandHandler, CommandList, RenderBlendMode};
use ruffle_render::filters::Filter;
use ruffle_render::matrix::Matrix;
use ruffle_render::quality::StageQuality;
use ruffle_render::transform::Transform;
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::render_thread::{ThreadedBackend, rebuild, with_wgpu_backend};
use ruffle_render_wgpu::target::TextureTarget;
use ruffle_render_wgpu::wgpu;
use std::num::NonZeroU32;
use std::sync::Arc;
use swf::{BlendMode, Color, Twips};

type Backend = WgpuRenderBackend<TextureTarget>;

const SIZE: (u32, u32) = (320, 240);
const CACHED: u32 = 64;

fn descriptors() -> Option<Arc<Descriptors>> {
    let instance = create_wgpu_instance(wgpu::Backends::METAL, Default::default(), None);
    let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
        wgpu::Backends::METAL,
        &instance,
        None,
        wgpu::PowerPreference::HighPerformance,
    ))
    .ok()?;
    Some(Arc::new(Descriptors::new(instance, adapter, device, queue)))
}

fn target(descriptors: &Descriptors) -> TextureTarget {
    TextureTarget::new(&descriptors.device, SIZE).expect("a target")
}

/// A renderer, directly or behind a render thread.
fn renderer(descriptors: &Arc<Descriptors>, threaded: bool) -> Box<dyn RenderBackend> {
    let mut backend = Backend::new(descriptors.clone(), target(descriptors)).expect("a renderer");
    backend.set_quality(StageQuality::High);
    if threaded {
        Box::new(ThreadedBackend::new(backend))
    } else {
        Box::new(backend)
    }
}

/// What the movie keeps: its own copy of a bitmap and a shape filled with it, and the handles.
struct Kept {
    pixels: Vec<u8>,
    bitmap: Option<BitmapHandle>,
    shapes: Vec<ShapeHandle>,
    cached: Option<BitmapHandle>,
}

struct Fill(BitmapHandle);

impl BitmapSource for Fill {
    fn bitmap_size(&self, _: u16) -> Option<BitmapSize> {
        Some(BitmapSize {
            width: 32,
            height: 32,
        })
    }
    fn bitmap_handle(&self, _: u16, _: &mut dyn RenderBackend) -> Option<BitmapHandle> {
        Some(self.0.clone())
    }
}

fn shape(fill: swf::FillStyle) -> swf::Shape {
    let px = Twips::from_pixels_i32;
    let bounds = swf::Rectangle {
        x_min: px(0),
        x_max: px(60),
        y_min: px(0),
        y_max: px(60),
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
            fill_styles: vec![fill],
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
            edge(60, 20),
            edge(-35, 40),
            edge(-25, -60),
        ],
    }
}

fn gradient() -> swf::FillStyle {
    let record = |ratio, r, g, b| swf::GradientRecord {
        ratio,
        color: Color { r, g, b, a: 255 },
    };
    swf::FillStyle::LinearGradient(swf::Gradient {
        matrix: swf::Matrix {
            tx: Twips::from_pixels_i32(30),
            ty: Twips::from_pixels_i32(30),
            ..swf::Matrix::scale(swf::Fixed16::from_f32(0.037), swf::Fixed16::from_f32(0.037))
        },
        spread: swf::GradientSpread::Pad,
        interpolation: swf::GradientInterpolation::Rgb,
        records: vec![record(0, 250, 40, 10), record(255, 10, 60, 240)],
    })
}

fn at(x: i32, y: i32) -> Transform {
    Transform {
        matrix: Matrix::translate(Twips::from_pixels_i32(x), Twips::from_pixels_i32(y)),
        ..Default::default()
    }
}

impl Kept {
    fn new() -> Self {
        Self {
            pixels: (0..32 * 32u32)
                .flat_map(|i| [(i * 7) as u8, (i * 3) as u8, (i / 4) as u8, 255])
                .collect(),
            bitmap: None,
            shapes: Vec::new(),
            cached: None,
        }
    }

    /// Registers what isn't registered, or was lost, as the movie does when it draws.
    fn register(&mut self, renderer: &mut dyn RenderBackend) {
        if self.bitmap.as_ref().is_none_or(|bitmap| bitmap.is_lost()) {
            let bitmap = Bitmap::new(32, 32, BitmapFormat::Rgba, self.pixels.clone());
            self.bitmap = Some(renderer.register_bitmap(bitmap).expect("a bitmap"));
        }
        self.shapes.retain(|shape| !shape.is_lost());
        if self.shapes.is_empty() {
            let fills = [
                swf::FillStyle::Color(Color::from_rgb(0x2a8c4f, 255)),
                gradient(),
                swf::FillStyle::Bitmap {
                    id: 1,
                    matrix: swf::Matrix::scale(
                        swf::Fixed16::from_f32(20.0),
                        swf::Fixed16::from_f32(20.0),
                    ),
                    is_smoothed: true,
                    is_repeating: true,
                },
            ];
            let source = Fill(self.bitmap.clone().expect("registered"));
            for fill in fills {
                let handle = renderer.register_shape((&shape(fill)).into(), &source);
                self.shapes.push(handle);
            }
        }
        if self.cached.as_ref().is_none_or(|cached| cached.is_lost()) {
            let side = NonZeroU32::new(CACHED).expect("not 0");
            self.cached = Some(
                renderer
                    .create_empty_texture(side, side)
                    .expect("a texture"),
            );
        }
    }

    /// Shapes of every fill, a bitmap, a blend, a mask and a glowing cached object.
    fn draw(&self, renderer: &mut dyn RenderBackend) {
        let mut commands = CommandList::new();
        for (i, shape) in self.shapes.iter().enumerate() {
            commands.render_shape(shape.clone(), at(10 + 70 * i as i32, 10));
        }
        let bitmap = self.bitmap.clone().expect("registered");
        let whole = PixelRegion::for_whole_size(32, 32);
        commands.render_bitmap(bitmap, at(230, 20), true, PixelSnapping::Never, whole);
        let mut blended = CommandList::new();
        blended.render_shape(self.shapes[1].clone(), at(40, 30));
        commands.blend(blended, RenderBlendMode::Builtin(BlendMode::Difference));
        commands.push_mask();
        commands.render_shape(self.shapes[0].clone(), at(120, 120));
        commands.activate_mask();
        commands.render_shape(self.shapes[2].clone(), at(130, 125));
        commands.deactivate_mask();
        commands.render_shape(self.shapes[0].clone(), at(120, 120));
        commands.pop_mask();
        let cached = self.cached.clone().expect("registered");
        let whole = PixelRegion::for_whole_size(CACHED, CACHED);
        commands.render_bitmap(
            cached.clone(),
            at(20, 130),
            false,
            PixelSnapping::Never,
            whole,
        );
        let mut inside = CommandList::new();
        inside.render_shape(self.shapes[1].clone(), at(4, 4));
        let blur = swf::Fixed16::from_f32(6.0);
        let entry = BitmapCacheEntry {
            handle: cached,
            commands: inside,
            clear: Color::TRANSPARENT,
            filters: vec![Filter::GlowFilter(swf::GlowFilter {
                color: Color::from_rgb(0xffcc00, 255),
                blur_x: blur,
                blur_y: blur,
                strength: swf::Fixed8::from_f32(2.0),
                flags: swf::GlowFilterFlags::COMPOSITE_SOURCE
                    | swf::GlowFilterFlags::from_passes(1),
            })],
            fresh: false,
            ancestors: Vec::new(),
        };
        renderer.submit_frame(Color::WHITE, commands, vec![entry]);
    }

    fn picture(&mut self, renderer: &mut dyn RenderBackend) -> image::RgbaImage {
        self.register(renderer);
        self.draw(renderer);
        with_wgpu_backend::<TextureTarget, _>(renderer, |backend| backend.capture_frame())
            .expect("a wgpu renderer")
            .expect("a picture")
    }
}

fn lose(descriptors: &Descriptors) {
    descriptors.device.destroy();
    let _ = descriptors.device.poll(wgpu::PollType::Poll);
    assert!(descriptors.loss.is_lost(), "the device says it's lost");
}

/// How many buffers and textures the device has in GPU memory. (Metal doesn't say how large.)
fn held(descriptors: &Descriptors) -> isize {
    let hal = descriptors.device.get_internal_counters().hal;
    hal.buffers.read() + hal.textures.read()
}

fn colours(picture: &image::RgbaImage) -> usize {
    let colours: std::collections::HashSet<_> = picture.pixels().map(|pixel| pixel.0).collect();
    colours.len()
}

fn the_same_picture(threaded: bool) {
    let Some(mut current) = descriptors() else {
        eprintln!("skipped: no Metal adapter");
        return;
    };
    let mut renderer = renderer(&current, threaded);
    let mut kept = Kept::new();
    let before = kept.picture(&mut *renderer);
    assert!(colours(&before) > 100, "the scene is drawn");
    let mut old = Vec::new();
    let in_use = held(&current);
    assert!(in_use > 20, "{in_use} buffers and textures in use");
    for round in 1..=3 {
        lose(&current);
        // The game goes on for a moment before the app sees it.
        kept.draw(&mut *renderer);
        assert!(
            !kept.shapes[0].is_lost(),
            "nothing to register it with before the renderer is rebuilt"
        );
        let stale = (
            kept.shapes.clone(),
            kept.bitmap.clone(),
            kept.cached.clone(),
        );
        let next = descriptors().expect("another device");
        rebuild(&mut *renderer, next.clone(), target(&next))
            .expect("a wgpu renderer")
            .expect("rebuilt");
        assert!(kept.shapes.iter().all(|shape| shape.is_lost()));
        assert!(kept.bitmap.as_ref().is_some_and(|bitmap| bitmap.is_lost()));
        // A handle nobody replaced is left out of the picture, which isn't fatal.
        kept.draw(&mut *renderer);
        let after = kept.picture(&mut *renderer);
        assert!(before == after, "round {round}: the picture is the same");
        assert_eq!(kept.picture(&mut *renderer), after, "and stays the same");
        assert!(next.loss.reason().is_none(), "the new device works");
        old.push((current, stale));
        current = next;
        let left: Vec<_> = old.iter().map(|(old, _)| held(old)).collect();
        let now = held(&current);
        println!("round {round}, threaded {threaded}: {now} in use, old devices {left:?}");
        assert!(
            now <= in_use,
            "no more in use than at first: {now}, {in_use}"
        );
    }
    for (descriptors, _handles_still_kept) in &old {
        let left = held(descriptors);
        assert!(
            left <= 4,
            "a lost device still holds {left} buffers and textures"
        );
    }
}

#[test]
fn the_picture_is_the_same_after_each_loss() {
    the_same_picture(false);
}

#[test]
fn the_picture_is_the_same_after_each_loss_with_a_render_thread() {
    the_same_picture(true);
}

/// The tabs share a device: each is rebuilt on the same new one.
#[test]
fn renderers_that_share_a_device_all_go_on() {
    let Some(first) = descriptors() else {
        return;
    };
    let mut tabs: Vec<_> = (0..3)
        .map(|_| (renderer(&first, true), Kept::new()))
        .collect();
    let before: Vec<_> = tabs
        .iter_mut()
        .map(|(renderer, kept)| kept.picture(&mut **renderer))
        .collect();
    lose(&first);
    let next = descriptors().expect("another device");
    for (renderer, _) in &mut tabs {
        rebuild(&mut **renderer, next.clone(), target(&next))
            .expect("a wgpu renderer")
            .expect("rebuilt");
    }
    for ((renderer, kept), before) in tabs.iter_mut().zip(&before) {
        assert!(kept.picture(&mut **renderer) == *before);
    }
    assert!(next.loss.reason().is_none());
}

/// The viewport and quality stay, and a rebuild that fails changes nothing.
#[test]
fn a_rebuild_that_fails_changes_nothing() {
    let Some(first) = descriptors() else {
        return;
    };
    let mut renderer = renderer(&first, true);
    renderer.set_viewport_dimensions(ViewportDimensions {
        width: 200,
        height: 150,
        scale_factor: 2.0,
    });
    let mut kept = Kept::new();
    let before = kept.picture(&mut *renderer);
    let next = descriptors().expect("another device");
    let mut too_large = target(&next);
    too_large.size.width = next.limits.max_texture_dimension_2d + 1;
    let failed = rebuild(&mut *renderer, next.clone(), too_large).expect("a wgpu renderer");
    assert!(failed.is_err());
    assert!(!kept.shapes[0].is_lost() && first.loss.reason().is_none());
    assert!(
        kept.picture(&mut *renderer) == before,
        "it goes on as it was"
    );
    lose(&first);
    rebuild(&mut *renderer, next.clone(), target(&next))
        .expect("a wgpu renderer")
        .expect("rebuilt");
    let viewport = renderer.viewport_dimensions();
    assert_eq!(
        (viewport.width, viewport.height, viewport.scale_factor),
        (200, 150, 2.0)
    );
    assert!(kept.picture(&mut *renderer) == before);
}

/// Pixels only the GPU had are reported lost, not read as transparent black.
#[test]
fn pixels_only_the_gpu_had_are_reported_lost() {
    let Some(first) = descriptors() else {
        return;
    };
    let mut renderer = renderer(&first, false);
    let mut kept = Kept::new();
    kept.register(&mut *renderer);
    let mut commands = CommandList::new();
    commands.render_shape(kept.shapes[0].clone(), at(0, 0));
    let drawn = kept.bitmap.clone().expect("registered");
    let whole = PixelRegion::for_whole_size(32, 32);
    let mut draw = || {
        renderer
            .render_offscreen(drawn.clone(), commands.clone(), StageQuality::Low, whole)
            .expect("drawn")
    };
    let (sync, later) = (draw(), draw());
    lose(&first);
    let read = |renderer: &mut dyn RenderBackend, sync| {
        let mut called = false;
        let result = renderer.resolve_sync_handle(sync, Box::new(|_, _| called = true));
        (
            matches!(result, Err(ruffle_render::error::Error::DeviceLost)),
            called,
        )
    };
    assert_eq!(read(&mut *renderer, sync), (true, false));
    let next = descriptors().expect("another device");
    rebuild(&mut *renderer, next.clone(), target(&next))
        .expect("a wgpu renderer")
        .expect("rebuilt");
    assert_eq!(read(&mut *renderer, later), (true, false));
    kept.picture(&mut *renderer);
    assert!(next.loss.reason().is_none());
}
