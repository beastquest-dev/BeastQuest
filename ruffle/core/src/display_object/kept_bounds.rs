//! AQW build: the bounds of a cached object's subtree, kept between frames.
//!
//! `render_base` needs them on every frame for every object with a bitmap cache, also when the
//! cached picture is reused as is, and working them out walks the whole subtree. They only
//! change when something in the subtree does, or the object's own linear transform or the
//! view's scale: a move of the object (tx, ty) only shifts them.
//!
//! A walk flags every object it visits (`BOUNDS_WALKED`). Anything that can change an
//! object's bounds drops what was kept on it and on the flagged objects above it
//! (`DisplayObjectBase::drop_bounds`): `replay::mark_dirty` and `invalidate_cached_bitmap`
//! for changes of an object, and `replay::mark_moved` (from the parent up) for changes of its
//! own transform. The climb stops at the first object nothing walked: nothing above it keeps
//! bounds that depend on it, as whatever put it there changed its parent.

use crate::display_object::{DisplayObject, DisplayObjectBase, TDisplayObject};
use ruffle_render::matrix::Matrix;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use swf::{Rectangle, Twips};

#[derive(Clone, Copy)]
struct Kept {
    /// The object's `a`, `b`, `c`, `d` and the view's `a`, `d` they were worked out with.
    key: [f32; 6],
    /// Relative to the object's origin (unless empty).
    bounds: Rectangle<Twips>,
}

/// Per display object. Copies (instantiated symbols) start with nothing kept.
#[derive(Default)]
pub struct KeptBounds(Cell<Option<Kept>>);

impl Clone for KeptBounds {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl KeptBounds {
    pub fn is_set(&self) -> bool {
        self.0.get().is_some()
    }

    pub fn clear(&self) {
        self.0.set(None);
    }
}

fn shift(bounds: Rectangle<Twips>, x: Twips, y: Twips) -> Rectangle<Twips> {
    if !bounds.is_valid() {
        return bounds;
    }
    Rectangle {
        x_min: Twips::new(bounds.x_min.get().wrapping_add(x.get())),
        x_max: Twips::new(bounds.x_max.get().wrapping_add(x.get())),
        y_min: Twips::new(bounds.y_min.get().wrapping_add(y.get())),
        y_max: Twips::new(bounds.y_max.get().wrapping_add(y.get())),
    }
}

/// Compare every reuse with a fresh walk: always in debug builds, else only with
/// `RUFFLE_CHECK_KEPT_BOUNDS=1`, for a check in the real game.
fn check() -> bool {
    static ASKED: OnceLock<bool> = OnceLock::new();
    cfg!(debug_assertions)
        || *ASKED.get_or_init(|| std::env::var("RUFFLE_CHECK_KEPT_BOUNDS").is_ok_and(|v| v == "1"))
}

fn count_check(stale: bool, id: u16) {
    static REUSED: AtomicU64 = AtomicU64::new(0);
    static STALE: AtomicU64 = AtomicU64::new(0);
    let reused = REUSED.fetch_add(1, Ordering::Relaxed) + 1;
    let total = STALE.fetch_add(u64::from(stale), Ordering::Relaxed) + u64::from(stale);
    if (stale && total <= 20) || reused.is_multiple_of(10_000) {
        tracing::info!(target: "ruffle_aqw_perf", "kept bounds: {reused} reused, {total} stale (object {id})");
    }
}

/// `object.render_bounds_with_transform(matrix, false, view_matrix)`, from what was kept if
/// nothing that goes into it changed.
pub(crate) fn render_bounds<'gc>(
    object: DisplayObject<'gc>,
    matrix: &Matrix,
    view_matrix: &Matrix,
) -> Rectangle<Twips> {
    let key = [
        matrix.a,
        matrix.b,
        matrix.c,
        matrix.d,
        view_matrix.a,
        view_matrix.d,
    ];
    let base: &DisplayObjectBase<'gc> = &object.base();
    if let Some(kept) = base.kept_bounds().0.get()
        && kept.key == key
    {
        let bounds = shift(kept.bounds, matrix.tx, matrix.ty);
        if check() {
            let fresh = object.render_bounds_with_transform(matrix, false, view_matrix);
            debug_assert_eq!(bounds, fresh, "object {} has stale bounds", object.id());
            count_check(bounds != fresh, object.id());
        }
        return bounds;
    }
    #[cfg(test)]
    WALKS.set(WALKS.get() + 1);
    let bounds = object.render_bounds_with_transform(matrix, false, view_matrix);
    // (Not if something changed during the walk itself.)
    if base.was_walked() {
        base.kept_bounds().0.set(Some(Kept {
            key,
            bounds: shift(
                bounds,
                Twips::new(matrix.tx.get().wrapping_neg()),
                Twips::new(matrix.ty.get().wrapping_neg()),
            ),
        }));
    }
    bounds
}

#[cfg(test)]
thread_local! {
    /// How often `render_bounds` had to walk.
    static WALKS: Cell<u32> = const { Cell::new(0) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::UpdateContext;
    use crate::display_object::{MovieClip, TDisplayObjectContainer as _};
    use crate::drawing::Drawing;
    use crate::tag_utils::{SwfMovie, SwfMovieData};
    use crate::PlayerBuilder;
    use ruffle_render::filters::Filter;
    use ruffle_render::shape_utils::DrawCommand;
    use swf::Point;

    const DEPTHS: i32 = 40;

    fn clip<'gc>(context: &mut UpdateContext<'gc>) -> MovieClip<'gc> {
        let movie = SwfMovie::new(context.gc(), SwfMovieData::empty(10, None));
        MovieClip::new(movie, context.gc())
    }

    /// Draws a line from (0, 0) to `to` pixels.
    fn draw(drawing: &mut Drawing, to: f64) {
        drawing.draw_command(DrawCommand::MoveTo(Point::new(Twips::ZERO, Twips::ZERO)));
        drawing.draw_command(DrawCommand::LineTo(Point::new(
            Twips::from_pixels(to),
            Twips::from_pixels(to),
        )));
    }

    fn add<'gc>(
        context: &mut UpdateContext<'gc>,
        parent: MovieClip<'gc>,
        depth: i32,
    ) -> MovieClip<'gc> {
        let child = clip(context);
        draw(&mut child.drawing_mut(), 10.0 + f64::from(depth));
        parent.as_container().unwrap()
            .replace_at_depth(context, child.into(), depth);
        child
    }

    /// The bounds asked for as `render_base` does, checked against a fresh walk. True if
    /// they were kept from before.
    fn ask<'gc>(x: MovieClip<'gc>, matrix: Matrix) -> bool {
        let object: DisplayObject<'gc> = x.into();
        let before = WALKS.get();
        let bounds = render_bounds(object, &matrix, &Matrix::IDENTITY);
        assert_eq!(
            bounds,
            object.render_bounds_with_transform(&matrix, false, &Matrix::IDENTITY)
        );
        WALKS.get() == before
    }

    fn kept<'gc>(x: MovieClip<'gc>) -> bool {
        x.base().kept_bounds().is_set()
    }

    fn with_context(f: impl for<'gc> FnOnce(&mut UpdateContext<'gc>)) {
        let player = PlayerBuilder::new().build();
        player.lock().unwrap().mutate_with_update_context(f);
    }

    #[test]
    fn kept_until_something_in_the_subtree_changes() {
        with_context(|context| {
            let top = clip(context);
            let x = add(context, top, 1);
            let a = add(context, x, 1);
            let b = add(context, a, 1);
            let m = Matrix::translate(Twips::from_pixels(100.0), Twips::from_pixels(50.0));
            // A change below x drops what x kept, and the next walk is right.
            let dropped = |name: &str| assert!(!kept(x), "{name}: still kept");

            assert!(!ask(x, m));
            assert!(ask(x, m));
            // Moves of x, and of the screen around it, keep.
            x.set_x(Twips::from_pixels(7.0));
            x.set_y(Twips::from_pixels(8.0));
            assert!(kept(x), "x moved");
            assert!(ask(x, Matrix::translate(Twips::new(-333), Twips::new(901))));
            // Its own linear transform, and the view's scale, don't.
            assert!(!ask(x, Matrix::scale(2.0, 2.0)));
            assert!(ask(x, Matrix::scale(2.0, 2.0)));
            assert!(!ask(x, m));

            b.set_x(Twips::from_pixels(30.0));
            dropped("moved");
            settle_again(x, m);
            b.set_y(Twips::from_pixels(-30.0));
            dropped("moved y");
            settle_again(x, m);
            b.set_matrix(Matrix::scale(3.0, 1.5));
            dropped("matrix");
            settle_again(x, m);
            a.set_scale_x(crate::display_object::Percent::from_unit(0.5));
            dropped("scaled");
            settle_again(x, m);
            a.set_rotation(crate::display_object::Degrees::from_radians(1.0));
            dropped("rotated");
            settle_again(x, m);
            b.set_visible(context, false);
            dropped("hidden");
            settle_again(x, m);
            b.set_filters(Box::new([Filter::BlurFilter(swf::BlurFilter {
                blur_x: swf::Fixed16::from_f64(4.0),
                blur_y: swf::Fixed16::from_f64(4.0),
                flags: swf::BlurFilterFlags::from_passes(1),
            })]));
            dropped("filters");
            settle_again(x, m);
            draw(&mut b.drawing_mut(), 500.0);
            dropped("drawing");
            settle_again(x, m);
            let c = add(context, b, 2);
            dropped("child added");
            settle_again(x, m);
            b.as_container().unwrap().remove_child(context, c.into());
            dropped("child removed");
            settle_again(x, m);
        });
    }

    fn settle_again<'gc>(x: MovieClip<'gc>, m: Matrix) {
        assert!(!ask(x, m));
        assert!(ask(x, m));
    }

    #[test]
    fn nested_kept_bounds_are_dropped_with_the_inner_change() {
        with_context(|context| {
            let outer = clip(context);
            let inner = add(context, outer, 1);
            let leaf = add(context, inner, 1);
            let other = add(context, outer, 2);
            let m = Matrix::IDENTITY;
            settle_again(outer, m);
            settle_again(inner, m);
            // A change beside the inner one leaves it alone.
            draw(&mut other.drawing_mut(), 70.0);
            assert!(!kept(outer) && kept(inner));
            // The outer one walks (flagging the inner subtree again), then the leaf changes.
            settle_again(outer, m);
            draw(&mut leaf.drawing_mut(), 300.0);
            assert!(!kept(outer) && !kept(inner));
            settle_again(inner, m);
            settle_again(outer, m);
        });
    }

    /// About 40 animated clips inside cached ones, most of them still: how many of the
    /// cached ones need a walk in a frame.
    #[test]
    fn walks_per_frame_in_a_crowd() {
        with_context(|context| {
            let top = clip(context);
            let crowd: Vec<_> = (0..DEPTHS)
                .map(|depth| {
                    let x = add(context, top, depth + 1);
                    let part = add(context, x, 1);
                    (x, add(context, part, 1))
                })
                .collect();
            let m = Matrix::IDENTITY;
            let mut walks = 0;
            for frame in 0..30 {
                // Three of them animate; all of them walk about.
                for (i, (x, leaf)) in crowd.iter().enumerate() {
                    x.set_x(Twips::new(frame * 20 + i as i32));
                    if i < 3 {
                        leaf.set_x(Twips::new(frame * 40));
                    }
                }
                for (x, _) in &crowd {
                    if !ask(*x, m) && frame > 0 {
                        walks += 1;
                    }
                }
            }
            println!("walks per frame: {} before, {} after", DEPTHS, walks / 29);
            assert_eq!(walks, 3 * 29);
        });
    }
}
