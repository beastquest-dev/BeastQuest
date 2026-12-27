//! AQW build: `wgpu_profiler` only when a developer builds it in (`render_debug_labels`
//! for pass labels, `profile-with-tracy` for timings). Its bookkeeping ran on every pass
//! of every frame with nobody reading it, so the app gets stand-ins that do nothing.

#[cfg(any(feature = "profile-with-tracy", feature = "render_debug_labels"))]
pub use wgpu_profiler::{GpuProfiler, Scope};

#[cfg(not(any(feature = "profile-with-tracy", feature = "render_debug_labels")))]
pub use off::{GpuProfiler, Scope};

#[cfg(not(any(feature = "profile-with-tracy", feature = "render_debug_labels")))]
mod off {
    use std::convert::Infallible;
    use std::ops::{Deref, DerefMut};

    pub struct GpuProfiler;

    impl GpuProfiler {
        pub fn scope<'a, R>(&'a self, _label: &str, recorder: &'a mut R) -> Scope<'a, R> {
            Scope { recorder }
        }

        pub fn resolve_queries(&mut self, _encoder: &mut wgpu::CommandEncoder) {}

        pub fn end_frame(&mut self) -> Result<(), Infallible> {
            Ok(())
        }

        pub fn process_finished_frame(&mut self, _timestamp_period: f32) {}
    }

    pub struct Scope<'a, R> {
        recorder: &'a mut R,
    }

    impl<R> Scope<'_, R> {
        pub fn scope(&mut self, _label: &str) -> Scope<'_, R> {
            Scope {
                recorder: self.recorder,
            }
        }
    }

    impl Scope<'_, wgpu::CommandEncoder> {
        pub fn scoped_render_pass<'p>(
            &'p mut self,
            _label: &str,
            descriptor: wgpu::RenderPassDescriptor<'_>,
        ) -> Pass<'p> {
            Pass(self.recorder.begin_render_pass(&descriptor))
        }
    }

    impl<R> Deref for Scope<'_, R> {
        type Target = R;

        fn deref(&self) -> &R {
            self.recorder
        }
    }

    impl<R> DerefMut for Scope<'_, R> {
        fn deref_mut(&mut self) -> &mut R {
            self.recorder
        }
    }

    /// A render pass with the `scope` call the profiler's passes have.
    pub struct Pass<'p>(wgpu::RenderPass<'p>);

    impl<'p> Pass<'p> {
        pub fn scope(&mut self, _label: &str) -> &mut wgpu::RenderPass<'p> {
            &mut self.0
        }
    }

    impl<'p> Deref for Pass<'p> {
        type Target = wgpu::RenderPass<'p>;

        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl DerefMut for Pass<'_> {
        fn deref_mut(&mut self) -> &mut Self::Target {
            &mut self.0
        }
    }
}
