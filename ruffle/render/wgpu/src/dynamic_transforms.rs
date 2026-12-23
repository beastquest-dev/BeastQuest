//! The transforms and quads of the draws in each chunk (a render pass's worth of commands).
//!
//! AQW build: every chunk used to be copied over the last one, at the start of the same two
//! buffers, so each render pass needed a copy pass of its own right before it: 280 of them in
//! a fight's frame.
//! Now each chunk has its own place in larger buffers, which are written once, ahead of the
//! commands that read them, when those are submitted (`upload`). `RUFFLE_CHUNK_COPIES=1`
//! goes back.

use crate::buffer_builder::BufferBuilder;
use crate::descriptors::Descriptors;
use crate::{PosUvVertex, Transforms};
use std::mem;
use std::sync::{Mutex, MutexGuard};

const ESTIMATED_OBJECTS_PER_CHUNK: u64 = 200;
/// Chunks are small (a few draws each), so a frame of hundreds fits in one or two of these.
const TRANSFORMS_SLAB: u64 = 1 << 20;
const VERTICES_SLAB: u64 = 512 << 10;
/// Submits in a row that didn't need the last slab before it is freed.
const IDLE_SUBMITS: u32 = 240;

pub struct DynamicTransforms {
    /// The most bytes of transforms and vertices one chunk can have.
    pub transforms_size: u64,
    pub vertices_size: u64,
    /// Copy each chunk over the last one, as before.
    copies: bool,
    slabs: Mutex<(Slabs, Slabs)>,
}

/// Where a chunk's data is (or will be, once uploaded).
pub struct ChunkData {
    bind_group: wgpu::BindGroup,
    transforms_offset: u32,
    vertex_buffer: wgpu::Buffer,
    vertices_offset: u64,
}

impl ChunkData {
    /// Binds the transforms, as group 1.
    pub fn set_on(&self, render_pass: &mut wgpu::RenderPass<'_>) {
        render_pass.set_bind_group(1, &self.bind_group, &[self.transforms_offset]);
    }

    /// The chunk's vertices.
    pub fn vertices(&self) -> wgpu::BufferSlice<'_> {
        self.vertex_buffer.slice(self.vertices_offset..)
    }
}

pub fn transforms_per_draw(limits: &wgpu::Limits) -> u64 {
    let maximum = limits.max_uniform_buffer_binding_size / size_of::<Transforms>() as u64;
    maximum.min(ESTIMATED_OBJECTS_PER_CHUNK)
}

struct Slab {
    buffer: wgpu::Buffer,
    /// Of the transforms (none for vertices).
    bind_group: Option<wgpu::BindGroup>,
    /// What the buffer will hold from its start on.
    bytes: Vec<u8>,
}

/// Buffers of one kind, filled one after the other.
struct Slabs {
    size: u64,
    /// Chunks start at a multiple of this.
    align: u64,
    /// The bytes that must be left in the buffer where a chunk starts.
    room: u64,
    slabs: Vec<Slab>,
    current: usize,
    idle: u32,
}

impl Slabs {
    fn new(size: u64, align: u64, room: u64) -> Self {
        Self {
            size: size.max(room),
            align,
            room,
            slabs: Vec::new(),
            current: 0,
            idle: 0,
        }
    }

    /// Adds a chunk's bytes: the slab they're in, and where.
    fn add(&mut self, data: &[u8], make: impl FnOnce(u64) -> Slab) -> (&Slab, u64) {
        debug_assert!(data.len() as u64 <= self.room);
        let start = |slab: &Slab| (slab.bytes.len() as u64).next_multiple_of(self.align);
        if let Some(slab) = self.slabs.get(self.current)
            && start(slab) + self.room > self.size
        {
            self.current += 1;
        }
        if self.current == self.slabs.len() {
            self.slabs.push(make(self.size));
        }
        let start = start(&self.slabs[self.current]);
        let slab = &mut self.slabs[self.current];
        slab.bytes.resize(start as usize, 0);
        slab.bytes.extend_from_slice(data);
        (slab, start)
    }

    fn upload(&mut self, queue: &wgpu::Queue) {
        let used = self.current + 1;
        for slab in self.slabs.iter_mut().take(used) {
            if !slab.bytes.is_empty() {
                queue.write_buffer(&slab.buffer, 0, &slab.bytes);
                slab.bytes.clear();
            }
        }
        self.current = 0;
        if self.slabs.len() > used {
            self.idle += 1;
            if self.idle >= IDLE_SUBMITS {
                self.slabs.pop();
                self.idle = 0;
            }
        } else {
            self.idle = 0;
        }
    }
}

impl DynamicTransforms {
    pub fn new(descriptors: &Descriptors) -> Self {
        let copies = std::env::var("RUFFLE_CHUNK_COPIES").is_ok_and(|v| !v.is_empty() && v != "0");
        Self::with_copies(descriptors, copies)
    }

    fn with_copies(descriptors: &Descriptors, copies: bool) -> Self {
        let limits = &descriptors.limits;
        let transforms_size = transforms_per_draw(limits) * size_of::<Transforms>() as u64;
        let vertex = mem::size_of::<PosUvVertex>() as u64;
        let vertices_size = (vertex * 4 * ESTIMATED_OBJECTS_PER_CHUNK).min(limits.max_buffer_size);
        // (Copied chunks all start at 0: a buffer for one is enough.)
        let slab = |size: u64| {
            if copies {
                0
            } else {
                size.min(limits.max_buffer_size)
            }
        };
        Self {
            transforms_size,
            vertices_size,
            copies,
            slabs: Mutex::new((
                Slabs::new(
                    slab(TRANSFORMS_SLAB),
                    limits.min_uniform_buffer_offset_alignment.into(),
                    transforms_size,
                ),
                Slabs::new(slab(VERTICES_SLAB), vertex, vertices_size),
            )),
        }
    }

    fn slabs(&self) -> MutexGuard<'_, (Slabs, Slabs)> {
        self.slabs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Gives a chunk's transforms and vertices their place, for a pass recorded into
    /// `encoder` after this.
    pub fn place(
        &self,
        descriptors: &Descriptors,
        staging_belt: &mut wgpu::util::StagingBelt,
        encoder: &mut wgpu::CommandEncoder,
        transforms: BufferBuilder,
        vertices: BufferBuilder,
    ) -> ChunkData {
        let make = |size, usage| {
            descriptors.device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let make_transforms = |size| {
            let buffer = make(size, wgpu::BufferUsages::UNIFORM);
            let bind_group = descriptors
                .device
                .create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &descriptors.bind_layouts.transforms,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &buffer,
                            offset: 0,
                            size: wgpu::BufferSize::new(self.transforms_size),
                        }),
                    }],
                });
            Slab {
                buffer,
                bind_group: Some(bind_group),
                bytes: Vec::new(),
            }
        };
        let make_vertices = |size| Slab {
            buffer: make(size, wgpu::BufferUsages::VERTEX),
            bind_group: None,
            bytes: Vec::new(),
        };
        // Copied chunks go through the staging belt, so nothing is left for `upload`.
        let kept = |bytes: &[u8]| -> usize { if self.copies { 0 } else { bytes.len() } };
        let mut slabs = self.slabs();
        let (all_transforms, all_vertices) = &mut *slabs;
        let (slab, transforms_offset) = all_transforms.add(
            &transforms.bytes()[..kept(transforms.bytes())],
            make_transforms,
        );
        let bind_group = slab.bind_group.clone().expect("transforms have one");
        if self.copies {
            transforms.copy_to(staging_belt, encoder, &slab.buffer);
        }
        let (slab, vertices_offset) =
            all_vertices.add(&vertices.bytes()[..kept(vertices.bytes())], make_vertices);
        if self.copies {
            vertices.copy_to(staging_belt, encoder, &slab.buffer);
        }
        ChunkData {
            bind_group,
            transforms_offset: transforms_offset as u32,
            vertex_buffer: slab.buffer.clone(),
            vertices_offset,
        }
    }

    /// Writes the chunks placed since the last call. To be called right before the commands
    /// that read them are submitted, once everything recorded earlier has been: the queue
    /// makes the writes after those submits, and before the next one.
    pub fn upload(&self, queue: &wgpu::Queue) {
        let (transforms, vertices) = &mut *self.slabs();
        transforms.upload(queue);
        vertices.upload(queue);
    }
}
