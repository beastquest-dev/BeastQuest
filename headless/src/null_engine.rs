//! Turu-style Headless Ruffle engine: runs `grimlite.swf` -> AQW `Game.swf` with
//! `NullRenderer` (0% GPU, no window, no sound, 2 FPS once in-game).

use grimlite_bot::Bot;
use grimlite_bot::host::FlashArg;
use grimlite_frontend::capture::CaptureNavigator;
use grimlite_frontend::external::GrimliteExternalInterface;
use grimlite_frontend::ruffle_host::{FlashCallRequest, RuffleFlashHost, answer_flash_call};
use ruffle_core::backend::navigator::{OwnedFuture, SocketMode};
use ruffle_core::backend::ui::NullUiBackend;
use ruffle_core::config::Letterbox;
use ruffle_core::{FloatDuration, LoadBehavior, PlayerBuilder};
use ruffle_frontend_utils::backends::navigator::{
    ExternalNavigatorBackend, FutureSpawner, NavigatorInterface,
};
use ruffle_frontend_utils::backends::storage::DiskStorageBackend;
use ruffle_frontend_utils::content::{ContentDescriptor, PlayingContent};
use ruffle_render::backend::ViewportDimensions;
use ruffle_render::backend::null::NullRenderer;
use ruffle_render::quality::StageQuality;
use std::collections::HashSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use url::Url;

const STAGE_W: u32 = 958;
const STAGE_H: u32 = 550;
/// 8 MB stack for Ruffle AVM2 execution on non-main threads (prevents 512KB macOS / 1MB Windows stack overflows).
const RUFFLE_THREAD_STACK_SIZE: usize = 8 * 1024 * 1024;
/// Periodic sweep interval for unused SWF libraries & allocator pages during overnight multi-account runs.
const HEADLESS_MEMORY_SWEEP_EVERY: Duration = Duration::from_secs(300);
/// Maximum idle wakeup slice between frames; incoming events still wake immediately.
const IDLE_RECV_SLICE: Duration = Duration::from_millis(200);

/// Single shared lightweight Tokio runtime for all headless tabs (avoids spawning N * CPU-cores threads).
fn shared_tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("grimlite-headless-io")
            .enable_all()
            .build()
            .expect("shared headless tokio runtime")
    })
}

enum EngineEvent {
    TaskPoll(async_task::Runnable),
    FlashCall(FlashCallRequest),
    Stop,
}

struct Executor {
    sender: Sender<EngineEvent>,
}

impl<E: std::error::Error + 'static> FutureSpawner<E> for Executor {
    fn spawn(&self, future: OwnedFuture<(), E>) {
        let future = async {
            let _ = future.await;
        };
        let sender = self.sender.clone();
        let schedule = move |task| {
            if let Err(err) = sender.send(EngineEvent::TaskPoll(task)) {
                // `spawn_local` Runnables panic if dropped on another thread (e.g. a Tokio I/O
                // worker waking a socket/HTTP future after this headless tab's engine exited).
                std::mem::forget(err);
            }
        };
        let (runnable, task) = async_task::spawn_local(future, schedule);
        task.detach();
        runnable.schedule();
    }
}

/// No window, so no questions: the game gets its own movie and no other file.
#[derive(Clone)]
struct NoDialogs {
    host_movie: PathBuf,
}

impl NavigatorInterface for NoDialogs {
    fn navigate_to_website(&self, _url: Url) {}

    async fn open_file(&self, path: &Path) -> std::io::Result<File> {
        // The host movie is a plain file, and it is the one path that is ever opened.
        let is_plain_file = std::fs::symlink_metadata(&self.host_movie)?.is_file();
        if !is_plain_file || path.canonicalize()? != self.host_movie.canonicalize()? {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        File::open(&self.host_movie)
    }

    async fn confirm_socket(&self, _host: &str, _port: u16) -> bool {
        true
    }
}

/// The game's servers are on the internet, so the game is connected to internet addresses only.
/// (The relay in front of a proxy is the app's own connection.)
fn for_the_game<F: FutureSpawner<ruffle_core::loader::Error>>(
    navigator: ExternalNavigatorBackend<F, NoDialogs>,
) -> ExternalNavigatorBackend<F, NoDialogs> {
    navigator.with_public_addresses_only()
}

pub struct HeadlessEngine {
    running: Arc<AtomicBool>,
    sender: Sender<EngineEvent>,
}

impl HeadlessEngine {
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::Release);
        let _ = self.sender.send(EngineEvent::Stop);
    }

    /// Spawns a Ruffle `NullRenderer` thread, loads `grimlite.swf` -> AQW, and logs in automatically.
    pub fn spawn(
        bot: Arc<Bot>,
        username: String,
        password: String,
        server_name: String,
    ) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let (sender, events) = mpsc::channel::<EngineEvent>();

        let run_flag = running.clone();
        let engine_sender = sender.clone();
        let bot_engine = bot.clone();

        let _ = std::thread::Builder::new()
            .name(format!("grimlite-null-ruffle-{}", sanitize_dir_name(&username)))
            .stack_size(RUFFLE_THREAD_STACK_SIZE)
            .spawn(move || {
                ruffle_core::set_show_all_apis(true);
                ruffle_core::set_forgiving_removal(true);
                let _guard = shared_tokio_runtime().enter();

                bot_engine.set_game_loaded(false);
                bot_engine.state.reset_session();
                bot_engine
                    .logs
                    .push_debug("[Headless] Starting Ruffle NullRenderer (0% GPU)...");

                let swf_path = ensure_host_swf();
                let Ok(movie_url) = Url::from_file_path(&swf_path) else {
                    bot_engine
                        .logs
                        .push_debug("[Headless] Invalid host SWF path");
                    run_flag.store(false, Ordering::Release);
                    return;
                };

                let content = PlayingContent::DirectFile(ContentDescriptor {
                    url: movie_url.clone(),
                    root_content_path: None,
                });

                let inner_nav = for_the_game(ExternalNavigatorBackend::new(
                    movie_url.clone(),
                    None,
                    None,
                    Executor {
                        sender: engine_sender.clone(),
                    },
                    // BeastQuest: the saved proxy, through the gate; never direct when one is set.
                    grimlite_bot::privacy::launch_proxy(None),
                    false,
                    HashSet::new(),
                    SocketMode::Allow,
                    Rc::new(content),
                    NoDialogs {
                        host_movie: swf_path,
                    },
                ));
                let navigator = CaptureNavigator::new(inner_nav, Some(bot_engine.capture.clone()));

                let renderer = NullRenderer::new(ViewportDimensions {
                    width: STAGE_W,
                    height: STAGE_H,
                    scale_factor: 1.0,
                });

                let storage_dir = data_dir()
                    .join("shared_objects")
                    .join(sanitize_dir_name(&username));
                let _ = std::fs::create_dir_all(&storage_dir);

                let player = PlayerBuilder::new()
                    .with_navigator(navigator)
                    .with_renderer(renderer)
                    .with_storage(Box::new(DiskStorageBackend::new(storage_dir)))
                    .with_ui(NullUiBackend::new())
                    .with_external_interface(Box::new(GrimliteExternalInterface::new(
                        bot_engine.clone(),
                    )))
                    .with_autoplay(true)
                    .with_letterbox(Letterbox::On)
                    .with_quality(StageQuality::Low)
                    .with_load_behavior(LoadBehavior::Streaming)
                    .with_player_version(Some(9))
                    .with_max_execution_duration(Duration::MAX)
                    .build();

                // Connect Rust -> Flash marshalling onto this engine thread
                let dispatch_sender = engine_sender.clone();
                let flash_host = Arc::new(RuffleFlashHost::new(
                    std::thread::current().id(),
                    move |req| {
                        dispatch_sender
                            .send(EngineEvent::FlashCall(req))
                            .map_err(|_| "headless engine stopped".to_string())
                    },
                ));
                bot_engine.set_host(flash_host);

                if let Ok(mut guard) = player.lock() {
                    guard.set_mouse_in_stage(false);
                    guard.fetch_root_movie(movie_url.to_string(), vec![], Box::new(|_| {}));
                }

                // Spawn auto-login helper thread (waits for Game.swf -> login -> clickServer -> 2 FPS)
                spawn_auto_login(
                    bot_engine.clone(),
                    run_flag.clone(),
                    username,
                    password,
                    server_name,
                );

                // Main windowless tick loop
                let mut last_tick = Instant::now();
                let mut last_memory_sweep = Instant::now();
                while run_flag.load(Ordering::Acquire) {
                    let now = Instant::now();
                    let next_frame = if let Ok(mut p) = player.lock() {
                        p.tick(FloatDuration::from_std(now.duration_since(last_tick)));
                        if bot_engine.is_logged_in()
                            && now.duration_since(last_memory_sweep) >= HEADLESS_MEMORY_SWEEP_EVERY
                        {
                            last_memory_sweep = now;
                            let (freed_libs, _) = p.free_unused_libraries_now();
                            // SAFETY: returns unused mimalloc pages for this account thread.
                            unsafe { libmimalloc_sys::mi_collect(false) };
                            if freed_libs > 0 {
                                bot_engine.logs.push_debug(format!(
                                    "[Headless] Swept {freed_libs} unused SWF libraries"
                                ));
                            }
                        }
                        now + p.time_til_next_frame()
                    } else {
                        now + Duration::from_millis(50)
                    };
                    last_tick = now;

                    loop {
                        let wait = next_frame
                            .saturating_duration_since(Instant::now())
                            .min(IDLE_RECV_SLICE);
                        match events.recv_timeout(wait) {
                            Ok(EngineEvent::TaskPoll(task)) => {
                                task.run();
                            }
                            Ok(EngineEvent::FlashCall(req)) => {
                                if let Ok(mut p) = player.lock() {
                                    answer_flash_call(Some(&mut p), req);
                                } else {
                                    answer_flash_call(None, req);
                                }
                            }
                            Ok(EngineEvent::Stop) => {
                                run_flag.store(false, Ordering::Release);
                                break;
                            }
                            Err(RecvTimeoutError::Timeout) => {
                                if Instant::now() >= next_frame || !run_flag.load(Ordering::Acquire)
                                {
                                    break;
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => {
                                run_flag.store(false, Ordering::Release);
                                break;
                            }
                        }
                    }
                }

                bot_engine.stop_bot();
                bot_engine.set_game_loaded(false);
                drop(player);
                // SAFETY: force-return this stopped account thread's freed pages to the OS.
                unsafe { libmimalloc_sys::mi_collect(true) };
                bot_engine
                    .logs
                    .push_debug("[Headless] NullRenderer stopped");
            });

        Self { running, sender }
    }
}

fn spawn_auto_login(
    bot: Arc<Bot>,
    running: Arc<AtomicBool>,
    username: String,
    password: String,
    server_name: String,
) {
    let _ = std::thread::Builder::new()
        .name("grimlite-headless-login".into())
        .spawn(move || {
            // 1. Wait for Game.swf to finish loading
            let start = Instant::now();
            while running.load(Ordering::Acquire) && !bot.is_game_loaded() {
                if start.elapsed() > Duration::from_secs(45) {
                    bot.logs
                        .push_debug("[Headless] Timeout waiting for Game.swf");
                    return;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            if !running.load(Ordering::Acquire) {
                return;
            }
            std::thread::sleep(Duration::from_millis(800));

            let Some(flash) = bot.flash() else {
                return;
            };

            // 2. Invoke AQW's native game.login(user, pass)
            bot.logs
                .push_debug(format!("[Headless] Logging in as `{username}`..."));
            let _ = flash.call_bool(
                "login",
                &[FlashArg::from(username.as_str()), FlashArg::from(password.as_str())],
            );

            // 3. Wait for server list and click selected server
            let srv_start = Instant::now();
            let mut clicked = false;
            while running.load(Ordering::Acquire) && srv_start.elapsed() < Duration::from_secs(30) {
                if flash.call_bool("isLoggedIn", &[]).unwrap_or(false) {
                    break;
                }
                if !clicked
                    && flash
                        .call_bool("clickServer", &[FlashArg::from(server_name.as_str())])
                        .unwrap_or(false)
                {
                    clicked = true;
                    bot.logs
                        .push_debug(format!("[Headless] Connecting to server `{server_name}`..."));
                }
                std::thread::sleep(Duration::from_millis(400));
            }

            // 4. Once in-game, drop stage FPS to 2 FPS (Turu headless optimization)
            let join_start = Instant::now();
            while running.load(Ordering::Acquire) && join_start.elapsed() < Duration::from_secs(30)
            {
                if flash.call_bool("isLoggedIn", &[]).unwrap_or(false) {
                    let mut opts = bot.options.get();
                    opts.fps = 2;
                    opts.lag_killer = true;
                    opts.disable_animations = true;
                    opts.skip_cutscenes = true;
                    bot.apply_options(opts);
                    bot.logs.push_debug(format!(
                        "[Headless] Connected to `{server_name}` (2 FPS low-CPU mode active)"
                    ));
                    return;
                }
                std::thread::sleep(Duration::from_millis(400));
            }
        });
}

fn sanitize_dir_name(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned
    }
}

fn data_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("BeastQuest")
}

fn ensure_host_swf() -> PathBuf {
    let dir = data_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("grimlite.swf");
    let up_to_date = std::fs::read(&path).is_ok_and(|b| b == grimlite_bot::HOST_SWF);
    if !up_to_date {
        let _ = std::fs::write(&path, grimlite_bot::HOST_SWF);
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_core::backend::navigator::{NavigatorBackend, Request};

    /// An empty folder of this test's own, with a host movie and another file in it.
    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("beastquest-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("folder");
        std::fs::write(dir.join("grimlite.swf"), "movie").expect("host movie");
        std::fs::write(dir.join("other.txt"), "other").expect("other file");
        dir
    }

    #[test]
    fn only_the_host_movie_opens() {
        let dir = folder("headless-files");
        let dialogs = NoDialogs {
            host_movie: dir.join("grimlite.swf"),
        };
        let opens = |path: PathBuf| {
            shared_tokio_runtime()
                .block_on(dialogs.open_file(&path))
                .is_ok()
        };
        assert!(opens(dir.join("grimlite.swf")));
        assert!(!opens(dir.join("other.txt")));
        assert!(!opens(dir.join("grimlite.swf/../other.txt")));
        #[cfg(unix)]
        {
            std::fs::remove_file(dir.join("grimlite.swf")).expect("removed");
            std::os::unix::fs::symlink(dir.join("other.txt"), dir.join("grimlite.swf"))
                .expect("link");
            assert!(!opens(dir.join("grimlite.swf")));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_game_is_refused_a_server_on_this_mac() {
        // A server of this test's own: it must never hear from the game.
        let server = std::net::TcpListener::bind("127.0.0.1:0").expect("local server");
        server.set_nonblocking(true).expect("nonblocking");
        let port = server.local_addr().expect("address").port();

        let dir = folder("headless-address");
        let host_movie = dir.join("grimlite.swf");
        let url = Url::from_file_path(&host_movie).expect("url");
        let (sender, _events) = mpsc::channel();
        let _guard = shared_tokio_runtime().enter();
        let navigator = for_the_game(ExternalNavigatorBackend::new(
            url.clone(),
            None,
            None,
            Executor { sender },
            None,
            false,
            HashSet::new(),
            SocketMode::Allow,
            Rc::new(PlayingContent::DirectFile(ContentDescriptor {
                url,
                root_content_path: None,
            })),
            NoDialogs { host_movie },
        ));
        let request = Request::get(format!("http://127.0.0.1:{port}/"));
        // (The server never answers, so a request that does go out ends here too.)
        let answer = shared_tokio_runtime().block_on(async {
            tokio::time::timeout(Duration::from_secs(2), navigator.fetch(request)).await
        });
        assert!(matches!(answer, Ok(Err(_))));
        assert!(server.accept().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
