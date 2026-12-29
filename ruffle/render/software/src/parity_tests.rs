//! Partial redraw parity: a frame drawn with partial redraw must be byte-identical to the
//! same frame drawn in full, for every kind of draw the room map can be made of.

use super::*;
use ruffle_render::backend::BitmapCacheEntry;
use ruffle_render::bitmap::{BitmapFormat, PixelSnapping};
use ruffle_render::commands::{CommandHandler, RenderBlendMode};
use ruffle_render::matrix::Matrix;
use ruffle_render::shape_utils::{DrawCommand, DrawPath, FillRule};
use ruffle_render::transform::Transform;
use swf::{BlendMode as SwfBlendMode, Twips};

const W: u32 = 160;
const H: u32 = 120;

#[derive(Default)]
struct NullTarget;

impl SoftwareTarget for NullTarget {
    fn resize(&mut self, _width: u32, _height: u32) {}
    fn present_rgba(&mut self, _w: u32, _h: u32, _y: u32, _rows: u32, _rgba: &[u8]) {}
}

fn empty_source() -> impl BitmapSource {
    use ruffle_render::bitmap::BitmapSize;
    struct Empty;
    impl BitmapSource for Empty {
        fn bitmap_size(&self, _id: u16) -> Option<BitmapSize> {
            None
        }
        fn bitmap_handle(&self, _id: u16, _r: &mut dyn RenderBackend) -> Option<BitmapHandle> {
            None
        }
    }
    Empty
}

/// A curved, gradient-filled, stroked shape spanning -10..10 local pixels.
fn register_blob<T: SoftwareTarget + 'static>(backend: &mut SoftwareRenderBackend<T>) -> ShapeHandle {
    let fill = swf::FillStyle::LinearGradient(swf::Gradient {
        matrix: swf::Matrix {
            a: swf::Fixed16::from_f32(0.02),
            d: swf::Fixed16::from_f32(0.02),
            ..Default::default()
        },
        spread: swf::GradientSpread::Pad,
        interpolation: swf::GradientInterpolation::Rgb,
        records: vec![
            swf::GradientRecord {
                ratio: 0,
                color: Color::from_rgba(0xFF_33_88_FF),
            },
            swf::GradientRecord {
                ratio: 255,
                color: Color::from_rgba(0xC0_EE_AA_22),
            },
        ],
    });
    let line = swf::LineStyle::new()
        .with_width(Twips::from_pixels(1.5))
        .with_color(Color::from_rgba(0xFF_11_22_33));
    let outline = vec![
        DrawCommand::MoveTo(swf::Point::from_pixels(-10.0, -8.0)),
        DrawCommand::QuadraticCurveTo {
            control: swf::Point::from_pixels(0.0, -14.0),
            anchor: swf::Point::from_pixels(10.0, -8.0),
        },
        DrawCommand::LineTo(swf::Point::from_pixels(8.0, 9.0)),
        DrawCommand::QuadraticCurveTo {
            control: swf::Point::from_pixels(0.0, 14.0),
            anchor: swf::Point::from_pixels(-8.0, 9.0),
        },
        DrawCommand::LineTo(swf::Point::from_pixels(-10.0, -8.0)),
    ];
    let shape = DistilledShape {
        paths: vec![
            DrawPath::Fill {
                style: &fill,
                winding_rule: FillRule::NonZero,
                commands: outline.clone(),
            },
            DrawPath::Stroke {
                style: &line,
                is_closed: true,
                commands: outline,
            },
        ],
        shape_bounds: swf::Rectangle::ZERO,
        edge_bounds: swf::Rectangle::ZERO,
        id: 7,
    };
    backend.register_shape(shape, &empty_source())
}

/// An opaque full-stage picture standing in for the room map.
fn map_bitmap() -> Bitmap<'static> {
    let mut data = Vec::with_capacity((W * H * 4) as usize);
    for y in 0..H {
        for x in 0..W {
            data.extend_from_slice(&[(x * 3 % 256) as u8, (y * 5 % 256) as u8, ((x + y) % 256) as u8, 255]);
        }
    }
    Bitmap::new(W, H, BitmapFormat::Rgba, data)
}

struct Rig {
    backend: SoftwareRenderBackend<NullTarget>,
    blob: ShapeHandle,
    map: BitmapHandle,
    cached: BitmapHandle,
}

impl Rig {
    fn new(threads: u16, partial: bool, strip_cache_bytes: usize) -> Self {
        let dims = ViewportDimensions {
            width: W,
            height: H,
            scale_factor: 1.0,
        };
        let mut backend =
            SoftwareRenderBackend::new_with_config(NullTarget, dims, threads, strip_cache_bytes);
        backend.set_partial_redraw_enabled(partial);
        let blob = register_blob(&mut backend);
        let map = backend.register_bitmap(map_bitmap()).unwrap();
        let cached = backend
            .create_empty_texture(NonZeroU32::new(40).unwrap(), NonZeroU32::new(30).unwrap())
            .unwrap();
        Self {
            backend,
            blob,
            map,
            cached,
        }
    }

    fn at(x: f64, y: f64, scale: f32) -> Transform {
        Transform {
            matrix: Matrix {
                a: scale,
                d: scale,
                tx: Twips::from_pixels(x),
                ty: Twips::from_pixels(y),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// One picture: map, every suspect overlapping the centre, and a small sprite at (sx, sy).
    fn frame(&mut self, clear: Color, sx: f64, sy: f64, first: bool) {
        let mut cmds = CommandList::new();
        // Full-stage map picture.
        cmds.render_bitmap(
            self.map.clone(),
            Transform::default(),
            false,
            PixelSnapping::Never,
            PixelRegion::for_whole_size(W, H),
        );
        // A HUD widget in the corner, away from the sprite, so partial frames cull it.
        cmds.render_shape(self.blob.clone(), Self::at(14.0, 14.0, 0.5));
        // Viewport-straddling, strip-cached shape (screen -20..180).
        cmds.render_shape(self.blob.clone(), Self::at(80.0, 60.0, 10.0));
        // cacheAsBitmap-style picture.
        cmds.render_bitmap(
            self.cached.clone(),
            Self::at(55.0, 35.0, 1.0),
            true,
            PixelSnapping::Never,
            PixelRegion::for_whole_size(40, 30),
        );
        // Multiply blend over the centre.
        let mut blended = CommandList::new();
        blended.draw_rect(
            Color::from_rgba(0xFF_80_C0_FF),
            Matrix::create_box(60.0, 50.0, Twips::from_pixels(50.0), Twips::from_pixels(35.0)),
        );
        blended.render_shape(self.blob.clone(), Self::at(80.0, 60.0, 1.5));
        cmds.blend(blended, RenderBlendMode::Builtin(SwfBlendMode::Multiply));
        // Vector mask block.
        cmds.push_mask();
        cmds.render_shape(self.blob.clone(), Self::at(85.0, 62.0, 1.2));
        cmds.activate_mask();
        cmds.draw_rect(
            Color::from_rgba(0xFF_20_E0_40),
            Matrix::create_box(50.0, 40.0, Twips::from_pixels(60.0), Twips::from_pixels(40.0)),
        );
        cmds.deactivate_mask();
        cmds.render_shape(self.blob.clone(), Self::at(85.0, 62.0, 1.2));
        cmds.pop_mask();
        // Alpha mask (cacheAsBitmap mask).
        let mut maskee = CommandList::new();
        maskee.draw_rect(
            Color::from_rgba(0xFF_E0_30_30),
            Matrix::create_box(70.0, 40.0, Twips::from_pixels(45.0), Twips::from_pixels(45.0)),
        );
        let mut mask = CommandList::new();
        mask.render_shape(self.blob.clone(), Self::at(78.0, 66.0, 2.0));
        cmds.render_alpha_mask(maskee, mask);
        // The moving sprite.
        cmds.draw_rect(
            Color::from_rgba(0xFF_FF_FF_00),
            Matrix::create_box(6.0, 6.0, Twips::from_pixels(sx), Twips::from_pixels(sy)),
        );

        let entries = if first {
            let mut inner = CommandList::new();
            inner.draw_rect(
                Color::from_rgba(0xFF_30_30_A0),
                Matrix::create_box(40.0, 30.0, Twips::ZERO, Twips::ZERO),
            );
            inner.render_shape(self.blob.clone(), Self::at(20.0, 15.0, 1.0));
            vec![BitmapCacheEntry {
                handle: self.cached.clone(),
                commands: inner,
                clear: Color::from_rgba(0),
                filters: Vec::new(),
                fresh: true,
                ancestors: Vec::new(),
            }]
        } else {
            Vec::new()
        };
        self.backend.submit_frame(clear, cmds, entries);
    }
}

fn run_parity(threads: u16, clear: Color) {
    // Partial redraw with the strip cache, as the game runs it, against a full redraw with
    // no cache at all, so a strip replay at the wrong offset shows up too.
    let mut partial = Rig::new(threads, true, 16 * 1024 * 1024);
    let mut full = Rig::new(threads, false, 0);
    let path = [(74.0, 54.0), (77.0, 56.5), (80.5, 59.0), (84.0, 61.5), (79.0, 63.0)];
    for (i, &(sx, sy)) in path.iter().enumerate() {
        partial.frame(clear, sx, sy, i == 0);
        full.frame(clear, sx, sy, i == 0);
        let p = partial.backend.framebuffer.data_as_u8_slice();
        let f = full.backend.framebuffer.data_as_u8_slice();
        if p != f {
            let diff: Vec<(usize, usize)> = p
                .chunks_exact(4)
                .zip(f.chunks_exact(4))
                .enumerate()
                .filter(|(_, (a, b))| a != b)
                .map(|(n, _)| (n % W as usize, n / W as usize))
                .collect();
            let (x0, y0) = diff.iter().fold((usize::MAX, usize::MAX), |a, d| (a.0.min(d.0), a.1.min(d.1)));
            let (x1, y1) = diff.iter().fold((0, 0), |a, d| (a.0.max(d.0), a.1.max(d.1)));
            panic!(
                "frame {i} (threads={threads}, clear={clear:?}): {} pixels differ in x {x0}..={x1}, y {y0}..={y1}",
                diff.len()
            );
        }
        assert!(
            p.chunks_exact(4).all(|px| px[3] == 255),
            "frame {i} (threads={threads}): a pixel under the opaque map is transparent"
        );
    }
    let stats = partial.backend.partial_redraw_stats();
    assert_eq!(stats.full_frames, 1, "threads={threads}: {stats:?}");
    assert_eq!(stats.partial_frames, path.len() as u64 - 1, "threads={threads}: {stats:?}");
    assert!(stats.culled_draws > 0, "threads={threads}: nothing was culled: {stats:?}");
    assert!(
        partial.backend.strip_cache_stats().hits > 0,
        "threads={threads}: partial frames never replayed a cached strip"
    );
}

#[test]
fn partial_redraw_matches_full_redraw_with_every_suspect_on_screen() {
    for threads in [0u16, 2] {
        run_parity(threads, Color::from_rgba(0xFF_00_00_00));
        run_parity(threads, Color::from_rgba(0));
    }
}

#[test]
fn partial_redraw_is_off_unless_the_env_turns_it_on() {
    use crate::dirty::partial_redraw_from_env;
    assert!(!partial_redraw_from_env(None), "unset must mean off");
    assert!(!partial_redraw_from_env(Some("0")));
    assert!(!partial_redraw_from_env(Some("")));
    assert!(partial_redraw_from_env(Some("1")));
    assert!(partial_redraw_from_env(Some(" 1 ")));
}

/// A handle another backend made (the game's deferred-tessellation placeholder is one): the
/// software backend can't bound it, and can't draw it either.
#[derive(Debug)]
struct Foreign;
impl ruffle_render::backend::ShapeHandleImpl for Foreign {}
impl ruffle_render::bitmap::BitmapHandleImpl for Foreign {}

/// The planner gives a foreign shape or Stage3D texture no bounds, so a frame where only such
/// an item appears, moves or goes is planned without a rect for it. That is only safe while
/// the backend draws nothing for it; this pins it: partial and full frames stay equal while
/// a shape is swapped for a placeholder and back, as a background tessellation does.
#[test]
fn items_without_bounds_draw_nothing_so_partial_frames_stay_equal() {
    let placeholder = ShapeHandle(std::sync::Arc::new(Foreign));
    let texture = BitmapHandle(std::sync::Arc::new(Foreign));
    let mut partial = Rig::new(0, true, 16 * 1024 * 1024);
    let mut full = Rig::new(0, false, 0);
    // (real shape at, placeholder at, foreign Stage3D at)
    let frames: [(Option<(f64, f64)>, Option<(f64, f64)>, Option<(f64, f64)>); 5] = [
        (Some((40.0, 40.0)), None, None),
        (None, Some((40.0, 40.0)), None),
        (None, Some((60.0, 50.0)), Some((90.0, 70.0))),
        (Some((60.0, 50.0)), None, Some((95.0, 72.0))),
        (None, None, None),
    ];
    for (i, (real, ph, stage3d)) in frames.iter().enumerate() {
        for rig in [&mut partial, &mut full] {
            let mut cmds = CommandList::new();
            cmds.render_bitmap(
                rig.map.clone(),
                Transform::default(),
                false,
                PixelSnapping::Never,
                PixelRegion::for_whole_size(W, H),
            );
            if let Some((x, y)) = real {
                cmds.render_shape(rig.blob.clone(), Rig::at(*x, *y, 1.5));
            }
            if let Some((x, y)) = ph {
                cmds.render_shape(placeholder.clone(), Rig::at(*x, *y, 1.5));
            }
            if let Some((x, y)) = stage3d {
                cmds.commands.push(ruffle_render::commands::Command::RenderStage3D {
                    bitmap: texture.clone(),
                    transform: Rig::at(*x, *y, 1.0),
                });
            }
            rig.backend.submit_frame(Color::from_rgba(0xFF_00_00_00), cmds, Vec::new());
        }
        let p = partial.backend.framebuffer.data_as_u8_slice();
        let f = full.backend.framebuffer.data_as_u8_slice();
        let differing = p.chunks_exact(4).zip(f.chunks_exact(4)).filter(|(a, b)| a != b).count();
        assert_eq!(differing, 0, "frame {i}: {differing} pixels differ");
    }
    let stats = partial.backend.partial_redraw_stats();
    // Frame 2 changed only items without bounds: planned clean, and still equal to full.
    assert!(stats.clean_frames >= 1, "{stats:?}");
    assert!(stats.partial_frames >= 2, "{stats:?}");
}
