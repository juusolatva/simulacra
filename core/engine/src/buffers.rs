//! Canvas-sized buffers a caller can reuse across renders.
//!
//! The brush styles stamp into a canvas-sized glow buffer, 8 bytes a pixel.
//! A fresh allocation this large comes from the operating system as untouched
//! pages, so a render that fills it pays a page fault per page, and freeing it
//! makes the kernel unmap pages under the other threads. An animation renders
//! many frames of one size, so the binary lends each frame the buffers of a
//! finished one with [`with_buffers`]: 4K brush animations ran 10 to 16%
//! faster. The RGB output is not reused: returning it to the next frame made
//! animations of shaded styles slower (`blobs` by a quarter), though they did
//! the same work.
//!
//! Reuse never changes an image: a reused glow buffer is cleared to zero
//! first, as a fresh one starts.

use std::cell::RefCell;

/// Buffers lent to renders with [`with_buffers`]: they keep their memory
/// between renders until dropped.
#[derive(Default)]
pub struct FrameBuffers {
    glow: Vec<f64>,
}

thread_local! {
    /// The buffers lent to the render running on this thread, if any.
    static LENT: RefCell<Option<FrameBuffers>> = const { RefCell::new(None) };
}

/// Puts back the buffers lent before, when [`with_buffers`] ends or unwinds.
struct Restore<'a> {
    buffers: &'a mut FrameBuffers,
    previous: Option<FrameBuffers>,
}

impl Drop for Restore<'_> {
    fn drop(&mut self) {
        let lent = LENT.replace(self.previous.take());
        *self.buffers = lent.unwrap_or_default();
    }
}

/// Runs `render` (such as [`render`](crate::render)) with `buffers` lent to
/// the renders it makes on this thread, and keeps what they leave in
/// `buffers` afterwards.
///
/// Calls may nest, as when the
/// thread pool runs another frame's job on this thread while a render waits
/// for its rows: each call lends its own buffers and puts the outer call's
/// back when it ends.
pub fn with_buffers<R>(buffers: &mut FrameBuffers, render: impl FnOnce() -> R) -> R {
    let previous = LENT.replace(Some(std::mem::take(buffers)));
    let _restore = Restore { buffers, previous };
    render()
}

/// A zeroed glow buffer of `len` cells: the lent one if it is large enough.
pub(crate) fn glow(len: usize) -> Vec<f64> {
    let lent = LENT.with_borrow_mut(|lent| lent.as_mut().map(|b| std::mem::take(&mut b.glow)));
    match lent {
        Some(mut cells) if cells.capacity() >= len => {
            cells.clear();
            cells.resize(len, 0.0);
            cells
        }
        // A new zeroed allocation can take pages the system already zeroed.
        _ => vec![0.0; len],
    }
}

/// Returns a glow buffer from [`glow`] to the lent buffers, if any are lent,
/// once the render is done with it.
pub(crate) fn return_glow(cells: Vec<f64>) {
    LENT.with_borrow_mut(|lent| {
        if let Some(buffers) = lent {
            buffers.glow = cells;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lent_buffers_are_zeroed_reused_and_kept() {
        let mut buffers = FrameBuffers::default();
        with_buffers(&mut buffers, || {
            let mut cells = glow(6);
            cells.fill(2.5);
            return_glow(cells);
        });
        let cells_at = buffers.glow.as_ptr();
        with_buffers(&mut buffers, || {
            let cells = glow(4);
            assert_eq!(cells, [0.0; 4]);
            assert_eq!(cells.as_ptr(), cells_at, "the glow buffer is reused");
            return_glow(cells);
        });
        assert_eq!(buffers.glow.len(), 4, "the glow buffer is kept");
    }

    #[test]
    fn without_lent_buffers_nothing_is_kept() {
        return_glow(vec![1.0; 8]);
        let cells = glow(3);
        assert_eq!(cells, [0.0; 3]);
        assert_eq!(cells.capacity(), 3, "a new buffer, not the returned one");
        assert!(LENT.with_borrow(Option::is_none));
    }

    #[test]
    fn nested_calls_put_the_outer_buffers_back() {
        let mut outer = FrameBuffers {
            glow: vec![0.0; 16],
        };
        with_buffers(&mut outer, || {
            let mut inner = FrameBuffers::default();
            with_buffers(&mut inner, || return_glow(glow(2)));
            assert_eq!(inner.glow.len(), 2);
            let cells = glow(10);
            assert_eq!(cells.capacity(), 16, "the outer buffer is lent again");
            return_glow(cells);
        });
        assert_eq!(outer.glow.len(), 10, "the outer buffers are kept");
        assert!(LENT.with_borrow(Option::is_none));
    }

    #[test]
    fn buffers_are_put_back_when_a_render_panics() {
        let mut buffers = FrameBuffers { glow: vec![0.0; 3] };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_buffers(&mut buffers, || panic!("render failed"))
        }));
        assert!(result.is_err());
        assert_eq!(buffers.glow.len(), 3);
        assert!(LENT.with_borrow(Option::is_none));
    }
}
