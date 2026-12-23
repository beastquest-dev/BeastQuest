//! A PNG of the app's own window, read back from the GPU: the frame the window shows is drawn a
//! second time into a texture of its own, copied into a buffer, and read on the thread that
//! asked (never the main or present thread). No Screen Recording permission is involved.
//!
//! Flow: a control worker puts a reply channel in the `CaptureSlot` and asks the window for a
//! frame; the window builds one at once, visible or not; `GuiController::render` takes the
//! capture, refuses at once when a window shows a secret or a route detail
//! (`admit_window_capture`), otherwise hands it with the frame to `present_frame`, which records
//! the copy and answers with a `Captured`; the worker turns that into a PNG (`to_png`). When the
//! window is not being presented (covered, minimized, display asleep, Mac locked) or its surface
//! gives no frame, the frame is drawn only into the capture's own texture (`capture_offscreen`),
//! so the answer never waits on the screen.
//!
//! BeastQuest also takes a picture of ONE tab's game alone (`capture_tab`), for stall evidence,
//! alerts and the phone: on the main thread, the tab's game picture is drawn now into that
//! tab's own texture (its `MovieView`, shown tab or not) and that texture is copied out. No UI
//! pass runs and the window is not involved, so no BeastQuest window, menu or other tab can be
//! in it, and it works the same while the window is minimized, covered, or the display asleep.
//! Where frames are submitted from a present thread, the copy is submitted there behind the
//! picture and answered from there, so the main thread never waits for a present either.
//! It is refused while the tab shows the game's login or server screen (`GameScreen`).
//!
//! Every failure says why in one line, `no screenshot: <reason>`; none is an empty image.

use crate::gui::{MovieView, MovieViewSoftwareTarget};
use grimlite_egui::screen_secrets::ScreenSecret;
use ruffle_core::Player;
use ruffle_core::external::Value as ExternalValue;
use ruffle_render::backend::RenderBackend;
use ruffle_render_wgpu::backend::WgpuRenderBackend;
use ruffle_render_wgpu::descriptors::Descriptors;
use ruffle_render_wgpu::present::PresentThread;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the window answers a capture with.
pub type CaptureResult = Result<Captured, CaptureError>;

/// The longest reason a refusal gives (text from wgpu or the game is cut there).
const MAX_REASON: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// A window shows a secret or a route detail (a picture of the whole window only).
    SecretOnScreen(ScreenSecret),
    /// The tab shows the game's login or server screen, or has no game loaded (a picture of
    /// one tab's game).
    NotInGame(GameScreen),
    /// There is no tab with this id.
    NoTab(u64),
    /// No frame was drawn or read back in time.
    TimedOut(String),
    /// The window is closing, or a newer request took this one's place.
    Gone(String),
    Failed(String),
}

impl std::fmt::Display for CaptureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self {
            Self::SecretOnScreen(secret) => secret.reason().to_string(),
            Self::NotInGame(screen) => screen.reason().to_string(),
            Self::NoTab(tab) => format!("there is no tab {tab}"),
            Self::TimedOut(m) | Self::Gone(m) | Self::Failed(m) => m.clone(),
        };
        write!(f, "no screenshot: {}", one_line(&reason))
    }
}

/// `text` on one line (runs of white space, line breaks included, become one space), at most
/// `MAX_REASON` characters.
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    if out.is_empty() {
        out.push_str("for no stated reason");
    }
    if out.chars().count() > MAX_REASON {
        out = out.chars().take(MAX_REASON - 3).collect::<String>() + "...";
    }
    out
}

/// What a tab's game shows, as far as a picture of it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameScreen {
    /// In a map, past the login and server screens: the picture may be taken.
    InWorld,
    /// The login or server screen, or on the way from them into a map: the login form shows
    /// the account name (and may show a password being typed), so no picture.
    LoginOrServers,
    /// The game has not loaded, or did not answer.
    NotLoaded,
}

impl GameScreen {
    /// Reads the game's own state answer (the host SWF's `getPlayerState`, from
    /// `StateReader.readPlayerState`). Its `loggedIn` is true only while the game is connected
    /// and has a world with the player's avatar in it, which the login and server screens do not
    /// have. Anything else (no answer, not JSON, no `loggedIn`) counts as not loaded. It is one
    /// of the two reads a picture needs (see [`GameScreen::from_reads`]).
    ///
    /// Unconfirmed against the live game: that `loggedIn` reads false on both the login screen
    /// and the server list (read from the host code, not seen in the game). This function is the
    /// one place to correct it.
    pub fn from_state_json(raw: &str) -> Self {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(raw.trim()) else {
            return Self::NotLoaded;
        };
        match value.get("loggedIn").and_then(serde_json::Value::as_bool) {
            Some(true) => Self::InWorld,
            Some(false) => Self::LoginOrServers,
            None => Self::NotLoaded,
        }
    }

    /// The screen from the game's two answers, read apart: its state answer (`state`, see
    /// [`GameScreen::from_state_json`]; `None` when it gave none) and whether its login
    /// screen's object is there (`login`, see [`LOGIN_SCREEN_OBJECT`]). In a map only when the
    /// state says logged in AND the login screen's object is gone: the login or server screen
    /// being drawn refuses whatever the state says (a connection and an avatar can outlive the
    /// world, as on a disconnect), and a game that does not say counts as not loaded.
    pub fn from_reads(state: Option<&str>, login: LoginScreen) -> Self {
        if login == LoginScreen::Up {
            return Self::LoginOrServers;
        }
        match state.map_or(Self::NotLoaded, Self::from_state_json) {
            Self::InWorld if login == LoginScreen::Gone => Self::InWorld,
            Self::InWorld => Self::NotLoaded,
            other => other,
        }
    }

    /// The screen as the game says it now (`fresh`) and as the tab's last state read said
    /// (`cached_in_world`, `Bot::is_logged_in`): in a map only when both say so, so a read a
    /// moment old cannot let a picture of the login screen through, nor the other way round.
    pub fn combine(fresh: Self, cached_in_world: bool) -> Self {
        match fresh {
            Self::InWorld if !cached_in_world => Self::LoginOrServers,
            other => other,
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::InWorld => "the tab is in a map",
            Self::LoginOrServers => {
                "the tab shows the game's login or server screen; log in and join a map first"
            }
            Self::NotLoaded => "the tab's game has not loaded yet",
        }
    }
}

/// The game object that is the login and server screen: it holds the account name field
/// (`ni`), the password field (`pi`) and the server list (`sl`), so it is there while either
/// screen is drawn and gone (null) in a map. The host reads this same object for both screens
/// (`Main.as` when it reads the login form and clicks a server, `AutoRelogin.as`, which goes
/// back to the login screen when it is null), and other clients decide "at the login screen"
/// by it too.
///
/// Unconfirmed against the live game: that it is null in every map and there on both the
/// login and the server screen (read from the host code, not seen in the game). This constant
/// and [`GameScreen::from_reads`] are the one place to correct it.
pub const LOGIN_SCREEN_OBJECT: &str = "mcLogin";

/// What the game answers when asked whether its login screen's object is there (the host's
/// `isNull` of [`LOGIN_SCREEN_OBJECT`], which says "true" for null and "false" for there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginScreen {
    /// The object is there: the login or server screen is drawn.
    Up,
    /// The object is null (or, as the host answers on any error, could not be read).
    Gone,
    /// No answer, or one that is neither: the host is not in.
    NoAnswer,
}

impl LoginScreen {
    pub fn from_is_null(answer: &ExternalValue) -> Self {
        let is_null = match answer {
            ExternalValue::Bool(b) => Some(*b),
            ExternalValue::String(s) => match s.trim() {
                t if t.eq_ignore_ascii_case("true") => Some(true),
                t if t.eq_ignore_ascii_case("false") => Some(false),
                _ => None,
            },
            _ => None,
        };
        match is_null {
            Some(true) => Self::Gone,
            Some(false) => Self::Up,
            None => Self::NoAnswer,
        }
    }
}

/// The screen tab `player` shows right now (main thread, the tab's player locked): the game is
/// asked directly, twice (its state, and whether its login screen's object is there, see
/// [`GameScreen::from_reads`]), and that is combined with the tab's last state read (see
/// [`GameScreen::combine`]). Only the fixed object name is ever asked about.
pub fn read_game_screen(player: &mut Player, cached_in_world: bool) -> GameScreen {
    read_game_screen_by(
        |name, args| player.call_internal_interface(name, args),
        cached_in_world,
    )
}

/// [`read_game_screen`], asking the game through `call` (name and arguments of a host call).
fn read_game_screen_by(
    mut call: impl FnMut(&str, Vec<ExternalValue>) -> ExternalValue,
    cached_in_world: bool,
) -> GameScreen {
    let state = match call("getPlayerState", Vec::new()) {
        ExternalValue::String(json) => Some(json),
        _ => None,
    };
    let login = LoginScreen::from_is_null(&call(
        "isNull",
        vec![ExternalValue::String(LOGIN_SCREEN_OBJECT.into())],
    ));
    GameScreen::combine(GameScreen::from_reads(state.as_deref(), login), cached_in_world)
}

fn replaced() -> CaptureError {
    CaptureError::Gone("a newer screenshot request replaced this one".into())
}

/// A frame copied into a buffer the GPU fills once `index` is done.
pub struct Captured {
    pub device: wgpu::Device,
    pub buffer: wgpu::Buffer,
    pub index: wgpu::SubmissionIndex,
    pub width: u32,
    pub height: u32,
    pub padded_bytes_per_row: u32,
    pub bgra: bool,
}

/// The one capture waiting for the next frame.
#[derive(Default)]
pub struct CaptureSlot {
    pending: Mutex<Option<SyncSender<CaptureResult>>>,
}

impl CaptureSlot {
    /// Asks for the next frame. A request still waiting is answered with an error: only the
    /// newest is kept.
    pub fn request(&self, reply: SyncSender<CaptureResult>) {
        let old = self.lock().replace(reply);
        if let Some(old) = old {
            let _ = old.try_send(Err(replaced()));
        }
    }

    /// The waiting capture, for the frame being built.
    pub fn take(self: &Arc<Self>) -> Option<PendingCapture> {
        let reply = self.lock().take()?;
        Some(PendingCapture {
            reply: Some(reply),
            slot: Arc::clone(self),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<SyncSender<CaptureResult>>> {
        self.pending.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// A capture travelling with one frame. A frame that is never drawn (skipped, superseded)
/// puts it back for the next one, unless a newer request took its place.
pub struct PendingCapture {
    reply: Option<SyncSender<CaptureResult>>,
    slot: Arc<CaptureSlot>,
}

impl PendingCapture {
    pub fn answer(mut self, result: CaptureResult) {
        if let Some(reply) = self.reply.take() {
            // (The asker may have timed out and gone: nothing to do then.)
            let _ = reply.try_send(result);
        }
    }
}

impl Drop for PendingCapture {
    fn drop(&mut self) {
        let Some(reply) = self.reply.take() else {
            return;
        };
        let mut pending = self.slot.lock();
        if pending.is_none() {
            *pending = Some(reply);
        } else {
            let _ = reply.try_send(Err(replaced()));
        }
    }
}

/// Whether frames of `format` can be captured (4 bytes a pixel, RGBA or BGRA order).
pub fn capturable(format: wgpu::TextureFormat) -> Option<bool> {
    use wgpu::TextureFormat as F;
    match format {
        F::Rgba8Unorm | F::Rgba8UnormSrgb => Some(false),
        F::Bgra8Unorm | F::Bgra8UnormSrgb => Some(true),
        _ => None,
    }
}

/// Bytes in one row of the copy, padded as `copy_texture_to_buffer` requires.
pub fn padded_bytes_per_row(width: u32) -> u32 {
    let unpadded = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    unpadded.div_ceil(align) * align
}

/// Records, into `encoder`, the frame drawn by `draw` into a texture of its own and its copy
/// into a readable buffer. `draw` gets a render pass on that texture.
pub fn record(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    draw: impl FnOnce(&mut wgpu::RenderPass<'static>),
) -> Result<(wgpu::Buffer, u32, bool), CaptureError> {
    let bgra = capturable(format).ok_or_else(|| {
        CaptureError::Failed(format!("the window's pixel format ({format:?}) can't be captured"))
    })?;
    if width == 0 || height == 0 {
        return Err(CaptureError::Failed("the window has no size (minimized?)".into()));
    }
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screenshot"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                label: Some("screenshot pass"),
                ..Default::default()
            })
            .forget_lifetime();
        draw(&mut pass);
    }
    let (buffer, padded) = copy_out(device, encoder, &texture);
    Ok((buffer, padded, bgra))
}

/// Records, into `encoder`, the copy of all of `texture` into a new readable buffer; returns the
/// buffer and its padded row length.
fn copy_out(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
) -> (wgpu::Buffer, u32) {
    let (width, height) = (texture.width(), texture.height());
    let padded = padded_bytes_per_row(width);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("screenshot readback"),
        size: u64::from(padded) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    (buffer, padded)
}

/// The full-window capture waiting for this frame, unless something on screen refuses it
/// (`shown`): then it is answered with that refusal at once and nothing is drawn for it.
pub fn admit_window_capture(
    pending: PendingCapture,
    shown: Option<ScreenSecret>,
) -> Option<PendingCapture> {
    match shown {
        Some(secret) => {
            pending.answer(Err(CaptureError::SecretOnScreen(secret)));
            None
        }
        None => Some(pending),
    }
}

/// A picture of one tab's game alone (main thread, the tab's player locked): refused unless the
/// tab is in a map ([`read_game_screen`]); otherwise drawn now ([`capture_stage`]). Answered
/// through `reply`, at once or from the present thread (see [`capture_stage`]); this thread
/// never waits for the window.
pub fn capture_tab(
    player: &mut Player,
    cached_in_world: bool,
    present: Option<&PresentThread>,
    reply: SyncSender<CaptureResult>,
) {
    let screen = read_game_screen(player, cached_in_world);
    capture_tab_showing(player, screen, present, reply)
}

/// [`capture_tab`] for a tab known to show `screen`: refused before anything is drawn unless
/// that is a map.
pub fn capture_tab_showing(
    player: &mut Player,
    screen: GameScreen,
    present: Option<&PresentThread>,
    reply: SyncSender<CaptureResult>,
) {
    if screen != GameScreen::InWorld {
        let _ = reply.try_send(Err(CaptureError::NotInGame(screen)));
        return;
    }
    capture_stage(player, present, reply)
}

/// Draws `player`'s game picture now into the tab's own texture (its `MovieView`: the shown tab
/// or one behind it, which otherwise is not drawn at all) and records its copy into a readable
/// buffer. Nothing of the UI or the window is drawn, so the window being minimized, covered or
/// asleep changes nothing.
///
/// `present` is the window's present thread, if frames are submitted from one. The picture's
/// own submit is then a job there, behind whatever the window sent before (a present can wait
/// on the screen). The copy is sent there too, right behind the picture, and answers `reply`
/// from there once submitted: so it reaches the GPU after the picture, and this (main) thread
/// never waits for the screen; the asking thread waits, up to its own deadline.
pub fn capture_stage(
    player: &mut Player,
    present: Option<&PresentThread>,
    reply: SyncSender<CaptureResult>,
) {
    player.render();
    let renderer = player.renderer_mut();
    // With a render thread the picture is recorded there (and its submit made, or handed to
    // the present thread, from there): wait until that is done, as every other call to the
    // renderer does. This waits on the render thread, not on the window's present thread.
    ruffle_render_wgpu::render_thread::settle::<MovieView>(renderer);
    let copy = stage_texture(renderer)
        .ok_or_else(|| {
            CaptureError::Failed(
                "this tab's game is drawn by a renderer whose picture can't be read".into(),
            )
        })
        .and_then(|(descriptors, texture)| {
            record_copy(&descriptors.device, &descriptors.queue, &texture)
        });
    match (copy, present) {
        (Ok(copy), Some(present)) => {
            present.run(Box::new(move || {
                let _ = reply.try_send(Ok(copy.submit()));
            }));
        }
        (copy, _) => {
            let _ = reply.try_send(copy.map(RecordedCopy::submit));
        }
    }
}

/// The texture `renderer` draws a tab's game picture into, and the GPU it lives on: the GPU
/// renderer's `MovieView` (behind a render thread or not), or the one the CPU renderer uploads
/// into.
fn stage_texture(renderer: &mut dyn RenderBackend) -> Option<(Arc<Descriptors>, wgpu::Texture)> {
    let gpu = ruffle_render_wgpu::render_thread::with_wgpu_backend(
        renderer,
        |backend: &mut WgpuRenderBackend<MovieView>| {
            (backend.descriptors().clone(), backend.target().texture().clone())
        },
    );
    if gpu.is_some() {
        return gpu;
    }
    let any: &dyn std::any::Any = renderer;
    any.downcast_ref::<ruffle_render_software::SoftwareRenderBackend<MovieViewSoftwareTarget>>()
        .map(|backend| {
            let target = backend.target();
            (target.descriptors().clone(), target.view().texture().clone())
        })
}

/// The copy of a game picture into a readable buffer, recorded but not yet submitted (see
/// [`capture_stage`] for where it is submitted).
pub struct RecordedCopy {
    device: wgpu::Device,
    queue: wgpu::Queue,
    commands: wgpu::CommandBuffer,
    buffer: wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
    bgra: bool,
}

impl RecordedCopy {
    /// Submits the copy (behind everything submitted before it); read it back with [`to_png`].
    pub fn submit(self) -> Captured {
        // (With the render thread, submits from other threads keep out of a surface reconfigure.)
        let _gate = ruffle_render_wgpu::render_thread::submitting();
        let index = self.queue.submit([self.commands]);
        Captured {
            device: self.device,
            buffer: self.buffer,
            index,
            width: self.width,
            height: self.height,
            padded_bytes_per_row: self.padded_bytes_per_row,
            bgra: self.bgra,
        }
    }
}

/// Records the copy of all of `texture` (a game picture) into a readable buffer.
pub fn record_copy(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<RecordedCopy, CaptureError> {
    let format = texture.format();
    let bgra = capturable(format).ok_or_else(|| {
        CaptureError::Failed(format!("the game's pixel format ({format:?}) can't be captured"))
    })?;
    if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
        return Err(CaptureError::Failed("the game's picture can't be copied".into()));
    }
    let (width, height) = (texture.width(), texture.height());
    if width == 0 || height == 0 {
        return Err(CaptureError::Failed("the game has no picture yet".into()));
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("tab picture encoder"),
    });
    let (buffer, padded_bytes_per_row) = copy_out(device, &mut encoder, texture);
    Ok(RecordedCopy {
        device: device.clone(),
        queue: queue.clone(),
        commands: encoder.finish(),
        buffer,
        width,
        height,
        padded_bytes_per_row,
        bgra,
    })
}

/// A capture with no surface at all: `draw` into a texture of its own (see [`record`]), then
/// submit `before` (the UI's buffer uploads) and `encoder` together. Used when the window is not
/// being presented (covered, minimized, display asleep, Mac locked) or the surface could not
/// give a frame: the picture is still the app's own frame, never the screen.
#[allow(clippy::too_many_arguments)]
pub fn capture_offscreen(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    mut encoder: wgpu::CommandEncoder,
    mut before: Vec<wgpu::CommandBuffer>,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
    draw: impl FnOnce(&mut wgpu::RenderPass<'static>),
) -> CaptureResult {
    let (buffer, padded_bytes_per_row, bgra) = record(device, &mut encoder, format, width, height, draw)?;
    before.push(encoder.finish());
    let index = queue.submit(before);
    Ok(Captured {
        device: device.clone(),
        buffer,
        index,
        width,
        height,
        padded_bytes_per_row,
        bgra,
    })
}

/// Reads `captured` back (waiting for the GPU at most until `deadline`) and encodes it as PNG.
/// Runs on the asking thread.
pub fn to_png(captured: Captured, deadline: Instant) -> Result<Vec<u8>, CaptureError> {
    let Captured {
        device,
        buffer,
        index,
        width,
        height,
        padded_bytes_per_row,
        bgra,
    } = captured;
    if width == 0 || height == 0 {
        return Err(CaptureError::Failed("the picture has no size".into()));
    }
    let remaining = |what: &str| {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| CaptureError::TimedOut(format!("timed out waiting for {what}")))
    };
    let (tx, rx) = std::sync::mpsc::channel();
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = tx.send(result);
    });
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: Some(remaining("the GPU")?),
        })
        .map_err(|e| CaptureError::Failed(format!("the GPU did not finish the copy: {e}")))?;
    match rx.recv_timeout(remaining("the copy")?) {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(CaptureError::Failed(format!("the copy couldn't be read: {e}"))),
        Err(_) => return Err(CaptureError::TimedOut("timed out waiting for the copy".into())),
    }
    let pixels = {
        let mapped = slice
            .get_mapped_range()
            .map_err(|e| CaptureError::Failed(format!("the copy couldn't be read: {e:?}")))?;
        unpad(&mapped, width, height, padded_bytes_per_row, bgra)
    };
    buffer.unmap();
    let png = encode_png(pixels, width, height).map_err(CaptureError::Failed)?;
    if png.is_empty() {
        return Err(CaptureError::Failed("the PNG came out empty".into()));
    }
    Ok(png)
}

/// Rows without their padding, in RGBA order.
fn unpad(data: &[u8], width: u32, height: u32, padded: u32, bgra: bool) -> Vec<u8> {
    let row = width as usize * 4;
    let mut out = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let start = y * padded as usize;
        out.extend_from_slice(&data[start..start + row]);
    }
    if bgra {
        for px in out.chunks_exact_mut(4) {
            px.swap(0, 2);
        }
    }
    // The window is opaque: a cleared alpha would make viewers show it see-through.
    for px in out.chunks_exact_mut(4) {
        px[3] = 255;
    }
    out
}

fn encode_png(rgba: Vec<u8>, width: u32, height: u32) -> Result<Vec<u8>, String> {
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| "the copy has the wrong size".to_string())?;
    let mut png = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .map_err(|e| format!("PNG encoding failed: {e}"))?;
    Ok(png.into_inner())
}

/// Waits for the window's answer to a capture request.
pub fn wait_for_frame(
    rx: &std::sync::mpsc::Receiver<CaptureResult>,
    timeout: Duration,
) -> Result<Captured, CaptureError> {
    wait_for_answer(rx, timeout, "the window drew no frame in time")
}

/// Waits for the answer to a picture of one tab's game (see [`capture_tab`]).
pub fn wait_for_tab_picture(
    rx: &std::sync::mpsc::Receiver<CaptureResult>,
    timeout: Duration,
) -> Result<Captured, CaptureError> {
    wait_for_answer(rx, timeout, "the game's picture was not ready in time")
}

fn wait_for_answer(
    rx: &std::sync::mpsc::Receiver<CaptureResult>,
    timeout: Duration,
    late: &str,
) -> Result<Captured, CaptureError> {
    match rx.recv_timeout(timeout) {
        Ok(result) => result,
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Err(CaptureError::TimedOut(late.into())),
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            Err(CaptureError::Gone("the window is closing".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_lose_their_padding_and_bgra_turns_rgba() {
        let padded = padded_bytes_per_row(2);
        assert_eq!(padded, wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let mut data = vec![0u8; padded as usize * 2];
        data[..8].copy_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        data[padded as usize..padded as usize + 8].copy_from_slice(&[7, 8, 9, 0, 10, 11, 12, 0]);
        let out = unpad(&data, 2, 2, padded, true);
        assert_eq!(out, vec![3, 2, 1, 255, 6, 5, 4, 255, 9, 8, 7, 255, 12, 11, 10, 255]);
        let png = encode_png(out, 2, 2).expect("png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    }

    #[test]
    fn a_frame_never_drawn_puts_its_capture_back_and_a_newer_request_wins() {
        let slot = Arc::new(CaptureSlot::default());
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        slot.request(tx);
        drop(slot.take().expect("pending"));
        assert!(slot.take().is_some(), "dropped capture was put back");

        let (tx1, rx1) = std::sync::mpsc::sync_channel(1);
        slot.request(tx1);
        let held = slot.take().expect("pending");
        let (tx2, _rx2) = std::sync::mpsc::sync_channel(1);
        slot.request(tx2);
        drop(held);
        assert!(rx1.try_recv().expect("answered").is_err(), "older one is told");
        assert!(rx.try_recv().expect("first was replaced").is_err());
        assert!(slot.take().is_some(), "newest stays");
    }

    /// The capture needs no window, no surface and no present: a frame drawn into a texture of
    /// its own is read back on a GPU device with nothing on screen, as when the window is
    /// covered, minimized, the display is asleep or the Mac is locked.
    #[test]
    fn a_frame_is_captured_with_no_window_at_all() {
        let gpu = headless_gpu();
        let (device, queue) = (&gpu.device, &gpu.queue);
        let encoder = device.create_command_encoder(&Default::default());
        let captured = capture_offscreen(device, queue, encoder, Vec::new(), wgpu::TextureFormat::Bgra8Unorm, 8, 6, |_| {})
            .expect("recorded");
        let png = to_png(captured, Instant::now() + Duration::from_secs(10)).expect("read back");
        let image = image::load_from_memory(&png).expect("a PNG").to_rgba8();
        assert_eq!(image.dimensions(), (8, 6));
        assert!(image.pixels().all(|p| p.0 == [0, 0, 0, 255]), "cleared to opaque black");
    }

    #[test]
    fn only_four_byte_formats_are_captured() {
        assert_eq!(capturable(wgpu::TextureFormat::Rgba8Unorm), Some(false));
        assert_eq!(capturable(wgpu::TextureFormat::Bgra8UnormSrgb), Some(true));
        assert_eq!(capturable(wgpu::TextureFormat::Rgba16Float), None);
    }
    // BeastQuest: a picture of one tab's game (`capture_tab`), on a GPU with nothing on screen.

    /// A GPU with no window, asked for the way the app asks for one. Every GPU test here takes
    /// it from this one place, and a machine with no adapter FAILS them: a picture test that
    /// returns early would pass with nothing checked. (This crate's tests run on a Mac, and
    /// every Mac the app runs on has a Metal adapter.)
    fn headless_gpu() -> Arc<Descriptors> {
        use ruffle_render_wgpu::backend::{create_wgpu_instance, request_adapter_and_device};
        let instance =
            create_wgpu_instance(wgpu::Backends::all(), wgpu::BackendOptions::default(), None);
        let found = futures::executor::block_on(request_adapter_and_device(
            wgpu::Backends::all(),
            &instance,
            None,
            wgpu::PowerPreference::LowPower,
        ));
        match found {
            Ok((adapter, device, queue)) => {
                Arc::new(Descriptors::new(instance, adapter, device, queue))
            }
            Err(e) => panic!(
                "no GPU adapter here ({e}): the picture tests need one and are not skipped; run them on a Mac"
            ),
        }
    }

    /// One tab's game: a player drawing into a view of its own (as each account tab has), its
    /// stage filled with `rgb`. Nothing is drawn until someone asks.
    fn game_tab(
        gpu: &Arc<Descriptors>,
        (width, height): (u32, u32),
        rgb: u32,
    ) -> Arc<Mutex<Player>> {
        let view = crate::gui::headless_view(&gpu.device, width, height);
        let renderer = WgpuRenderBackend::new(gpu.clone(), view).expect("renderer");
        let player = ruffle_core::PlayerBuilder::new()
            .with_renderer(renderer)
            .with_letterbox(ruffle_core::config::Letterbox::Off)
            .with_viewport_dimensions(width, height, 1.0)
            .build();
        player
            .lock()
            .unwrap()
            .set_background_color(Some(ruffle_core::Color::from_rgb(rgb, 255)));
        player
    }

    /// The same, drawn by the CPU renderer into the same kind of view.
    fn cpu_game_tab(
        gpu: &Arc<Descriptors>,
        (width, height): (u32, u32),
        rgb: u32,
    ) -> Arc<Mutex<Player>> {
        let view = crate::gui::headless_view(&gpu.device, width, height);
        let target = MovieViewSoftwareTarget::new(view, gpu.clone());
        let dims = ruffle_render::backend::ViewportDimensions {
            width,
            height,
            scale_factor: 1.0,
        };
        let renderer = ruffle_render_software::SoftwareRenderBackend::new(target, dims);
        let player = ruffle_core::PlayerBuilder::new()
            .with_renderer(renderer)
            .with_letterbox(ruffle_core::config::Letterbox::Off)
            .with_viewport_dimensions(width, height, 1.0)
            .build();
        player
            .lock()
            .unwrap()
            .set_background_color(Some(ruffle_core::Color::from_rgb(rgb, 255)));
        player
    }

    /// A picture of `player`'s game as the app asks for one, with no present thread (as on
    /// macOS, where frames are submitted from the main thread): answered before the call
    /// returns.
    fn take(player: &mut Player, screen: GameScreen) -> CaptureResult {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        capture_tab_showing(player, screen, None, tx);
        rx.try_recv().expect("answered before the call returned")
    }

    /// [`copy_texture`] as the tests need it: the copy of `texture`, submitted now.
    fn copy_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) -> CaptureResult {
        record_copy(device, queue, texture).map(RecordedCopy::submit)
    }

    fn decode(result: CaptureResult) -> image::RgbaImage {
        let captured = result.expect("a picture");
        let png = to_png(captured, Instant::now() + Duration::from_secs(10)).expect("read back");
        image::load_from_memory(&png).expect("a PNG").to_rgba8()
    }

    fn all_close(image: &image::RgbaImage, rgb: [u8; 3]) -> bool {
        image.pixels().all(|p| {
            p.0[3] == 255
                && p.0[..3]
                    .iter()
                    .zip(rgb)
                    .all(|(have, want)| have.abs_diff(want) <= 2)
        })
    }

    /// The tab behind is drawn on its own, into its own view, at its own size: never the shown
    /// tab's picture. There is no window and no UI pass at all here, which is the state of a
    /// minimized or covered window or a sleeping display: the picture does not depend on them,
    /// and nothing of a BeastQuest window can be in it (every pixel is the game's).
    #[test]
    fn a_background_tab_is_drawn_alone_and_never_shows_the_shown_tab() {
        let gpu = headless_gpu();
        let shown = game_tab(&gpu, (64, 40), 0xd03020);
        let behind = game_tab(&gpu, (48, 30), 0x2050e0);
        // The shown tab draws every frame; the one behind never has.
        shown.lock().unwrap().render();

        let picture = decode(take(&mut behind.lock().unwrap(), GameScreen::InWorld));
        assert_eq!(
            picture.dimensions(),
            (48, 30),
            "the tab behind, at its own size"
        );
        assert!(
            all_close(&picture, [0x20, 0x50, 0xe0]),
            "only the tab behind's game: {:?}",
            picture.get_pixel(0, 0)
        );

        let picture = decode(take(&mut shown.lock().unwrap(), GameScreen::InWorld));
        assert_eq!(picture.dimensions(), (64, 40));
        assert!(
            all_close(&picture, [0xd0, 0x30, 0x20]),
            "{:?}",
            picture.get_pixel(0, 0)
        );
    }

    /// Where frames go out through a present thread (every tab's renderer submits there then)
    /// and that thread is stuck on the screen (a present that waits for a display that sleeps
    /// or a window that is covered), the main thread does not wait for it: the call returns at
    /// once, the asker gets a plain timeout meanwhile, and once the present thread moves on the
    /// picture arrives, drawn after the game and of this tab alone.
    #[test]
    fn a_tab_picture_never_holds_the_main_thread_behind_a_stuck_present_thread() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let gpu = headless_gpu();
        let present = PresentThread::new("test present");
        // The window's frame ahead of the picture, stuck on the screen until let go (and let
        // go after 5 seconds in any case, so a capture that waits fails instead of hanging).
        let (let_go, stuck) = std::sync::mpsc::channel::<()>();
        let moved_on = Arc::new(AtomicBool::new(false));
        {
            let moved_on = moved_on.clone();
            present.run(Box::new(move || {
                let _ = stuck.recv_timeout(Duration::from_secs(5));
                moved_on.store(true, Ordering::SeqCst);
            }));
        }
        let tab = game_tab(&gpu, (24, 16), 0x40a0d0);
        ruffle_render_wgpu::render_thread::with_wgpu_backend(
            tab.lock().unwrap().renderer_mut(),
            |renderer: &mut WgpuRenderBackend<MovieView>| {
                renderer.set_present_thread(present.clone())
            },
        );

        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        capture_tab_showing(
            &mut tab.lock().unwrap(),
            GameScreen::InWorld,
            Some(&present),
            tx,
        );
        let held = moved_on.load(Ordering::SeqCst);
        let early = wait_for_tab_picture(&rx, Duration::from_millis(20)).err();
        let _ = let_go.send(());
        assert!(
            !held,
            "the capture held the calling (main) thread until the present thread moved on"
        );
        let Some(CaptureError::TimedOut(why)) = early else {
            panic!("while the present thread is stuck the asker times out: {early:?}");
        };
        assert!(why.contains("not ready in time"), "{why}");

        let picture = decode(wait_for_tab_picture(&rx, Duration::from_secs(10)));
        assert_eq!(picture.dimensions(), (24, 16));
        assert!(
            all_close(&picture, [0x40, 0xa0, 0xd0]),
            "the copy went out after the picture's own submit: {:?}",
            picture.get_pixel(0, 0)
        );
    }

    #[test]
    fn a_tab_drawn_by_the_cpu_renderer_is_captured_the_same_way() {
        let gpu = headless_gpu();
        let tab = cpu_game_tab(&gpu, (40, 24), 0x30a040);
        let picture = decode(take(&mut tab.lock().unwrap(), GameScreen::InWorld));
        assert_eq!(picture.dimensions(), (40, 24));
        assert!(
            all_close(&picture, [0x30, 0xa0, 0x40]),
            "{:?}",
            picture.get_pixel(0, 0)
        );
    }

    /// At the login or server screen no picture is made, and nothing is drawn for it: the tab's
    /// view still holds what it held before (here: never drawn, all zero).
    #[test]
    fn at_the_login_or_server_screen_no_picture_is_made() {
        let gpu = headless_gpu();
        let tab = game_tab(&gpu, (32, 20), 0xffffff);
        for screen in [GameScreen::LoginOrServers, GameScreen::NotLoaded] {
            let refused = take(&mut tab.lock().unwrap(), screen);
            let Err(e) = refused else {
                panic!("{screen:?}: a picture was made");
            };
            assert_eq!(e, CaptureError::NotInGame(screen));
        }
        let mut player = tab.lock().unwrap();
        let (descriptors, texture) = stage_texture(player.renderer_mut()).expect("its view");
        let untouched = decode(copy_texture(
            &descriptors.device,
            &descriptors.queue,
            &texture,
        ));
        assert!(
            untouched.pixels().all(|p| p.0[..3] == [0, 0, 0]),
            "the game was drawn for a refused picture"
        );
    }

    /// A tab whose game has not loaded (nothing answers the state call, as before the host is
    /// in) is refused even when the tab's last state read said it was in a map.
    #[test]
    fn a_game_that_does_not_answer_is_refused_whatever_the_last_read_said() {
        let gpu = headless_gpu();
        let tab = game_tab(&gpu, (16, 16), 0xffffff);
        let mut player = tab.lock().unwrap();
        assert_eq!(read_game_screen(&mut player, true), GameScreen::NotLoaded);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        capture_tab(&mut player, true, None, tx);
        let refused = rx.try_recv().expect("answered at once").err();
        assert_eq!(
            refused,
            Some(CaptureError::NotInGame(GameScreen::NotLoaded))
        );
    }

    /// The reviewer's case: the game still says it is connected with an avatar (so its state
    /// answer says logged in, and the tab's last read agrees) while the login or server screen
    /// is drawn. The login screen's own object being there refuses the picture.
    #[test]
    fn the_login_screen_refuses_even_when_the_state_answer_says_logged_in() {
        let in_map = r#"{"loggedIn":true,"username":"Tester","map":"battleon","cell":"Enter"}"#;
        let fresh = GameScreen::from_reads(Some(in_map), LoginScreen::Up);
        assert_eq!(fresh, GameScreen::LoginOrServers);
        assert_eq!(GameScreen::combine(fresh, true), GameScreen::LoginOrServers);
    }

    /// The tab's screen is read by asking the game both things, the login screen's object by
    /// its fixed name only; a game that says logged in while that object is there is refused.
    #[test]
    fn the_tab_s_screen_is_read_by_asking_the_game_both_things() {
        let in_map = r#"{"loggedIn":true,"username":"Tester","map":"battleon","cell":"Enter"}"#;
        for (login_object_null, want) in [
            ("false", GameScreen::LoginOrServers),
            ("true", GameScreen::InWorld),
        ] {
            let mut asked = Vec::new();
            let screen = read_game_screen_by(
                |name, args| {
                    asked.push((name.to_string(), args.clone()));
                    match name {
                        "getPlayerState" => ExternalValue::String(in_map.into()),
                        "isNull" => ExternalValue::String(login_object_null.into()),
                        _ => ExternalValue::Null,
                    }
                },
                true,
            );
            assert_eq!(screen, want, "isNull answered {login_object_null}");
            assert_eq!(
                asked,
                vec![
                    ("getPlayerState".to_string(), Vec::new()),
                    (
                        "isNull".to_string(),
                        vec![ExternalValue::String(LOGIN_SCREEN_OBJECT.into())]
                    ),
                ]
            );
        }
    }

    /// Both reads must say "in a map"; either one alone refuses, and so does no answer.
    #[test]
    fn a_picture_needs_both_reads_to_say_in_a_map() {
        let in_map = r#"{"loggedIn":true,"username":"Tester","map":"battleon","cell":"Enter"}"#;
        let at_login = r#"{"loggedIn":false,"username":"","map":"","cell":""}"#;
        use GameScreen::*;
        use LoginScreen::*;
        let table = [
            (Some(in_map), Gone, InWorld),
            (Some(in_map), Up, LoginOrServers),
            (Some(in_map), NoAnswer, NotLoaded),
            (Some(at_login), Gone, LoginOrServers),
            (Some(at_login), Up, LoginOrServers),
            (Some(at_login), NoAnswer, LoginOrServers),
            (Some("not json"), Gone, NotLoaded),
            (None, Gone, NotLoaded),
            (None, NoAnswer, NotLoaded),
            (None, Up, LoginOrServers),
        ];
        for (state, login, want) in table {
            assert_eq!(GameScreen::from_reads(state, login), want, "{state:?} {login:?}");
        }
    }

    /// The host's `isNull` answers "true" or "false" as text; anything else is no answer.
    #[test]
    fn the_login_screen_answer_is_read_strictly() {
        use ExternalValue as V;
        assert_eq!(LoginScreen::from_is_null(&V::String("false".into())), LoginScreen::Up);
        assert_eq!(LoginScreen::from_is_null(&V::String(" FALSE ".into())), LoginScreen::Up);
        assert_eq!(LoginScreen::from_is_null(&V::Bool(false)), LoginScreen::Up);
        assert_eq!(LoginScreen::from_is_null(&V::String("true".into())), LoginScreen::Gone);
        assert_eq!(LoginScreen::from_is_null(&V::Bool(true)), LoginScreen::Gone);
        for odd in [
            V::Null,
            V::Undefined,
            V::Number(0.0),
            V::String(String::new()),
            V::String("null".into()),
        ] {
            assert_eq!(LoginScreen::from_is_null(&odd), LoginScreen::NoAnswer, "{odd:?}");
        }
    }

    /// The game's own state answer decides; the last read can only refuse more.
    #[test]
    fn the_game_state_answer_decides_the_screen() {
        // Shaped like the host SWF's `getPlayerState` answer (fixtures written for this test).
        let in_map = r#"{"loggedIn":true,"username":"Tester","map":"battleon","cell":"Enter"}"#;
        let at_login = r#"{"loggedIn":false,"username":"","map":"","cell":""}"#;
        assert_eq!(GameScreen::from_state_json(in_map), GameScreen::InWorld);
        assert_eq!(
            GameScreen::from_state_json(at_login),
            GameScreen::LoginOrServers
        );
        for broken in [
            "",
            "null",
            "not json",
            r#"{"map":"battleon"}"#,
            r#"{"loggedIn":"true"}"#,
        ] {
            assert_eq!(
                GameScreen::from_state_json(broken),
                GameScreen::NotLoaded,
                "{broken:?}"
            );
        }
        assert_eq!(
            GameScreen::combine(GameScreen::InWorld, true),
            GameScreen::InWorld
        );
        assert_eq!(
            GameScreen::combine(GameScreen::InWorld, false),
            GameScreen::LoginOrServers,
            "a stale read that says logged out refuses"
        );
        assert_eq!(
            GameScreen::combine(GameScreen::LoginOrServers, true),
            GameScreen::LoginOrServers
        );
        assert_eq!(
            GameScreen::combine(GameScreen::NotLoaded, true),
            GameScreen::NotLoaded
        );
    }

    #[test]
    fn every_failure_says_why_in_one_line() {
        let errors = [
            CaptureError::SecretOnScreen(ScreenSecret::PairingCode),
            CaptureError::NotInGame(GameScreen::LoginOrServers),
            CaptureError::NotInGame(GameScreen::NotLoaded),
            CaptureError::NoTab(3),
            CaptureError::TimedOut("timed out\nwaiting for the GPU".into()),
            CaptureError::Gone(String::new()),
            CaptureError::Failed("x".repeat(5000)),
        ];
        for e in errors {
            let line = e.to_string();
            assert!(line.starts_with("no screenshot: "), "{line}");
            assert!(!line.contains('\n') && !line.contains('\r'), "{line}");
            assert!(
                line.chars().count() <= "no screenshot: ".len() + MAX_REASON,
                "{} chars",
                line.len()
            );
            assert!(
                line.len() > "no screenshot: ".len(),
                "a reason is given: {line}"
            );
        }
    }

    /// A failure is an error, never an empty image.
    #[test]
    fn a_picture_that_cannot_be_made_is_an_error_not_an_empty_image() {
        let gpu = headless_gpu();
        let device = &gpu.device;
        let not_copyable = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let e = copy_texture(device, &gpu.queue, &not_copyable)
            .err()
            .expect("refused");
        assert!(e.to_string().starts_with("no screenshot: "), "{e}");

        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 256,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let index = gpu.queue.submit([]);
        let empty = Captured {
            device: device.clone(),
            buffer,
            index,
            width: 0,
            height: 1,
            padded_bytes_per_row: 256,
            bgra: false,
        };
        let e =
            to_png(empty, Instant::now() + Duration::from_secs(5)).expect_err("no size, no image");
        assert!(e.to_string().starts_with("no screenshot: "), "{e}");
    }

    /// REL section 12's open fact: what a picture of a tab behind costs. On a GPU with no window:
    /// drawing the stage (an empty stage here; a crowded map costs more, which only the live
    /// game can show), the copy and readback, and the PNG, at a 2x Retina game size. Printed for
    /// the record; run with `--nocapture` to see it.
    #[test]
    fn what_a_background_tab_picture_costs_on_a_headless_device() {
        let gpu = headless_gpu();
        let size = (1920, 1100);
        let tab = game_tab(&gpu, size, 0x406080);
        let mut draw_and_copy = Vec::new();
        let mut readback_and_png = Vec::new();
        let mut last = Vec::new();
        for _ in 0..5 {
            let started = Instant::now();
            let captured = take(&mut tab.lock().unwrap(), GameScreen::InWorld).expect("copy");
            draw_and_copy.push(started.elapsed());
            let started = Instant::now();
            let png = to_png(captured, Instant::now() + Duration::from_secs(10)).expect("png");
            readback_and_png.push(started.elapsed());
            last = png;
        }
        // A picture this large is still the whole game, right: its size and its pixels.
        let picture = image::load_from_memory(&last).expect("a PNG").to_rgba8();
        assert_eq!(picture.dimensions(), size);
        assert!(
            all_close(&picture, [0x40, 0x60, 0x80]),
            "{:?}",
            picture.get_pixel(size.0 / 2, size.1 / 2)
        );
        draw_and_copy.sort();
        readback_and_png.sort();
        // The main thread's part is the draw and the recorded copy only: no wait on the screen
        // or the GPU. Measured here at about a millisecond; a second means something waits.
        assert!(
            draw_and_copy[2] < Duration::from_secs(1),
            "the main thread's part of a tab picture took {:?}",
            draw_and_copy[2]
        );
        eprintln!(
            "tab picture at {}x{} on {:?}: draw and copy (main thread) median {:?}, max {:?}; readback and PNG (asking thread) median {:?}, max {:?}",
            size.0,
            size.1,
            gpu.adapter.get_info().backend,
            draw_and_copy[2],
            draw_and_copy[4],
            readback_and_png[2],
            readback_and_png[4],
        );
    }
}
