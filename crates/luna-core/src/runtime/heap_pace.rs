//! Byte accounting and collection pacing.

use super::*;

/// A byte allocated pays for the collector to visit one object per
/// `BYTES_PER_WORK` bytes, times the step multiplier over 100 where that is
/// more than one.
const BYTES_PER_WORK: usize = 2;
/// A step that is not paid for waits until this much more is allocated.
const STEP_BYTES: usize = 8 << 10;
/// A cycle whose steps were granted this many times `live + want` objects is
/// no longer held to what was paid.
const UNPACED_VISITS: usize = 4;

/// The objects `to - from` bytes pay for at `stepmul`, in 128 bits: on a
/// 32-bit target the product passes `usize` after 86 MB.
fn paid_work(to: u64, from: u64, stepmul: usize) -> usize {
    let bytes = u128::from(to.saturating_sub(from));
    let paid = bytes / BYTES_PER_WORK as u128 * stepmul.max(100) as u128 / 100;
    usize::try_from(paid).unwrap_or(usize::MAX)
}

impl Heap {
    /// Number of GC-managed objects currently linked into the heap (live + not
    /// yet swept). Useful for `collectgarbage("count")`-style introspection.
    pub fn live_objects(&self) -> usize {
        self.live
    }

    /// Approximate heap size in bytes.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Pure-read walk over the intrusive `all`
    /// objects list, invoking `visit(tag)` once per live (or
    /// not-yet-swept) GC-managed object. Used by `luna-tools`'s
    /// `luna-heap-dump` to build a per-type histogram; embedders
    /// can reuse it for ad-hoc heap introspection.
    ///
    /// # Read-only contract
    ///
    /// The callback receives only the [`ObjTag`] discriminant and
    /// is invoked under a `&self` borrow on the heap: no pointer
    /// to the GC payload escapes, no `as_mut`-style aliasing is
    /// available, and the walk performs zero allocation in the
    /// loop. Safe to call between dispatch ticks (the only allocs
    /// happen in the caller's bookkeeping).
    ///
    /// The walk visits the live `all` list, the `sweep_cur` detached
    /// list and the never-swept fixed list, so a mid-cycle invocation
    /// reports the same total as [`Heap::live_objects`].
    pub fn walk_objects(&self, mut visit: impl FnMut(ObjTag)) {
        for head in [self.all, self.sweep_cur, self.fixed] {
            let mut cur = head;
            while !cur.is_null() {
                // SAFETY: pointers come from the runtime's
                // intrusive all-objects list. `&self` borrow on
                // the heap prevents concurrent mutation; the GC
                // cannot run while this walk holds the borrow,
                // so every `next` link is valid until consumed.
                let (tag, next) = unsafe { ((*cur).tag, (*cur).next) };
                visit(tag);
                cur = next;
            }
        }
    }

    /// Whether allocation has crossed the auto-GC threshold (cheap safe-point
    /// check for the interpreter loop).
    #[inline(always)]
    pub fn gc_due(&self) -> bool {
        self.bytes >= self.gc_limit && !self.no_gc()
    }

    /// No collection runs (`gc-trace` with `R38_NOGC` set).
    #[inline(always)]
    pub(crate) fn no_gc(&self) -> bool {
        #[cfg(feature = "gc-trace")]
        return self.trace.no_gc;
        #[cfg(not(feature = "gc-trace"))]
        false
    }

    /// `collectgarbage("stop"/"restart")`: suspend or resume auto-GC.
    pub(crate) fn gc_is_stopped(&self) -> bool {
        self.gc_stopped
    }

    pub(crate) fn gc_set_stopped(&mut self, stopped: bool) {
        self.gc_stopped = stopped;
        self.set_next_gc(self.next_gc);
    }

    pub(super) fn set_next_gc(&mut self, next: usize) {
        self.next_gc = next;
        self.gc_limit = if self.gc_stopped { usize::MAX } else { next };
    }

    /// Re-arm with caller-supplied `pause` (PUC param, % of live bytes): the
    /// next cycle is due at that size, and never under `GC_MIN_THRESHOLD`
    /// bytes. On a 32-bit target the product saturates, so a heap past 43 MB
    /// is always due.
    pub fn rearm_gc_pause(&mut self, pause: i64) {
        let pause = pause.max(0) as usize;
        let target = self
            .bytes
            .saturating_mul(pause)
            .saturating_div(100)
            .max(GC_MIN_THRESHOLD);
        self.set_next_gc(target);
    }

    /// The budget of the next automatic step, at most `want` objects: what
    /// the bytes allocated since the last cycle ended pay for (PUC's debt),
    /// less what this cycle's steps were granted. `None`, and the step is
    /// asked for again `STEP_BYTES` later, while that is under what
    /// `STEP_BYTES` pays for at a multiplier of 100. A cycle whose steps were
    /// granted `UNPACED_VISITS` times `live + want` objects gets `want`.
    #[inline(never)]
    pub(crate) fn take_step(&mut self, want: usize, stepmul: usize) -> Option<usize> {
        if self.step_taken / UNPACED_VISITS >= self.live.saturating_add(want) {
            return Some(want);
        }
        let left = paid_work(
            self.bytes as u64 + self.step_swept as u64,
            self.paid_from as u64,
            stepmul,
        )
        .saturating_sub(self.step_taken);
        if left < STEP_BYTES / BYTES_PER_WORK {
            // asked for only when a collection is due, so not while stopped
            self.gc_limit = self.bytes.saturating_add(STEP_BYTES);
            return None;
        }
        let budget = want.min(left);
        self.step_taken = self.step_taken.saturating_add(budget);
        Some(budget)
    }

    /// Whether automatic steps have been given work on the cycle under
    /// way. They set the next threshold when they end a cycle; an explicit
    /// collection or step that ends it for them has to do the same, or the
    /// old threshold, already passed, would start the next cycle at once.
    pub(crate) fn paced_cycle(&self) -> bool {
        self.step_taken > 0
    }

    /// A sweep step freed what it could: a step that was waiting for
    /// `STEP_BYTES` more is asked for at the pause's threshold again.
    pub(super) fn swept_some(&mut self) {
        self.set_next_gc(self.next_gc);
    }

    /// A cycle ended, whoever drove it (an automatic step, an explicit
    /// step or collection, an emergency): the next one is paid for from
    /// here, and a step that was waiting is asked for again at `next_gc`.
    pub(super) fn cycle_ended(&mut self) {
        self.paid_from = self.bytes;
        self.step_taken = 0;
        self.step_swept = 0;
        self.set_next_gc(self.next_gc);
    }

    /// Re-arm the auto-GC threshold after a collection: the next one is due
    /// once the heap doubles, and never under `GC_MIN_THRESHOLD` bytes.
    pub fn rearm_gc(&mut self) {
        self.set_next_gc(self.bytes.saturating_mul(2).max(GC_MIN_THRESHOLD));
    }

    /// Every live object is rooted now (an interpreter safe point, or the
    /// end of a collection): objects allocated from here on are young
    /// until the next such point.
    #[inline(always)]
    pub(crate) fn safe_point(&mut self) {
        self.young = self.all;
    }

    /// Mark every object allocated since the last [`Heap::safe_point`],
    /// and the object that was newest then, which keeps the boundary from
    /// being freed (and its address reused) by the collection. An
    /// emergency collection runs in the middle of an operation, whose new
    /// objects may be held only by Rust locals.
    pub(crate) fn mark_young(&self, m: &mut Marker) {
        let mut cur = self.all;
        while !cur.is_null() {
            // SAFETY: `cur` is on `all`, whose objects are allocated (nothing
            // is freed while marking); only the header is touched
            unsafe {
                m.header(cur);
                if cur == self.young {
                    break;
                }
                cur = (*cur).next;
            }
        }
    }
}
