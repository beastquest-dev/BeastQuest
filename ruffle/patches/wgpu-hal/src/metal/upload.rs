//! AQW build: upload four-byte colors in a render pass to leave the blit scratch pool
//! idle (see `transfer`). The staging buffer may itself have just been written by the
//! GPU. A CPU replaceRegion would race it, even on a Mac with shared memory.
//!
//! Keep private storage. RenderTarget alone doesn't rule out lossless compression as
//! ShaderWrite and PixelFormatView can. Metal allows a linear view of an sRGB texture
//! without PixelFormatView. Keep that view alive with its parent, even for command
//! buffers created with unretained references.

use alloc::string::String;
use core::{ptr::NonNull, sync::atomic::Ordering};

use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_foundation::{ns_string, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLDevice, MTLLibrary, MTLLoadAction, MTLPixelFormat,
    MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState, MTLScissorRect, MTLStorageMode,
    MTLStoreAction, MTLTexture, MTLTextureType,
};

const SOURCE: &str = r"
#include <metal_stdlib>
using namespace metal;

vertex float4 aqw_upload_triangle(uint id [[vertex_id]]) {
    return float4(id == 1 ? 3.0f : -1.0f, id == 2 ? 3.0f : -1.0f, 0.0f, 1.0f);
}

struct UploadArgs { uint x, y, width, height, first, stride, bgra; };

fragment float4 aqw_upload(float4 pos [[position]],
                           const device uchar4* src [[buffer(0)]],
                           constant UploadArgs& a [[buffer(1)]]) {
    // Keep even helper lanes outside the scissor within the buffer.
    uint2 p = min(uint2(pos.xy) - uint2(a.x, a.y), uint2(a.width, a.height) - 1u);
    uchar4 bytes = src[a.first + p.y * a.stride + p.x];
    // Linear UNORM8 rounds back to the nearest byte (MSL 8.7.1). BGRA targets
    // store blue first, so give the rasterizer red and blue in reverse order.
    return float4(a.bgra ? bytes.bgra : bytes) / 255.0f;
}
";

type Pipeline = Retained<ProtocolObject<dyn MTLRenderPipelineState>>;
type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

#[derive(Debug)]
pub(super) struct Pipelines {
    rgba: Pipeline,
    bgra: Pipeline,
}

impl Pipelines {
    fn build(device: &ProtocolObject<dyn MTLDevice>) -> Option<Self> {
        if std::env::var("RUFFLE_METAL_BLIT_TEXTURES").is_ok_and(|v| !v.is_empty() && v != "0") {
            return None;
        }
        Self::compile(device)
            .inspect_err(|error| {
                log::warn!("metal: texture uploads use blit passes: {error}");
            })
            .ok()
    }

    fn compile(device: &ProtocolObject<dyn MTLDevice>) -> Result<Self, String> {
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(SOURCE), None)
            .map_err(|e| format!("upload shaders: {e:?}"))?;
        let vertex = library
            .newFunctionWithName(ns_string!("aqw_upload_triangle"))
            .ok_or_else(|| String::from("upload vertex function missing"))?;
        let fragment = library
            .newFunctionWithName(ns_string!("aqw_upload"))
            .ok_or_else(|| String::from("upload fragment function missing"))?;
        let pipeline = |format| {
            let descriptor = MTLRenderPipelineDescriptor::new();
            descriptor.setLabel(Some(ns_string!("texture upload")));
            descriptor.setVertexFunction(Some(&vertex));
            descriptor.setFragmentFunction(Some(&fragment));
            let color = unsafe { descriptor.colorAttachments().objectAtIndexedSubscript(0) };
            color.setPixelFormat(format);
            color.setBlendingEnabled(false);
            device
                .newRenderPipelineStateWithDescriptor_error(&descriptor)
                .map_err(|e| format!("upload pipeline {format:?}: {e:?}"))
        };
        Ok(Self {
            rgba: pipeline(MTLPixelFormat::RGBA8Unorm)?,
            bgra: pipeline(MTLPixelFormat::BGRA8Unorm)?,
        })
    }
}

// Only these formats have both the byte layout and the linear render target
// conversion the fragment function expects.
fn linear_format(
    usage: wgt::TextureUses,
    ty: MTLTextureType,
    storage: MTLStorageMode,
    format: MTLPixelFormat,
) -> Option<MTLPixelFormat> {
    use MTLPixelFormat as F;
    if !usage.contains(wgt::TextureUses::COPY_DST)
        || usage.contains(wgt::TextureUses::TRANSIENT)
        || !matches!(ty, MTLTextureType::Type2D | MTLTextureType::Type2DArray)
        || storage != MTLStorageMode::Private
    {
        return None;
    }
    match format {
        F::RGBA8Unorm | F::RGBA8Unorm_sRGB => Some(F::RGBA8Unorm),
        F::BGRA8Unorm | F::BGRA8Unorm_sRGB => Some(F::BGRA8Unorm),
        _ => None,
    }
}

#[derive(Debug)]
pub(super) struct Target {
    texture: Texture,
    pipeline: Pipeline,
    bgra: bool,
}

impl super::Adapter {
    /// AQW build: the adapter's availability-checked supportsFamily(Apple7) result.
    pub fn aqw_apple7_or_later(&self) -> bool {
        self.shared.private_texture_format_caps.msaa_apple7
    }
}

/// Decide before allocation so disabled or failed pipelines never add usage flags.
pub(super) fn prepare(
    shared: &super::AdapterShared,
    usage: wgt::TextureUses,
    ty: MTLTextureType,
    storage: MTLStorageMode,
    format: MTLPixelFormat,
) -> Option<impl FnOnce(&Texture) -> Option<Target> + '_> {
    // adapter.rs already queried supportsFamily(Apple7) when available.
    if !shared.private_texture_format_caps.msaa_apple7 {
        return None;
    }
    let linear = linear_format(usage, ty, storage, format)?;
    let pipelines = shared
        .upload_pipelines
        .get_or_init(|| Pipelines::build(&shared.device))
        .as_ref()?;
    // Compile before the first switch to drawn copies, off the copy path.
    shared.copy_pipelines();
    Some(move |raw: &Texture| {
        let texture = if format == linear {
            raw.clone()
        } else {
            raw.newTextureViewWithPixelFormat(linear)?
        };
        let bgra = linear == MTLPixelFormat::BGRA8Unorm;
        let pipeline = if bgra {
            &pipelines.bgra
        } else {
            &pipelines.rgba
        };
        Some(Target {
            texture,
            pipeline: pipeline.clone(),
            bgra,
        })
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Draw {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    first: u32,
    stride: u32,
    level: u32,
    slice: u32,
}

/// wgpu-core splits array copies and advances the byte offset for each layer.
/// The shader addresses uchar4 elements from the start of the buffer.
pub(super) fn plan(
    copy: &crate::BufferTextureCopy,
    src_size: u64,
    size: crate::CopyExtent,
    levels: u32,
    layers: u32,
) -> Option<Draw> {
    let base = &copy.texture_base;
    let wgt::Origin3d { x, y, z } = base.origin;
    let crate::CopyExtent {
        width,
        height,
        depth,
    } = copy.size;
    if base.aspect != crate::FormatAspects::COLOR
        || z != 0
        || depth != 1
        || width == 0
        || height == 0
        || base.mip_level >= levels
        || base.mip_level >= u32::BITS
        || base.array_layer >= layers
    {
        return None;
    }
    let mip = size.at_mip_level(base.mip_level);
    if x.checked_add(width)? > mip.width || y.checked_add(height)? > mip.height {
        return None;
    }
    let layout = copy.buffer_layout;
    let row = match layout.bytes_per_row {
        Some(row) => row,
        None if height == 1 => width.checked_mul(4)?,
        None => return None,
    };
    if !layout.offset.is_multiple_of(4) || !row.is_multiple_of(4) || row / 4 < width {
        return None;
    }
    let first = u32::try_from(layout.offset / 4).ok()?;
    let stride = row / 4;
    let last = first
        .checked_add((height - 1).checked_mul(stride)?)?
        .checked_add(width - 1)?;
    if (u64::from(last) + 1) * 4 > src_size {
        return None;
    }
    Some(Draw {
        x,
        y,
        width,
        height,
        first,
        stride,
        level: base.mip_level,
        slice: base.array_layer,
    })
}

impl Target {
    /// The texture as linear UNORM8, for `copy`.
    pub(super) fn linear(&self) -> &ProtocolObject<dyn MTLTexture> {
        &self.texture
    }

    pub(super) fn is_bgra(&self) -> bool {
        self.bgra
    }

    pub(super) fn record(
        &self,
        commands: &ProtocolObject<dyn MTLCommandBuffer>,
        src: &super::Buffer,
        draw: Draw,
    ) -> bool {
        autoreleasepool(|_| {
            let pass = MTLRenderPassDescriptor::new();
            let color = unsafe { pass.colorAttachments().objectAtIndexedSubscript(0) };
            color.setTexture(Some(&self.texture));
            color.setLevel(draw.level as usize);
            color.setSlice(draw.slice as usize);
            color.setLoadAction(MTLLoadAction::Load);
            color.setStoreAction(MTLStoreAction::Store);
            let Some(encoder) = commands.renderCommandEncoderWithDescriptor(&pass) else {
                return false;
            };
            encoder.setLabel(Some(ns_string!("texture upload")));
            encoder.setRenderPipelineState(&self.pipeline);
            encoder.setScissorRect(MTLScissorRect {
                x: draw.x as usize,
                y: draw.y as usize,
                width: draw.width as usize,
                height: draw.height as usize,
            });
            let args = [
                draw.x,
                draw.y,
                draw.width,
                draw.height,
                draw.first,
                draw.stride,
                self.bgra as u32,
            ];
            unsafe {
                encoder.setFragmentBuffer_offset_atIndex(Some(&src.raw), 0, 0);
                encoder.setFragmentBytes_length_atIndex(
                    NonNull::from(&args).cast(),
                    size_of_val(&args),
                    1,
                );
                encoder.drawPrimitives_vertexStart_vertexCount(MTLPrimitiveType::Triangle, 0, 3);
            }
            encoder.endEncoding();
            crate::AQW_METAL_TEXTURE_DRAWS.fetch_add(1, Ordering::Relaxed);
            true
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_metal::{MTLPixelFormat as F, MTLStorageMode as S, MTLTextureType as T};
    use wgt::TextureUses as U;

    #[test]
    fn only_private_copy_destinations_with_linear_color_targets() {
        for (format, linear) in [
            (F::RGBA8Unorm, F::RGBA8Unorm),
            (F::BGRA8Unorm, F::BGRA8Unorm),
            (F::RGBA8Unorm_sRGB, F::RGBA8Unorm),
            (F::BGRA8Unorm_sRGB, F::BGRA8Unorm),
        ] {
            for ty in [T::Type2D, T::Type2DArray] {
                assert_eq!(
                    linear_format(U::COPY_DST | U::RESOURCE, ty, S::Private, format),
                    Some(linear)
                );
            }
            for usage in [U::RESOURCE, U::COLOR_TARGET, U::COPY_DST | U::TRANSIENT] {
                assert_eq!(linear_format(usage, T::Type2D, S::Private, format), None);
            }
            for ty in [
                T::Type1D,
                T::Type3D,
                T::Type2DMultisample,
                T::Type2DMultisampleArray,
                T::TypeCube,
            ] {
                assert_eq!(linear_format(U::COPY_DST, ty, S::Private, format), None);
            }
            for storage in [S::Memoryless, S::Shared] {
                assert_eq!(linear_format(U::COPY_DST, T::Type2D, storage, format), None);
            }
        }
        for format in [
            F::RGBA8Uint,
            F::R32Float,
            F::Depth32Float,
            F::BC1_RGBA,
            F::RGBA8Snorm,
        ] {
            assert_eq!(
                linear_format(U::COPY_DST, T::Type2D, S::Private, format),
                None
            );
        }
    }

    fn region() -> crate::BufferTextureCopy {
        crate::BufferTextureCopy {
            texture_base: crate::TextureCopyBase {
                mip_level: 1,
                array_layer: 2,
                origin: wgt::Origin3d { x: 3, y: 1, z: 0 },
                aspect: crate::FormatAspects::COLOR,
            },
            buffer_layout: wgt::TexelCopyBufferLayout {
                offset: 12,
                bytes_per_row: Some(256),
                rows_per_image: Some(10),
            },
            size: crate::CopyExtent {
                width: 5,
                height: 3,
                depth: 1,
            },
        }
    }

    fn draw(copy: &crate::BufferTextureCopy, bytes: u64) -> Option<Draw> {
        plan(
            copy,
            bytes,
            crate::CopyExtent {
                width: 17,
                height: 9,
                depth: 1,
            },
            2,
            3,
        )
    }

    #[test]
    fn padded_rows_end_on_the_last_texel() {
        let mut copy = region();
        assert_eq!(
            draw(&copy, 544),
            Some(Draw {
                x: 3,
                y: 1,
                width: 5,
                height: 3,
                first: 3,
                stride: 64,
                level: 1,
                slice: 2,
            })
        );
        assert_eq!(draw(&copy, 543), None);
        copy.buffer_layout.bytes_per_row = None;
        assert_eq!(draw(&copy, 544), None);
        copy.size.height = 1;
        assert_eq!(draw(&copy, 32).unwrap().stride, 5);
    }

    #[test]
    fn invalid_regions_fall_back() {
        let invalid: &[fn(&mut crate::BufferTextureCopy)] = &[
            |c| c.texture_base.aspect = crate::FormatAspects::DEPTH,
            |c| c.texture_base.origin.z = 1,
            |c| c.texture_base.origin.x = u32::MAX,
            |c| c.texture_base.mip_level = 2,
            |c| c.texture_base.array_layer = 3,
            |c| c.size.depth = 2,
            |c| c.size.width = 6,
            |c| c.size.height = 4,
            |c| c.size.width = 0,
            |c| c.size.height = 0,
            |c| c.buffer_layout.offset = 2,
            |c| c.buffer_layout.offset = (u32::MAX as u64 + 1) * 4,
            |c| c.buffer_layout.offset = (u32::MAX as u64 - 1) * 4,
            |c| c.buffer_layout.bytes_per_row = Some(16),
            |c| c.buffer_layout.bytes_per_row = Some(21),
        ];
        for change in invalid {
            let mut copy = region();
            change(&mut copy);
            assert_eq!(draw(&copy, u64::MAX), None, "{copy:?}");
        }
    }
}
