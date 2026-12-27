//! AQW build: draw texture copies, so the driver needn't keep memory for blit passes. A run
//! of copies between two passes costs more memory drawn than blitted, so Ruffle turns drawing
//! off while frames have very many runs. RUFFLE_METAL_DRAW_TEXTURE_COPIES overrides the choice.
//!
//! A destination made for drawn uploads (see `upload`) is already a render target with a
//! linear view, so a copy is one triangle that reads the source texel under each pixel. Even
//! when on, copies go to blit passes wherever uploads do (`RUFFLE_METAL_BLIT_TEXTURES=1`, GPUs
//! before the Apple7 family, other formats), and when shaders can't read the source.

use alloc::string::String;
use core::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::sync::OnceLock;

use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_foundation::{ns_string, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLDevice, MTLLibrary, MTLLoadAction, MTLPixelFormat,
    MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLScissorRect, MTLStoreAction,
    MTLTexture, MTLTextureType, MTLTextureUsage,
};

static DRAW: AtomicBool = AtomicBool::new(true);
static RUNS: AtomicU64 = AtomicU64::new(0);

fn forced() -> Option<bool> {
    static FORCE: OnceLock<Option<bool>> = OnceLock::new();
    *FORCE.get_or_init(|| {
        std::env::var("RUFFLE_METAL_DRAW_TEXTURE_COPIES")
            .ok()
            .map(|v| !v.is_empty() && v != "0")
    })
}

/// Ruffle's choice for all adapters and recording threads.
pub fn aqw_set_draw_texture_copies(draw: bool) {
    DRAW.store(draw, Ordering::Relaxed);
}

/// Runs of texture copies with no pass in between, drawn or blitted, since startup.
pub fn aqw_texture_copy_runs() -> u64 {
    RUNS.load(Ordering::Relaxed)
}

pub(super) fn count_run() {
    RUNS.fetch_add(1, Ordering::Relaxed);
}

/// Whether to try drawing eligible copies.
pub fn aqw_draw_texture_copies() -> bool {
    forced().unwrap_or_else(|| DRAW.load(Ordering::Relaxed))
}

#[derive(Clone, Copy)]
pub(super) enum Fallback {
    NoTarget,
    SameTexture,
    Format,
    NoShaderRead,
    NoLinearView,
    Pipeline,
    SourceType,
    TimerQuery,
    Region,
    Encoder,
}

const REASONS: [&str; 10] = [
    "no upload target",
    "same texture",
    "different formats",
    "no ShaderRead",
    "no linear source view",
    "pipeline",
    "source type",
    "timer query",
    "region",
    "encoder",
];
static FALLBACKS: [AtomicU64; REASONS.len()] = [const { AtomicU64::new(0) }; REASONS.len()];

impl Fallback {
    pub(super) fn count(self) {
        FALLBACKS[self as usize].fetch_add(1, Ordering::Relaxed);
    }
}

impl super::Adapter {
    /// Counts regions, including those that joined an already open blit pass.
    pub fn aqw_texture_copy_report(&self) -> String {
        let mode = if !aqw_draw_texture_copies() {
            "blit"
        } else if !self.aqw_apple7_or_later() {
            "blit (pre-Apple7)"
        } else if matches!(self.shared.upload_pipelines.get(), Some(None)) {
            "blit (uploads disabled or unavailable)"
        } else if matches!(self.shared.copy_pipelines.get(), Some(None)) {
            "blit (copy pipeline unavailable)"
        } else {
            "draw"
        };
        let policy = match forced() {
            Some(true) => "forced draw",
            Some(false) => "forced blit",
            None => "auto",
        };
        format!(
            "texture copy mode {mode} ({policy}), {} copy runs, {}",
            aqw_texture_copy_runs(),
            fallback_report()
        )
    }
}

fn fallback_report() -> String {
    use core::fmt::Write;
    let mut reasons = String::new();
    let mut total = 0;
    for (name, counter) in REASONS.iter().zip(&FALLBACKS) {
        let count = counter.load(Ordering::Relaxed);
        if count != 0 {
            total += count;
            write!(reasons, ", {name} {count}").unwrap();
        }
    }
    format!("{total} blit fallbacks{reasons}")
}

const SOURCE: &str = r"
#include <metal_stdlib>
using namespace metal;

vertex float4 aqw_copy_triangle(uint id [[vertex_id]]) {
    return float4(id == 1 ? 3.0f : -1.0f, id == 2 ? 3.0f : -1.0f, 0.0f, 1.0f);
}

struct CopyArgs { uint src_x, src_y, dst_x, dst_y, level, slice; };

static uint2 source_texel(float4 pos, constant CopyArgs& a) {
    return uint2(pos.xy) - uint2(a.dst_x, a.dst_y) + uint2(a.src_x, a.src_y);
}

// Both views are linear UNORM8, which reads and rounds back to the same byte (MSL 8.7.1).
fragment float4 aqw_copy(float4 pos [[position]],
                         texture2d<float, access::read> src [[texture(0)]],
                         constant CopyArgs& a [[buffer(0)]]) {
    return src.read(source_texel(pos, a), a.level);
}

fragment float4 aqw_copy_array(float4 pos [[position]],
                               texture2d_array<float, access::read> src [[texture(0)]],
                               constant CopyArgs& a [[buffer(0)]]) {
    return src.read(source_texel(pos, a), a.slice, a.level);
}
";

type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;

/// One pipeline for sources with layers and one without, for each byte order.
#[derive(Debug)]
struct Pair {
    single: Pipeline,
    array: Pipeline,
}

#[derive(Debug)]
pub(super) struct Pipelines {
    rgba: Pair,
    bgra: Pair,
}

impl Pipelines {
    /// The pipelines, or `None` when texture copies stay on blit passes.
    pub(super) fn build(device: &ProtocolObject<dyn MTLDevice>) -> Option<Self> {
        if forced() == Some(false) {
            return None;
        }
        Self::compile(device)
            .inspect_err(|error| log::warn!("metal: texture copies use blit passes: {error}"))
            .ok()
    }

    fn compile(device: &ProtocolObject<dyn MTLDevice>) -> Result<Self, String> {
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(SOURCE), None)
            .map_err(|e| format!("copy shaders: {e:?}"))?;
        let function = |name: &str| {
            library
                .newFunctionWithName(&NSString::from_str(name))
                .ok_or_else(|| format!("copy shader {name} missing"))
        };
        let vertex = function("aqw_copy_triangle")?;
        let pipeline = |name: &str, format| -> Result<Pipeline, String> {
            let fragment = function(name)?;
            let descriptor = MTLRenderPipelineDescriptor::new();
            descriptor.setLabel(Some(ns_string!("texture copy")));
            descriptor.setVertexFunction(Some(&vertex));
            descriptor.setFragmentFunction(Some(&fragment));
            let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
            color.setPixelFormat(format);
            color.setBlendingEnabled(false);
            device
                .newRenderPipelineStateWithDescriptor_error(&descriptor)
                .map_err(|e| format!("copy pipeline {name} {format:?}: {e:?}"))
        };
        let pair = |format| -> Result<Pair, String> {
            Ok(Pair {
                single: pipeline("aqw_copy", format)?,
                array: pipeline("aqw_copy_array", format)?,
            })
        };
        Ok(Self {
            rgba: pair(MTLPixelFormat::RGBA8Unorm)?,
            bgra: pair(MTLPixelFormat::BGRA8Unorm)?,
        })
    }
}

/// The size, mip levels and layers of one side of a copy.
#[derive(Clone, Copy)]
struct Shape {
    size: crate::CopyExtent,
    levels: u32,
    layers: u32,
}

impl Shape {
    fn of(texture: &super::Texture) -> Self {
        Self {
            size: texture.copy_size,
            levels: texture.mip_levels,
            layers: texture.array_layers,
        }
    }

    /// The size of the mip level `base` names, if the region lies inside it.
    fn level_with(
        &self,
        base: &crate::TextureCopyBase,
        size: crate::CopyExtent,
    ) -> Option<crate::CopyExtent> {
        if base.aspect != crate::FormatAspects::COLOR
            || base.origin.z != 0
            || base.mip_level >= self.levels
            || base.mip_level >= u32::BITS
            || base.array_layer >= self.layers
        {
            return None;
        }
        let mip = self.size.at_mip_level(base.mip_level);
        (base.origin.x.checked_add(size.width)? <= mip.width
            && base.origin.y.checked_add(size.height)? <= mip.height)
            .then_some(mip)
    }
}

/// Whether the whole destination level is overwritten, or `None` if the copy can't be drawn.
fn plan(copy: &crate::TextureCopy, src: Shape, dst: Shape) -> Option<bool> {
    let size = copy.size;
    if size.depth != 1 || size.width == 0 || size.height == 0 {
        return None;
    }
    src.level_with(&copy.src_base, size)?;
    let mip = dst.level_with(&copy.dst_base, size)?;
    Some(size.width == mip.width && size.height == mip.height)
}

/// What stays the same for every region of a copy between two textures.
pub(super) struct Copier<'a> {
    source: &'a ProtocolObject<dyn MTLTexture>,
    target: &'a ProtocolObject<dyn MTLTexture>,
    pipeline: &'a ProtocolObject<dyn MTLRenderPipelineState>,
    src: Shape,
    dst: Shape,
}

impl<'a> Copier<'a> {
    pub(super) fn new(
        shared: &'a super::AdapterShared,
        src: &'a super::Texture,
        dst: &'a super::Texture,
    ) -> Result<Self, Fallback> {
        let target = dst.upload.as_ref().ok_or(Fallback::NoTarget)?;
        // A pass can't read the texture it draws on.
        if Retained::as_ptr(&src.raw) == Retained::as_ptr(&dst.raw) {
            return Err(Fallback::SameTexture);
        }
        if src.format.remove_srgb_suffix() != dst.format.remove_srgb_suffix() {
            return Err(Fallback::Format);
        }
        if !src.raw.usage().contains(MTLTextureUsage::ShaderRead) {
            return Err(Fallback::NoShaderRead);
        }
        // Reading through an sRGB view would decode the bytes.
        let source: &ProtocolObject<dyn MTLTexture> = if src.format.is_srgb() {
            src.upload.as_ref().ok_or(Fallback::NoLinearView)?.linear()
        } else {
            &src.raw
        };
        let pipelines = shared.copy_pipelines().ok_or(Fallback::Pipeline)?;
        let pair = if target.is_bgra() {
            &pipelines.bgra
        } else {
            &pipelines.rgba
        };
        let pipeline = match src.raw_type {
            MTLTextureType::Type2D => &pair.single,
            MTLTextureType::Type2DArray => &pair.array,
            _ => return Err(Fallback::SourceType),
        };
        Ok(Self {
            source,
            target: target.linear(),
            pipeline,
            src: Shape::of(src),
            dst: Shape::of(dst),
        })
    }

    /// Whether [`Self::record`] can draw this region; asked before the open encoder is ended.
    pub(super) fn can_draw(&self, copy: &crate::TextureCopy) -> bool {
        plan(copy, self.src, self.dst).is_some()
    }

    /// Draws one region in a pass of its own. `false`, with nothing recorded, when it has to
    /// go to a blit pass.
    pub(super) fn record(
        &self,
        commands: &ProtocolObject<dyn MTLCommandBuffer>,
        copy: &crate::TextureCopy,
    ) -> bool {
        let Some(whole) = plan(copy, self.src, self.dst) else {
            return false;
        };
        autoreleasepool(|_| {
            let (from, to) = (&copy.src_base, &copy.dst_base);
            let pass = MTLRenderPassDescriptor::new();
            let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(self.target));
            color.setLevel(to.mip_level as usize);
            color.setSlice(to.array_layer as usize);
            color.setLoadAction(if whole {
                MTLLoadAction::DontCare
            } else {
                MTLLoadAction::Load
            });
            color.setStoreAction(MTLStoreAction::Store);
            let Some(encoder) = commands.renderCommandEncoderWithDescriptor(&pass) else {
                return false;
            };
            encoder.setLabel(Some(ns_string!("texture copy")));
            encoder.setRenderPipelineState(self.pipeline);
            if !whole {
                encoder.setScissorRect(MTLScissorRect {
                    x: to.origin.x as usize,
                    y: to.origin.y as usize,
                    width: copy.size.width as usize,
                    height: copy.size.height as usize,
                });
            }
            let args = [
                from.origin.x,
                from.origin.y,
                to.origin.x,
                to.origin.y,
                from.mip_level,
                from.array_layer,
            ];
            unsafe {
                encoder.setFragmentTexture_atIndex(Some(self.source), 0);
                encoder.setFragmentBytes_length_atIndex(
                    NonNull::from(&args).cast(),
                    size_of_val(&args),
                    0,
                );
                encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
            encoder.endEncoding();
            crate::AQW_METAL_COPY_DRAWS.fetch_add(1, Ordering::Relaxed);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_totals_count_regions_by_reason() {
        assert_eq!(fallback_report(), "0 blit fallbacks");
        Fallback::NoTarget.count();
        Fallback::NoShaderRead.count();
        Fallback::Format.count();
        Fallback::NoShaderRead.count();
        assert_eq!(
            fallback_report(),
            "4 blit fallbacks, no upload target 1, different formats 1, no ShaderRead 2"
        );
    }

    const SRC: Shape = Shape {
        size: crate::CopyExtent {
            width: 40,
            height: 20,
            depth: 1,
        },
        levels: 2,
        layers: 3,
    };
    const DST: Shape = Shape {
        size: crate::CopyExtent {
            width: 16,
            height: 8,
            depth: 1,
        },
        levels: 1,
        layers: 1,
    };

    fn region() -> crate::TextureCopy {
        let base = crate::TextureCopyBase {
            mip_level: 0,
            array_layer: 0,
            origin: wgt::Origin3d::ZERO,
            aspect: crate::FormatAspects::COLOR,
        };
        crate::TextureCopy {
            src_base: crate::TextureCopyBase {
                mip_level: 1,
                array_layer: 2,
                origin: wgt::Origin3d { x: 4, y: 2, z: 0 },
                ..base.clone()
            },
            dst_base: base,
            size: crate::CopyExtent {
                width: 16,
                height: 8,
                depth: 1,
            },
        }
    }

    #[test]
    fn only_a_whole_level_skips_the_load() {
        assert_eq!(plan(&region(), SRC, DST), Some(true));
        let mut part = region();
        part.size.width = 15;
        assert_eq!(plan(&part, SRC, DST), Some(false));
        part.dst_base.origin.x = 1;
        assert_eq!(plan(&part, SRC, DST), Some(false));
    }

    #[test]
    fn regions_outside_either_texture_fall_back() {
        let invalid: &[fn(&mut crate::TextureCopy)] = &[
            |c| c.src_base.aspect = crate::FormatAspects::DEPTH,
            |c| c.dst_base.aspect = crate::FormatAspects::STENCIL,
            |c| c.src_base.origin.z = 1,
            |c| c.dst_base.origin.z = 1,
            |c| c.src_base.origin.x = 5,
            |c| c.src_base.origin.y = 3,
            |c| c.src_base.origin.x = u32::MAX,
            |c| c.dst_base.origin.x = 1,
            |c| c.dst_base.origin.y = u32::MAX,
            |c| c.src_base.mip_level = 2,
            |c| c.dst_base.mip_level = 1,
            |c| c.src_base.array_layer = 3,
            |c| c.dst_base.array_layer = 1,
            |c| c.size.depth = 2,
            |c| c.size.width = 0,
            |c| c.size.height = 0,
        ];
        for change in invalid {
            let mut copy = region();
            change(&mut copy);
            assert_eq!(plan(&copy, SRC, DST), None, "{copy:?}");
        }
    }
}
