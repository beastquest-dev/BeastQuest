use crate::backends::{
    DataFolder, DesktopExternalInterfaceProvider, DesktopFSCommandProvider, DesktopNavigatorInterface,
    DesktopUiBackend, PathAllowList,
};
use crate::cli::FilesystemAccessMode;
use crate::cli::GameModePreference;
use crate::custom_event::RuffleEvent;
use crate::gui::{FilePicker, MovieView, MovieViewSoftwareTarget};
use crate::preferences::GlobalPreferences;
use crate::{CALLSTACK, RENDER_INFO, SWF_INFO};
use anyhow::anyhow;
use ruffle_core::backend::navigator::{OwnedFuture, SocketMode};
use ruffle_core::config::Letterbox;
use ruffle_core::font::DefaultFont;
use ruffle_core::{LoadBehavior, Player, PlayerBuilder, PlayerEvent};
use ruffle_frontend_utils::backends::audio::CpalAudioBackend;
use ruffle_frontend_utils::backends::navigator::{
    ExternalNavigatorBackend, FutureSpawner, NavigatorInterface,
};
use ruffle_frontend_utils::bundle::source::BundleSourceError;
use ruffle_frontend_utils::bundle::{Bundle, BundleError};
use ruffle_frontend_utils::content::{ContentDescriptor, PlayingContent};
use ruffle_frontend_utils::player_options::PlayerOptions;
use ruffle_frontend_utils::recents::Recent;
use ruffle_render::backend::RenderBackend;
use ruffle_render::quality::StageQuality;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::clap::PowerPreference;
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::target::RenderTarget as _;
use std::borrow::Cow;
use std::cell::Cell;
use std::collections::HashSet;
use std::fmt::Debug;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use grimlite_frontend::gpu::TabPlayerGuard;
use url::Url;
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

/// Options used when creating a Player (& passed through to a PlayerBuilder).
/// These may be primed by command line arguments.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub player: PlayerOptions,
    pub proxy: Option<Url>,
    pub socket_allowed: HashSet<String>,
    pub tcp_connections: Option<SocketMode>,
    pub fullscreen: bool,
    pub save_directory: PathBuf,
    pub cache_directory: PathBuf,
    pub filesystem_access_mode: FilesystemAccessMode,
    pub avm2_early_binding_enabled: bool,
    pub avm2_dse_enabled: bool,
}

impl From<&GlobalPreferences> for LaunchOptions {
    fn from(value: &GlobalPreferences) -> Self {
        Self {
            player: PlayerOptions {
                parameters: value.cli.parameters().collect(),
                max_execution_duration: value.cli.max_execution_duration,
                base: value.cli.base.clone(),
                quality: value.cli.quality,
                align: value.cli.align,
                force_align: if value.cli.force_align {
                    Some(true)
                } else {
                    None
                },
                scale: value.cli.scale,
                force_scale: if value.cli.force_scale {
                    Some(true)
                } else {
                    None
                },
                upgrade_to_https: if value.cli.upgrade_to_https {
                    Some(true)
                } else {
                    None
                },
                load_behavior: value.cli.load_behavior,
                letterbox: value.cli.letterbox,
                spoof_url: value.cli.spoof_url.clone(),
                referer: value.cli.referer.clone(),
                cookie: value.cli.cookie.clone(),
                player_version: value.cli.player_version,
                player_runtime: value.cli.player_runtime,
                frame_rate: value.cli.frame_rate,
                dummy_external_interface: if value.cli.dummy_external_interface {
                    Some(true)
                } else {
                    None
                },
            },
            // BeastQuest: through the proxy gate whenever a proxy is set or required.
            proxy: grimlite_bot::privacy::launch_proxy(value.cli.proxy.clone()),
            fullscreen: value.cli.fullscreen,
            save_directory: value.cli.save_directory.clone(),
            cache_directory: value.cli.cache_directory.clone(),
            filesystem_access_mode: value.cli.filesystem_access_mode,
            socket_allowed: HashSet::from_iter(value.cli.socket_allow.iter().cloned()),
            tcp_connections: value.cli.tcp_connections,
            avm2_early_binding_enabled: !value.cli.disable_avm2_early_binding,
            avm2_dse_enabled: !value.cli.disable_avm2_dse,
        }
    }
}

/// Represents a current Player and any associated state with that player,
/// which may be lost when this Player is closed (dropped)
struct ActivePlayer {
    id: PlayerId,
    player: Arc<Mutex<Player>>,

    #[cfg(target_os = "linux")]
    _gamemode_session: crate::dbus::GameModeSession,
}

impl ActivePlayer {
    #[expect(clippy::too_many_arguments)]
    pub fn new(
        tab_id: u64,
        bot: Arc<grimlite_bot::Bot>,
        opt: &LaunchOptions,
        event_loop: EventLoopProxy<RuffleEvent>,
        content_descriptor: &ContentDescriptor,
        window: Arc<Window>,
        descriptors: Arc<Descriptors>,
        movie_view: MovieView,
        font_database: Rc<fontdb::Database>,
        preferences: GlobalPreferences,
        file_picker: FilePicker,
    ) -> Self {
        let player_id = PlayerId::new();
        crate::app::startup_mark("creating the player");
        let mut builder = PlayerBuilder::new();

        match CpalAudioBackend::new(preferences.output_device_name().as_deref()) {
            Ok(audio) => {
                builder = builder.with_audio(audio);
            }
            Err(e) => {
                tracing::error!("Unable to create audio device: {}", e);
            }
        };
        crate::app::startup_mark("audio output open");

        let data_folder = DataFolder::of_this_app();
        let is_host_movie = data_folder.is_host_movie(content_descriptor);
        let mut content = PlayingContent::DirectFile(content_descriptor.clone());
        if content_descriptor.url.scheme() == "file"
            && let Ok(path) = content_descriptor.url.to_file_path()
            && data_folder.allows_bundle(&path)
        {
            match Bundle::from_path(&path) {
                Ok(bundle) => {
                    if bundle.warnings().is_empty() {
                        tracing::info!("Opening bundle at {}", grimlite_bot::home_path::display_path(&path));
                    } else {
                        // TODO: Show warnings to user (toast?)
                        tracing::warn!("Opening bundle at {} with warnings", grimlite_bot::home_path::display_path(&path));
                        for warning in bundle.warnings() {
                            tracing::warn!("{warning}");
                        }
                    }
                    content = PlayingContent::Bundle(content_descriptor.clone(), Box::new(bundle));
                }
                Err(
                    BundleError::BundleDoesntExist
                    | BundleError::InvalidSource(BundleSourceError::UnknownSource),
                ) => {
                    // Do nothing and carry on opening it as a swf - this likely isn't a bundle at all
                }
                Err(e) => {
                    // TODO: Visible popup when a bundle (or regular file) fails to open
                    tracing::error!("Couldn't open bundle at {}: {e}", grimlite_bot::home_path::display_path(&path));
                }
            }
        }

        let recent_limit = preferences.recent_limit();
        if let Err(e) = preferences.write_recents(|writer| {
            writer.push(
                Recent {
                    content_descriptor: content_descriptor.clone(),
                    name: content.name(),
                },
                recent_limit,
            )
        }) {
            tracing::warn!("Couldn't update recents: {e}");
        }

        let opt = match &content {
            PlayingContent::DirectFile(_) => Cow::Borrowed(opt),
            PlayingContent::Bundle(_, bundle) => {
                let player = opt.player.or(&bundle.information().player);

                Cow::Owned(LaunchOptions {
                    player,
                    proxy: opt.proxy.clone(),
                    socket_allowed: opt.socket_allowed.clone(),
                    tcp_connections: opt.tcp_connections,
                    fullscreen: opt.fullscreen,
                    save_directory: opt.save_directory.clone(),
                    cache_directory: opt.cache_directory.clone(),
                    filesystem_access_mode: opt.filesystem_access_mode,
                    avm2_early_binding_enabled: opt.avm2_early_binding_enabled,
                    avm2_dse_enabled: opt.avm2_dse_enabled,
                })
            }
        };

        let future_spawner = WinitExecutor {
            event_loop: event_loop.clone(),
            player_id,
        };
        let movie_url = content.initial_swf_url().clone();
        let readable_name = content.name();
        let initial_allow_list = PathAllowList::new(content_descriptor, &data_folder);
        let navigator = ExternalNavigatorBackend::new(
            opt.player
                .base
                .to_owned()
                .unwrap_or_else(|| movie_url.clone()),
            opt.player.referer.clone(),
            opt.player.cookie.clone(),
            future_spawner,
            // BeastQuest: every proxy comes from the gate, so it sits behind the relay and the
            // address check. A launch that asks for its own proxy (File > Open) while the gate is
            // Direct starts a checked gate for it; with a gate already in front of a proxy, that
            // gate decides. No route hands the navigator an unchecked proxy.
            grimlite_bot::privacy::launch_proxy(opt.proxy.clone()),
            opt.player.upgrade_to_https.unwrap_or_default(),
            opt.socket_allowed.clone(),
            socket_mode(opt.tcp_connections, is_host_movie),
            Rc::new(content),
            DesktopNavigatorInterface::new(
                preferences.clone(),
                event_loop.clone(),
                initial_allow_list,
                opt.filesystem_access_mode,
                data_folder,
            ),
        )
        .with_http_cache(grimlite_frontend::shared_http_cache(
            &opt.cache_directory.join("gamefiles"),
        ));
        let navigator = with_reach_of_the_movie(navigator, is_host_movie);

        if cfg!(feature = "external_video") && preferences.openh264_enabled() {
            #[cfg(feature = "external_video")]
            {
                use ruffle_video_external::{
                    backend::ExternalVideoBackend, decoder::openh264::OpenH264Codec,
                };
                // BeastQuest: Ruffle's loader would download Cisco's library directly. Instead a
                // cached copy that matches its pinned SHA-256 loads with no network, and a
                // download goes through the proxy gate: direct only when no proxy is in use,
                // otherwise only through the gate's relay once its address check has passed.
                // Ruffle's loader then finds the file and never downloads by itself. No file,
                // no OpenH264: the player uses the built-in decoders. Under the hardened runtime
                // macOS refuses Cisco's library (another signer), so then nothing is downloaded
                // or loaded at all.
                let video_dir = opt.cache_directory.join("video");
                let route = || -> grimlite_bot::openh264::Route {
                    if grimlite_bot::privacy::outside_proxy_allowed() {
                        Ok(None)
                    } else {
                        grimlite_bot::privacy::checked_route(std::time::Duration::from_secs(15)).map(Some)
                    }
                };
                let at_launch = openh264_at_launch(code_signing_flags());
                let openh264 = fetch_openh264(at_launch, || {
                    tokio::task::block_in_place(|| {
                        grimlite_bot::openh264::ensure_library(&video_dir, route)
                            .map_err(Box::<dyn std::error::Error>::from)
                            .and_then(|_| OpenH264Codec::load(&video_dir))
                    })
                });
                let backend = match openh264 {
                    Some(Ok(codec)) => {
                        crate::app::startup_mark("OpenH264 loaded");
                        ExternalVideoBackend::new_with_openh264(codec)
                    }
                    Some(Err(e)) => {
                        tracing::error!("Failed to load OpenH264: {}", e);
                        crate::app::startup_mark("OpenH264 failed to load");
                        ExternalVideoBackend::new()
                    }
                    None => {
                        log_openh264_unavailable_once();
                        crate::app::startup_mark("OpenH264 unavailable");
                        ExternalVideoBackend::new()
                    }
                };
                builder = builder.with_video(backend);
            }
        } else {
            #[cfg(feature = "software_video")]
            {
                builder =
                    builder.with_video(ruffle_video_software::backend::SoftwareVideoBackend::new());
            }
        }

        #[cfg_attr(not(target_os = "linux"), allow(unused))]
        let gamemode_enable = match preferences.gamemode_preference() {
            GameModePreference::Default => {
                preferences.graphics_power_preference() == PowerPreference::High
            }
            GameModePreference::On => {
                if cfg!(not(target_os = "linux")) {
                    tracing::warn!("Cannot enable GameMode, as it is supported only on Linux");
                }
                true
            }
            GameModePreference::Off => false,
        };

        let renderer: Box<dyn RenderBackend> = if crate::mugetsu::use_software_renderer() {
            // `vello_cpu` rasterizes exact curves with analytic AA at any scale/stretch, so
            // Lyon soft-edge skirts (`flash_aa`) are unnecessary and would otherwise multiply
            // `TessellationCache` entries and glyph re-registrations.
            ruffle_render::tessellator::set_flash_aa(false);
            ruffle_render::tessellator::set_edge_mode(ruffle_render::tessellator::EdgeMode::Off);
            let dims = ruffle_render::backend::ViewportDimensions {
                width: movie_view.width(),
                height: movie_view.height(),
                scale_factor: window.scale_factor(),
            };
            let target = MovieViewSoftwareTarget::new(movie_view, descriptors);
            let renderer = ruffle_render_software::SoftwareRenderBackend::new(target, dims);
            crate::log_renderer_in_use(
                true,
                &crate::cpu_renderer_note(renderer.partial_redraw_enabled()),
            );
            RENDER_INFO.with(|i| *i.borrow_mut() = Some(renderer.debug_info().to_string()));
            Box::new(renderer)
        } else {
            let adapter = descriptors.adapter.get_info();
            let renderer = WgpuRenderBackend::new(descriptors, movie_view)
                .map_err(|e| anyhow!(e.to_string()))
                .expect("Couldn't create wgpu rendering backend");
            crate::log_renderer_in_use(
                false,
                &crate::gpu_renderer_note(adapter.backend, adapter.device_type, &adapter.name),
            );
            RENDER_INFO.with(|i| *i.borrow_mut() = Some(renderer.debug_info().to_string()));
            // AQW build: with the render thread on, pictures are recorded there (see
            // `ruffle_render_wgpu::render_thread`).
            if ruffle_render_wgpu::render_thread::enabled() {
                Box::new(ruffle_render_wgpu::render_thread::ThreadedBackend::new(
                    renderer,
                ))
            } else {
                Box::new(renderer)
            }
        };

        if opt.player.dummy_external_interface.unwrap_or_default() {
            builder = builder.with_external_interface(Box::new(DesktopExternalInterfaceProvider {
                spoof_url: opt.player.spoof_url.clone(),
            }));
        } else {
            // BeastQuest: connect host SWF ExternalInterface to our Rust bot engine.
            builder = builder.with_external_interface(Box::new(
                grimlite_frontend::external::GrimliteExternalInterface::new(bot.clone()),
            ));
        }

        let (notification_sender, notification_recv) = async_channel::unbounded();

        let event_loop2 = event_loop.clone();
        tokio::spawn(async move {
            while let Ok(notification) = notification_recv.recv().await {
                let event = RuffleEvent::PlayerNotification(notification);
                match event_loop2.send_event(event) {
                    Ok(_) => continue,
                    Err(_) => break,
                }
            }
        });

        let navigator = grimlite_frontend::capture::CaptureNavigator::new(
            navigator,
            Some(bot.capture.clone()),
        );

        builder = builder
            .with_navigator(navigator)
            .with_boxed_renderer(renderer)
            .with_storage(preferences.storage_backend().create_backend(&opt))
            .with_notification_sender(notification_sender)
            .with_fs_commands(Box::new(DesktopFSCommandProvider {
                event_loop: event_loop.clone(),
            }))
            .with_ui(
                DesktopUiBackend::new(
                    window.clone(),
                    event_loop.clone(),
                    font_database,
                    preferences,
                    file_picker,
                )
                .expect("Couldn't create ui backend"),
            )
            .with_autoplay(true)
            .with_letterbox(opt.player.letterbox.unwrap_or(Letterbox::On))
            .with_max_execution_duration(opt.player.max_execution_duration.unwrap_or(Duration::MAX))
            .with_quality(
                opt.player
                    .quality
                    .unwrap_or_else(crate::mugetsu::default_stage_quality),
            )
            .with_align(
                opt.player.align.unwrap_or_default(),
                opt.player.force_align.unwrap_or_default(),
            )
            .with_scale_mode(
                opt.player.scale.unwrap_or_default(),
                opt.player.force_scale.unwrap_or_default(),
            )
            .with_fullscreen(opt.fullscreen)
            .with_load_behavior(opt.player.load_behavior.unwrap_or(LoadBehavior::Streaming))
            .with_spoofed_url(opt.player.spoof_url.clone().map(|url| url.to_string()))
            .with_page_url(opt.player.spoof_url.clone().map(|url| url.to_string()))
            .with_player_version(opt.player.player_version)
            .with_player_runtime(opt.player.player_runtime.unwrap_or_default())
            .with_frame_rate(opt.player.frame_rate)
            .with_avm2_early_binding_enabled(opt.avm2_early_binding_enabled)
            .with_avm2_dse_enabled(opt.avm2_dse_enabled);
        let player = builder.build();
        crate::app::startup_mark("player built");

        // BeastQuest: connect Rust -> Flash marshalling onto this engine thread for this tab.
        let dispatch_loop = event_loop.clone();
        let flash_host = Arc::new(grimlite_frontend::ruffle_host::RuffleFlashHost::new(
            std::thread::current().id(),
            move |req| {
                dispatch_loop
                    .send_event(RuffleEvent::GrimliteFlashCall(tab_id, req))
                    .map_err(|_| "event loop closed".to_string())
            },
        ));
        bot.set_host(flash_host);

        window.set_title("BeastQuest");

        SWF_INFO.with(|i| *i.borrow_mut() = Some(readable_name));

        let on_metadata = move |swf_header: &ruffle_core::swf::HeaderExt| {
            crate::app::startup_mark("movie header read");
            let _ = event_loop.send_event(RuffleEvent::OnMetadata(swf_header.clone()));
        };

        {
            let mut player_lock = player.lock().expect("Player lock must be available");
            CALLSTACK.with(|callstack| {
                *callstack.borrow_mut() = Some(player_lock.callstack());
            });
            player_lock.fetch_root_movie(
                movie_url.to_string(),
                opt.player.parameters.to_owned(),
                Box::new(on_metadata),
            );

            player_lock.set_default_font(
                DefaultFont::Serif,
                vec![
                    "Times New Roman".into(),
                    "Tinos".into(),
                    "Liberation Serif".into(),
                    "DejaVu Serif".into(),
                ],
            );
            player_lock.set_default_font(
                DefaultFont::Sans,
                vec![
                    "Arial".into(),
                    "Arimo".into(),
                    "Liberation Sans".into(),
                    "DejaVu Sans".into(),
                ],
            );
            player_lock.set_default_font(
                DefaultFont::Typewriter,
                vec![
                    "Courier New".into(),
                    "Cousine".into(),
                    "Liberation Mono".into(),
                    "DejaVu Sans Mono".into(),
                ],
            );
            player_lock.set_default_font(
                DefaultFont::JapaneseGothic,
                vec![
                    "ヒラギノ角ゴ Pro W3".into(), // Mac with Japanese environment
                    "MS UI Gothic".into(),        // Windows
                    "Noto Sans CJK JP".into(),    // Linux
                    "Arial Unicode MS".into(),    // Mac fallback
                ],
            );
            player_lock.set_default_font(
                DefaultFont::JapaneseGothicMono,
                vec![
                    "Osaka－等幅".into(),      // Mac with Japanese environment
                    "MS Gothic".into(),        // Windows
                    "Noto Sans CJK JP".into(), // Linux
                    "Arial Unicode MS".into(), // Mac fallback
                ],
            );
            player_lock.set_default_font(
                DefaultFont::JapaneseMincho,
                vec![
                    "ヒラギノ明朝 Pro W3".into(), // Mac with Japanese environment
                    "MS PMincho".into(),          // Windows
                    "Noto Sans CJK JP".into(),    // Linux
                    "Arial Unicode MS".into(),    // Mac fallback
                ],
            );
        }

        Self {
            id: player_id,
            player,
            #[cfg(target_os = "linux")]
            _gamemode_session: crate::dbus::GameModeSession::new(gamemode_enable),
        }
    }
}

struct TabSession {
    tab_id: u64,
    bot: Arc<grimlite_bot::Bot>,
    active: ActivePlayer,
    segments: Mutex<Vec<wgpu::CommandEncoder>>,
    saved_volume: Cell<Option<f32>>,
    /// AQW build: this tab's audio output is suspended (it is behind another tab; see
    /// `sync_tab_activity_states`).
    audio_suspended: Cell<bool>,
    bg_accum_ms: Cell<f64>,
    /// BeastQuest: this tab is in low-memory mode (`grimlite_egui::tools::low_memory`).
    low_memory: Cell<bool>,
    /// When this tab's last capped picture was due, while it is shown in low-memory mode.
    last_picture: Cell<Option<Instant>>,
    /// The quality low-memory mode lowered this tab from (MSAA only), given back when it is
    /// turned off.
    low_memory_saved: Cell<Option<StageQuality>>,
}

/// Owner of one or more Ruffle Players (one per account tab),
/// responsible for creating, switching, ticking background tabs, and destroying sessions.
pub struct PlayerController {
    tabs: Vec<TabSession>,
    active_index: usize,
    bg_cursor: Cell<usize>,
    next_tab_id: u64,
    last_opt: Option<LaunchOptions>,
    last_content: Option<ContentDescriptor>,
    cursor_in_window: Cell<bool>,
    window_focused: Cell<bool>,
    event_loop: EventLoopProxy<RuffleEvent>,
    window: Arc<Window>,
    descriptors: Arc<Descriptors>,
    font_database: Rc<fontdb::Database>,
    preferences: GlobalPreferences,
    file_picker: FilePicker,
}

impl PlayerController {
    pub fn new(
        event_loop: EventLoopProxy<RuffleEvent>,
        window: Arc<Window>,
        descriptors: Arc<Descriptors>,
        font_database: fontdb::Database,
        preferences: GlobalPreferences,
        file_picker: FilePicker,
    ) -> Self {
        Self {
            tabs: Vec::new(),
            active_index: 0,
            bg_cursor: Cell::new(0),
            next_tab_id: 1,
            last_opt: None,
            last_content: None,
            cursor_in_window: Cell::new(true),
            window_focused: Cell::new(true),
            event_loop,
            window,
            descriptors,
            font_database: Rc::new(font_database),
            preferences,
            file_picker,
        }
    }

    pub fn set_cursor_in_window(&self, in_window: bool) {
        self.cursor_in_window.set(in_window);
    }

    pub fn cursor_in_window(&self) -> bool {
        self.cursor_in_window.get()
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.window_focused.set(focused);
    }

    pub fn window_focused(&self) -> bool {
        self.window_focused.get()
    }

    /// The launch options and content of the last game opened, to open it again (Restart game).
    pub fn last_launch(&self) -> Option<(LaunchOptions, ContentDescriptor)> {
        Some((self.last_opt.clone()?, self.last_content.clone()?))
    }

    /// The bot of the tab shown now.
    pub fn active_bot(&self) -> Option<Arc<grimlite_bot::Bot>> {
        self.tabs.get(self.active_index).map(|tab| tab.bot.clone())
    }

    pub fn create(
        &mut self,
        opt: &LaunchOptions,
        content_descriptor: &ContentDescriptor,
        movie_view: MovieView,
    ) -> (u64, Arc<grimlite_bot::Bot>) {
        self.last_opt = Some(opt.clone());
        self.last_content = Some(content_descriptor.clone());

        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;
        let bot = grimlite_bot::Bot::new();
        let active = ActivePlayer::new(
            tab_id,
            bot.clone(),
            opt,
            self.event_loop.clone(),
            content_descriptor,
            self.window.clone(),
            self.descriptors.clone(),
            movie_view,
            self.font_database.clone(),
            self.preferences.clone(),
            self.file_picker.clone(),
        );
        // Any segments cut during `ActivePlayer::new` belong to this new tab.
        let initial_segments = ruffle_render_wgpu::segments::take_pending();
        self.tabs.push(TabSession {
            tab_id,
            bot: bot.clone(),
            active,
            segments: Mutex::new(initial_segments),
            saved_volume: Cell::new(None),
            audio_suspended: Cell::new(false),
            bg_accum_ms: Cell::new(0.0),
            low_memory: Cell::new(false),
            last_picture: Cell::new(None),
            low_memory_saved: Cell::new(None),
        });
        self.cover_with(self.tabs.len() - 1);
        self.sync_tab_activity_states();
        (tab_id, bot)
    }

    /// BeastQuest: waits until every tab's render thread has nothing left to do.
    pub fn settle_renderers(&self) {
        for tab in &self.tabs {
            let mut player = TabPlayerGuard::lock(&tab.active.player, &tab.segments);
            ruffle_render_wgpu::render_thread::settle::<MovieView>(player.renderer_mut());
        }
    }

    /// BeastQuest: the game of every tab goes on with another graphics device, drawn into a
    /// new view (`movie_view`, given its size). (The guard gives the tab's recorded segments
    /// to this thread, where the rebuild lets go of them.)
    pub fn replace_device(
        &mut self,
        descriptors: &Arc<Descriptors>,
        movie_view: impl Fn(u32, u32) -> MovieView,
    ) -> anyhow::Result<()> {
        self.descriptors = descriptors.clone();
        for tab in &self.tabs {
            let mut player = TabPlayerGuard::lock(&tab.active.player, &tab.segments);
            let size = player.renderer().viewport_dimensions();
            let view = movie_view(size.width.max(1), size.height.max(1));
            ruffle_render_wgpu::render_thread::rebuild(
                player.renderer_mut(),
                descriptors.clone(),
                view,
            )
            .ok_or_else(|| anyhow!("the software renderer can't change its graphics device"))?
            .map_err(|e| anyhow!("tab {}: {e}", tab.tab_id))?;
            player.graphics_device_replaced();
        }
        Ok(())
    }

    /// Spawns a new independent account tab using the initial launch options & host SWF.
    pub fn create_new_tab(
        &mut self,
        movie_view: MovieView,
    ) -> Option<(u64, Arc<grimlite_bot::Bot>)> {
        let opt = self.last_opt.clone()?;
        let content = self.last_content.clone()?;
        Some(self.create(&opt, &content, movie_view))
    }

    pub fn switch_tab(&mut self, tab_id: u64) -> bool {
        if let Some(idx) = self.tabs.iter().position(|t| t.tab_id == tab_id) {
            self.cover_with(idx);
            true
        } else {
            false
        }
    }

    /// Shows tab `next`: the tab it covers, if in low-memory mode, lets go of what it drew
    /// (switching to another tab, adding one, or launching accounts).
    fn cover_with(&mut self, next: usize) {
        if let Some(index) = covered_low_memory_tab(self.active_index, next, |i| {
            self.tabs.get(i).is_some_and(|tab| tab.low_memory.get())
        }) && let Some(prev) = self.tabs.get(index)
            && let Some(mut p) = TabPlayerGuard::try_lock(&prev.active.player, &prev.segments)
        {
            trim_tab_memory(&mut p);
        }
        self.active_index = next;
        self.sync_tab_activity_states();
    }

    /// Closes `tab_id` (refusing to close the last remaining tab) and returns the new active tab ID.
    pub fn close_tab(&mut self, tab_id: u64) -> Option<u64> {
        if self.tabs.len() <= 1 {
            return None;
        }
        let idx = self.tabs.iter().position(|t| t.tab_id == tab_id)?;
        let removed = self.tabs.remove(idx);
        // Everything the tab's bot runs stops (plugins and its worker thread too), so the
        // closed tab's `Bot` and its packet log are freed with the player.
        removed.bot.shutdown();
        drop(removed);

        if self.active_index >= self.tabs.len() {
            self.active_index = self.tabs.len() - 1;
        }
        self.sync_tab_activity_states();
        Some(self.tabs[self.active_index].tab_id)
    }

    /// Parks mouse off-stage (avoiding expensive display-list `run_mouse_pick` hit-testing on hidden
    /// tabs) and mutes background tab audio, while restoring `mouse_in_stage`, stage focus, and audio
    /// on the newly active tab so Flash hit-testing works immediately without leaving/re-entering the window.
    fn sync_tab_activity_states(&self) {
        let cursor_in = self.cursor_in_window.get();
        let focused = self.window_focused.get();
        for (idx, tab) in self.tabs.iter().enumerate() {
            let is_active = idx == self.active_index;
            if let Some(mut p) = TabPlayerGuard::try_lock(&tab.active.player, &tab.segments) {
                if is_active {
                    if tab.audio_suspended.replace(false) {
                        p.set_audio_suspended(false);
                    }
                    if let Some(vol) = tab.saved_volume.take() {
                        p.set_volume(vol);
                    }
                    p.set_mouse_in_stage(cursor_in);
                    if focused {
                        p.handle_event(PlayerEvent::FocusGained);
                    }
                } else {
                    if p.mouse_in_stage() {
                        p.set_mouse_in_stage(false);
                        p.handle_event(PlayerEvent::MouseLeave);
                        p.handle_event(PlayerEvent::FocusLost);
                    }
                    if tab.saved_volume.get().is_none() {
                        tab.saved_volume.set(Some(p.volume()));
                        p.set_volume(0.0);
                    }
                    // AQW build: a muted tab needs no live output stream (a real-time audio
                    // thread mixing silence ~100 times a second per tab).
                    // `BEASTQUEST_BACKGROUND_AUDIO_LIVE=1` keeps it running, as before.
                    if !background_audio_live() && !tab.audio_suspended.replace(true) {
                        p.set_audio_suspended(true);
                    }
                }
            }
        }
    }

    pub fn destroy(&mut self) {
        for tab in self.tabs.drain(..) {
            tab.bot.shutdown();
        }
        self.active_index = 0;
    }

    /// The id of the shown tab (for `get_by_tab_id`).
    pub fn active_tab_id(&self) -> Option<u64> {
        self.tabs.get(self.active_index).map(|tab| tab.tab_id)
    }

    pub fn get(&self) -> Option<TabPlayerGuard<'_>> {
        self.tabs.get(self.active_index).map(|tab| {
            TabPlayerGuard::try_lock(&tab.active.player, &tab.segments)
                .expect("Player lock must be available")
        })
    }

    pub fn get_by_tab_id(&self, tab_id: u64) -> Option<TabPlayerGuard<'_>> {
        self.tabs
            .iter()
            .find(|t| t.tab_id == tab_id)
            .map(|tab| {
                TabPlayerGuard::try_lock(&tab.active.player, &tab.segments)
                    .expect("Player lock must be available")
            })
    }

    /// BeastQuest: the bot of tab `tab_id`, shown or not (for a picture of that tab's game, see
    /// `GuiController::capture_tab`).
    /// BeastQuest: turns low-memory mode on or off for one tab, on its running player (no
    /// reload). Returns false when there is no such tab or its player is busy; try again then.
    pub fn set_tab_low_memory(&self, tab_id: u64, on: bool) -> bool {
        let Some(tab) = self.tabs.iter().find(|t| t.tab_id == tab_id) else {
            return false;
        };
        let Some(mut player) = TabPlayerGuard::try_lock(&tab.active.player, &tab.segments) else {
            return false;
        };
        let mut saved = tab.low_memory_saved.get();
        apply_low_memory(&mut player, on, &mut saved, crate::mugetsu::renderer_smooths_edges());
        tab.low_memory_saved.set(saved);
        tab.low_memory.set(on);
        tab.last_picture.set(None);
        true
    }

    /// BeastQuest: background lowering ends for `tab_id` and would give it `quality`: a tab in
    /// low-memory mode (MSAA on wgpu) stays at Low and takes `quality` for when the mode is turned off.
    /// Returns whether it took it (then nothing is to be set).
    pub fn hand_background_quality_to_low_memory(&self, tab_id: u64, quality: StageQuality) -> bool {
        let Some(tab) = self.tabs.iter().find(|t| t.tab_id == tab_id) else {
            return false;
        };
        let mut saved = tab.low_memory_saved.get();
        let taken = hand_over_background_quality(
            tab.low_memory.get(),
            crate::mugetsu::renderer_smooths_edges(),
            &mut saved,
            quality,
        );
        tab.low_memory_saved.set(saved);
        taken
    }

    /// BeastQuest: when the shown tab may draw its next picture, if it is in low-memory mode and
    /// has drawn one (see `TabDrawing::slot_opens`).
    pub fn active_slot_opens(&self) -> Option<Instant> {
        let tab = self.tabs.get(self.active_index)?;
        grimlite_egui::tools::low_memory::TabDrawing::for_tab(tab.low_memory.get())
            .slot_opens(tab.last_picture.get())
    }

    /// BeastQuest: the shown tab is drawn at a capped rate (low-memory mode).
    pub fn active_tab_capped(&self) -> bool {
        self.tabs.get(self.active_index).is_some_and(|tab| tab.low_memory.get())
    }

    /// BeastQuest: whether the shown tab may draw a picture now. Always true for a normal tab;
    /// a low-memory tab gets 12 a second.
    pub fn take_active_draw_slot(&self, now: Instant) -> bool {
        let Some(tab) = self.tabs.get(self.active_index) else {
            return true;
        };
        let drawing = grimlite_egui::tools::low_memory::TabDrawing::for_tab(tab.low_memory.get());
        let mut last = tab.last_picture.get();
        let may = drawing.take_draw_slot(&mut last, now);
        tab.last_picture.set(last);
        may
    }

    pub fn tab_bot(&self, tab_id: u64) -> Option<Arc<grimlite_bot::Bot>> {
        self.tabs
            .iter()
            .find(|t| t.tab_id == tab_id)
            .map(|tab| tab.bot.clone())
    }

    /// Advances non-active account tabs at a throttled cadence (~12.5 FPS while loading or running
    /// Bot/AutoAttack/Maid, ~4 FPS when idle) with per-tab `SEGMENTS` isolation and zero GPU rendering.
    /// -> whether a tab ticked.
    pub fn tick_background_tabs(&self, dt: ruffle_core::FloatDuration) -> bool {
        let len = self.tabs.len();
        if len <= 1 {
            return false;
        }
        let delta_ms = dt.as_millis();
        for (idx, tab) in self.tabs.iter().enumerate() {
            if idx != self.active_index {
                tab.bg_accum_ms.set(tab.bg_accum_ms.get() + delta_ms);
            }
        }

        // Round-robin: tick at most ONE due background tab per frame so multiple background
        // bots never pile up on the same main-thread frame. Logged-in background tabs run at
        // `LOW_RESOURCE_FPS` (4 FPS = 250 ms/frame), so a single <=260 ms step advances at most
        // one AVM2 frame without multi-frame catch-up bursts.
        let start = self.bg_cursor.get() % len;
        for offset in 0..len {
            let idx = (start + offset) % len;
            if idx == self.active_index {
                continue;
            }
            let tab = &self.tabs[idx];
            let target_ms = if !tab.bot.is_logged_in() {
                80.0
            } else if tab.bot.runner.is_running()
                || tab.bot.auto_attack.is_running()
                || tab.bot.maid.is_running()
            {
                250.0
            } else {
                500.0
            };
            let accum = tab.bg_accum_ms.get();
            if accum < target_ms {
                continue;
            }
            tab.bg_accum_ms.set(0.0);
            self.bg_cursor.set((idx + 1) % len);
            if let Some(mut player) = TabPlayerGuard::try_lock(&tab.active.player, &tab.segments) {
                let one_frame_cap = (1000.0 / player.frame_rate().max(1.0) + 10.0).min(260.0);
                player.tick(ruffle_core::FloatDuration::from_millis(
                    accum.min(one_frame_cap),
                ));
                return true;
            }
            break;
        }
        false
    }

    pub fn handle_event(&self, event: PlayerEvent) -> bool {
        if let Some(mut player) = self.get()
            && player.is_playing()
        {
            return player.handle_event(event);
        }

        false
    }

    pub fn poll(&self, task: PlayerRunnable) {
        // Route the async future to whichever tab owns its `PlayerId` (active or background),
        // isolating thread-local `SEGMENTS` around `task.0.run()`.
        let target_id = *task.0.metadata();
        if let Some(tab) = self.tabs.iter().find(|t| t.active.id == target_id) {
            let outer = ruffle_render_wgpu::segments::take_pending();
            let saved = std::mem::take(
                &mut *tab
                    .segments
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()),
            );
            ruffle_render_wgpu::segments::restore(saved);
            task.0.run();
            let remaining = ruffle_render_wgpu::segments::take_pending();
            *tab.segments
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = remaining;
            if !outer.is_empty() {
                ruffle_render_wgpu::segments::restore(outer);
            }
        }
    }
}

/// AQW build: `BEASTQUEST_BACKGROUND_AUDIO_LIVE=1` keeps the audio output of tabs behind the
/// shown one running (muted), as before (see `PlayerController::sync_tab_activity_states`).
/// BeastQuest: what low-memory mode changes on a running player: the stage quality (with MSAA
/// on wgpu only, see `low_memory_quality`), when that saves memory without touching what every
/// tab shares, and, when it is turned on, the spare memory the tab's renderer holds (see
/// `trim_tab_memory`). The tab keeps the renderer it has.
fn apply_low_memory(
    player: &mut Player,
    on: bool,
    saved: &mut Option<StageQuality>,
    own_edges: bool,
) {
    if let Some(quality) = low_memory_quality(on, player.quality(), saved, own_edges)
        && player.quality() != quality
    {
        player.set_quality(quality);
    }
    if on {
        trim_tab_memory(player);
    }
}

/// The stage quality a tab draws at. When the renderer draws its own smooth edges (`own_edges`,
/// see `mugetsu::smooth_edges_for`: Flash-style edges, or the CPU renderer) it is never touched.
/// The GPU renderer's `set_quality` also sets the
/// tessellator's edge mode, which every tab shares (`ruffle_render_wgpu::surface`
/// `set_stage_edge_mode`). With Flash-style edges (the default) a lower quality would change
/// every tab's edges and save nothing, since nothing is multisampled at any quality; with MSAA
/// the edge mode is Off at every quality and Low drops the multisampled render targets. So the
/// quality is lowered only with MSAA. Turned on at `current`, it saves that quality in `saved`;
/// turned off, it gives it back, unless the game or the player changed it meanwhile (the tab is
/// no longer at Low). `None`: left as it is. With Flash-style edges the quality is never
/// touched: it is what the player or AQW chose. (The launch default is never set: on a software
/// adapter it is Low, and it overwrote the game's High at every toggle.)
fn low_memory_quality(
    on: bool,
    current: StageQuality,
    saved: &mut Option<StageQuality>,
    own_edges: bool,
) -> Option<StageQuality> {
    let low = StageQuality::Low;
    if on {
        if own_edges || current == low {
            return None;
        }
        *saved = Some(current);
        Some(low)
    } else {
        let back = saved.take()?;
        (current == low && back != low).then_some(back)
    }
}

/// BeastQuest: the tab a low-memory tab hands the screen to (`next`, from `active`): `active`
/// if it is in low-memory mode and goes behind, so it lets go of what it drew.
fn covered_low_memory_tab(active: usize, next: usize, low_memory: impl Fn(usize) -> bool) -> Option<usize> {
    (active != next && low_memory(active)).then_some(active)
}

/// BeastQuest: the window was shown again and background lowering gives `quality` back to a tab
/// in low-memory mode under MSAA on wgpu: the mode keeps it at Low, and gives `quality` back when it
/// is turned off (`saved`), unless it saved one of its own. Returns whether it took it.
fn hand_over_background_quality(
    low_memory: bool,
    own_edges: bool,
    saved: &mut Option<StageQuality>,
    quality: StageQuality,
) -> bool {
    if !low_memory || own_edges {
        return false;
    }
    saved.get_or_insert(quality);
    true
}

/// Frees the spare memory of one tab's renderer (see `trim_renderer`).
fn trim_tab_memory(player: &mut Player) {
    if trim_renderer::<MovieViewSoftwareTarget>(player.renderer_mut()).is_none() {
        tracing::debug!("low-memory mode: no renderer to trim");
    }
}

/// Which renderer `trim_renderer` trimmed.
#[derive(Debug, PartialEq, Eq)]
enum Trimmed {
    Gpu,
    Cpu,
}

/// Frees what `renderer` holds spare: wgpu's spare textures and pending arena memory, or the CPU
/// renderer's scratch buffers and strip cache (`S` is its target; its next picture is then drawn
/// in full). `None` for another kind of backend.
fn trim_renderer<S: ruffle_render_software::SoftwareTarget>(
    renderer: &mut dyn RenderBackend,
) -> Option<Trimmed> {
    if ruffle_render_wgpu::render_thread::with_wgpu_backend(
        &mut *renderer,
        |r: &mut ruffle_render_wgpu::backend::WgpuRenderBackend<MovieView>| r.aqw_trim_memory(),
    )
    .is_some()
    {
        return Some(Trimmed::Gpu);
    }
    let any: &mut dyn std::any::Any = renderer;
    any.downcast_mut::<ruffle_render_software::SoftwareRenderBackend<S>>()?.trim_memory();
    Some(Trimmed::Cpu)
}

fn background_audio_live() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("BEASTQUEST_BACKGROUND_AUDIO_LIVE").is_some())
}

/// A unique identifier for a given `Player` instance.
/// Used to track which player any currently executing future is bound to.
#[derive(Copy, Clone, Eq, PartialEq)]
struct PlayerId(i64);

impl PlayerId {
    fn new() -> Self {
        use std::sync::atomic::{AtomicI64, Ordering};

        static NEXT: AtomicI64 = AtomicI64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        assert!(id >= 0, "PlayerId overflowed!");
        Self(id)
    }
}

/// A `Player`-bound future that is currently running.
pub struct PlayerRunnable(async_task::Runnable<PlayerId>);

/// A bare-bones executor that schedules tasks on the winit event loop.
struct WinitExecutor {
    event_loop: EventLoopProxy<RuffleEvent>,
    player_id: PlayerId,
}

impl<E: std::error::Error + 'static> FutureSpawner<E> for WinitExecutor {
    fn spawn(&self, future: OwnedFuture<(), E>) {
        // Discard any errors.
        let future = async {
            if let Err(e) = future.await {
                tracing::error!("Async error: {}", e);
            }
        };

        let event_loop = self.event_loop.clone();
        let scheduler = move |task| {
            let event = RuffleEvent::TaskPoll(PlayerRunnable(task));
            if event_loop.send_event(event).is_err() {
                tracing::error!("Couldn't schedule task - event loop is closed");
            }
        };

        let (runnable, task) = async_task::Builder::new()
            .metadata(self.player_id)
            .spawn_local(|_| future, scheduler);

        // The future should run in the background.
        task.detach();
        // Immediately schedule the future to be polled for the first time.
        runnable.schedule();
    }
}

/// Whether OpenH264 can be used in this process, decided before anything touches the network.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OpenH264AtLaunch {
    /// Fetch (from the cache, or through the proxy gate) and load it.
    Load,
    /// macOS will not load it, so it is neither downloaded nor loaded.
    Unavailable,
}

/// The hardened runtime flag in a process's code-signing status (`CS_RUNTIME`, <kern/cs_blobs.h>).
const CS_RUNTIME: u32 = 0x0001_0000;

/// Under the hardened runtime macOS loads only libraries from the app's own signer or Apple, and
/// Cisco signs OpenH264 itself. A process whose signing status can't be read (`None`) is treated
/// the same way: a download it might not be able to use is not worth the network call.
fn openh264_at_launch(code_signing_flags: Option<u32>) -> OpenH264AtLaunch {
    match code_signing_flags {
        Some(flags) if flags & CS_RUNTIME == 0 => OpenH264AtLaunch::Load,
        _ => OpenH264AtLaunch::Unavailable,
    }
}

/// Runs `fetch_and_load` (which may download through the gate) only when the library can load.
fn fetch_openh264<T>(at_launch: OpenH264AtLaunch, fetch_and_load: impl FnOnce() -> T) -> Option<T> {
    match at_launch {
        OpenH264AtLaunch::Load => Some(fetch_and_load()),
        OpenH264AtLaunch::Unavailable => None,
    }
}

/// This process's code-signing status flags, or `None` when they can't be read.
#[cfg(target_os = "macos")]
fn code_signing_flags() -> Option<u32> {
    const CS_OPS_STATUS: u32 = 0;
    unsafe extern "C" {
        fn csops(pid: i32, ops: u32, useraddr: *mut std::ffi::c_void, usersize: usize) -> i32;
    }
    let pid = i32::try_from(std::process::id()).ok()?;
    let mut flags: u32 = 0;
    // SAFETY: CS_OPS_STATUS writes one u32 into the buffer, which is a live u32 of that size.
    let result = unsafe {
        csops(
            pid,
            CS_OPS_STATUS,
            (&raw mut flags).cast(),
            std::mem::size_of::<u32>(),
        )
    };
    (result == 0).then_some(flags)
}

/// No code signing outside macOS, so no hardened runtime.
#[cfg(not(target_os = "macos"))]
fn code_signing_flags() -> Option<u32> {
    Some(0)
}

fn log_openh264_unavailable_once() {
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        tracing::warn!(
            "OpenH264 is turned on but unavailable in this build: macOS only lets BeastQuest load code signed like the app itself, and Cisco signs OpenH264. Nothing was downloaded; videos use the built-in decoders."
        );
    });
}

#[cfg(test)]
mod openh264_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn the_hardened_runtime_skips_the_download_and_makes_no_network_call() {
        let dir = std::env::temp_dir().join(format!("bq-openh264-off-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let routes_asked = Cell::new(0);
        let fetched = fetch_openh264(openh264_at_launch(Some(0x0001_0002)), || {
            grimlite_bot::openh264::ensure_library(&dir, || {
                routes_asked.set(routes_asked.get() + 1);
                Err("no network in this test".to_string())
            })
        });
        let written = std::fs::read_dir(&dir).expect("read dir").count();
        std::fs::remove_dir(&dir).expect("remove the empty temp dir");
        assert!(fetched.is_none(), "the fetch ran under the hardened runtime");
        assert_eq!(routes_asked.get(), 0, "a network route was asked for");
        assert_eq!(written, 0, "a file was written");
    }

    #[test]
    fn unreadable_signing_status_skips_the_download_too() {
        assert_eq!(openh264_at_launch(None), OpenH264AtLaunch::Unavailable);
        assert!(fetch_openh264(OpenH264AtLaunch::Unavailable, || panic!("fetched")).is_none());
    }

    #[test]
    fn without_the_hardened_runtime_the_fetch_runs_once() {
        assert_eq!(openh264_at_launch(Some(0x2)), OpenH264AtLaunch::Load);
        let runs = Cell::new(0);
        assert_eq!(fetch_openh264(OpenH264AtLaunch::Load, || runs.set(runs.get() + 1)), Some(()));
        assert_eq!(runs.get(), 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_process_signing_status_reads_and_a_test_binary_is_not_hardened() {
        let flags = code_signing_flags().expect("csops reads this process's status");
        assert_eq!(flags & CS_RUNTIME, 0, "cargo test binaries are not built with the hardened runtime");
    }

    #[test]
    fn the_player_fetches_openh264_only_through_the_launch_decision() {
        let source = include_str!("player.rs");
        let shipped = &source[..source.find("#[cfg(test)]\nmod openh264_tests").expect("test module")];
        let decide = shipped.find("let at_launch = openh264_at_launch(code_signing_flags());").expect("decision");
        let guarded = shipped.find("let openh264 = fetch_openh264(at_launch, || {").expect("guarded fetch");
        // Split so this test's own text doesn't count in the gate's source scan of this file.
        let fetch = shipped.find(concat!("grimlite_bot::openh264::", "ensure_library(&video_dir, route)")).expect("fetch");
        assert!(decide < guarded && guarded < fetch, "the fetch is not inside the launch decision");
        assert_eq!(shipped.matches(concat!("ensure_", "library(")).count(), 1, "a second fetch path");
        assert_eq!(shipped.matches(concat!("OpenH264Codec", "::load(")).count(), 1, "a second load path");
    }
}

/// BeastQuest: real movies go on after their graphics device is lost (see
/// `PlayerController::replace_device`): the same picture as before, twice in a row.
#[cfg(all(test, target_os = "macos"))]
mod device_loss_tests {
    use super::*;
    use ruffle_render_wgpu::backend::{create_wgpu_instance, request_adapter_and_device};
    use ruffle_render_wgpu::render_thread::{ThreadedBackend, rebuild, with_wgpu_backend};
    use std::path::{Path, PathBuf};

    fn gpu() -> Arc<Descriptors> {
        let instance = create_wgpu_instance(wgpu::Backends::METAL, Default::default(), None);
        let (adapter, device, queue) = futures::executor::block_on(request_adapter_and_device(
            wgpu::Backends::METAL,
            &instance,
            None,
            wgpu::PowerPreference::HighPerformance,
        ))
        .expect("every Mac has a Metal adapter");
        Arc::new(Descriptors::new(instance, adapter, device, queue))
    }

    /// The movie at `path` after a few of its frames.
    fn play(gpu: &Arc<Descriptors>, path: &Path, threaded: bool) -> Option<Arc<Mutex<Player>>> {
        let data = std::fs::read(path).expect("a movie");
        let movie =
            ruffle_core::tag_utils::SwfMovieData::from_data(&data, "file:///test.swf".into(), None, None)
                .ok()?;
        let (width, height) = (
            (movie.width().to_pixels() as u32).clamp(16, 900),
            (movie.height().to_pixels() as u32).clamp(16, 700),
        );
        let view = crate::gui::headless_view(&gpu.device, width, height);
        let renderer = WgpuRenderBackend::new(gpu.clone(), view).expect("renderer");
        let builder = PlayerBuilder::new();
        let builder = if threaded {
            builder.with_boxed_renderer(Box::new(ThreadedBackend::new(renderer)))
        } else {
            builder.with_boxed_renderer(Box::new(renderer))
        };
        let player = builder
            .with_video(ruffle_video_software::backend::SoftwareVideoBackend::new())
            .with_movie(movie)
            .with_autoplay(true)
            .with_viewport_dimensions(width, height, 1.0)
            .build();
        {
            let mut player = player.lock().unwrap();
            player.preload(&mut ruffle_core::limits::ExecutionLimit::none());
            for _ in 0..6 {
                player.run_frame();
                player.render();
            }
        }
        Some(player)
    }

    fn picture(player: &mut Player) -> image::RgbaImage {
        player.render();
        with_wgpu_backend(
            player.renderer_mut(),
            |renderer: &mut WgpuRenderBackend<MovieView>| {
                let descriptors = renderer.descriptors().clone();
                let copy = crate::screenshot::record_copy(
                    &descriptors.device,
                    &descriptors.queue,
                    renderer.target().texture(),
                )
                .expect("a copy")
                .submit();
                let png = crate::screenshot::to_png(copy, std::time::Instant::now() + Duration::from_secs(10))
                    .expect("read back");
                image::load_from_memory(&png).expect("a PNG").to_rgba8()
            },
        )
        .expect("a wgpu renderer")
    }

    /// The picture once two in a row are the same (shapes are prepared in the background).
    fn settled(player: &mut Player) -> image::RgbaImage {
        let mut last = picture(player);
        for _ in 0..50 {
            std::thread::sleep(Duration::from_millis(3));
            let next = picture(player);
            if next == last {
                break;
            }
            last = next;
        }
        last
    }

    fn lose_and_go_on(gpu: &Arc<Descriptors>, player: &mut Player) -> Arc<Descriptors> {
        gpu.device.destroy();
        player.render();
        // As the app does before each frame (see `GuiController::device_lost`): on a busy computer the
        // word comes a moment later.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !gpu.loss.is_lost() && std::time::Instant::now() < until {
            let _ = gpu.device.poll(wgpu::PollType::Poll);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gpu.loss.is_lost());
        player.render();
        let next = self::gpu();
        let size = player.renderer().viewport_dimensions();
        let view = crate::gui::headless_view(&next.device, size.width, size.height);
        rebuild(player.renderer_mut(), next.clone(), view)
            .expect("a wgpu renderer")
            .expect("rebuilt");
        player.graphics_device_replaced();
        next
    }

    fn differing(a: &image::RgbaImage, b: &image::RgbaImage) -> usize {
        a.pixels().zip(b.pixels()).filter(|(a, b)| a != b).count()
    }

    fn swfs() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../ruffle/tests/tests/swfs")
    }

    /// How many pixels of the movie's picture differ after one loss and after a second one,
    /// how many handles of a lost device were still used, and how many colours the picture has.
    fn after_two_losses(path: &Path, threaded: bool) -> Option<([usize; 2], u32, usize)> {
        let first = gpu();
        let player = play(&first, path, threaded)?;
        let mut player = player.lock().unwrap();
        let before = settled(&mut player);
        let colours: std::collections::HashSet<_> = before.pixels().map(|p| p.0).collect();
        let stale = ruffle_render_wgpu::device_loss::stale_uses();
        let second = lose_and_go_on(&first, &mut player);
        let after = settled(&mut player);
        let third = lose_and_go_on(&second, &mut player);
        let twice = settled(&mut player);
        assert!(!third.loss.is_lost(), "the last device works");
        for old in [first, second] {
            let hal = old.device.get_internal_counters().hal;
            let left = hal.buffers.read() + hal.textures.read();
            assert!(left <= 8, "{path:?}: a lost device holds {left} buffers and textures");
        }
        let stale = ruffle_render_wgpu::device_loss::stale_uses() - stale;
        let differ = [differing(&before, &after), differing(&before, &twice)];
        if differ != [0, 0] {
            let at = |picture: &image::RgbaImage| picture.get_pixel(5, 5).0;
            println!("{path:?}: {:?}, {:?}, {:?}", at(&before), at(&after), at(&twice));
        }
        Some((differ, stale, colours.len()))
    }

    /// (One after the other: the count of handles still used is of the whole process.)
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

    fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Shapes, gradients, text and fields, embedded and script-made bitmaps, script drawings,
    /// cached objects, filters, masks, blends and tweens.
    #[test]
    fn real_movies_look_the_same_after_two_losses() {
        let _one = one_at_a_time();
        for (movie, threaded) in [
            ("visual/simple_shapes/strokes/scale", true),
            ("visual/simple_shapes/gradients/radial", true),
            ("visual/drawing_api/fills_and_lines", true),
            ("visual/edittext/edittext_border_filters", true),
            ("visual/fonts/glyph", true),
            ("visual/blend_modes/overlay", true),
            ("visual/blend_modes/overlay", false),
            ("visual/cache_as_bitmap/cab_mask_filters", true),
            ("visual/cache_as_bitmap/cab_mask_filters", false),
            ("visual/cache_as_bitmap/children_changed", true),
            ("visual/cache_as_bitmap/morph", true),
            ("visual/filters/glow", true),
            ("visual/filters/drop_shadow", true),
            ("avm2/morph_shape", true),
            ("avm2/bitmapdata_copypixels", true),
        ] {
            let path = swfs().join(movie).join("test.swf");
            let (differ, stale, colours) = after_two_losses(&path, threaded).expect("readable");
            assert!(colours > 1, "{movie}: something is drawn");
            assert_eq!((differ, stale), ([0, 0], 0), "{movie}, render thread: {threaded}");
        }
    }

    /// Every movie of Ruffle's own tests that is about drawing. What a lost device takes along
    /// for good is listed: a movie that isn't may not change. (A few minutes.)
    #[test]
    #[ignore = "slow: run it after a change to what is registered with the renderer"]
    fn no_other_movie_changes_after_two_losses() {
        const LOST_FOR_GOOD: [&str; 15] = [
            // Everything a Stage3D context made.
            "stage3d",
            "context3d_",
            // Pixels only the GPU had: drawn or filtered into a BitmapData, never read back.
            "applyfilter",
            "bitmapdata_draw",
            "bitmapdata_opaque",
            "bitmapdata_filter_sourcerect",
            "bitmap_changed",
            "filters/blur_",
            "static_text_offstage",
            "pixelbender_",
            // Handles kept without what they were made from: fills with a BitmapData, the map
            // of a displacement filter.
            "graphics_bitmap",
            "displacement_map",
            "from_shumway/avm1/filters",
            // A video that is paused (its next frame is drawn).
            "visual/video",
            // (Fails on its own, without a loss.)
            "pixelDissolve",
        ];
        const ABOUT_DRAWING: [&str; 7] = [
            "/visual/", "/bitmap", "morph", "drawing", "video", "graphics", "filter",
        ];
        let _one = one_at_a_time();
        let (mut folders, mut changed, mut same) = (vec![swfs()], Vec::new(), 0);
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = entry.path();
                let name = path.to_string_lossy().into_owned();
                if path.is_dir() && !name.contains("netconnection") {
                    folders.push(path);
                } else if path.ends_with("test.swf")
                    && ABOUT_DRAWING.iter().any(|part| name.contains(part))
                    && !LOST_FOR_GOOD.iter().any(|part| name.contains(part))
                {
                    match after_two_losses(&path, true) {
                        Some(([0, 0], 0, _)) => same += 1,
                        Some(other) => changed.push((name, other)),
                        None => {}
                    }
                }
            }
        }
        assert!(changed.is_empty(), "{changed:#?}");
        assert!(same > 150, "only {same} movies were checked");
    }
}

/// How a movie's sockets are answered: as the owner asked (`--tcp-connections` or File > Open),
/// for every movie. Without that the game connects to its servers, and any other movie asks.
fn socket_mode(asked_for: Option<SocketMode>, is_host_movie: bool) -> SocketMode {
    asked_for.unwrap_or(if is_host_movie {
        SocketMode::Allow
    } else {
        SocketMode::Ask
    })
}

/// BeastQuest: the game's servers are on the internet, so the game is connected to internet
/// addresses only. (The relay in front of a proxy is the app's own connection.)
fn with_reach_of_the_movie<F: FutureSpawner<ruffle_core::loader::Error>, I: NavigatorInterface>(
    navigator: ExternalNavigatorBackend<F, I>,
    is_host_movie: bool,
) -> ExternalNavigatorBackend<F, I> {
    if is_host_movie {
        navigator.with_public_addresses_only()
    } else {
        navigator
    }
}

#[cfg(test)]
mod low_memory_tests {
    use super::*;
    use ruffle_render::tessellator::{edge_mode, flash_aa_switch};

    #[test]
    fn quality_drops_only_where_it_cannot_change_shared_edges() {
        let low = StageQuality::Low;
        for had in [StageQuality::High, StageQuality::Best, StageQuality::Medium] {
            // Flash-style edges: the quality, and so every tab's edge mode, stays.
            let mut saved = None;
            assert_eq!(low_memory_quality(true, had, &mut saved, true), None);
            assert_eq!(low_memory_quality(false, had, &mut saved, true), None);
            assert_eq!(saved, None);
            // MSAA: edges are Off at every quality, and Low drops the multisampling.
            assert_eq!(low_memory_quality(true, had, &mut saved, false), Some(low));
            assert_eq!(low_memory_quality(false, low, &mut saved, false), Some(had));
            assert_eq!(saved, None);
            // Changed by the game while the mode was on: that change stays.
            low_memory_quality(true, had, &mut saved, false);
            assert_eq!(low_memory_quality(false, StageQuality::Medium, &mut saved, false), None);
        }
        // At Low already (the game's choice): nothing lowered, nothing given back.
        let mut saved = None;
        assert_eq!(low_memory_quality(true, low, &mut saved, false), None);
        assert_eq!(low_memory_quality(false, low, &mut saved, false), None);
    }

    #[test]
    fn turning_low_memory_on_and_off_never_touches_the_tessellator_flags() {
        let player = ruffle_core::PlayerBuilder::new().with_quality(StageQuality::High).build();
        let mut player = player.lock().unwrap();
        let mut saved = None;
        let (aa, edges) = (flash_aa_switch(), edge_mode());
        apply_low_memory(&mut player, true, &mut saved, aa);
        let expected = if aa { StageQuality::High } else { StageQuality::Low };
        assert_eq!(player.quality(), expected);
        assert_eq!((flash_aa_switch(), edge_mode()), (aa, edges), "edges are shared by every tab");
        apply_low_memory(&mut player, false, &mut saved, aa);
        assert_eq!(player.quality(), StageQuality::High);
        assert_eq!((flash_aa_switch(), edge_mode()), (aa, edges));
    }

    /// With Flash-style edges the stage quality is the player's or AQW's own choice: turning
    /// low-memory mode on or off leaves it as it is.
    #[test]
    fn flash_style_edges_keep_the_quality_the_game_chose() {
        for chosen in [StageQuality::High, StageQuality::Medium, StageQuality::Best] {
            let player = ruffle_core::PlayerBuilder::new().with_quality(chosen).build();
            let mut player = player.lock().unwrap();
            let mut saved = None;
            apply_low_memory(&mut player, true, &mut saved, true);
            assert_eq!(player.quality(), chosen, "on");
            apply_low_memory(&mut player, false, &mut saved, true);
            assert_eq!(player.quality(), chosen, "off");
        }
    }

    /// With MSAA, low-memory mode drops to Low, and turning it off gives back the quality the
    /// tab had when it was turned on (the game's or the player's choice), never the launch
    /// default (High, or Low on a software adapter).
    #[test]
    fn msaa_turning_off_gives_back_the_quality_the_tab_had() {
        for had in [StageQuality::Medium, StageQuality::High, StageQuality::Best] {
            let player = ruffle_core::PlayerBuilder::new().with_quality(had).build();
            let mut player = player.lock().unwrap();
            let mut saved = None;
            apply_low_memory(&mut player, true, &mut saved, false);
            assert_eq!(player.quality(), StageQuality::Low);
            apply_low_memory(&mut player, false, &mut saved, false);
            assert_eq!(player.quality(), had);
        }
    }

    #[test]
    fn showing_another_tab_trims_a_low_memory_tab_it_covers() {
        let low = |i: usize| i == 0;
        assert_eq!(covered_low_memory_tab(0, 1, low), Some(0), "a switch, a new tab or a launch");
        assert_eq!(covered_low_memory_tab(0, 0, low), None, "still shown");
        assert_eq!(covered_low_memory_tab(1, 2, low), None, "a normal tab keeps what it drew");
    }

    /// Background lowering ending while low-memory mode is on (MSAA) leaves the tab at Low and
    /// hands its quality to the mode, which gives it back when turned off.
    #[test]
    fn a_background_restore_does_not_undo_low_memory_mode() {
        let mut saved = None;
        assert!(hand_over_background_quality(true, false, &mut saved, StageQuality::High));
        assert_eq!(saved, Some(StageQuality::High));
        // Turned off later, still at Low: the tab gets that quality back.
        assert_eq!(low_memory_quality(false, StageQuality::Low, &mut saved, false), Some(StageQuality::High));
        // The mode saved its own already: that one stays.
        let mut own = Some(StageQuality::Medium);
        assert!(hand_over_background_quality(true, false, &mut own, StageQuality::High));
        assert_eq!(own, Some(StageQuality::Medium));
        // Not in the mode, or Flash-style edges (the mode never lowers then): the restore runs.
        let mut none = None;
        assert!(!hand_over_background_quality(false, false, &mut none, StageQuality::High));
        assert!(!hand_over_background_quality(true, true, &mut none, StageQuality::High));
        assert_eq!(none, None);
    }

    /// The CPU renderer turns the Flash-style switch off, but its edges are exact at any
    /// quality: low-memory mode keeps the game's quality there, as with Flash-style edges.
    #[test]
    fn under_the_cpu_renderer_low_memory_keeps_the_quality() {
        let own = crate::mugetsu::smooth_edges_for(false, true);
        for had in [StageQuality::High, StageQuality::Best, StageQuality::Medium] {
            let mut saved = None;
            assert_eq!(low_memory_quality(true, had, &mut saved, own), None, "{had:?}");
            assert_eq!(low_memory_quality(false, had, &mut saved, own), None);
            assert_eq!(saved, None);
        }
        let mut none = None;
        assert!(!hand_over_background_quality(true, own, &mut none, StageQuality::High));
        assert_eq!(none, None);
    }

    /// The tab, the background lowering and the window all ask the renderer in use, never the
    /// Flash-style switch alone (which the CPU renderer turns off).
    #[test]
    fn the_renderer_in_use_is_asked_never_a_switch_or_default() {
        let code = include_str!("player.rs").split("#[cfg(test)]").next().unwrap_or_default();
        assert!(!code.contains("cpu_renderer_note(ruffle_render_software::default_partial_redraw_enabled())"));
        for (file, src) in [("player.rs", include_str!("player.rs")), ("app.rs", include_str!("app.rs"))] {
            let code = src.split("#[cfg(test)]").next().unwrap_or(src);
            assert!(!code.contains("tessellator::flash_aa_switch()"), "{file} reads flash_aa alone");
        }
    }

    struct Pixels;

    impl ruffle_render_software::SoftwareTarget for Pixels {
        fn resize(&mut self, _width: u32, _height: u32) {}
        fn present_rgba(&mut self, _w: u32, _h: u32, _y: u32, _rows: u32, _rgba: &[u8]) {}
    }

    /// Low-memory mode trims the CPU renderer too, where memory matters most.
    #[test]
    fn low_memory_trims_the_cpu_renderer() {
        let dims = ruffle_render::backend::ViewportDimensions { width: 64, height: 48, scale_factor: 1.0 };
        let mut soft = ruffle_render_software::SoftwareRenderBackend::new(Pixels, dims);
        assert_eq!(trim_renderer::<Pixels>(&mut soft), Some(Trimmed::Cpu));
        let mut other = ruffle_render::backend::null::NullRenderer::new(dims);
        assert_eq!(trim_renderer::<Pixels>(&mut other), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_core::backend::navigator::{NavigatorBackend, Request};

    #[derive(Clone)]
    struct NoWindow;

    impl NavigatorInterface for NoWindow {
        fn navigate_to_website(&self, _url: Url) {}

        async fn open_file(&self, _path: &std::path::Path) -> std::io::Result<std::fs::File> {
            Err(std::io::ErrorKind::PermissionDenied.into())
        }

        async fn confirm_socket(&self, _host: &str, _port: u16) -> bool {
            false
        }
    }

    struct NoTasks;

    impl<E> FutureSpawner<E> for NoTasks {
        fn spawn(&self, _future: OwnedFuture<(), E>) {}
    }

    /// Whether a movie's web request reaches a server on this Mac: one of this test's own.
    fn reaches_this_mac(is_host_movie: bool) -> bool {
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("local server");
        server.set_nonblocking(true).expect("nonblocking");
        let address = server.local_addr().expect("address");
        let url = Url::parse("https://example.com/movie.swf").expect("url");
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let _guard = runtime.enter();
        let navigator = ExternalNavigatorBackend::new(
            url.clone(),
            None,
            None,
            NoTasks,
            None,
            false,
            HashSet::new(),
            SocketMode::Deny,
            Rc::new(PlayingContent::DirectFile(ContentDescriptor {
                url,
                root_content_path: None,
            })),
            NoWindow,
        );
        let request = Request::get(format!("http://{address}/"));
        let answer = with_reach_of_the_movie(navigator, is_host_movie).fetch(request);
        // (The server never answers, so a request that does go out ends here.)
        let _ = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), answer).await.is_ok()
        });
        server.accept().is_ok()
    }

    #[test]
    fn the_game_does_not_reach_this_mac() {
        assert!(!reaches_this_mac(true));
        // (Another movie's request does, so the check above can tell.)
        assert!(reaches_this_mac(false));
    }

    #[test]
    fn only_the_game_connects_without_a_question() {
        assert!(matches!(socket_mode(None, true), SocketMode::Allow));
        assert!(matches!(socket_mode(None, false), SocketMode::Ask));
        // What the owner asked for counts for every movie.
        for is_host_movie in [true, false] {
            let mode = |asked_for| socket_mode(Some(asked_for), is_host_movie);
            assert!(matches!(mode(SocketMode::Allow), SocketMode::Allow));
            assert!(matches!(mode(SocketMode::Ask), SocketMode::Ask));
            assert!(matches!(mode(SocketMode::Deny), SocketMode::Deny));
        }
    }
}
