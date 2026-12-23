//! AQW build: buffer copies and clears as vertex-only draws in render passes.
//!
//! On Apple GPUs the Metal driver keeps scratch memory for every GPU core per kind of pass it
//! has run: about 225 MB for render passes and about 160 MB for blit and compute passes on a
//! 40-core M3 Max (measured with `footprint` as "Owned physical footprint (unmapped)
//! (graphics)", not counted in `currentAllocatedSize`). Each pool becomes purgeable about a
//! second after its last pass. wgpu turns every `write_buffer` and every staging-belt upload
//! into a blit copy, so a game drawing every frame kept both pools in use, although the
//! frames only need render passes.
//!
//! Here a buffer copy or clear is a draw of points with rasterization off whose vertex
//! function moves the words; consecutive transfers share one render pass with no attachments.
//! Texture uploads have their own switch and pipelines (see `upload`). Buffer draws are off with
//! `RUFFLE_METAL_BLIT_COPIES=1`, on GPUs before the Apple7 family (Intel and AMD Macs keep
//! blits), and if the pipelines fail to build.

use alloc::string::String;
use core::{num::NonZeroU64, ptr::NonNull, sync::atomic::Ordering};

use objc2::{rc::{autoreleasepool, Retained}, runtime::ProtocolObject};
use objc2_foundation::{ns_string, NSString};
use objc2_metal::{
    MTLCommandBuffer, MTLCommandEncoder, MTLCompileOptions, MTLDevice, MTLGPUFamily,
    MTLLibrary, MTLPrimitiveType, MTLRenderCommandEncoder, MTLRenderPassDescriptor,
    MTLRenderPipelineDescriptor, MTLRenderPipelineState,
};
use smallvec::SmallVec;

const SOURCE: &str = r"
#include <metal_stdlib>
using namespace metal;

// x: first source element (or the fill value), y: first destination element.
struct TransferArgs { uint x; uint y; };

vertex void aqw_copy_words(uint vid [[vertex_id]],
                           const device uint* src [[buffer(0)]],
                           device uint* dst [[buffer(1)]],
                           constant TransferArgs& args [[buffer(2)]]) {
    dst[args.y + vid] = src[args.x + vid];
}

vertex void aqw_copy_vec4(uint vid [[vertex_id]],
                          const device uint4* src [[buffer(0)]],
                          device uint4* dst [[buffer(1)]],
                          constant TransferArgs& args [[buffer(2)]]) {
    dst[args.y + vid] = src[args.x + vid];
}

vertex void aqw_fill_words(uint vid [[vertex_id]],
                           device uint* dst [[buffer(1)]],
                           constant TransferArgs& args [[buffer(2)]]) {
    dst[args.y + vid] = args.x;
}
";

const SRC_INDEX: usize = 0;
const DST_INDEX: usize = 1;
const ARGS_INDEX: usize = 2;

/// Which vertex function a transfer draw runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TransferKind {
    /// 4-byte words.
    CopyWords,
    /// 16-byte elements, for copies whose offsets and size are multiples of 16.
    CopyVec4,
    /// Writes one 4-byte value.
    FillWords,
}

/// The three vertex-only pipelines, built once per device on first use.
#[derive(Debug)]
pub(super) struct TransferPipelines {
    copy_words: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    copy_vec4: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
    fill_words: Retained<ProtocolObject<dyn MTLRenderPipelineState>>,
}

impl TransferPipelines {
    /// The pipelines, or `None` (with the reason logged) when transfers stay on blit passes.
    pub(super) fn build(device: &ProtocolObject<dyn MTLDevice>) -> Option<Self> {
        if std::env::var("RUFFLE_METAL_BLIT_COPIES").is_ok_and(|v| !v.is_empty() && v != "0") {
            log::info!("metal: buffer copies use blit passes (RUFFLE_METAL_BLIT_COPIES)");
            return None;
        }
        if !device.supportsFamily(MTLGPUFamily::Apple7) {
            log::info!("metal: buffer copies use blit passes (not an Apple7+ GPU)");
            return None;
        }
        match Self::compile(device) {
            Ok(pipelines) => {
                log::info!("metal: buffer copies and clears are drawn in render passes");
                Some(pipelines)
            }
            Err(error) => {
                log::warn!("metal: buffer copies use blit passes: {error}");
                None
            }
        }
    }

    fn compile(device: &ProtocolObject<dyn MTLDevice>) -> Result<Self, String> {
        let options = MTLCompileOptions::new();
        let library = device
            .newLibraryWithSource_options_error(&NSString::from_str(SOURCE), Some(&options))
            .map_err(|e| format!("transfer shaders: {e:?}"))?;
        let pipeline = |name: &str| -> Result<_, String> {
            let function = library
                .newFunctionWithName(&NSString::from_str(name))
                .ok_or_else(|| format!("transfer shader {name} missing"))?;
            let descriptor = MTLRenderPipelineDescriptor::new();
            descriptor.setVertexFunction(Some(&function));
            descriptor.setRasterizationEnabled(false);
            descriptor.setLabel(Some(&NSString::from_str(name)));
            device
                .newRenderPipelineStateWithDescriptor_error(&descriptor)
                .map_err(|e| format!("transfer pipeline {name}: {e:?}"))
        };
        Ok(Self {
            copy_words: pipeline("aqw_copy_words")?,
            copy_vec4: pipeline("aqw_copy_vec4")?,
            fill_words: pipeline("aqw_fill_words")?,
        })
    }

    fn get(&self, kind: TransferKind) -> &ProtocolObject<dyn MTLRenderPipelineState> {
        match kind {
            TransferKind::CopyWords => &self.copy_words,
            TransferKind::CopyVec4 => &self.copy_vec4,
            TransferKind::FillWords => &self.fill_words,
        }
    }
}

/// One transfer draw, planned: element indices instead of byte offsets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TransferDraw {
    pub kind: TransferKind,
    /// First source element, or the fill value.
    pub x: u32,
    /// First destination element.
    pub y: u32,
    /// Elements to move (vertices drawn).
    pub count: u32,
}

/// The draw for copying `size` bytes, or `None` if it can't be drawn (offsets or size not
/// multiples of 4, or element indices past `u32`): then it goes to a blit pass.
pub(super) fn plan_copy(src_offset: u64, dst_offset: u64, size: NonZeroU64) -> Option<TransferDraw> {
    let size = size.get();
    let (kind, unit) = if (src_offset | dst_offset | size) % 16 == 0 {
        (TransferKind::CopyVec4, 16)
    } else if (src_offset | dst_offset | size) % 4 == 0 {
        (TransferKind::CopyWords, 4)
    } else {
        return None;
    };
    let count = u32::try_from(size / unit).ok()?;
    let x = u32::try_from(src_offset / unit).ok()?;
    let y = u32::try_from(dst_offset / unit).ok()?;
    x.checked_add(count)?;
    y.checked_add(count)?;
    Some(TransferDraw { kind, x, y, count })
}

/// The draw for zeroing `start..end`, or `None` (see [`plan_copy`]). An empty range is
/// `Some` with `count` 0, which draws nothing.
pub(super) fn plan_clear(start: u64, end: u64) -> Option<TransferDraw> {
    if start % 4 != 0 || end % 4 != 0 || end < start {
        return None;
    }
    let count = u32::try_from((end - start) / 4).ok()?;
    let y = u32::try_from(start / 4).ok()?;
    y.checked_add(count)?;
    Some(TransferDraw {
        kind: TransferKind::FillWords,
        x: 0,
        y,
        count,
    })
}

/// Bytes `start..end` of the buffer at `buffer` (its address).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Span {
    buffer: usize,
    start: u64,
    end: u64,
}

impl Span {
    fn overlaps(&self, other: &Span) -> bool {
        self.buffer == other.buffer && self.start < other.end && other.start < self.end
    }
}

impl TransferDraw {
    fn unit(&self) -> u64 {
        match self.kind {
            TransferKind::CopyVec4 => 16,
            TransferKind::CopyWords | TransferKind::FillWords => 4,
        }
    }

    /// The bytes this draw reads from its source (none for a fill).
    fn source_span(&self, buffer: usize) -> Option<Span> {
        (self.kind != TransferKind::FillWords).then(|| Span {
            buffer,
            start: u64::from(self.x) * self.unit(),
            end: (u64::from(self.x) + u64::from(self.count)) * self.unit(),
        })
    }

    /// The bytes this draw writes.
    fn destination_span(&self, buffer: usize) -> Span {
        Span {
            buffer,
            start: u64::from(self.y) * self.unit(),
            end: (u64::from(self.y) + u64::from(self.count)) * self.unit(),
        }
    }
}

/// What the draws of one pass read and wrote. Draws in one pass may run at the same time, so
/// a draw that would read bytes an earlier one wrote, or write bytes an earlier one read or
/// wrote, goes into a new pass (Metal orders the passes of a command buffer by the resources
/// they use). Disjoint parts of one buffer don't conflict: the uploads of a frame write
/// neighbouring parts of the same buffers.
#[derive(Debug, Default)]
pub(super) struct PassSpans {
    read: SmallVec<[Span; 8]>,
    written: SmallVec<[Span; 8]>,
}

/// Spans a pass keeps track of before it is ended anyway, so a long run of uploads doesn't
/// make every check slower.
const MAX_SPANS: usize = 64;

impl PassSpans {
    pub(super) fn conflicts(&self, read: Option<Span>, written: Span) -> bool {
        self.read.len() + self.written.len() >= MAX_SPANS
            || read.is_some_and(|read| self.written.iter().any(|w| w.overlaps(&read)))
            || self.written.iter().any(|w| w.overlaps(&written))
            || self.read.iter().any(|r| r.overlaps(&written))
    }

    pub(super) fn add(&mut self, read: Option<Span>, written: Span) {
        if let Some(read) = read {
            self.read.push(read);
        }
        self.written.push(written);
    }
}

/// An open render pass with no attachments that transfers are drawn in.
#[derive(Debug)]
pub(super) struct TransferPass {
    encoder: Retained<ProtocolObject<dyn MTLRenderCommandEncoder>>,
    spans: PassSpans,
    pipeline: Option<TransferKind>,
}

impl TransferPass {
    pub(super) fn end(self) {
        self.encoder.endEncoding();
    }
}

fn address(buffer: &super::Buffer) -> usize {
    Retained::as_ptr(&buffer.raw) as *const () as usize
}

/// Draws `draw` into `pass` (opening one on `cmd_buf` if there is none, or a new one if this
/// draw conflicts with what the open one did; see [`PassSpans`]).
pub(super) fn record(
    pass: &mut Option<TransferPass>,
    cmd_buf: &ProtocolObject<dyn MTLCommandBuffer>,
    pipelines: &TransferPipelines,
    src: Option<&super::Buffer>,
    dst: &super::Buffer,
    draw: TransferDraw,
) {
    if draw.count == 0 {
        return;
    }
    let read = src.and_then(|src| draw.source_span(address(src)));
    let written = draw.destination_span(address(dst));
    if pass
        .as_ref()
        .is_some_and(|open| open.spans.conflicts(read, written))
    {
        pass.take().unwrap().end();
    }
    let open = pass.get_or_insert_with(|| {
        let encoder = autoreleasepool(|_| {
            let descriptor = MTLRenderPassDescriptor::new();
            descriptor.setRenderTargetWidth(1);
            descriptor.setRenderTargetHeight(1);
            descriptor.setDefaultRasterSampleCount(1);
            let encoder = cmd_buf
                .renderCommandEncoderWithDescriptor(&descriptor)
                .expect("metal: a render pass for buffer transfers");
            encoder.setLabel(Some(ns_string!("buffer transfers")));
            encoder
        });
        crate::AQW_METAL_TRANSFER_PASSES.fetch_add(1, Ordering::Relaxed);
        TransferPass {
            encoder,
            spans: PassSpans::default(),
            pipeline: None,
        }
    });
    if open.pipeline != Some(draw.kind) {
        open.encoder.setRenderPipelineState(pipelines.get(draw.kind));
        open.pipeline = Some(draw.kind);
    }
    let args = [draw.x, draw.y];
    unsafe {
        if let Some(src) = src {
            open.encoder
                .setVertexBuffer_offset_atIndex(Some(&src.raw), 0, SRC_INDEX);
        }
        open.encoder
            .setVertexBuffer_offset_atIndex(Some(&dst.raw), 0, DST_INDEX);
        open.encoder.setVertexBytes_length_atIndex(
            NonNull::from(&args).cast(),
            size_of_val(&args),
            ARGS_INDEX,
        );
        open.encoder.drawPrimitives_vertexStart_vertexCount(
            MTLPrimitiveType::Point,
            0,
            draw.count as usize,
        );
    }
    open.spans.add(read, written);
    crate::AQW_METAL_TRANSFER_DRAWS.fetch_add(1, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(bytes: u64) -> NonZeroU64 {
        NonZeroU64::new(bytes).unwrap()
    }

    #[test]
    fn copies_aligned_to_16_move_vec4_elements() {
        assert_eq!(
            plan_copy(32, 4096, size(64)),
            Some(TransferDraw {
                kind: TransferKind::CopyVec4,
                x: 2,
                y: 256,
                count: 4
            })
        );
    }

    #[test]
    fn copies_aligned_to_4_move_words() {
        assert_eq!(
            plan_copy(4, 16, size(32)),
            Some(TransferDraw {
                kind: TransferKind::CopyWords,
                x: 1,
                y: 4,
                count: 8
            })
        );
        // One misaligned value is enough to fall back to words.
        assert_eq!(plan_copy(16, 16, size(20)).unwrap().kind, TransferKind::CopyWords);
    }

    #[test]
    fn unaligned_or_huge_copies_go_to_blit_passes() {
        assert_eq!(plan_copy(2, 0, size(8)), None);
        assert_eq!(plan_copy(0, 0, size(6)), None);
        // Element indices past u32.
        assert_eq!(plan_copy(4 * u64::from(u32::MAX), 0, size(4)), None);
        assert_eq!(plan_copy(0, 4 * (u64::from(u32::MAX) - 1), size(8)), None);
    }

    #[test]
    fn clears_fill_words_with_zero() {
        assert_eq!(
            plan_clear(8, 40),
            Some(TransferDraw {
                kind: TransferKind::FillWords,
                x: 0,
                y: 2,
                count: 8
            })
        );
        assert_eq!(plan_clear(8, 8).unwrap().count, 0);
        assert_eq!(plan_clear(2, 8), None);
        assert_eq!(plan_clear(8, 4), None);
    }

    fn span(buffer: usize, start: u64, end: u64) -> Span {
        Span { buffer, start, end }
    }

    #[test]
    fn draw_spans_are_in_bytes() {
        let copy = plan_copy(32, 4096, size(64)).unwrap();
        assert_eq!(copy.source_span(1), Some(span(1, 32, 96)));
        assert_eq!(copy.destination_span(2), span(2, 4096, 4160));
        let clear = plan_clear(8, 40).unwrap();
        assert_eq!(clear.source_span(1), None);
        assert_eq!(clear.destination_span(2), span(2, 8, 40));
    }

    #[test]
    fn only_overlapping_reads_after_writes_and_writes_after_either_conflict() {
        let mut spans = PassSpans::default();
        // a[0..64] -> b[0..64]
        spans.add(Some(span(1, 0, 64)), span(2, 0, 64));
        // Reading a again, or other parts of b, and writing next to b[0..64]: same pass.
        assert!(!spans.conflicts(Some(span(1, 0, 64)), span(2, 64, 128)));
        assert!(!spans.conflicts(Some(span(2, 64, 128)), span(3, 0, 64)));
        // Reading what was written.
        assert!(spans.conflicts(Some(span(2, 60, 70)), span(3, 0, 64)));
        // Writing what was written.
        assert!(spans.conflicts(None, span(2, 0, 4)));
        // Writing what was read.
        assert!(spans.conflicts(Some(span(4, 0, 4)), span(1, 32, 36)));
        // Touching ends don't overlap.
        assert!(!spans.conflicts(Some(span(2, 64, 68)), span(1, 64, 68)));
    }

    #[test]
    fn a_pass_with_many_spans_is_ended() {
        let mut spans = PassSpans::default();
        for i in 0..(MAX_SPANS as u64 / 2) {
            assert!(!spans.conflicts(Some(span(1, i * 4, i * 4 + 4)), span(2, i * 4, i * 4 + 4)));
            spans.add(Some(span(1, i * 4, i * 4 + 4)), span(2, i * 4, i * 4 + 4));
        }
        assert!(spans.conflicts(None, span(3, 0, 4)));
    }
}
