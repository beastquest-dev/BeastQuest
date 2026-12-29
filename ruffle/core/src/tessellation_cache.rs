use ruffle_render::backend::{NO_STRETCH, ShapeHandle, Stretch};
use ruffle_render::tessellator::{EdgeMode, edge_mode};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

/// The scale ratio threshold beyond which a graphic or a drawing will be retessellated.
const RETESSELLATION_SCALE_THRESHOLD: f32 = 2.0;

/// The maximum number of retessellated shapes to cache per original shape.
const RETESSELLATION_CACHE_SIZE: usize = 12;

/// AQW build: how many tessellations a shape keeps: Ruffle's 4, or with Flash-style edges 12,
/// as each copy of a shape drawn squashed differently (a tree made of one branch, rotated and
/// stretched 10 ways) needs its own.
fn capacity() -> usize {
    if ruffle_render::tessellator::edge_aa() {
        RETESSELLATION_CACHE_SIZE
    } else {
        4
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TessellationCache {
    /// (scale (AQW build: and stretch), handle, AQW build: when it was last drawn, see `Drawn`)
    entries: [Option<(Measure, ShapeHandle, Drawn)>; RETESSELLATION_CACHE_SIZE],
    len: usize,
    /// AQW build: the edge mode the entries were tessellated for (see `MadeFor`).
    mode: EdgeMode,
    /// AQW build: in how many different seconds a tessellation was missing only for the
    /// shape's stretch, and the last one (see `find_near_and_touch`).
    stretch_misses: u8,
    stretch_miss_at: u32,
    /// AQW build: which cache this is (see `made_alike`).
    id: u32,
    /// Turu: the entries of the edge mode before `mode` (see `check_mode`).
    parked: Option<Box<Parked>>,
}

/// Turu: a tessellation cache's entries for another edge mode than the current one.
#[derive(Clone, Debug)]
struct Parked {
    mode: EdgeMode,
    entries: [Option<(Measure, ShapeHandle, Drawn)>; RETESSELLATION_CACHE_SIZE],
    len: usize,
}

/// AQW build, for lean render's check only (`RUFFLE_LEAN_RENDER_VERIFY`): which cache (a
/// shape's, a drawing's) each tessellation was made for.
///
/// The check draws a branch twice in one picture and compares the tessellations. Both times
/// each shape's is looked up, and the second lookup can find another one than the first where
/// the cache changed in between: a shape drawn at more sizes than its cache holds finds none
/// of them again (each lookup makes one and pushes another out, until `find_near_and_touch`
/// gives up on its stretch, from that lookup on, in the middle of a picture); a copy drawn
/// later in the picture at another size has one made that is closer to the first copy's size
/// than the one that was drawn with. A walk alone meets the same from one picture to the next.
/// So two tessellations of one cache are alike: the same shape, at a size its cache took for
/// near enough. (A tessellation of another shape, or of a drawing as it was before it changed,
/// is of another cache.)
mod made_for {
    use ruffle_render::backend::{ShapeHandle, ShapeHandleImpl};
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;
    use std::sync::{Arc, Weak};

    type Made = (Weak<dyn ShapeHandleImpl>, u32);

    thread_local! {
        /// By the tessellation's address. (The weak pointer keeps the address from being
        /// given to another one while its entry is here.)
        static MADE: RefCell<HashMap<usize, Made>> = RefCell::new(HashMap::new());
        static NEXT_PRUNE: Cell<usize> = const { Cell::new(4096) };
    }

    fn address(handle: &ShapeHandle) -> usize {
        Arc::as_ptr(&handle.0) as *const () as usize
    }

    pub(super) fn on() -> bool {
        crate::display_object::replay::lean_verify()
    }

    pub(super) fn note(handle: &ShapeHandle, cache: u32) {
        MADE.with(|made| {
            let mut made = made.borrow_mut();
            if made.len() >= NEXT_PRUNE.with(Cell::get) {
                made.retain(|_, entry| entry.0.strong_count() > 0);
                NEXT_PRUNE.with(|next| next.set((made.len() * 2).max(4096)));
            }
            made.insert(address(handle), (Arc::downgrade(&handle.0), cache));
        });
    }

    /// `new` takes `old`'s place in its cache (a tessellation made in the background).
    pub(super) fn pass_on(old: &ShapeHandle, new: &ShapeHandle) {
        MADE.with(|made| {
            let mut made = made.borrow_mut();
            if let Some(cache) = made.get(&address(old)).map(|made| made.1) {
                made.insert(address(new), (Arc::downgrade(&new.0), cache));
            }
        });
    }

    pub(super) fn alike(a: &ShapeHandle, b: &ShapeHandle) -> bool {
        MADE.with(|made| {
            let made = made.borrow();
            match (made.get(&address(a)), made.get(&address(b))) {
                (Some(a), Some(b)) => a.1 == b.1,
                _ => false,
            }
        })
    }
}

/// AQW build: whether two tessellations are the same one, or (known to lean render's check
/// only) were made for the same cache, i.e. from the same shape.
pub(crate) fn made_alike(a: &ShapeHandle, b: &ShapeHandle) -> bool {
    std::sync::Arc::ptr_eq(&a.0, &b.0) || made_for::alike(a, b)
}

/// AQW build: what a tessellation was made for. With Flash-style edges, a shape is tessellated
/// for the size it's drawn at and the quality's edge mode (its soft edges are part of it).
#[derive(Clone, Copy, Debug)]
pub(crate) struct MadeFor {
    measure: Measure,
    mode: EdgeMode,
}

impl MadeFor {
    pub(crate) fn now(measure: Measure) -> Self {
        Self {
            measure,
            mode: edge_mode(),
        }
    }

    /// Whether it can be drawn at `measure` now.
    pub(crate) fn fits(&self, measure: Measure) -> bool {
        self.mode == edge_mode() && measure.near(&self.measure)
    }

    /// How far `measure`'s scale is from the one it was made for (0: the same).
    pub(crate) fn deviation(&self, measure: Measure) -> f32 {
        (measure.scale / self.measure.scale - 1.0).abs()
    }
}

/// AQW build: the size a shape is drawn at, to tessellate it for: its scale and, with
/// Flash-style edges, how it's squashed (see `Stretch`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Measure {
    pub scale: f32,
    pub stretch: Stretch,
}

impl Measure {
    /// For a shape drawn with `matrix`. Ruffle's scale, from |a + c| and |b + d|, is fine for
    /// the flattening tolerance, but Flash-style edges (half a pixel wide at the scale
    /// tessellated at) need the size on screen: then the scale is the area's (exact for any
    /// rotation), and a shape squashed more than 1.3x (floor circles and rugs drawn flat) also
    /// gets its stretch, so its edges are half a pixel wide across the squashed direction too
    /// (a flat floor circle's thin line came out dashed). Less squash than that (characters'
    /// animations) counts as none, so animating it doesn't tessellate again.
    pub(crate) fn of(matrix: &ruffle_render::matrix::Matrix) -> Self {
        Self::of_with_edge_aa(matrix, ruffle_render::tessellator::edge_aa())
    }

    pub(crate) fn of_with_edge_aa(matrix: &ruffle_render::matrix::Matrix, edge_aa: bool) -> Self {
        let scale_x = f32::abs(matrix.a + matrix.c);
        let scale_y = f32::abs(matrix.b + matrix.d);
        let ruffle = ((scale_x * scale_x + scale_y * scale_y) / 2.0).sqrt();
        let safe_ruffle = if ruffle.is_finite() && ruffle > f32::EPSILON {
            ruffle
        } else {
            1.0
        };
        if !edge_aa {
            return Self {
                scale: safe_ruffle,
                stretch: NO_STRETCH,
            };
        }
        let (a, b, c, d) = (matrix.a, matrix.b, matrix.c, matrix.d);
        let det = (a * d - b * c).abs();
        let scale = det.sqrt();
        if !scale.is_finite()
            || !ruffle.is_finite()
            || scale <= f32::EPSILON
            || det <= f32::EPSILON * f32::EPSILON
            || scale < ruffle * 0.05
        {
            // Collapsed, NaN, or squashed nearly flat: nothing to see of its edges.
            return Self {
                scale: safe_ruffle,
                stretch: NO_STRETCH,
            };
        }
        // The squash: the ratio of the largest to the smallest scale in any direction.
        let sum = a * a + b * b + c * c + d * d;
        let spread = (sum * sum - 4.0 * det * det).max(0.0).sqrt();
        let squash = ((sum + spread) / (sum - spread).max(f32::EPSILON)).sqrt();
        let detail = ruffle / scale;
        let stretch = if squash.is_finite() && squash > 1.3 {
            [
                (a * a + b * b) / det,
                (a * c + b * d) / det,
                (c * c + d * d) / det,
                detail,
            ]
        } else {
            [1.0, 0.0, 1.0, detail]
        };
        if stretch.iter().any(|v| !v.is_finite()) {
            return Self {
                scale,
                stretch: NO_STRETCH,
            };
        }
        Self { scale, stretch }
    }

    /// AQW build: a detailed shape (`records`) is tessellated for at least `min_size` pixels
    /// across (its larger side, `bounds` in its own coordinates): drawn smaller (an effect
    /// growing from nothing, drawn at 0.01x), it's drawn with that tessellation. Made for its
    /// size, a 1-pixel tessellation of a 3,000-record shape with Flash-style edges (fades half
    /// a pixel wide, wider than the shape) took up to 275 ms and 90,000 vertices, again for
    /// every step it grew by (3.6 ms at full size, 11 ms at 9 px). Simple shapes are cheap at
    /// any size and keep their own tessellation: tiny glowing dots drawn see-through as thinner
    /// than a pixel looked closer to Flash than tessellated bigger.
    ///
    /// The floor was 8 px; it's 32 px now, except on a dedicated graphics card, which keeps
    /// 8 px (see `set_min_size`; `RUFFLE_SHAPE_MIN_PX` sets it, for comparisons). On a laptop
    /// (i7-8565U), three 6,300-record map shapes drawn 9 px across took 73-92 ms EACH on
    /// entering Battleon, and a 6,000-record weapon growing in from 14 to 50 px was
    /// tessellated four times (117, 79, 31 and 22 ms): the cost grows as the size shrinks, and
    /// every step up to the floor is a new size. Made for 32 px, the tiny sizes share one
    /// cheaper tessellation; drawn at 10 px with it, its half-pixel fades are a sixth of a
    /// pixel, i.e. the sprite's edges are a little crisper than Flash's at that size.
    pub(crate) fn at_least_min_size(
        mut self,
        bounds: &swf::Rectangle<swf::Twips>,
        records: usize,
    ) -> Self {
        const DETAILED: usize = 256;
        if records <= DETAILED {
            return self;
        }
        let largest = bounds.width().to_pixels().max(bounds.height().to_pixels()) as f32;
        if largest > 0.0 && largest * self.scale < min_size() {
            self.scale = min_size() / largest;
        }
        self
    }

    /// AQW build: the very same numbers (also where they aren't numbers).
    fn same_bits(&self, other: &Measure) -> bool {
        self.scale.to_bits() == other.scale.to_bits()
            && self.stretch.map(f32::to_bits) == other.stretch.map(f32::to_bits)
    }

    pub(crate) fn near(&self, cached: &Measure) -> bool {
        let [x0, y0, z0, d0] = self.stretch;
        let [x1, y1, z1, d1] = cached.stretch;
        near_scale(self.scale, cached.scale)
            && (x0 - x1).abs() + (y0 - y1).abs() + (z0 - z1).abs() < 0.3
            && (d0 / d1 - 1.0).abs() < 0.2
    }
}

/// AQW build: the size detailed shapes are tessellated for at least (see `at_least_min_size`):
/// `RUFFLE_SHAPE_MIN_PX` if it's set, else the player's choice (`set_min_size`), else 32 px.
fn min_size() -> f32 {
    static ENV: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        std::env::var("RUFFLE_SHAPE_MIN_PX")
            .ok()
            .and_then(|px| px.parse::<f32>().ok())
            .filter(|px| px.is_finite() && *px >= 1.0)
    })
    .unwrap_or_else(|| f32::from_bits(MIN_SIZE.load(std::sync::atomic::Ordering::Relaxed)))
}

/// AQW build: see `set_min_size` (the f32's bits).
static MIN_SIZE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(32.0f32.to_bits());

/// AQW build: sets the size detailed shapes are tessellated for at least (see
/// `at_least_min_size`), before the first one is. The desktop player keeps the old 8 px on a
/// dedicated graphics card, where tiny detailed sprites then keep Flash's edges, and uses
/// 32 px on anything else (built-in graphics: the stalls were a laptop's). Returns the size in
/// effect (`RUFFLE_SHAPE_MIN_PX` still wins).
pub fn set_min_size(px: f32) -> f32 {
    if px.is_finite() && px >= 1.0 {
        MIN_SIZE.store(px.to_bits(), std::sync::atomic::Ordering::Relaxed);
    }
    min_size()
}

thread_local! {
    /// AQW build: seconds since the player started, as of the last render (see `set_clock`).
    static CLOCK: Cell<u32> = const { Cell::new(0) };
    /// AQW build: every shared tessellation cache, for `evict_unused`.
    static REGISTRY: RefCell<Vec<Weak<RefCell<TessellationCache>>>> =
        const { RefCell::new(Vec::new()) };
    /// Registry length at which dead entries are next removed (see `new_shared`).
    static NEXT_PRUNE: Cell<usize> = const { Cell::new(4096) };
    /// The next cache's number (see `made_alike`).
    static NEXT_ID: Cell<u32> = const { Cell::new(0) };
}

/// AQW build: whether a tessellation made at `cached` scale can be drawn at `target`. With
/// Flash-style edges its soft edges are half a pixel wide only at the scale it was made at
/// (2x off, they're a pixel or a quarter), so it's kept closer then.
pub(crate) fn near_scale(target: f32, cached: f32) -> bool {
    let threshold = if ruffle_render::tessellator::edge_aa() {
        std::f32::consts::SQRT_2
    } else {
        RETESSELLATION_SCALE_THRESHOLD
    };
    let ratio = f32::abs(target / cached);
    ratio <= threshold && ratio >= 1.0 / threshold
}

/// AQW build: sets the clock shapes are stamped with when drawn (called every render).
pub(crate) fn set_clock(secs: u32) {
    CLOCK.with(|c| c.set(secs));
}

pub(crate) fn clock() -> u32 {
    CLOCK.with(Cell::get)
}

/// BeastQuest: drops the tessellations that were lost with their graphics device (see
/// `Player::graphics_device_replaced`): each shape is tessellated again when it's next drawn.
/// Returns how many there were.
pub(crate) fn forget_lost() -> usize {
    REGISTRY.with(|registry| {
        let caches = registry.borrow();
        let caches = caches.iter().filter_map(Weak::upgrade);
        caches
            .map(|cache| {
                let mut cache = cache.borrow_mut();
                cache.evict(|(_, handle, _)| handle.is_lost())
            })
            .sum()
    })
}

/// BeastQuest: a cacheAsBitmap cache, as what keeps the shapes drawn into it from being freed.
///
/// A valid cache is drawn from its texture without walking its children, so their
/// tessellations are not touched while it is on screen, and the sweep (`evict_unused`) used to
/// free them: each redraw of the cache tessellated them again (a hitch). Instead each
/// tessellation notes the caches it was drawn into (`Drawn::held`), and a cache is stamped once
/// a picture it is drawn in (`shown`): one stamp per cache, no walk of its children. A shape is
/// freed once neither its own stamp nor a cache holding it was drawn since the cutoff. Each
/// redraw of a cache starts a new round: a shape not drawn into it again (its clip removed) is
/// no longer held by it, and the same goes for a cache inside another one.
#[derive(Debug, Default)]
pub(crate) struct Holder {
    /// When the cache was last drawn (see `clock`).
    shown: Cell<u32>,
    /// How many times it was redrawn (see `Held`).
    round: Cell<u32>,
    /// The caches this one is drawn into (it is inside their clips).
    outer: RefCell<Vec<Held>>,
}

/// A cache something was drawn into, and in which of its rounds (redraws).
type Held = (Weak<Holder>, u32);

/// Caches nested deeper than this are not looked through (each level is a cached clip inside a
/// cached clip; AQW nests two or three).
const MAX_NESTING: u8 = 8;

thread_local! {
    /// BeastQuest: the caches being redrawn, innermost last (see `Holder::begin_redraw`).
    static HOLDING: RefCell<Vec<Rc<Holder>>> = const { RefCell::new(Vec::new()) };
}

impl Holder {
    /// The cache is drawn in this picture, from its texture or redrawn.
    pub(crate) fn shown(&self) {
        self.shown.set(clock());
        HOLDING.with_borrow(|holding| {
            if let Some(outer) = holding.last() {
                note(&mut self.outer.borrow_mut(), outer);
            }
        });
    }

    /// The cache is redrawn: the shapes drawn until `end_redraw` are drawn into it.
    pub(crate) fn begin_redraw(self: &Rc<Self>) {
        self.round.set(self.round.get().wrapping_add(1));
        HOLDING.with_borrow_mut(|holding| holding.push(self.clone()));
    }

    pub(crate) fn end_redraw() {
        HOLDING.with_borrow_mut(|holding| holding.pop());
    }

    /// Whether this cache, or one it is drawn into, was drawn since `cutoff`.
    fn shown_since(&self, cutoff: u32, depth: u8) -> bool {
        self.shown.get() >= cutoff
            || (depth < MAX_NESTING
                && self
                    .outer
                    .borrow()
                    .iter()
                    .any(|held| holds(held).is_some_and(|outer| outer.shown_since(cutoff, depth + 1))))
    }
}

/// The cache `held` names, if it still draws what noted it (alive, and not redrawn since).
fn holds(held: &Held) -> Option<Rc<Holder>> {
    held.0.upgrade().filter(|holder| holder.round.get() == held.1)
}

/// Notes that something is drawn into `holder` in its current round.
fn note(held: &mut Vec<Held>, holder: &Rc<Holder>) {
    let round = holder.round.get();
    if let Some(same) = held.iter_mut().find(|held| held.0.as_ptr() == Rc::as_ptr(holder)) {
        same.1 = round;
        return;
    }
    held.retain(|held| holds(held).is_some());
    held.push((Rc::downgrade(holder), round));
}

/// AQW build: when a tessellation was last drawn (see `clock`), and BeastQuest: the caches it
/// was drawn into (see `Holder`).
#[derive(Clone, Debug)]
struct Drawn {
    at: u32,
    held: Vec<Held>,
}

impl Drawn {
    fn now() -> Self {
        let mut drawn = Self {
            at: 0,
            held: Vec::new(),
        };
        drawn.touch();
        drawn
    }

    fn touch(&mut self) {
        self.at = clock();
        HOLDING.with_borrow(|holding| {
            if let Some(holder) = holding.last() {
                note(&mut self.held, holder);
            }
        });
    }

    /// Whether it was drawn since `cutoff`, itself or through a cache it is drawn into.
    fn since(&self, cutoff: u32) -> bool {
        self.at >= cutoff
            || self
                .held
                .iter()
                .any(|held| holds(held).is_some_and(|holder| holder.shown_since(cutoff, 0)))
    }
}

/// AQW build: frees the tessellations (GPU geometry) of shapes not drawn in the last
/// `unused_secs` seconds; a shape drawn again later is tessellated again. AQW keeps every
/// gear SWF it ever loaded, so a long session (AFK in a busy town, players coming and going)
/// kept growing ~500 MB of shape geometry an hour, until a 4 GB card ran out (players arriving
/// drawn without their gear). Only used while the GPU's memory is nearly full. Returns how many
/// tessellations were freed.
pub fn evict_unused(unused_secs: u32) -> usize {
    let cutoff = clock().saturating_sub(unused_secs);
    REGISTRY.with(|registry| {
        let mut registry = registry.borrow_mut();
        let mut freed = 0;
        registry.retain(|cache| {
            let Some(cache) = cache.upgrade() else {
                return false;
            };
            // A cache in use right now (it can't be, between frames) is just skipped.
            if let Ok(mut cache) = cache.try_borrow_mut() {
                freed += cache.evict_older_than(cutoff);
            }
            true
        });
        // Turu: the parses of shapes not drawn or hit-tested since, too (they're parsed again
        // from their tags if drawn again, see `graphic::parse_slots`).
        let parses = crate::display_object::graphic::parse_slots::evict_older_than(cutoff);
        if parses > 0 {
            tracing::info!(
                target: "ruffle_aqw_perf",
                "let go of {parses} shape parses not drawn for {unused_secs} s"
            );
        }
        freed
    })
}

/// A cache for tessellated shapes at different scales, using a simple LRU eviction policy.
/// (LRU index: 0, MRU index: len - 1)
///
/// The cache stores a fixed number of entries, and when it is full, the least recently
/// used entry is evicted to make room for new entries.
///
/// This is used to avoid retessellating shapes at similar scales multiple times, which can be expensive.
impl TessellationCache {
    /// Creates a new, empty tessellation cache.
    pub(crate) fn new() -> Self {
        Self {
            entries: std::array::from_fn(|_| None),
            len: 0,
            mode: edge_mode(),
            stretch_misses: 0,
            stretch_miss_at: u32::MAX,
            parked: None,
            id: NEXT_ID.with(|next| {
                let id = next.get();
                next.set(id.wrapping_add(1));
                id
            }),
        }
    }

    /// AQW build: a new, empty cache to share, registered for `evict_unused`.
    pub(crate) fn new_shared() -> Rc<RefCell<Self>> {
        let cache = Rc::new(RefCell::new(Self::new()));
        REGISTRY.with(|registry| {
            let mut registry = registry.borrow_mut();
            // Dead entries keep their (small) allocation; drop them now and then, so scripts
            // creating many `Shape`s over hours don't pile them up.
            if registry.len() >= NEXT_PRUNE.with(Cell::get) {
                registry.retain(|cache| cache.strong_count() > 0);
                NEXT_PRUNE.with(|next| next.set((registry.len() * 2).max(4096)));
            }
            registry.push(Rc::downgrade(&cache));
        });
        cache
    }

    /// AQW build: drops the entries when the edge mode has changed (the stage quality, with
    /// Flash-style edges).
    ///
    /// Turu: keeps them aside instead, and takes back those of the new mode if they're the ones
    /// kept aside. AQW's automatic quality switches between Medium and Low every few seconds on
    /// a slow phone (Low makes the game fast enough, so it goes back to Medium), and each switch
    /// tessellated every shape on screen again (about a thousand in Battleon); the shapes not
    /// ready in time were left out of that picture, so the skill bar and the Game Menu
    /// flickered. With two modes' tessellations kept, only the first switch each way costs. (The
    /// kept ones are freed as the others when not drawn for a while: `evict_older_than`.)
    fn check_mode(&mut self) {
        let mode = edge_mode();
        if self.mode != mode {
            let current = Parked {
                mode: self.mode,
                entries: std::mem::replace(&mut self.entries, std::array::from_fn(|_| None)),
                len: std::mem::take(&mut self.len),
            };
            if let Some(parked) = self.parked.take().filter(|parked| parked.mode == mode) {
                self.entries = parked.entries;
                self.len = parked.len;
            }
            self.parked = (current.len > 0).then(|| Box::new(current));
            self.mode = mode;
        }
    }

    /// AQW build: drops the entries last drawn before `cutoff`; returns how many.
    fn evict_older_than(&mut self, cutoff: u32) -> usize {
        self.evict(|(_, _, drawn)| !drawn.since(cutoff))
    }

    /// Drops the entries that are `unwanted`; returns how many.
    fn evict(&mut self, unwanted: impl Fn(&(Measure, ShapeHandle, Drawn)) -> bool) -> usize {
        let mut kept = 0;
        for i in 0..self.len {
            let entry = self.entries[i].take();
            if let Some(entry) = entry
                && !unwanted(&entry)
            {
                self.entries[kept] = Some(entry);
                kept += 1;
            }
        }
        let mut evicted = self.len - kept;
        self.len = kept;
        // Turu: the other mode's too.
        if let Some(parked) = &mut self.parked {
            let mut kept = 0;
            for i in 0..parked.len {
                let entry = parked.entries[i].take();
                if let Some(entry) = entry
                    && !unwanted(&entry)
                {
                    parked.entries[kept] = Some(entry);
                    kept += 1;
                }
            }
            evicted += parked.len - kept;
            parked.len = kept;
            if kept == 0 {
                self.parked = None;
            }
        }
        evicted
    }

    /// Finds the cached shape handle with the closest scale to the target scale.
    ///
    /// If the closest scale is NOT within the retessellation threshold,
    /// then `None` is returned, indicating that the shape should be retessellated at the target scale.
    ///
    /// AQW build: a shape whose stretch keeps changing (squashed and turning, like a magic
    /// circle spinning on a floor drawn flat) was tessellated again every frame; when it keeps
    /// missing only for the stretch, in 3 different seconds (copies of a shape drawn squashed
    /// differently miss only in the first frame), it's tessellated without one (`target` is
    /// changed to say so; tessellate for it on a miss).
    pub(crate) fn find_near_and_touch(&mut self, target: &mut Measure) -> Option<ShapeHandle> {
        let unstretched = |target: &mut Measure| {
            target.stretch = [1.0, 0.0, 1.0, target.stretch[3]];
        };
        if self.stretch_misses >= 3 {
            unstretched(target);
        }
        let found = self.find(*target);
        if found.is_none()
            && target.stretch[..3] != NO_STRETCH[..3]
            && self.entries[..self.len]
                .iter()
                .flatten()
                .any(|(cached, _, _)| near_scale(target.scale, cached.scale))
        {
            let now = clock();
            if self.stretch_miss_at != now {
                self.stretch_miss_at = now;
                self.stretch_misses += 1;
            }
            if self.stretch_misses >= 3 {
                unstretched(target);
                return self.find(*target);
            }
        }
        found
    }

    fn find(&mut self, target: Measure) -> Option<ShapeHandle> {
        self.check_mode();
        let mut best_index = None;
        let mut best_deviation = f32::INFINITY;
        // AQW build, with lean render only (see `replay::lean_render`): a measure that isn't
        // near any, itself included (a shape scaled to nothing, or by something that isn't a
        // number), never found a tessellation: each lookup made a new one and pushed another
        // out, so every picture tessellated the shape again, and its other copies with it
        // once theirs were pushed out. Lean render's check compares a walk's tessellations
        // with those of a second walk of the same picture: such a measure finds the one made
        // for exactly it.
        let lost = crate::display_object::replay::lean_tracking() && !target.near(&target);

        for (index, entry) in self.entries[..self.len].iter().enumerate() {
            if let Some((cached, _, _)) = entry {
                let ratio = f32::abs(target.scale / cached.scale);

                // Check if the cached scale is within the retessellation threshold of the target scale.
                if target.near(cached) {
                    // Choose the cached entry with the smallest deviation from the target scale.
                    let deviation = f32::abs(ratio - 1.0);

                    if deviation < best_deviation {
                        best_deviation = deviation;
                        best_index = Some(index);
                    }
                } else if lost && target.same_bits(cached) {
                    best_index = Some(index);
                    break;
                }
            }
        }

        // If we found a suitable cached entry, move it to the most recently used position.
        best_index.map(|index| self.touch_entry(index))
    }

    /// Inserts a new cached shape handle with the given scale.
    ///
    /// If the cache is full, the least recently used entry will be evicted to make room for the new entry.
    /// We assume that the caller has already checked that the new entry is not too similar to existing entries.
    pub(crate) fn insert(&mut self, measure: Measure, handle: ShapeHandle) {
        self.check_mode();
        if made_for::on() {
            made_for::note(&handle, self.id);
        }
        if self.len < capacity() {
            // If the cache is not full, simply add the new entry at the end.
            self.entries[self.len] = Some((measure, handle, Drawn::now()));
            self.len += 1;
            return;
        }

        // If the cache is full, evict the least recently used entry.
        for i in 1..self.len {
            self.entries[i - 1] = self.entries[i].take();
        }

        self.entries[self.len - 1] = Some((measure, handle, Drawn::now()));
    }

    /// AQW build: swaps the entry holding `old` (compared by identity) for `new`, keeping its
    /// scale and position; with `None` the entry is removed. Used to fill in a deferred
    /// tessellation (see `graphic::deferred_shapes`).
    pub(crate) fn replace(&mut self, old: &ShapeHandle, new: Option<ShapeHandle>) {
        let holds_old = |entry: &Option<(Measure, ShapeHandle, Drawn)>| {
            entry
                .as_ref()
                .is_some_and(|(_, handle, _)| std::sync::Arc::ptr_eq(&handle.0, &old.0))
        };
        // Turu: a tessellation started before the edge mode changed is with the other mode's
        // (`check_mode`).
        if !self.entries[..self.len].iter().any(holds_old)
            && let Some(parked) = &mut self.parked
            && let Some(index) = parked.entries[..parked.len].iter().position(holds_old)
        {
            match new {
                Some(new) => {
                    if made_for::on() {
                        made_for::pass_on(old, &new);
                    }
                    if let Some((_, handle, _)) = &mut parked.entries[index] {
                        *handle = new;
                    }
                }
                None => {
                    for i in index + 1..parked.len {
                        parked.entries[i - 1] = parked.entries[i].take();
                    }
                    parked.entries[parked.len - 1] = None;
                    parked.len -= 1;
                }
            }
            return;
        }
        let Some(index) = self.entries[..self.len].iter().position(holds_old) else {
            return;
        };
        match new {
            Some(new) => {
                if made_for::on() {
                    made_for::pass_on(old, &new);
                }
                if let Some((_, handle, _)) = &mut self.entries[index] {
                    *handle = new;
                }
            }
            None => {
                for i in index + 1..self.len {
                    self.entries[i - 1] = self.entries[i].take();
                }
                self.entries[self.len - 1] = None;
                self.len -= 1;
            }
        }
    }

    /// Returns the number of cached entries currently stored in the cache.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Moves the entry at the given index to the most recently used position and returns its shape handle.
    fn touch_entry(&mut self, index: usize) -> ShapeHandle {
        if let Some(entry) = &mut self.entries[index] {
            entry.2.touch();
        }
        if index == self.len - 1 {
            // The entry is already the most recently used, so we can return its handle directly.
            return self.entries[index]
                .as_ref()
                .expect("tessellation cache entry exists")
                .1
                .clone();
        }

        let entry = self.entries[index].take().expect("entry exists");

        for i in index + 1..self.len {
            self.entries[i - 1] = self.entries[i].take();
        }

        // Move touched entry to MRU position (end)
        self.entries[self.len - 1] = Some(entry.clone());
        entry.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruffle_render::backend::ShapeHandleImpl;
    use std::sync::Arc;

    #[derive(Debug)]
    struct Tessellation;
    impl ShapeHandleImpl for Tessellation {}

    const AT: Measure = Measure {
        scale: 1.0,
        stretch: NO_STRETCH,
    };

    fn shape() -> ShapeHandle {
        ShapeHandle(Arc::new(Tessellation))
    }

    /// The 3-minute sweep (`evict_unused` at `now`).
    fn sweep(cache: &mut TessellationCache, now: u32) -> usize {
        set_clock(now);
        cache.evict_older_than(now.saturating_sub(180))
    }

    /// A valid cached clip is drawn from its texture without walking its children: their
    /// shapes are held by the cache for as long as it is drawn, and let go on schedule once
    /// it isn't (hidden, off the stage).
    #[test]
    fn a_shape_in_a_cached_clip_on_screen_is_kept_until_the_clip_is_not_drawn() {
        let holder = Rc::new(Holder::default());
        let mut cache = TessellationCache::new();
        set_clock(100);
        holder.shown();
        holder.begin_redraw();
        cache.insert(AT, shape());
        Holder::end_redraw();
        // Ten minutes drawn from its texture, one stamp a picture.
        for now in (101..=700).step_by(60) {
            set_clock(now);
            holder.shown();
            assert_eq!(sweep(&mut cache, now), 0, "on screen at {now} s, inside the cached clip");
        }
        assert_eq!(cache.len(), 1);
        // Last drawn at 641 s: freed like any shape not drawn for 3 minutes.
        assert_eq!(sweep(&mut cache, 821), 0);
        assert_eq!(sweep(&mut cache, 822), 1);
    }

    /// A shape the cache no longer draws (its clip removed, then the cache redrawn) and a shape
    /// of a cache that is gone are freed on schedule.
    #[test]
    fn a_shape_removed_from_a_cached_clip_or_with_its_cache_gone_is_let_go() {
        let holder = Rc::new(Holder::default());
        let (mut removed, mut kept) = (TessellationCache::new(), TessellationCache::new());
        set_clock(100);
        holder.shown();
        holder.begin_redraw();
        removed.insert(AT, shape());
        kept.insert(AT, shape());
        Holder::end_redraw();
        // Redrawn without the first one.
        set_clock(200);
        holder.shown();
        holder.begin_redraw();
        assert!(kept.find_near_and_touch(&mut AT.clone()).is_some());
        Holder::end_redraw();
        set_clock(700);
        holder.shown();
        assert_eq!(sweep(&mut removed, 700), 1, "removed from the clip");
        assert_eq!(sweep(&mut kept, 700), 0, "still in it");
        drop(holder);
        assert_eq!(sweep(&mut kept, 700), 1, "the cache is gone");
    }

    /// A cached clip inside another: while the outer one is drawn from its texture neither is
    /// walked, so the inner one's shapes are held through the outer one, until the outer one
    /// is redrawn without it.
    #[test]
    fn a_cached_clip_inside_another_is_held_by_the_outer_one() {
        let (outer, inner) = (Rc::new(Holder::default()), Rc::new(Holder::default()));
        let mut cache = TessellationCache::new();
        set_clock(100);
        outer.shown();
        outer.begin_redraw();
        inner.shown();
        inner.begin_redraw();
        cache.insert(AT, shape());
        Holder::end_redraw();
        Holder::end_redraw();
        set_clock(700);
        outer.shown();
        assert_eq!(sweep(&mut cache, 700), 0, "held through the outer cache");
        set_clock(710);
        outer.shown();
        outer.begin_redraw();
        Holder::end_redraw();
        assert_eq!(sweep(&mut cache, 710), 1, "the outer cache no longer draws the inner one");
    }

    /// A shape scaled to nothing (or by something that isn't a number) never found its
    /// tessellation: every lookup missed, so every picture made a new one. With lean render it
    /// finds the one made for exactly that measure; without, nothing changes.
    #[test]
    fn a_measure_near_nothing_finds_its_own_only_with_lean_render() {
        for lean in [false, true] {
            crate::display_object::replay::force_lean_tracking(Some(lean));
            let mut cache = TessellationCache::new();
            let handle = || ShapeHandle(Arc::new(Tessellation));
            let usual = Measure {
                scale: 1.0,
                stretch: NO_STRETCH,
            };
            let nothing = Measure {
                scale: 0.0,
                stretch: NO_STRETCH,
            };
            let not_a_number = Measure {
                scale: f32::NAN,
                stretch: NO_STRETCH,
            };
            let (for_usual, for_nothing, for_nan) = (handle(), handle(), handle());
            cache.insert(usual, for_usual.clone());
            cache.insert(nothing, for_nothing.clone());
            cache.insert(not_a_number, for_nan.clone());

            let mut found = |mut measure: Measure| cache.find_near_and_touch(&mut measure);
            let is = |found: Option<ShapeHandle>, handle: &ShapeHandle| {
                found.is_some_and(|found| Arc::ptr_eq(&found.0, &handle.0))
            };
            // A usual measure finds the one near it, as ever.
            assert!(is(found(usual), &for_usual));
            let close = Measure {
                scale: 1.2,
                stretch: NO_STRETCH,
            };
            assert!(is(found(close), &for_usual));
            assert_eq!(is(found(nothing), &for_nothing), lean);
            assert_eq!(is(found(not_a_number), &for_nan), lean);
            if !lean {
                assert!(found(nothing).is_none() && found(not_a_number).is_none());
            }
        }
        crate::display_object::replay::force_lean_tracking(None);
    }

    /// What lean render's check takes for the same tessellation: the very one, or one made
    /// for the same cache (from the same shape).
    #[test]
    fn tessellations_of_one_cache_are_alike() {
        let handle = || ShapeHandle(Arc::new(Tessellation));
        let (one, again, elsewhere, unknown) = (handle(), handle(), handle(), handle());
        made_for::note(&one, 7);
        made_for::note(&again, 7);
        made_for::note(&elsewhere, 8);
        assert!(made_alike(&one, &one) && made_alike(&unknown, &unknown));
        assert!(made_alike(&one, &again));
        assert!(!made_alike(&one, &elsewhere));
        assert!(!made_alike(&one, &unknown));
        // One made in the background takes its stand-in's place.
        let made = handle();
        assert!(!made_alike(&made, &one));
        made_for::pass_on(&again, &made);
        assert!(made_alike(&made, &one));
    }

    #[test]
    fn measure_of_handles_zero_and_nan_matrices_safely() {
        let zero = ruffle_render::matrix::Matrix {
            a: 0.0,
            b: 0.0,
            c: 0.0,
            d: 0.0,
            ..Default::default()
        };
        let nan = ruffle_render::matrix::Matrix {
            a: f32::NAN,
            b: 0.0,
            c: 0.0,
            d: f32::INFINITY,
            ..Default::default()
        };
        for edge_aa in [false, true] {
            let m_zero = Measure::of_with_edge_aa(&zero, edge_aa);
            assert!(m_zero.scale.is_finite() && m_zero.scale > 0.0);
            assert!(m_zero.stretch.iter().all(|v| v.is_finite()));

            let m_nan = Measure::of_with_edge_aa(&nan, edge_aa);
            assert!(m_nan.scale.is_finite() && m_nan.scale > 0.0);
            assert!(m_nan.stretch.iter().all(|v| v.is_finite()));
        }
    }
}
