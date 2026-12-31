use super::dialogs::export_bundle_dialog::ExportBundleDialogConfiguration;
use super::{DialogDescriptor, FilePicker};
use crate::backends::DesktopUiBackend;
use crate::custom_event::RuffleEvent;
use crate::gui::movie::{MovieView, MovieViewRenderer, MovieViewSoftwareTarget};
use crate::gui::theme::ThemeController;
use crate::gui::RuffleGui;
use crate::gui::movie::MovieRect;
use grimlite_egui::shell::ChromeInsets;
use crate::player::{LaunchOptions, PlayerController};
use crate::preferences::GlobalPreferences;
use anyhow::anyhow;
use egui::{Context, FontData, FontDefinitions, ViewportId};
use fontdb::{Database, Family, Query, Source};
use ruffle_core::events::{ImeCursorArea, ImePurpose};
use ruffle_core::{Player, PlayerEvent};
use ruffle_frontend_utils::content::ContentDescriptor;
use ruffle_render_wgpu::backend::{
    WgpuRenderBackend, create_wgpu_instance, request_adapter_and_device,
};
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::present::PresentThread;
use ruffle_render_wgpu::utils::{format_list, get_backend_names};
use std::any::Any;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use url::Url;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::EventLoopProxy;
use winit::keyboard::{Key, NamedKey};
use winit::window::{ImePurpose as WinitImePurpose, Theme, Window};

/// See `GuiController::device_lost`.
const DEVICE_ASKED_EVERY: Duration = Duration::from_millis(250);

/// AQW build: the window's surface and how it's configured, shared with the present thread
/// (see `present_frame`).
struct SurfaceSlot {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
}

const CHROME_REFRESH: Duration = Duration::from_millis(125);

#[derive(PartialEq)]
struct ChromeState {
    size: PhysicalSize<u32>,
    scale: f64,
    movie: MovieRect,
    fullscreen: bool,
    tab: u64,
    tabs: usize,
    cursor: Option<egui::CursorIcon>,
    fps: bool,
    navigation: Option<(bool, String, String, String)>,
    run: Option<String>,
}

#[derive(Default)]
struct UiActivity {
    input: bool,
    hotkey: bool,
    window: bool,
    popup: bool,
    prompt: bool,
    tool: bool,
    screenshot: bool,
    control: bool,
    script: bool,
}

impl UiActivity {
    fn overlay(&self) -> bool {
        self.window || self.popup || self.prompt || self.tool
    }

    fn reuse(
        &self,
        cache: Option<&(ChromeState, Primitives)>,
        state: &ChromeState,
        age: Duration,
        repaint_after: Duration,
    ) -> Option<(Primitives, egui::TexturesDelta)> {
        let (previous, primitives) = cache?;
        if self.input
            || self.hotkey
            || self.overlay()
            || self.screenshot
            || self.control
            || self.script
            || age >= repaint_after.min(CHROME_REFRESH)
            || previous != state
        {
            return None;
        }
        Some((primitives.clone(), egui::TexturesDelta::default()))
    }
}

fn window_visible(ctx: &Context) -> bool {
    ctx.memory(|m| {
        m.layer_ids()
            .any(|id| id.order != egui::Order::Background && m.areas().is_visible(&id))
    })
}

type Primitives = Arc<Vec<egui::ClippedPrimitive>>;

struct UiRenderer {
    renderer: egui_wgpu::Renderer,
    uploaded: std::sync::Weak<Vec<egui::ClippedPrimitive>>,
}

/// AQW build: a window frame to draw and present (see `present_frame`).
struct GuiFrame {
    primitives: Primitives,
    textures_delta: egui::TexturesDelta,
    screen_descriptor: egui_wgpu::ScreenDescriptor,
    /// The movie's picture (its view's texture), if a movie is open.
    movie: Option<wgpu::BindGroup>,
    /// A screenshot to take of this frame.
    capture: Option<crate::screenshot::PendingCapture>,
    /// BeastQuest: the window is not being presented (minimized or covered, which macOS also
    /// reports for a sleeping display and a locked Mac): a capture is drawn only into its own
    /// texture and the surface is not asked for a frame.
    hidden: bool,
}

/// Coordinates backpressure and frame coalescing when window presentation runs
/// asynchronously on `PresentThread` (enabled by default on Windows).
///
/// Interactive `egui` overlays (`TabBar`, `NavBar`, detached tool windows) can
/// request repaints faster than DXGI VSync drains the unbounded `PresentThread`
/// channel, stalling the main thread behind `ensure_presented()` waits.
#[derive(Default)]
struct PresentBackpressure {
    in_flight: AtomicUsize,
    latest_seq: AtomicU64,
    deferred_redraw: AtomicBool,
}

impl PresentBackpressure {
    /// Marks a new frame as queued on `PresentThread` and returns its sequence number.
    fn begin_frame(&self) -> u64 {
        self.deferred_redraw.store(false, Ordering::SeqCst);
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        self.latest_seq.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Returns whether at least one `present_frame` job is still queued or running.
    fn is_busy(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) > 0
    }

    /// Returns whether a newer frame has already been queued after `seq`.
    fn is_superseded(&self, seq: u64) -> bool {
        seq != self.latest_seq.load(Ordering::Acquire)
    }

    /// Requests a follow-up redraw once the in-flight present finishes.
    /// Returns `true` if `PresentThread` already became idle concurrently and the
    /// caller should request the redraw immediately (Dekker `SeqCst` handshake).
    fn defer_redraw(&self) -> bool {
        self.deferred_redraw.store(true, Ordering::SeqCst);
        self.in_flight.load(Ordering::SeqCst) == 0
            && self.deferred_redraw.swap(false, Ordering::SeqCst)
    }

    /// Marks one queued/running frame complete. Returns `true` if the queue just
    /// drained to zero and a deferred GUI redraw was pending.
    fn finish_frame(&self) -> bool {
        self.in_flight.fetch_sub(1, Ordering::SeqCst) == 1
            && self.deferred_redraw.swap(false, Ordering::SeqCst)
    }
}

/// RAII guard ensuring `PresentBackpressure::finish_frame` always runs even if a
/// queued job exits early, panics, or is dropped during shutdown.
struct PresentGuard {
    state: Arc<PresentBackpressure>,
    window: Arc<Window>,
}

impl Drop for PresentGuard {
    fn drop(&mut self) {
        if self.state.finish_frame() {
            self.window.request_redraw();
        }
    }
}

/// Integration layer connecting wgpu+winit to egui.
pub struct GuiController {
    descriptors: Arc<Descriptors>,
    egui_winit: egui_winit::State,
    /// AQW build: used by the present thread (see `present_frame`).
    egui_renderer: Arc<Mutex<UiRenderer>>,
    chrome_cache: Option<(ChromeState, Primitives)>,
    input_pending: bool,
    control_pending: std::cell::Cell<bool>,
    repaint_deadline: Arc<Mutex<Option<Instant>>>,
    gui: RuffleGui,
    window: Arc<Window>,
    last_update: Instant,
    repaint_after: Duration,
    surface: Arc<Mutex<SurfaceSlot>>,
    /// BeastQuest: what `egui_renderer` was given, for the next one (see `recover_device`).
    ui_textures: UiTextures,
    /// When the device was last asked whether it's there (see `device_lost`).
    device_asked: Instant,
    preferences: GlobalPreferences,
    movie_view_renderer: Arc<MovieViewRenderer>,
    /// AQW build: frames are submitted and shown from here (see
    /// `ruffle_render_wgpu::present`); none when that's off (`PresentThread::enabled`).
    present: Option<Arc<PresentThread>>,
    /// Tracks queued/in-flight `PresentThread` frames to coalesce stale presents
    /// and apply backpressure to GUI-only redraws on Windows.
    present_state: Arc<PresentBackpressure>,
    /// AQW build: with the render thread, what draws the movie's texture, and the state of
    /// the movie's target it was read at (see `render`).
    movie_binds: Option<(u64, wgpu::BindGroup)>,
    // Note that `window.get_inner_size` can change at any point on x11, even between two lines of code.
    // Use this instead.
    size: PhysicalSize<u32>,
    /// If this is set, we should not render the main menu.
    no_gui: bool,
    /// AQW build: whether egui drew anything (menu bar, dialog, context menu, debug UI) in the
    /// last frame. Without any of it, a GUI-only repaint would present the same picture again.
    ui_visible: bool,
    /// Whether the pointer is over the BeastQuest shell (sidebar, top bar, dock) rather than the
    /// game.
    pointer_in_chrome: bool,
    /// Room the shell takes around the game, in points (from the last UI pass).
    chrome: ChromeInsets,
    /// The shell's size changed in the last UI pass: the game must be laid out again.
    chrome_changed: bool,
    /// A screenshot waiting for the next frame (see `crate::screenshot`).
    capture: Arc<crate::screenshot::CaptureSlot>,
    /// BeastQuest: see `GuiFrame::hidden`.
    window_hidden: bool,
    theme_controller: ThemeController,
    #[cfg(feature = "tracy_images")]
    tracy_frame_captures: crate::tracy::FrameCapturesHolder,
}

impl GuiController {
    pub fn new(
        window: Arc<Window>,
        event_loop: EventLoopProxy<RuffleEvent>,
        preferences: GlobalPreferences,
        font_database: &Database,
        initial_movie_url: Option<Url>,
        no_gui: bool,
    ) -> anyhow::Result<Self> {
        let wanted: wgpu::Backends = preferences.graphics_backends().into();
        // AQW build: a driver crash from here until shortly after the first frame counts as
        // the Vulkan driver crashing at startup (see `mugetsu`).
        crate::mugetsu::graphics_startup_begin(
            wanted.contains(wgpu::Backends::VULKAN),
            wanted.contains(wgpu::Backends::DX12),
        );
        let open = |wanted: wgpu::Backends| -> anyhow::Result<_> {
            let (instance, backend) = select_wgpu_backend(wanted, &window)?;
            // (The one that is really being started: another one is used where the wanted
            // one is not there at all.)
            crate::mugetsu::graphics_startup_begin(
                backend.contains(wgpu::Backends::VULKAN),
                backend.contains(wgpu::Backends::DX12),
            );
            #[cfg(windows)]
            crate::windows::test_native_crash();
            let surface = instance.create_surface(window.clone())?;
            let (adapter, device, queue) = open_adapter(
                backend,
                &instance,
                &surface,
                preferences.graphics_power_preference().into(),
            )?;
            Ok((instance, surface, adapter, device, queue))
        };
        // AQW build: DirectX 12 is the default on Windows. Where it is there but cannot be
        // started (an old graphics chip or driver), Vulkan is tried before giving up.
        // (`RUFFLE_TEST_DX12_FAILS`, testing: DirectX 12 is taken as not startable.)
        let first = if wanted == wgpu::Backends::DX12
            && std::env::var_os("RUFFLE_TEST_DX12_FAILS").is_some()
        {
            Err(anyhow!("RUFFLE_TEST_DX12_FAILS is set"))
        } else {
            open(wanted)
        };
        let (instance, surface, adapter, device, queue) = match first {
            Err(error) if wanted == wgpu::Backends::DX12 => {
                tracing::warn!("DirectX 12 could not be started ({error}); trying Vulkan");
                crate::mugetsu::graphics_startup_begin(true, false);
                open(wgpu::Backends::VULKAN)?
            }
            Ok((instance, surface, adapter, device, queue))
                if wanted == wgpu::Backends::DX12
                    && adapter.get_info().device_type == wgpu::DeviceType::Cpu
                    && crate::mugetsu::saved_graphics().is_none()
                    && crate::mugetsu::vulkan_crashed_before().is_none() =>
            {
                crate::mugetsu::graphics_startup_begin(true, false);
                let has_hw_vulkan = {
                    let probe = wgpu::Instance::new(wgpu::InstanceDescriptor {
                        backends: wgpu::Backends::VULKAN,
                        ..wgpu::InstanceDescriptor::new_without_display_handle()
                    });
                    futures::executor::block_on(probe.enumerate_adapters(wgpu::Backends::VULKAN))
                        .into_iter()
                        .any(|candidate| {
                            candidate.get_info().device_type != wgpu::DeviceType::Cpu
                        })
                };
                if has_hw_vulkan {
                    tracing::warn!(
                        "DirectX 12 selected a software adapter ({}); trying hardware Vulkan instead",
                        adapter.get_info().name
                    );
                    drop((device, queue, adapter, surface, instance));
                    match open(wgpu::Backends::VULKAN) {
                        Ok(vulkan_opened) => vulkan_opened,
                        Err(error) => {
                            tracing::warn!(
                                "Vulkan hardware fallback failed ({error}); returning to DirectX 12 software adapter"
                            );
                            crate::mugetsu::graphics_startup_begin(false, true);
                            open(wgpu::Backends::DX12)?
                        }
                    }
                } else {
                    crate::mugetsu::graphics_startup_begin(false, true);
                    (instance, surface, adapter, device, queue)
                }
            }
            opened => opened?,
        };
        let adapter_info = adapter.get_info();
        crate::mugetsu::set_adapter_ids(adapter_info.vendor, adapter_info.device);
        #[cfg(not(windows))]
        crate::mugetsu::set_video_memory_adapter(adapter.clone());
        // Which drawing speed-ups are switched off (for test logs).
        let off = crate::mugetsu::drawing_switches_off();
        if !off.is_empty() {
            tracing::info!("Drawing speed-ups switched off: {off:?}");
        }
        ruffle_render_wgpu::set_transient_textures_enabled(!crate::mugetsu::exe_flag(
            "no-transient-memory",
        ));
        tracing::info!(
            "Using graphics API {} on {} (type: {:?})",
            adapter_info.backend.to_str(),
            adapter_info.name,
            adapter_info.device_type
        );
        if adapter_info.device_type == wgpu::DeviceType::Cpu {
            crate::mugetsu::apply_software_adapter_defaults(&adapter_info.name);
            window.set_title(&crate::window_title());
        }
        // AQW build: the adapters Options > Performance offers, and what this run uses.
        let hardware = crate::mugetsu::hardware_view(
            gpu_list(&instance, wgpu::Backends::from(adapter_info.backend)),
            adapter_info.name.clone(),
            // The renderer `ActivePlayer::new` builds, now the software adapter defaults are in.
            crate::mugetsu::use_software_renderer(),
        );
        tracing::info!(
            target: "ruffle_aqw_perf",
            "hardware: gpu {} ({:?}, {} found); renderer {}; worker threads {} of {} cores; anti-aliasing {}; present thread {}; render thread {}; memory {} MB",
            hardware.in_use.gpu,
            adapter_info.device_type,
            hardware.gpus.len(),
            if crate::mugetsu::use_software_renderer() { "vello_cpu" } else { "wgpu" },
            hardware.in_use.worker_threads,
            hardware.cores,
            hardware.in_use.anti_aliasing.label(),
            if hardware.in_use.present_thread { "on" } else { "off" },
            if hardware.in_use.render_thread { "on" } else { "off" },
            hardware.total_memory_mb,
        );
        // AQW build: hand-set hardware choices put back on Auto after a crashed start, said once.
        if let Some(notice) = crate::mugetsu::take_safe_start_notice() {
            let _ = event_loop.send_event(RuffleEvent::ClientNotice(notice));
        }
        if wanted.contains(wgpu::Backends::VULKAN) && adapter_info.backend != wgpu::Backend::Vulkan
        {
            aqw_warn_vulkan_fallback(&preferences, adapter_info.backend, &window, &event_loop);
        } else if wanted == wgpu::Backends::DX12 && adapter_info.backend != wgpu::Backend::Dx12 {
            // AQW build: Vulkan runs as well, so the title says it and nothing is asked.
            let name = match adapter_info.backend {
                wgpu::Backend::Vulkan => "Vulkan",
                wgpu::Backend::Gl => "OpenGL, slower",
                other => other.to_str(),
            };
            tracing::warn!("DirectX 12 is not available; using {name}");
            crate::mugetsu::add_title_note(format!("{name}: DirectX 12 not available"));
            window.set_title(&crate::window_title());
        }
        crate::mugetsu::check_gpu_choice(
            window.clone(),
            event_loop.clone(),
            &adapter_info,
            preferences.graphics_power_preference().into(),
        );
        // AQW build: detailed shapes drawn tiny are tessellated for at least 32 px, as those
        // tessellations stalled a laptop's CPU; with a dedicated card they keep the old 8 px
        // (see core's `tessellation_cache::set_min_size`).
        let shape_min_px = ruffle_core::set_shape_min_px(
            if adapter_info.device_type == wgpu::DeviceType::DiscreteGpu {
                8.0
            } else {
                32.0
            },
        );
        tracing::info!("Detailed shapes are tessellated for at least {shape_min_px} px");
        // BeastQuest: disable Mugetsu's update checker popup.
        let _ = &event_loop;
        #[cfg(windows)]
        if crate::mugetsu::plays_aqw() {
            crate::windows::add_graphics_menu(&window, event_loop.clone());
        }
        let surface_format = window_format(&surface, &adapter);
        tracing::info!("Using surface format {:?}", surface_format);
        let size = window.inner_size();
        let surface_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width,
            height: size.height,
            present_mode: Default::default(),
            desired_maximum_frame_latency: if crate::mugetsu::is_software_adapter() {
                1
            } else {
                2
            },
            alpha_mode: Default::default(),
            view_formats: Default::default(),
        };
        surface.configure(&device, &surface_config);
        let descriptors = Descriptors::new(instance, adapter, device, queue);
        let egui_ctx = Context::default();
        // The rest of the desktop UI (menu bar offset, movie viewport, egui-wgpu
        // screen descriptor) assumes egui's pixels_per_point equals the window
        // scale factor, so egui's own UI zoom would break the layout.
        egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let theme_controller = futures::executor::block_on(ThemeController::new(
            window.clone(),
            preferences.clone(),
            egui_ctx.clone(),
        ));
        let mut egui_winit = egui_winit::State::new(
            egui_ctx,
            ViewportId::ROOT,
            window.as_ref(),
            None,
            None,
            None,
        );
        egui_winit.set_max_texture_side(descriptors.limits.max_texture_dimension_2d as usize);

        let chrome = grimlite_egui::shell::initial_chrome_insets(
            (f64::from(size.width) / window.scale_factor()) as f32,
        );
        let movie_view_renderer = Arc::new(MovieViewRenderer::new(
            &descriptors.device,
            surface_format,
            movie_rect_for(chrome, size, window.scale_factor()),
            (size.width, size.height),
        ));
        let egui_renderer = Arc::new(Mutex::new(UiRenderer {
            renderer: new_egui_renderer(&descriptors.device, surface_format),
            uploaded: Default::default(),
        }));
        let descriptors = Arc::new(descriptors);
        let gui = RuffleGui::new(
            Arc::downgrade(&window),
            event_loop,
            initial_movie_url.map(|url| ContentDescriptor {
                url,
                root_content_path: None,
            }),
            LaunchOptions::from(&preferences),
            preferences.clone(),
        );
        gui.perf_bridge().update_view(|view| view.hardware = hardware);
        let system_fonts = load_system_fonts(font_database, preferences.language());
        egui_winit.egui_ctx().set_fonts(system_fonts);

        egui_extras::install_image_loaders(egui_winit.egui_ctx());

        // A worker can ask for an earlier repaint between two movie frames.
        let repaint_deadline = Arc::new(Mutex::new(None));
        let deadline = repaint_deadline.clone();
        egui_winit.egui_ctx().set_request_repaint_callback(move |request| {
            if let Some(at) = Instant::now().checked_add(request.delay) {
                let mut next = lock(&deadline);
                *next = Some(next.map_or(at, |old: Instant| old.min(at)));
            }
        });

        #[cfg(feature = "tracy_images")]
        let tracy_frame_captures = crate::tracy::FrameCapturesHolder::new(&descriptors.device);

        Ok(Self {
            descriptors,
            egui_winit,
            egui_renderer,
            chrome_cache: None,
            input_pending: false,
            control_pending: std::cell::Cell::new(false),
            repaint_deadline,
            ui_textures: UiTextures::default(),
            device_asked: Instant::now(),
            preferences,
            gui,
            window,
            last_update: Instant::now(),
            repaint_after: Duration::ZERO,
            surface: Arc::new(Mutex::new(SurfaceSlot {
                surface,
                config: surface_config,
            })),
            movie_view_renderer,
            present: PresentThread::enabled().then(|| PresentThread::new("present")),
            present_state: Arc::new(PresentBackpressure::default()),
            movie_binds: None,
            size,
            no_gui,
            ui_visible: false,
            pointer_in_chrome: false,
            chrome,
            chrome_changed: false,
            theme_controller,
            capture: Arc::default(),
            window_hidden: false,
            #[cfg(feature = "tracy_images")]
            tracy_frame_captures,
        })
    }

    pub fn set_theme(&self, theme: Theme) {
        self.theme_controller.set_theme(theme);
        self.egui_winit.egui_ctx().request_repaint();
    }

    pub fn descriptors(&self) -> &Arc<Descriptors> {
        &self.descriptors
    }

    pub fn file_picker(&self) -> FilePicker {
        self.gui.dialogs.file_picker()
    }

    pub fn window(&self) -> &Arc<Window> {
        &self.window
    }

    pub fn resize(&mut self, size: PhysicalSize<u32>) {
        if size.width > 0 && size.height > 0 {
            self.size = size;
            self.reconfigure_surface();
        }
    }

    /// AQW build: waits until the present thread has done everything sent to it so far (see
    /// `settle_before_resize` in the app).
    pub fn settle_present(&self) {
        if let Some(present) = &self.present {
            present.wait_for(present.run(Box::new(|| {})));
        }
    }

    /// BeastQuest: why the graphics device was lost, or `None` while it works.
    ///
    /// wgpu tells of some losses only when the device is asked, and drawing doesn't ask one
    /// that is gone already: it's asked here, now and then (this is called on every wake of
    /// the loop).
    pub fn device_lost(&mut self) -> Option<String> {
        let loss = &self.descriptors.loss;
        if !loss.is_lost() && self.device_asked.elapsed() >= DEVICE_ASKED_EVERY {
            self.device_asked = Instant::now();
            let _ = self.descriptors.device.poll(wgpu::PollType::Poll);
        }
        loss.is_lost().then(|| loss.reason().unwrap_or_default())
    }

    /// BeastQuest: goes on with a new graphics device after the last one was lost: the
    /// window's surface, the UI and the game of every tab, shown or not. The games, their
    /// logins and their bots run on. After an error nothing can be drawn any more.
    /// (`RUFFLE_TEST_REBUILD_FAILS`, testing: it fails.)
    pub fn recover_device(&mut self, player: &mut PlayerController) -> anyhow::Result<()> {
        // Every picture and window frame on its way: the render threads first, as they hand
        // the window's frames to the present thread.
        player.settle_renderers();
        self.settle_present();
        if std::env::var_os("RUFFLE_TEST_REBUILD_FAILS").is_some() {
            return Err(anyhow!("RUFFLE_TEST_REBUILD_FAILS is set"));
        }
        let instance = self.descriptors.wgpu_instance.clone();
        let backend = wgpu::Backends::from(self.descriptors.adapter.get_info().backend);
        let mut slot = lock(&self.surface);
        let (adapter, device, queue) = open_adapter(
            backend,
            &instance,
            &slot.surface,
            self.preferences.graphics_power_preference().into(),
        )?;
        let adapter_info = adapter.get_info();
        crate::mugetsu::set_adapter_ids(adapter_info.vendor, adapter_info.device);
        #[cfg(not(windows))]
        crate::mugetsu::set_video_memory_adapter(adapter.clone());
        let descriptors = Arc::new(Descriptors::new(instance, adapter, device, queue));

        let format = window_format(&slot.surface, &descriptors.adapter);
        slot.config.format = format;
        slot.config.width = self.size.width;
        slot.config.height = self.size.height;
        configure_on_new_device(&slot, &descriptors.device)?;
        drop(slot);

        let mut egui_renderer = new_egui_renderer(&descriptors.device, format);
        self.ui_textures
            .upload(&mut egui_renderer, &descriptors.device, &descriptors.queue);
        self.egui_renderer = Arc::new(Mutex::new(UiRenderer {
            renderer: egui_renderer,
            uploaded: Default::default(),
        }));
        self.chrome_cache = None;
        self.egui_winit
            .set_max_texture_side(descriptors.limits.max_texture_dimension_2d as usize);
        self.movie_view_renderer = Arc::new(MovieViewRenderer::new(
            &descriptors.device,
            format,
            self.movie_rect(),
            (self.size.width, self.size.height),
        ));
        #[cfg(feature = "tracy_images")]
        {
            self.tracy_frame_captures = crate::tracy::FrameCapturesHolder::new(&descriptors.device);
        }
        self.movie_binds = None;
        self.descriptors = descriptors.clone();
        player.replace_device(&descriptors, |width, height| {
            MovieView::new(
                self.movie_view_renderer.clone(),
                &descriptors.device,
                width,
                height,
                #[cfg(feature = "tracy_images")]
                self.tracy_frame_captures.clone(),
            )
        })?;
        self.sync_active_viewport_dimensions(player);
        self.window.request_redraw();
        tracing::info!("Graphics recovered on {}", adapter_info.name);
        Ok(())
    }

    /// AQW build: whether frames sent to the window wait for the monitor's refresh (v-sync,
    /// as always before) or go out at once ("uncapped" frame pacing, see
    /// `mugetsu::uncapped`): then the first of immediate (tearing allowed, what a
    /// variable-refresh monitor follows), mailbox (the newest frame at each refresh) and
    /// v-sync that the system has. The caller lets everything on its way through first, as
    /// before a resize. Says what it got.
    pub fn set_vsync(&self, vsync: bool) -> &'static str {
        let (mode, got) = if vsync {
            (wgpu::PresentMode::Fifo, "in step with the monitor (v-sync)")
        } else {
            let has = lock(&self.surface)
                .surface
                .get_capabilities(&self.descriptors.adapter)
                .present_modes;
            let got = if has.contains(&wgpu::PresentMode::Immediate) {
                "at once (immediate)"
            } else if has.contains(&wgpu::PresentMode::Mailbox) {
                "at once, the newest at each refresh (mailbox)"
            } else {
                "in step with the monitor: this system has no other way"
            };
            (wgpu::PresentMode::AutoNoVsync, got)
        };
        let changed = {
            let mut slot = lock(&self.surface);
            let changed = slot.config.present_mode != mode;
            slot.config.present_mode = mode;
            changed
        };
        if changed {
            self.reconfigure_surface();
        }
        got
    }

    pub fn reconfigure_surface(&self) {
        {
            let mut slot = lock(&self.surface);
            let SurfaceSlot { surface, config } = &mut *slot;
            config.width = self.size.width;
            config.height = self.size.height;
            // AQW build: (with the render thread: nothing submits meanwhile.)
            let _gate = ruffle_render_wgpu::render_thread::reconfiguring();
            surface.configure(&self.descriptors.device, config);
        }
        self.movie_view_renderer.update_resolution(
            &self.descriptors,
            self.movie_rect(),
            (self.size.width, self.size.height),
        );
    }

    /// Returns whether an asynchronous `PresentThread` job is currently queued or running.
    /// Always `false` on platforms without `PresentThread` (macOS, Linux).
    pub fn is_present_busy(&self) -> bool {
        self.present.is_some() && self.present_state.is_busy()
    }

    /// Defers a GUI-only redraw until the in-flight `PresentThread` job completes,
    /// or requests it immediately if `PresentThread` just became idle.
    pub fn defer_gui_redraw(&self) {
        if self.present.is_none() || self.present_state.defer_redraw() {
            self.window.request_redraw();
        }
    }

    #[must_use]
    pub fn handle_event(&mut self, event: &WindowEvent) -> bool {
        self.input_pending |= !matches!(event, WindowEvent::RedrawRequested);
        if let WindowEvent::Resized(size) = &event {
            self.resize(*size);
        }

        if let WindowEvent::ThemeChanged(theme) = &event {
            self.set_theme(*theme);
        }

        if matches!(
            &event,
            WindowEvent::KeyboardInput {
                event: winit::event::KeyEvent {
                    logical_key: Key::Named(NamedKey::Tab),
                    ..
                },
                ..
            }
        ) {
            // Prevent egui from consuming the Tab key.
            return false;
        }

        let was_in_chrome = self.pointer_in_chrome;
        match event {
            WindowEvent::CursorMoved { position, .. } => {
                self.pointer_in_chrome = !self.movie_rect().contains(position.x, position.y);
            }
            WindowEvent::CursorLeft { .. } => {
                self.pointer_in_chrome = false;
            }
            _ => {}
        }
        let top_bar_event = self.pointer_in_chrome || was_in_chrome;

        let response = self.egui_winit.on_window_event(&self.window, event);
        // AQW build: egui asks for a repaint on every mouse move and key press. When no interactive
        // overlay/popup is open and the event happened over the Flash game canvas (not the shell),
        // skipping immediate GUI-only redraws avoids extra v-sync presents that stall typing/frames;
        // the input still reaches egui with the next movie frame.
        if response.repaint && (self.wants_redraws() || top_bar_event || response.consumed) {
            if self.is_present_busy() {
                self.defer_gui_redraw();
            } else {
                let is_move = matches!(event, WindowEvent::CursorMoved { .. });
                if !is_move || self.last_update.elapsed() >= Duration::from_millis(16) {
                    self.window.request_redraw();
                }
            }
        }
        response.consumed
    }

    pub fn close_movie(&mut self, player: &mut PlayerController) {
        player.destroy();
        self.gui.clear_tabs();
        self.chrome_cache = None;
        self.gui.on_player_destroyed();
        self.movie_binds = None;
    }

    pub fn create_movie(
        &mut self,
        player: &mut PlayerController,
        opt: LaunchOptions,
        content_descriptor: ContentDescriptor,
    ) {
        tracing::info!("Opening {}", content_descriptor.describe());

        self.close_movie(player);
        let (movie_w, movie_h) = self.movie_size();
        let movie_view = MovieView::new(
            self.movie_view_renderer.clone(),
            &self.descriptors.device,
            crate::mugetsu::drawn_len(movie_w),
            crate::mugetsu::drawn_len(movie_h),
            #[cfg(feature = "tracy_images")]
            self.tracy_frame_captures.clone(),
        );
        let (tab_id, bot) = player.create(&opt, &content_descriptor, movie_view);
        self.gui.register_tab(tab_id, bot);
        // AQW build: the movie's frames are submitted and shown from the present thread (see
        // `ruffle_render_wgpu::present`).
        if let Some(present) = &self.present
            && let Some(mut player) = player.get()
        {
            ruffle_render_wgpu::render_thread::with_wgpu_backend(
                player.renderer_mut(),
                |renderer: &mut WgpuRenderBackend<MovieView>| {
                    renderer.set_present_thread(present.clone())
                },
            );
        }
        self.movie_binds = None;
        self.gui.on_player_created(
            opt,
            content_descriptor,
            player
                .get()
                .expect("Player must exist after being created."),
        );
    }

    fn clear_egui_focus(&self) {
        self.egui_winit.egui_ctx().memory_mut(|mem| {
            if let Some(focused) = mem.focused() {
                mem.surrender_focus(focused);
            }
        });
    }

    /// Spawns a new independent account tab and switches to it.
    pub fn create_new_tab(
        &mut self,
        player: &mut PlayerController,
    ) -> Option<std::sync::Arc<grimlite_bot::Bot>> {
        let (movie_w, movie_h) = self.movie_size();
        let movie_view = MovieView::new(
            self.movie_view_renderer.clone(),
            &self.descriptors.device,
            crate::mugetsu::drawn_len(movie_w),
            crate::mugetsu::drawn_len(movie_h),
            #[cfg(feature = "tracy_images")]
            self.tracy_frame_captures.clone(),
        );
        let (tab_id, bot) = player.create_new_tab(movie_view)?;
        if let Some(present) = &self.present
            && let Some(mut p) = player.get()
        {
            ruffle_render_wgpu::render_thread::with_wgpu_backend(
                p.renderer_mut(),
                |renderer: &mut WgpuRenderBackend<MovieView>| {
                    renderer.set_present_thread(present.clone())
                },
            );
        }
        self.clear_egui_focus();
        self.sync_active_viewport_dimensions(player);
        let bot_ret = bot.clone();
        self.gui.register_tab(tab_id, bot);
        self.movie_binds = None;
        self.window.request_redraw();
        Some(bot_ret)
    }

    /// Returns the `Bot` handle of the currently active desktop tab, if any.
    pub fn active_bot(&self) -> Option<std::sync::Arc<grimlite_bot::Bot>> {
        self.gui.active_bot()
    }

    /// Arms the tab owning `bot` to start `account_hash`'s last script once login and map load finish.
    pub fn arm_last_script(
        &mut self,
        bot: &std::sync::Arc<grimlite_bot::Bot>,
        account_hash: String,
        since: std::time::Instant,
    ) {
        self.gui.arm_last_script(bot, account_hash, since);
    }

    /// Opens the tour, the course or the setup screen, as Help in the sidebar does (`help.show`).
    pub fn show_help(&self, flow: grimlite_egui::shell::onboarding::Flow) {
        self.control_pending.set(true);
        grimlite_egui::shell::onboarding::request(self.egui_winit.egui_ctx(), flow);
        self.window.request_redraw();
    }

    /// Opens a panel on the shown tab, as its sidebar entry does (`ui.open`).
    pub fn open_panel(&self, name: &str) {
        self.control_pending.set(true);
        grimlite_egui::shell::request_panel(self.egui_winit.egui_ctx(), name);
        self.window.request_redraw();
    }

    /// Switches the active visible account tab.
    /// Returns whether `tab_id` is an open tab (and now the shown one).
    pub fn switch_tab(&mut self, player: &mut PlayerController, tab_id: u64) -> bool {
        let switched = player.switch_tab(tab_id);
        if switched {
            self.clear_egui_focus();
            self.gui.set_active_tab(tab_id);
            self.sync_active_viewport_dimensions(player);
            self.movie_binds = None;
            if let Some(mut p) = player.get() {
                p.render();
            }
            self.window.request_redraw();
        }
        switched
    }

    /// Closes an account tab (if more than one exists) and activates its neighbor.
    pub fn close_tab(&mut self, player: &mut PlayerController, tab_id: u64) {
        if let Some(new_active) = player.close_tab(tab_id) {
            self.clear_egui_focus();
            self.gui.remove_tab(tab_id);
            self.gui.set_active_tab(new_active);
            self.sync_active_viewport_dimensions(player);
            self.movie_binds = None;
            if let Some(mut p) = player.get() {
                p.render();
            }
            self.window.request_redraw();
        }
    }

    pub fn sync_active_viewport_dimensions(&self, player: &PlayerController) {
        self.control_pending.set(true);
        // (For `Performance::Logical`, which draws one pixel per point.)
        let factor = self.window.scale_factor();
        crate::mugetsu::set_window_scale_factor(factor);
        self.gui
            .perf_bridge()
            .update_view(|view| view.retina = factor > 1.0);
        if let Some(mut p) = player.get() {
            let scale = self.window.scale_factor();
            let (avail_w, avail_h) = self.movie_size();
            let max_fit_scale = (f64::from(avail_w.max(1)) / 960.0)
                .min(f64::from(avail_h.max(1)) / 550.0)
                .max(0.5);
            let effective_scale = scale.min(max_fit_scale);
            p.set_viewport_dimensions(ruffle_render::backend::ViewportDimensions {
                width: crate::mugetsu::drawn_len(avail_w),
                height: crate::mugetsu::drawn_len(avail_h),
                scale_factor: effective_scale * crate::mugetsu::render_scale(),
            });
        }
    }

    pub fn handle_scale_factor_changed(&mut self, player: &PlayerController) {
        self.size = self.window.inner_size();
        self.reconfigure_surface();
        self.sync_active_viewport_dimensions(player);
    }

    /// Where the game is drawn in the window, in physical pixels: what the shell leaves free.
    pub fn movie_rect(&self) -> MovieRect {
        movie_rect_for(self.chrome, self.size, self.window.scale_factor())
    }

    /// The game's size in physical pixels (at least 1 x 1).
    fn movie_size(&self) -> (u32, u32) {
        let r = self.movie_rect();
        (r.width as u32, r.height as u32)
    }

    /// Room the shell takes around the game, in points.
    pub fn chrome(&self) -> ChromeInsets {
        self.chrome
    }

    /// Whether the shell changed size in the last UI pass; the caller then lays the game out
    /// again (`sync_active_viewport_dimensions`). Clears the flag.
    pub fn take_chrome_changed(&mut self) -> bool {
        std::mem::take(&mut self.chrome_changed)
    }

    /// Takes the game's space from the UI pass that just ran; when the shell changed size (a
    /// tool docked or closed, the sidebar narrowed), the picture moves at once and the caller
    /// is told to lay the game out again (see [`Self::take_chrome_changed`]).
    fn adopt_game_rect(&mut self) {
        let Some(rect) = self.gui.game_rect() else {
            return;
        };
        let window_w = (f64::from(self.size.width) / self.window.scale_factor()) as f32;
        let next = ChromeInsets {
            left: rect.left().max(0.0),
            top: rect.top().max(0.0),
            right: (window_w - rect.right()).max(0.0),
        };
        let moved = (next.left - self.chrome.left).abs() > 0.5
            || (next.top - self.chrome.top).abs() > 0.5
            || (next.right - self.chrome.right).abs() > 0.5;
        if moved {
            self.chrome = next;
            self.chrome_changed = true;
            self.movie_view_renderer.update_resolution(
                &self.descriptors,
                self.movie_rect(),
                (self.size.width, self.size.height),
            );
            self.window.request_redraw();
        }
    }

    pub fn window_to_movie_position(&self, position: PhysicalPosition<f64>) -> (f64, f64) {
        // AQW build: (the movie's own pixels are fewer than the window's in Performance
        // mode, see `mugetsu::Performance`.)
        let scale = crate::mugetsu::render_scale();
        let movie = self.movie_rect();
        let x = (position.x - movie.x) * scale;
        let y = (position.y - movie.y) * scale;
        (x, y)
    }

    pub fn movie_to_window_position(&self, x: f64, y: f64) -> PhysicalPosition<f64> {
        let scale = crate::mugetsu::render_scale();
        let movie = self.movie_rect();
        PhysicalPosition::new(x / scale + movie.x, y / scale + movie.y)
    }

    fn layout_chrome(
        &mut self,
        mut player: Option<&mut Player>,
        state: &ChromeState,
    ) -> (Primitives, egui::TexturesDelta) {
        *lock(&self.repaint_deadline) = None;
        let raw_input = self.egui_winit.take_egui_input(&self.window);
        let show_menu = !state.fullscreen && !self.no_gui;
        let counter_origin = (state.movie.x, state.movie.y);
        let mut full_output = self.egui_winit.egui_ctx().run_ui(raw_input, |ui| {
            self.gui.update(
                self.egui_winit.egui_ctx(),
                ui,
                show_menu,
                player.as_deref_mut(),
                counter_origin.1,
            );
            if state.fps {
                let _ = fps_counter(ui.ctx(), counter_origin);
            }
        });
        self.adopt_game_rect();
        // Static top chrome (`TabBar` + `NavBar`) is always present; only request standalone GUI
        // repaints between SWF frames when an interactive window, popup, or text input is active.
        self.ui_visible = !self.no_gui
            || self.gui.has_interactive_overlay(self.egui_winit.egui_ctx())
            || player
                .as_deref_mut()
                .is_some_and(|p| p.debug_ui().has_open_windows());
        self.last_update = Instant::now();
        self.repaint_after = full_output
            .viewport_output
            .get(&ViewportId::ROOT)
            .expect("Root viewport must exist")
            .repaint_delay;

        // If we're not in a UI, tell egui which cursor we prefer to use instead
        if !self.egui_winit.egui_ctx().egui_wants_pointer_input()
            && let Some(player) = player.as_deref()
        {
            full_output.platform_output.cursor_icon =
                <dyn Any>::downcast_ref::<DesktopUiBackend>(player.ui())
                    .unwrap_or_else(|| panic!("UI Backend should be DesktopUiBackend"))
                    .cursor();
        }
        // BeastQuest: every link egui would open (About, Help, the tools' links) goes through
        // `util::open_url`, which opens nothing while the proxy gate is in use; the link then
        // shows with Copy link. egui-winit never opens a URL itself.
        let mut held_links = Vec::new();
        full_output.platform_output.commands.retain(|command| match command {
            egui::OutputCommand::OpenUrl(open) => {
                held_links.push(open.url.clone());
                false
            }
            _ => true,
        });
        for link in held_links {
            match url::Url::parse(&link) {
                Ok(url) => {
                    if !crate::util::open_url(&url) {
                        self.open_dialog(DialogDescriptor::OpenUrl(url));
                    }
                }
                Err(e) => tracing::warn!("Not opening a link that isn't a URL ({e})"),
            }
        }
        self.egui_winit
            .handle_platform_output(&self.window, full_output.platform_output);

        let clipped_primitives = self
            .egui_winit
            .egui_ctx()
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        (Arc::new(clipped_primitives), full_output.textures_delta)
    }

    /// AQW build: runs the UI on this thread, then draws and presents the window frame: on the
    /// present thread, after the movie's own submit (see `ruffle_render_wgpu::present`), or
    /// here when that's switched off (`present_frame` either way).
    pub fn render(
        &mut self,
        _event_loop: &winit::event_loop::ActiveEventLoop,
        mut player: Option<grimlite_frontend::gpu::TabPlayerGuard<'_>>,
    ) {
        #[cfg(feature = "tracy_images")]
        if player.is_none() {
            self.tracy_frame_captures
                .set_target(&self.descriptors.device, None);
        }

        self.gui.sync_drop_filter();
        // Reserve this frame's request before deciding whether to draw. Later requests
        // stay queued for a fresh pass with their own secret check.
        let pending_capture = self.capture.take();
        let ctx = self.egui_winit.egui_ctx();
        let bot = self.gui.active_bot();
        let state = ChromeState {
            size: self.size,
            scale: self.window.scale_factor(),
            movie: self.movie_rect(),
            fullscreen: self.window.fullscreen().is_some(),
            tab: self.gui.active_tab_id,
            tabs: self.gui.tab_bots.len(),
            cursor: player.as_deref().and_then(|p| {
                <dyn Any>::downcast_ref::<DesktopUiBackend>(p.ui()).map(DesktopUiBackend::cursor)
            }),
            fps: crate::mugetsu::show_fps(),
            navigation: bot.as_ref().map(|bot| {
                let snap = bot.player_snapshot();
                (snap.logged_in, snap.map, snap.cell, snap.pad)
            }),
            run: bot.as_ref().and_then(|bot| bot.runner.runs().current()).map(|r| r.run_id.clone()),
        };
        let activity = UiActivity {
            input: std::mem::take(&mut self.input_pending)
                || !self.egui_winit.egui_input().events.is_empty(),
            hotkey: ctx.data(|d| {
                d.get_temp::<Vec<egui::Key>>(egui::Id::new("grimlite_child_pressed_keys"))
                    .is_some_and(|keys| !keys.is_empty())
            }),
            window: window_visible(ctx)
                || player.as_deref_mut().is_some_and(|p| p.debug_ui().has_open_windows()),
            popup: egui::Popup::is_any_open(ctx) || self.gui.is_context_menu_visible(),
            prompt: self.gui.privacy_needs_pass() || !self.gui.prompts.is_empty()
                || bot.as_ref().is_some_and(|b| b.anti_mod.active_alert().is_some()),
            tool: self.chrome.right > 0.5 || self.gui.has_interactive_overlay(ctx),
            screenshot: pending_capture.is_some(),
            control: self.control_pending.replace(false),
            script: bot.as_ref().is_some_and(|b| grimlite_bot::control::prompt::pending(b).is_some()),
        };
        let delay = if self.repaint_due() { Duration::ZERO } else { self.repaint_after };
        let cached = activity.reuse(self.chrome_cache.as_ref(), &state, self.last_update.elapsed(), delay);
        let (clipped_primitives, textures_delta) = cached.unwrap_or_else(|| {
            let (primitives, delta) = self.layout_chrome(player.as_deref_mut(), &state);
            // Closing an overlay may still paint it in this pass. Never retain that
            // picture, a texture about to be freed, or a callback needing preparation.
            self.chrome_cache = if activity.overlay()
                || !delta.free.is_empty()
                || primitives.iter().any(|p| matches!(p.primitive, egui::epaint::Primitive::Callback(_)))
            {
                None
            } else {
                Some((state, primitives.clone()))
            };
            (primitives, delta)
        });

        let scale_factor = self.window.scale_factor() as f32;
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.size.width, self.size.height],
            pixels_per_point: scale_factor,
        };

        let low_resource = self.gui.is_active_tab_low_resource();

        // (From upstream.) Debug tools draw over the movie and can modify it. While any of
        // them is open, show that right away, instead of waiting for the movie to render on
        // its own. This happens after updating the GUI, so that the changes made in this pass
        // are visible.
        if !low_resource
            && let Some(player) = player.as_deref_mut()
            && player.debug_ui().has_open_windows()
        {
            player.render();
        }

        // AQW build: with the render thread, what draws the movie's texture is kept here
        // for as long as the movie's target can't have changed (a resize, a new movie), so
        // that asking for it doesn't wait for the picture being recorded (see
        // `ruffle_render_wgpu::render_thread`).
        let movie = if low_resource {
            None
        } else {
            player.as_deref_mut().and_then(|player| {
            use ruffle_render_wgpu::render_thread;
            let fresh = |player: &mut Player| {
                render_thread::with_wgpu_backend(
                    player.renderer_mut(),
                    |renderer: &mut WgpuRenderBackend<MovieView>| renderer.target().bind_group(),
                )
                .or_else(|| {
                    (player.renderer() as &dyn Any)
                        .downcast_ref::<ruffle_render_software::SoftwareRenderBackend<MovieViewSoftwareTarget>>()
                        .map(|renderer| renderer.target().bind_group())
                })
            };
            let Some(state) = render_thread::target_state::<MovieView>(player.renderer()) else {
                return fresh(player);
            };
            if self
                .movie_binds
                .as_ref()
                .is_none_or(|(known, _)| *known != state)
            {
                let binds = fresh(player)?;
                // (Reading it counted as a change of state itself.)
                let state = render_thread::target_state::<MovieView>(player.renderer())?;
                self.movie_binds = Some((state, binds));
            }
            self.movie_binds.as_ref().map(|(_, binds)| binds.clone())
            })
        };
        // A screenshot waiting for a frame: never of one that shows a secret or a route detail.
        let capture = pending_capture.and_then(|pending| {
            crate::screenshot::admit_window_capture(pending, self.gui.secret_on_screen())
        });
        self.ui_textures.apply(&textures_delta);
        let frame = GuiFrame {
            primitives: clipped_primitives,
            textures_delta,
            screen_descriptor,
            movie,
            capture,
            hidden: self.window_hidden,
        };
        #[cfg(feature = "tracy_images")]
        let tracy_frame_captures = self.tracy_frame_captures.clone();
        if let Some(present) = &self.present {
            let descriptors = self.descriptors.clone();
            let surface = self.surface.clone();
            let egui_renderer = self.egui_renderer.clone();
            let movie_view_renderer = self.movie_view_renderer.clone();
            let window = self.window.clone();
            let seq = self.present_state.begin_frame();
            let present_state = self.present_state.clone();
            let guard = PresentGuard {
                state: present_state.clone(),
                window: self.window.clone(),
            };
            let job: ruffle_render_wgpu::present::Job = Box::new(move || {
                let _guard = guard;
                present_frame(
                    &descriptors,
                    &surface,
                    &egui_renderer,
                    &movie_view_renderer,
                    &window,
                    frame,
                    Some((&present_state, seq)),
                    #[cfg(feature = "tracy_images")]
                    tracy_frame_captures,
                )
            });
            // AQW build: with the render thread, the movie's own submit reaches the present
            // thread from there: the window's frame is sent after it, through the same
            // thread, or it would show the picture before (see
            // `ruffle_render_wgpu::render_thread`).
            let present = present.clone();
            let send: ruffle_render_wgpu::present::Job = Box::new(move || {
                present.run(job);
            });
            match player.as_deref_mut() {
                Some(player) => ruffle_render_wgpu::render_thread::run_after_picture::<MovieView>(
                    player.renderer_mut(),
                    send,
                ),
                None => send(),
            }
        } else {
            present_frame(
                &self.descriptors,
                &self.surface,
                &self.egui_renderer,
                &self.movie_view_renderer,
                &self.window,
                frame,
                None,
                #[cfg(feature = "tracy_images")]
                tracy_frame_captures,
            );
        }
    }

    pub fn show_context_menu(
        &mut self,
        menu: Vec<ruffle_core::ContextMenuItem>,
        settings: Option<crate::mugetsu::MenuSettings>,
        close_event: PlayerEvent,
    ) {
        self.gui.show_context_menu(menu, settings, close_event);
        self.window.request_redraw();
    }

    pub fn is_context_menu_visible(&self) -> bool {
        self.gui.is_context_menu_visible()
    }

    /// AQW build: see `RuffleGui::ask_graphics_restart`.
    pub fn ask_graphics_restart(&mut self, choice: Option<crate::mugetsu::Graphics>) {
        self.gui.ask_graphics_restart(choice);
        self.window.request_redraw();
    }

    /// AQW build: see `RuffleGui::offer_interpolation_restart`.
    pub fn offer_interpolation_restart(&mut self, wanted: bool) {
        self.gui.offer_interpolation_restart(wanted);
        self.window.request_redraw();
    }

    /// AQW build: see `RuffleGui::show_notice`.
    pub fn show_notice(&mut self, notice: crate::mugetsu::Notice) {
        self.gui.show_notice(notice);
        self.window.request_redraw();
    }

    /// BeastQuest: where a screenshot waits for the next frame.
    pub fn capture_slot(&self) -> &Arc<crate::screenshot::CaptureSlot> {
        &self.capture
    }

    /// BeastQuest: a picture of tab `tab_id`'s game alone, drawn now whether that tab is shown
    /// or not and whatever the window's state, answered through `reply` (see
    /// `crate::screenshot::capture_tab`; this thread never waits for the present thread).
    pub fn capture_tab(
        &self,
        player: &PlayerController,
        tab_id: u64,
        reply: std::sync::mpsc::SyncSender<crate::screenshot::CaptureResult>,
    ) {
        use crate::screenshot::CaptureError;
        let (Some(bot), Some(mut tab)) = (player.tab_bot(tab_id), player.get_by_tab_id(tab_id))
        else {
            let _ = reply.try_send(Err(CaptureError::NoTab(tab_id)));
            return;
        };
        crate::screenshot::capture_tab(
            &mut tab,
            bot.is_logged_in(),
            self.present.as_deref(),
            reply,
        )
    }

    /// BeastQuest: whether the window is being presented (see `GuiFrame::hidden`).
    pub fn set_window_hidden(&mut self, hidden: bool) {
        self.window_hidden = hidden;
    }

    /// BeastQuest: see `RuffleGui::control_registry`.
    pub fn control_registry(&self) -> &Arc<grimlite_bot::control::registry::TabRegistry> {
        self.gui.control_registry()
    }

    /// BeastQuest: see `RuffleGui::control_bridge`.
    pub fn control_bridge(&self) -> Option<&Arc<grimlite_egui::ai_control::ControlBridge>> {
        self.gui.control_bridge()
    }

    /// AQW build: see `RuffleGui::perf_bridge`.
    pub fn perf_bridge(&self) -> &std::sync::Arc<grimlite_egui::perf::PerfBridge> {
        self.gui.perf_bridge()
    }

    /// AQW build: every open tab's bot (see `RuffleGui::tab_bots`).
    pub fn tab_bots(&self) -> Vec<std::sync::Arc<grimlite_bot::Bot>> {
        self.gui.tab_bots().cloned().collect()
    }

    /// Whether the active tab has Low Resource Mode enabled (Flash rendering suspended).
    pub fn is_active_tab_low_resource(&self) -> bool {
        self.gui.is_active_tab_low_resource()
    }

    /// Turns low-memory mode on or off for a tab and saves it for its account.
    pub fn set_tab_low_memory(&mut self, tab_id: u64, on: bool) -> Result<(), String> {
        self.gui.set_tab_low_memory(tab_id, on)
    }

    /// Low-memory changes the tabs' players still have to take: `(tab id, on)`.
    pub fn take_low_memory_changes(&mut self) -> Vec<(u64, bool)> {
        self.gui.take_low_memory_changes()
    }

    /// Puts back a low-memory change a busy player could not take yet.
    pub fn retry_low_memory_change(&mut self, tab_id: u64, on: bool) {
        self.gui.retry_low_memory_change(tab_id, on);
    }

    /// Toggles Low Resource Mode (Flash rendering suspended) for a specific account tab.
    pub fn toggle_tab_low_resource(&self, tab_id: u64) {
        self.gui.toggle_tab_low_resource(tab_id);
        self.window.request_redraw();
    }

    /// AQW build: whether GUI-only repaints are useful: egui shows something, or is about to.
    pub fn wants_redraws(&self) -> bool {
        self.ui_visible || self.gui.is_context_menu_visible()
    }

    fn repaint_due(&self) -> bool {
        lock(&self.repaint_deadline).is_some_and(|at| Instant::now() >= at)
    }

    pub fn needs_render(&self) -> bool {
        self.last_update.elapsed() >= self.repaint_after || self.repaint_due()
    }

    pub fn show_open_dialog(&mut self) {
        self.egui_winit.egui_ctx().request_repaint();
        self.gui.dialogs.open_file_advanced()
    }

    pub fn open_dialog(&mut self, dialog_event: DialogDescriptor) {
        self.egui_winit.egui_ctx().request_repaint();
        self.gui.dialogs.open_dialog(dialog_event);
        self.window.request_redraw();
    }

    pub fn set_ime_allowed(&self, allowed: bool) {
        self.window.set_ime_allowed(allowed);
    }

    pub fn set_ime_purpose(&self, purpose: ImePurpose) {
        self.window.set_ime_purpose(match purpose {
            ImePurpose::Standard => WinitImePurpose::Normal,
            ImePurpose::Password => WinitImePurpose::Password,
        });
    }

    pub fn set_ime_cursor_area(&self, cursor_area: ImeCursorArea) {
        self.window.set_ime_cursor_area(
            self.movie_to_window_position(cursor_area.x, cursor_area.y),
            PhysicalSize::new(cursor_area.width, cursor_area.height),
        );
    }

    pub fn export_bundle(&mut self) {
        self.egui_winit.egui_ctx().request_repaint();
        let Some(content_descriptor) = self.gui.dialogs.saved_content_descriptor() else {
            return;
        };

        let launch_options = self.gui.dialogs.saved_launch_options();
        let player_options = launch_options.player.clone();
        self.gui
            .dialogs
            .open_dialog(DialogDescriptor::ExportBundle(Box::new(
                ExportBundleDialogConfiguration::new(content_descriptor, player_options),
            )));
        self.gui.on_player_destroyed();
    }
}

/// AQW build: opens the graphics adapter saved in Options > Performance (by name), or Auto:
/// the power-preference pick, as before the setting. A saved one that is not there (another
/// computer, a removed card, another graphics API) or will not start falls back to Auto, and the
/// log says so.
fn open_adapter(
    backend: wgpu::Backends,
    instance: &wgpu::Instance,
    surface: &wgpu::Surface<'static>,
    power: wgpu::PowerPreference,
) -> anyhow::Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue)> {
    if let Some(name) = crate::mugetsu::hardware_at_start().gpu.as_deref() {
        let found = futures::executor::block_on(instance.enumerate_adapters(backend))
            .into_iter()
            .find(|adapter| adapter.get_info().name == name && adapter.is_surface_supported(surface));
        match found {
            Some(adapter) => match futures::executor::block_on(
                ruffle_render_wgpu::backend::request_device(&adapter),
            ) {
                Ok((device, queue)) => {
                    tracing::info!(target: "ruffle_aqw_perf", "using the saved GPU {name}");
                    return Ok((adapter, device, queue));
                }
                Err(error) => tracing::warn!(
                    target: "ruffle_aqw_perf",
                    "the saved GPU {name} could not be started ({error}); using Auto"
                ),
            },
            None => tracing::warn!(
                target: "ruffle_aqw_perf",
                "the saved GPU {name} is not on this computer with {}; using Auto",
                format_list(&get_backend_names(backend), "or")
            ),
        }
    }
    futures::executor::block_on(request_adapter_and_device(backend, instance, Some(surface), power))
        .map_err(|e| anyhow!(e.to_string()))
}

/// Every adapter `backend` has, for Options > Performance's GPU choice.
fn gpu_list(instance: &wgpu::Instance, backend: wgpu::Backends) -> Vec<grimlite_egui::perf::GpuInfo> {
    futures::executor::block_on(instance.enumerate_adapters(backend))
        .into_iter()
        .map(|adapter| {
            let info = adapter.get_info();
            grimlite_egui::perf::GpuInfo {
                kind: gpu_kind(info.device_type),
                backend: info.backend.to_str().to_owned(),
                name: info.name,
            }
        })
        .collect()
}

fn gpu_kind(kind: wgpu::DeviceType) -> grimlite_egui::perf::GpuKind {
    use grimlite_egui::perf::GpuKind;
    match kind {
        wgpu::DeviceType::DiscreteGpu => GpuKind::Discrete,
        wgpu::DeviceType::IntegratedGpu => GpuKind::Integrated,
        wgpu::DeviceType::VirtualGpu => GpuKind::Virtual,
        wgpu::DeviceType::Cpu => GpuKind::Software,
        wgpu::DeviceType::Other => GpuKind::Other,
    }
}

fn select_wgpu_backend(
    preferred_backends: wgpu::Backends,
    window: &Arc<Window>,
) -> anyhow::Result<(wgpu::Instance, wgpu::Backends)> {
    for backend in preferred_backends.iter() {
        if let Some(instance) = try_wgpu_backend(backend, window.clone()) {
            tracing::info!(
                "Using preferred backend {}",
                format_list(&get_backend_names(backend), "and")
            );
            return Ok((instance, backend));
        }
    }

    tracing::warn!(
        "Preferred backend(s) of {} not available; falling back to any",
        format_list(&get_backend_names(preferred_backends), "or")
    );

    // AQW build: try the native APIs before OpenGL (plain bit order tried GL before DX12,
    // and wgpu's GL backend is much slower on Windows). Vulkan too: it is what DirectX 12,
    // the default on Windows, falls back to.
    let remaining = wgpu::Backends::all() - preferred_backends;
    let native = [
        wgpu::Backends::DX12,
        wgpu::Backends::VULKAN,
        wgpu::Backends::METAL,
        wgpu::Backends::GL,
    ];
    let rest = native
        .iter()
        .fold(remaining, |rest, backend| rest - *backend);
    let ordered = native
        .into_iter()
        .filter(|b| remaining.contains(*b))
        .chain(rest.iter());
    for backend in ordered {
        if let Some(instance) = try_wgpu_backend(backend, window.clone()) {
            tracing::info!(
                "Using fallback backend {}",
                format_list(&get_backend_names(backend), "and")
            );
            return Ok((instance, backend));
        }
    }

    Err(anyhow!(
        "No compatible graphics backends of any kind were available"
    ))
}

fn try_wgpu_backend(backend: wgpu::Backends, window: Arc<Window>) -> Option<wgpu::Instance> {
    let instance = create_wgpu_instance(
        backend,
        wgpu::BackendOptions::default(),
        Some(Box::new(window)),
    );
    if futures::executor::block_on(instance.enumerate_adapters(backend)).is_empty() {
        None
    } else {
        Some(instance)
    }
}

/// The format of the window's surface on `adapter`.
fn window_format(surface: &wgpu::Surface<'_>, adapter: &wgpu::Adapter) -> wgpu::TextureFormat {
    let preferred_formats = [
        // by egui
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ];
    let supported_formats = surface.get_capabilities(adapter).formats;
    preferred_formats
        .iter()
        .find(|format| supported_formats.contains(format))
        .or_else(|| supported_formats.first())
        .copied()
        .expect("At least one format should be supported")
}

fn new_egui_renderer(device: &wgpu::Device, format: wgpu::TextureFormat) -> egui_wgpu::Renderer {
    egui_wgpu::Renderer::new(
        device,
        format,
        egui_wgpu::RendererOptions {
            msaa_samples: 1,
            depth_stencil_format: None,
            dithering: false,
            predictable_texture_filtering: false,
        },
    )
}

/// BeastQuest: configures the window's surface for a device that replaces a lost one. A frame
/// that was asked for on the lost device and never shown is refused once and forgotten by
/// that, so a second try goes through.
fn configure_on_new_device(slot: &SurfaceSlot, device: &wgpu::Device) -> anyhow::Result<()> {
    // AQW build: (with the render thread: nothing submits meanwhile.)
    let _gate = ruffle_render_wgpu::render_thread::reconfiguring();
    let configure = || {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        slot.surface.configure(device, &slot.config);
        futures::executor::block_on(scope.pop())
    };
    let Some(first) = configure() else {
        return Ok(());
    };
    tracing::warn!("The window's surface was refused by the new graphics device: {first}");
    match configure() {
        None => Ok(()),
        Some(error) => Err(anyhow!("the window can't be drawn to: {error}")),
    }
}

/// BeastQuest: the pictures egui gave its renderer (the font atlas, icons), as they are now.
/// egui sends each only once, and afterwards only what changed in it, so a renderer on a new
/// graphics device gets them from here.
#[derive(Default)]
struct UiTextures(HashMap<egui::TextureId, egui::epaint::ImageDelta>);

impl UiTextures {
    fn apply(&mut self, delta: &egui::TexturesDelta) {
        for (id, changes) in &delta.set {
            for change in changes {
                let Some([left, top]) = change.pos else {
                    self.0.insert(*id, change.clone());
                    continue;
                };
                let Some(whole) = self.0.get_mut(id) else {
                    tracing::warn!("egui changed part of a picture it never sent: {id:?}");
                    continue;
                };
                whole.options = change.options;
                let egui::ImageData::Color(image) = &mut whole.image;
                let egui::ImageData::Color(part) = &change.image;
                let image = Arc::make_mut(image);
                let ([width, _], [part_width, _]) = (image.size, part.size);
                for (row, pixels) in part.pixels.chunks_exact(part_width.max(1)).enumerate() {
                    let at = (top + row) * width + left;
                    image.pixels[at..at + part_width].copy_from_slice(pixels);
                }
            }
        }
        for id in &delta.free {
            self.0.remove(id);
        }
    }

    fn upload(
        &self,
        renderer: &mut egui_wgpu::Renderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) {
        for (id, whole) in &self.0 {
            renderer.update_texture(device, queue, *id, whole);
        }
    }
}

// Load fallback fonts
/// AQW build: draws the window frame (the movie's picture, then the UI) into the surface and
/// presents it. From the present thread (after the movie's submit, which it ordered before
/// this) or the main thread (see `GuiController::render`).
fn present_frame(
    descriptors: &Descriptors,
    surface: &Mutex<SurfaceSlot>,
    egui_renderer: &Mutex<UiRenderer>,
    movie_view_renderer: &MovieViewRenderer,
    window: &Window,
    mut frame: GuiFrame,
    coalesce: Option<(&PresentBackpressure, u64)>,
    #[cfg(feature = "tracy_images")] tracy_frame_captures: crate::tracy::FrameCapturesHolder,
) {
    // BeastQuest: nothing can be drawn with a lost device; the app goes on with another one
    // (see `GuiController::recover_device`, which has the UI's textures of this frame too).
    if descriptors.loss.is_lost() {
        frame.textures_delta.clear();
        return;
    }
    // The UI's texture changes first (a font atlas, say): a frame that can't be drawn must not
    // lose them, or the menus would show missing or garbled text until egui remade them.
    let mut ui = lock(egui_renderer);
    let UiRenderer { renderer: egui_renderer, uploaded } = &mut *ui;
    // A capture-only draw can overwrite the buffers without presenting.
    if frame.capture.is_some() {
        *uploaded = Default::default();
    }
    for (id, image_deltas) in frame.textures_delta.set.drain() {
        for image_delta in &image_deltas {
            egui_renderer.update_texture(&descriptors.device, &descriptors.queue, id, image_delta);
        }
    }
    // BeastQuest: a frame of a window nobody sees (drawn for a screenshot): only the capture,
    // if one is still waiting, gets it, in a texture of its own. The surface is never asked for
    // a frame then, which would wait (up to a second, on this thread) or be refused.
    if frame.hidden {
        let format = lock(surface).config.format;
        capture_only(descriptors, egui_renderer, movie_view_renderer, &mut frame, format);
        free_textures(egui_renderer, &mut frame);
        return;
    }
    // If a newer frame is already queued on `PresentThread`, skip swapchain acquire/present
    // so superseded frames do not stall behind extra DXGI VSync intervals.
    if let Some((state, seq)) = coalesce
        && state.is_superseded(seq)
    {
        free_textures(egui_renderer, &mut frame);
        return;
    }
    let mut slot = lock(surface);
    // Laid out for another size: the window was resized after this frame was queued (the
    // resize reconfigured the surface under this lock). Skip it; the next frame is laid out
    // for the new size. Drawn, its menu would fall outside the surface (a wgpu validation
    // error: "Scissor Rect ... is not contained in the render target", fatal).
    if frame.screen_descriptor.size_in_pixels != [slot.config.width, slot.config.height] {
        capture_only(descriptors, egui_renderer, movie_view_renderer, &mut frame, slot.config.format);
        free_textures(egui_renderer, &mut frame);
        return;
    }
    let surface_texture = match slot.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(surface_texture) => surface_texture,
        wgpu::CurrentSurfaceTexture::Suboptimal(surface_texture) => {
            // The acquired texture is still usable - no reason to waste
            // this frame. The surface should ideally be reconfigured
            // before the next acquire; usually a resize event arrives and
            // does that, but not always (e.g. on a display transform
            // change) - we accept staying suboptimal in that case for now.
            surface_texture
        }
        state @ (wgpu::CurrentSurfaceTexture::Lost | wgpu::CurrentSurfaceTexture::Outdated) => {
            // Reconfigure the surface if lost or outdated.
            // Some sources suggest ignoring `Outdated` and waiting for the next frame,
            // but I suspect this advice is related explicitly to resizing,
            // because the future resize event will reconfigure the surface.
            // However, resizing is not the only possible reason for the surface
            // to become outdated (resolution / refresh rate change, some internal
            // platform-specific reasons, wgpu bugs?).
            // Testing on Vulkan shows that reconfiguring the surface works in that case.
            tracing::warn!("Surface became unavailable: {:?}, reconfiguring", state);
            let SurfaceSlot { surface, config } = &mut *slot;
            // AQW build: (with the render thread: nothing submits meanwhile.)
            let _gate = ruffle_render_wgpu::render_thread::reconfiguring();
            surface.configure(&descriptors.device, config);
            let format = config.format;
            capture_only(descriptors, egui_renderer, movie_view_renderer, &mut frame, format);
            free_textures(egui_renderer, &mut frame);
            return;
        }
        wgpu::CurrentSurfaceTexture::Timeout => {
            // Acquiring the frame took too long (a full second, as of wgpu 29).
            // The best thing we can do is skip a frame and wait.
            tracing::warn!("Surface acquisition timed out, skipping a frame");
            capture_only(descriptors, egui_renderer, movie_view_renderer, &mut frame, slot.config.format);
            free_textures(egui_renderer, &mut frame);
            return;
        }
        wgpu::CurrentSurfaceTexture::Occluded => {
            // The window is occluded (e.g. minimized or fully covered by
            // another window), so there is no point in drawing anything.
            // We normally don't even get here, as `WindowEvent::Occluded`
            // makes us skip rendering entirely - but the two can race, and
            // not every platform reports occlusion through winit.
            // Unlike `Timeout`, this returns immediately, so it would repeat
            // at the movie's frame rate: keep it quiet, it's not an error.
            tracing::trace!("Surface is occluded, skipping a frame");
            capture_only(descriptors, egui_renderer, movie_view_renderer, &mut frame, slot.config.format);
            free_textures(egui_renderer, &mut frame);
            return;
        }
        // (BeastQuest: the device was lost just now.)
        wgpu::CurrentSurfaceTexture::Validation if descriptors.loss.is_lost() => {
            free_textures(egui_renderer, &mut frame);
            return;
        }
        wgpu::CurrentSurfaceTexture::Validation => {
            // Generic error, not much we can do.
            panic!("wgpu: Acquiring a texture failed with a validation error");
        }
    };

    let mut encoder = descriptors
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("egui encoder"),
        });

    // A queued pass can be superseded or occluded before it reaches this point.
    let mut command_buffers = if uploaded.as_ptr() == Arc::as_ptr(&frame.primitives) {
        Vec::new()
    } else {
        let uploads = egui_renderer.update_buffers(
            &descriptors.device,
            &descriptors.queue,
            &mut encoder,
            &frame.primitives,
            &frame.screen_descriptor,
        );
        *uploaded = Arc::downgrade(&frame.primitives);
        uploads
    };

    {
        let surface_view = surface_texture.texture.create_view(&Default::default());

        let mut render_pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &surface_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                label: Some("egui_render"),
                ..Default::default()
            })
            .forget_lifetime();

        if let Some(movie) = &frame.movie {
            crate::gui::movie::blit(movie_view_renderer, movie, &mut render_pass);
        }

        egui_renderer.render(
            &mut render_pass,
            &frame.primitives,
            &frame.screen_descriptor,
        );

        #[cfg(feature = "tracy_images")]
        {
            drop(render_pass);
            tracy_frame_captures.capture_frame(&descriptors.device, &mut encoder);
        }
    }

    // BeastQuest: a screenshot asked for this frame: drawn again into a texture of its own and
    // copied out, read back by the thread that asked (see `crate::screenshot`).
    let (width, height) = (slot.config.width, slot.config.height);
    let capture = frame.capture.take().map(|pending| {
        let recorded = crate::screenshot::record(
            &descriptors.device,
            &mut encoder,
            slot.config.format,
            width,
            height,
            |pass| {
                if let Some(movie) = &frame.movie {
                    crate::gui::movie::blit(movie_view_renderer, movie, pass);
                }
                egui_renderer.render(pass, &frame.primitives, &frame.screen_descriptor);
            },
        );
        (pending, recorded)
    });

    command_buffers.push(encoder.finish());
    let submitted = descriptors.queue.submit(command_buffers);
    if let Some((pending, recorded)) = capture {
        pending.answer(recorded.map(|(buffer, padded_bytes_per_row, bgra)| {
            crate::screenshot::Captured {
                device: descriptors.device.clone(),
                buffer,
                index: submitted,
                width,
                height,
                padded_bytes_per_row,
                bgra,
            }
        }));
    }

    // Free textures only after submitting the command buffer that may still
    // reference them.  Destroying a texture before its usage is submitted
    // causes a wgpu validation panic.
    free_textures(egui_renderer, &mut frame);
    drop(ui);

    window.pre_present_notify();
    descriptors.queue.present(surface_texture);
    crate::mugetsu::frame_presented();
    #[cfg(feature = "tracy")]
    tracing_tracy::client::frame_mark();
    #[cfg(feature = "tracy_images")]
    tracy_frame_captures.finish_frame();
}

/// BeastQuest: the capture waiting on `frame`, if any, taken without the surface: the frame is
/// drawn only into the capture's own texture (see `crate::screenshot::capture_offscreen`).
fn capture_only(
    descriptors: &Descriptors,
    egui_renderer: &mut egui_wgpu::Renderer,
    movie_view_renderer: &MovieViewRenderer,
    frame: &mut GuiFrame,
    format: wgpu::TextureFormat,
) {
    let Some(pending) = frame.capture.take() else {
        return;
    };
    let mut encoder = descriptors
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("screenshot encoder"),
        });
    let uploads = egui_renderer.update_buffers(
        &descriptors.device,
        &descriptors.queue,
        &mut encoder,
        &frame.primitives,
        &frame.screen_descriptor,
    );
    let [width, height] = frame.screen_descriptor.size_in_pixels;
    let egui_renderer = &*egui_renderer;
    let result = crate::screenshot::capture_offscreen(
        &descriptors.device,
        &descriptors.queue,
        encoder,
        uploads,
        format,
        width,
        height,
        |pass| {
            if let Some(movie) = &frame.movie {
                crate::gui::movie::blit(movie_view_renderer, movie, pass);
            }
            egui_renderer.render(pass, &frame.primitives, &frame.screen_descriptor);
        },
    );
    pending.answer(result);
}

/// Frees the UI textures `frame` no longer uses.
fn free_textures(egui_renderer: &mut egui_wgpu::Renderer, frame: &mut GuiFrame) {
    for id in frame.textures_delta.free.drain() {
        egui_renderer.free_texture(&id);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_system_fonts(
    font_database: &Database,
    locale: unic_langid::LanguageIdentifier,
) -> egui::FontDefinitions {
    let mut fd: FontDefinitions = egui::FontDefinitions::default();

    let lang = locale.language.as_str();
    let is_ja = lang == "ja";
    let is_ko = lang == "ko";
    let is_zh = lang == "zh";
    let is_sc = is_zh && locale.to_string().as_str() == "zh-CN";
    let is_tc = is_zh && !is_sc;

    let mut queries: PrioritizedQueries = Vec::new();

    // The main font
    queries.push((1, vec![Family::SansSerif]));

    // Pan-CJK fonts
    queries.push((
        2,
        vec![
            Family::Name("Noto Sans CJK"),     // Open font
            Family::Name("Source Han Sans"),   // Open font, same as Noto Sans CJK
            Family::Name("WenQuanYi Zen Hei"), // Open font
            Family::Name("Arial Unicode MS"),  // MacOS
        ],
    ));

    // Korean
    queries.push((
        3 + if is_ko { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK KR"), // Open font
            Family::Name("Malgun Gothic"),    // Windows
        ],
    ));

    // Japanese
    queries.push((
        3 + if is_ja { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK JP"), // Open font
            Family::Name("MS UI Gothic"),     // Windows
        ],
    ));

    // Chinese Simplified
    queries.push((
        3 + if is_sc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK SC"), // Open font
            Family::Name("Microsoft YaHei"),  // Windows
        ],
    ));

    // Chinese Traditional
    queries.push((
        3 + if is_tc { 0 } else { 1 },
        vec![
            Family::Name("Noto Sans CJK TC"),   // Open font
            Family::Name("Microsoft JhengHei"), // Windows
        ],
    ));

    // Hebrew
    queries.push((
        4,
        vec![
            Family::Name("Noto Sans Hebrew"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Arabic
    queries.push((
        5,
        vec![
            Family::Name("Noto Sans Arabic"), // Open font
            Family::Name("Tahoma"),           // Windows
        ],
    ));

    // Thai
    queries.push((
        6,
        vec![
            Family::Name("Noto Sans Thai"), // Open font
            Family::Name("Tahoma"),         // Windows
        ],
    ));

    register_family(
        font_database,
        &mut fd,
        egui::FontFamily::Proportional,
        queries,
    );

    fd
}

type FamilyQuery<'a> = Vec<Family<'a>>;
type PrioritizedQueries<'a> = Vec<(usize, FamilyQuery<'a>)>;

fn register_family(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    mut queries: PrioritizedQueries<'_>,
) {
    queries.sort_by_key(|(priority, _)| *priority);
    for (_, query) in queries {
        register_family_font(font_database, fd, family.clone(), &query);
    }
}

fn register_family_font(
    font_database: &Database,
    fd: &mut FontDefinitions,
    family: egui::FontFamily,
    query: &FamilyQuery<'_>,
) {
    let (name, fontdata) = match load_system_font(font_database, query) {
        Ok((name, fontdata)) => (name, fontdata),
        Err(e) => {
            tracing::warn!("Failed to register {query:?} as {family}: {e}");
            return;
        }
    };

    tracing::debug!("Registering font {name} as {family}");

    fd.font_data.insert(name.clone(), fontdata.into());
    fd.families.entry(family).or_default().push(name);
}

fn load_system_font(
    font_database: &Database,
    families: &Vec<Family<'_>>,
) -> anyhow::Result<(String, FontData)> {
    let system_unicode_fonts = Query {
        families,
        ..Query::default()
    };

    let id = font_database
        .query(&system_unicode_fonts)
        .ok_or(anyhow!("no unicode fonts found!"))?;
    let (name, src, index) = font_database
        .face(id)
        .map(|f| (f.post_script_name.clone(), f.source.clone(), f.index))
        .expect("id not found in font database");

    let mut fontdata = match src {
        Source::File(path) | Source::SharedFile(path, _) => {
            let data = mmap_system_font(&path)?;

            // egui accepts only static data, so we have to leak mmapped fonts.
            // This is acceptable, as we're doing it only once.
            let data = Box::leak(Box::new(data));

            egui::FontData::from_static(data)
        }
        Source::Binary(bin) => {
            let data = bin.as_ref().as_ref().to_vec();
            egui::FontData::from_owned(data)
        }
    };
    fontdata.index = index;

    Ok((name, fontdata))
}

fn mmap_system_font(path: &Path) -> anyhow::Result<memmap2::Mmap> {
    let file = File::open(path).map_err(|e| anyhow!("Couldn't open font file at {path:?}: {e}"))?;

    // SAFETY: We have to assume that the font file won't change.
    // This assumption is realistic, as we're using system fonts only.
    let mmap = unsafe { memmap2::Mmap::map(&file) };

    let mmap = mmap.map_err(|e| anyhow!("Failed to mmap font file at {path:?}: {e}"))?;
    Ok(mmap)
}

/// AQW build: Vulkan was asked for (Mugetsu always does) but this PC doesn't have it, so Ruffle
/// fell back to another API. Says so in the window title, and once in the game window (a
/// marker file in the config directory remembers it was shown). DirectX 12 runs about as well
/// as Vulkan since Mugetsu 1.1; OpenGL is much slower.
fn aqw_warn_vulkan_fallback(
    preferences: &GlobalPreferences,
    backend: wgpu::Backend,
    window: &Window,
    events: &EventLoopProxy<RuffleEvent>,
) {
    let (name, slower) = match backend {
        wgpu::Backend::Dx12 => ("DirectX 12", false),
        wgpu::Backend::Gl => ("OpenGL", true),
        other => (other.to_str(), true),
    };
    tracing::warn!("Vulkan is not available; using {name}");
    crate::mugetsu::add_title_note(if slower {
        format!("{name}, slower: Vulkan not available")
    } else {
        format!("{name}: Vulkan not available")
    });
    window.set_title(&crate::window_title());

    let marker = preferences.cli.config.join("mugetsu-vulkan-warning-shown");
    if marker.exists() {
        return;
    }
    let _ = std::fs::create_dir_all(&preferences.cli.config);
    let _ = std::fs::write(&marker, name);
    // Shown in the game window once it's up (see `gui::prompt`); the game keeps loading.
    let _ = events.send_event(RuffleEvent::ClientNotice(
        crate::mugetsu::Notice::VulkanUnavailable { name, slower },
    ));
}

/// AQW build: draws the FPS counter (a small badge in the top-left corner of the game); returns
/// how many shapes it added.
fn fps_counter(ctx: &egui::Context, origin_px: (f64, f64)) -> usize {
    use egui::{Color32, CornerRadius, FontId, Id, LayerId, Order, Rect, pos2, vec2};
    let fps = f32::from_bits(crate::mugetsu::SHOWN_FPS.load(std::sync::atomic::Ordering::Relaxed));
    let text = format!("{fps:.0} FPS");
    let ppp = ctx.pixels_per_point();
    let origin = pos2(
        origin_px.0 as f32 / ppp + 8.0,
        origin_px.1 as f32 / ppp + 8.0,
    );
    let painter = ctx.layer_painter(LayerId::new(Order::Background, Id::new("grimlite_fps")));
    let galley = painter.layout_no_wrap(
        text,
        FontId::monospace(12.0),
        Color32::from_rgb(232, 234, 242),
    );
    let badge = Rect::from_min_size(origin, galley.size() + vec2(22.0, 8.0));
    let dot = if fps >= 50.0 {
        Color32::from_rgb(124, 220, 140)
    } else if fps >= 24.0 {
        Color32::from_rgb(232, 210, 120)
    } else {
        Color32::from_rgb(240, 120, 110)
    };
    painter.rect_filled(
        badge,
        CornerRadius::same(7),
        Color32::from_rgba_premultiplied(14, 16, 22, 200),
    );
    painter.circle_filled(pos2(badge.left() + 9.0, badge.center().y), 3.0, dot);
    painter.galley(
        badge.left_top() + vec2(16.0, 4.0),
        galley,
        Color32::from_rgb(232, 234, 242),
    );
    3
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The hardware view is taken once a CPU adapter's defaults are in, for the renderer the
    /// player is built with (`use_software_renderer`, the same call `ActivePlayer::new` makes):
    /// taken before, a CPU adapter's run read as wgpu with its render thread on.
    #[test]
    fn the_hardware_view_follows_the_renderer_the_player_builds() {
        let src = include_str!("controller.rs");
        let code = src.split("#[cfg(test)]").next().unwrap_or(src);
        let defaults = code.find("apply_software_adapter_defaults(").expect("software defaults");
        let view = code.find("mugetsu::hardware_view(").expect("hardware view");
        assert!(defaults < view, "the view is taken before the software adapter defaults");
        let call = &code[view..view + code[view..].find(");").expect("end of call")];
        assert!(call.contains("use_software_renderer()"), "{call}");
        let player = include_str!("../player.rs");
        assert!(player.contains("if crate::mugetsu::use_software_renderer() {"));
    }

    fn chrome() -> ChromeState {
        ChromeState {
            size: PhysicalSize::new(1000, 600),
            scale: 1.0,
            movie: MovieRect { x: 40.0, y: 50.0, width: 960.0, height: 550.0 },
            fullscreen: false,
            tab: 1,
            tabs: 2,
            cursor: None,
            fps: false,
            navigation: None,
            run: None,
        }
    }

    #[test]
    fn idle_chrome_reuses_meshes_without_replaying_texture_changes_until_due() {
        let idle = UiActivity::default();
        let meshes = Arc::new(Vec::new());
        let cache = Some((chrome(), meshes.clone()));
        let age = Duration::from_millis(124);
        assert!(idle.reuse(None, &chrome(), age, Duration::MAX).is_none());
        let (same, delta) = idle.reuse(cache.as_ref(), &chrome(), age, Duration::MAX).unwrap();
        assert!(Arc::ptr_eq(&same, &meshes));
        assert!(delta.is_empty());
        assert!(idle.reuse(cache.as_ref(), &chrome(), age, age).is_none());
        assert!(idle.reuse(cache.as_ref(), &chrome(), Duration::from_millis(125), Duration::MAX).is_none());
    }

    #[test]
    fn every_kind_of_activity_forces_a_pass() {
        let cache = Some((chrome(), Arc::new(Vec::new())));
        for (name, activity) in [
            ("input", UiActivity { input: true, ..Default::default() }),
            ("hotkey", UiActivity { hotkey: true, ..Default::default() }),
            ("window", UiActivity { window: true, ..Default::default() }),
            ("popup", UiActivity { popup: true, ..Default::default() }),
            ("prompt", UiActivity { prompt: true, ..Default::default() }),
            ("tool", UiActivity { tool: true, ..Default::default() }),
            ("screenshot", UiActivity { screenshot: true, ..Default::default() }),
            ("control", UiActivity { control: true, ..Default::default() }),
            ("script", UiActivity { script: true, ..Default::default() }),
        ] {
            assert!(activity.reuse(cache.as_ref(), &chrome(), Duration::ZERO, Duration::MAX).is_none(), "{name}");
        }
    }

    #[test]
    fn geometry_tab_cursor_navigation_and_run_changes_force_a_pass() {
        let idle = UiActivity::default();
        let cache = Some((chrome(), Arc::new(Vec::new())));
        let mut moved = chrome();
        moved.movie.x += 1.0;
        for state in [
            moved,
            ChromeState { size: PhysicalSize::new(999, 600), ..chrome() },
            ChromeState { scale: 2.0, ..chrome() },
            ChromeState { fullscreen: true, ..chrome() },
            ChromeState { tab: 2, ..chrome() },
            ChromeState { tabs: 3, ..chrome() },
            ChromeState { cursor: Some(egui::CursorIcon::Grab), ..chrome() },
            ChromeState { fps: true, ..chrome() },
            ChromeState { navigation: Some((true, "town".into(), "A".into(), "Left".into())), ..chrome() },
            ChromeState { run: Some("new".into()), ..chrome() },
        ] {
            assert!(idle.reuse(cache.as_ref(), &state, Duration::ZERO, Duration::MAX).is_none());
        }
    }

    #[test]
    fn a_dialog_keeps_the_pass_live_but_a_static_toolbar_does_not() {
        let ctx = Context::default();
        for show in [false, true, true, false] {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::Panel::top("toolbar").show(ui, |ui| ui.label("Menu"));
                if show {
                    egui::Window::new("Dialog").show(ui.ctx(), |ui| ui.label("Open"));
                }
            });
            out.textures_delta.clear();
            assert_eq!(window_visible(&ctx), show);
        }
    }

    #[test]
    fn backpressure_coalesces_superseded_frames_and_wakes_deferred_redraw() {
        let state = PresentBackpressure::default();
        assert!(!state.is_busy());

        let seq1 = state.begin_frame();
        assert!(state.is_busy());
        assert!(!state.is_superseded(seq1));

        // Deferring while busy does not trigger an immediate wakeup.
        assert!(!state.defer_redraw());

        // Queueing a newer frame supersedes seq1 and clears the prior deferred flag.
        let seq2 = state.begin_frame();
        assert!(state.is_superseded(seq1));
        assert!(!state.is_superseded(seq2));

        // Defer again while two frames are in flight.
        assert!(!state.defer_redraw());
        // Finishing the superseded frame does not wake yet because seq2 is still in flight.
        assert!(!state.finish_frame());
        assert!(state.is_busy());

        // Finishing the last in-flight frame wakes the deferred GUI redraw exactly once.
        assert!(state.finish_frame());
        assert!(!state.is_busy());

        // Deferring while idle triggers an immediate redraw wakeup.
        assert!(state.defer_redraw());
    }
}

/// The game's place in a window `size` pixels big at `scale` pixels per point, with the shell
/// taking `chrome` (in points). Whole pixels, so the picture stays sharp; never empty.
fn movie_rect_for(chrome: ChromeInsets, size: PhysicalSize<u32>, scale: f64) -> MovieRect {
    let x = (f64::from(chrome.left) * scale).round();
    let y = (f64::from(chrome.top) * scale).round();
    let right = (f64::from(chrome.right) * scale).round();
    MovieRect {
        x,
        y,
        width: (f64::from(size.width) - x - right).max(1.0),
        height: (f64::from(size.height) - y).max(1.0),
    }
}

/// BeastQuest: what the window needs after its graphics device was lost (see
/// `GuiController::recover_device`), without a window.
#[cfg(all(test, target_os = "macos"))]
mod device_loss_tests {
    use super::*;

    fn gpu(surface: Option<&wgpu::Surface<'static>>, instance: &wgpu::Instance) -> Descriptors {
        let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
            wgpu::Backends::METAL,
            instance,
            surface,
            wgpu::PowerPreference::HighPerformance,
        ))
        .expect("every Mac has a Metal adapter");
        Descriptors::new(instance.clone(), adapter, device, queue)
    }

    fn instance() -> wgpu::Instance {
        create_wgpu_instance(wgpu::Backends::METAL, Default::default(), None)
    }

    fn lose(gpu: &Descriptors) {
        gpu.device.destroy();
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        assert!(gpu.loss.is_lost());
    }

    const SIZE: [u32; 2] = [420, 160];

    fn ui_picture(
        gpu: &Descriptors,
        renderer: &mut egui_wgpu::Renderer,
        primitives: &[egui::ClippedPrimitive],
    ) -> Vec<u8> {
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: SIZE,
            pixels_per_point: 1.0,
        };
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let buffers =
            renderer.update_buffers(&gpu.device, &gpu.queue, &mut encoder, primitives, &screen);
        let captured = crate::screenshot::capture_offscreen(
            &gpu.device,
            &gpu.queue,
            encoder,
            buffers,
            wgpu::TextureFormat::Bgra8Unorm,
            SIZE[0],
            SIZE[1],
            |pass| renderer.render(pass, primitives, &screen),
        )
        .expect("recorded");
        crate::screenshot::to_png(captured, Instant::now() + Duration::from_secs(10))
            .expect("read back")
    }

    /// The font atlas grows in patches as new letters show up, and an icon is sent once: a
    /// renderer on a new device draws both as the old one did.
    #[test]
    fn the_ui_looks_the_same_with_a_renderer_on_a_new_device() {
        let instance = instance();
        let mut gpu_now = gpu(None, &instance);
        let mut renderer = new_egui_renderer(&gpu_now.device, wgpu::TextureFormat::Bgra8Unorm);
        let ctx = Context::default();
        let icon = ctx.load_texture(
            "icon",
            egui::ColorImage::filled([8, 8], egui::Color32::from_rgb(200, 40, 90)),
            Default::default(),
        );
        let mut textures = UiTextures::default();
        let (mut patches, mut pictures) = (0, Vec::new());
        for text in ["abc", "abc def GHI", "The quick brown fox 0123456789 #&"] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(SIZE[0] as f32, SIZE[1] as f32),
                )),
                ..Default::default()
            };
            let output = ctx.run_ui(input, |ui| {
                ui.heading(text);
                ui.label(text);
                ui.image(&icon);
            });
            let primitives = ctx.tessellate(output.shapes, output.pixels_per_point);
            let mut delta = output.textures_delta;
            textures.apply(&delta);
            for (id, changes) in &delta.set {
                for change in changes {
                    patches += usize::from(change.pos.is_some());
                    renderer.update_texture(&gpu_now.device, &gpu_now.queue, *id, change);
                }
            }
            delta.clear();
            pictures.push((ui_picture(&gpu_now, &mut renderer, &primitives), primitives));
        }
        assert!(patches > 0, "the font atlas was patched");
        let (before, primitives) = pictures.pop().expect("drawn");
        assert_ne!(before, pictures[0].0);
        for _ in 0..2 {
            lose(&gpu_now);
            gpu_now = gpu(None, &instance);
            renderer = new_egui_renderer(&gpu_now.device, wgpu::TextureFormat::Bgra8Unorm);
            textures.upload(&mut renderer, &gpu_now.device, &gpu_now.queue);
            assert!(ui_picture(&gpu_now, &mut renderer, &primitives) == before);
        }
    }

    /// The window's surface goes on with a new device, also when a frame of it was asked for on
    /// the lost one and never shown.
    #[test]
    fn a_surface_goes_on_with_a_new_device() {
        let instance = instance();
        // SAFETY: `new` of a `CAMetalLayer`, which is kept (never released) in this test.
        let layer: *mut objc2::runtime::AnyObject =
            unsafe { objc2::msg_send![objc2::class!(CAMetalLayer), new] };
        // SAFETY: the pointer is a live `CAMetalLayer`.
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                layer.cast(),
            ))
        }
        .expect("a surface");
        let mut gpu_now = gpu(Some(&surface), &instance);
        let config = surface
            .get_default_config(&gpu_now.adapter, 64, 48)
            .expect("supported");
        let slot = SurfaceSlot { surface, config };
        slot.surface.configure(&gpu_now.device, &slot.config);
        for keep_a_frame in [false, true, true] {
            let frame = slot.surface.get_current_texture();
            assert!(matches!(frame, wgpu::CurrentSurfaceTexture::Success(_)), "{frame:?}");
            if !keep_a_frame {
                drop(frame);
                lose(&gpu_now);
            } else {
                lose(&gpu_now);
                drop(frame);
            }
            let next = gpu(Some(&slot.surface), &instance);
            assert_eq!(
                window_format(&slot.surface, &next.adapter),
                window_format(&slot.surface, &gpu_now.adapter)
            );
            configure_on_new_device(&slot, &next.device).expect("configured");
            gpu_now = next;
        }
        assert!(!gpu_now.loss.is_lost());
    }
}
