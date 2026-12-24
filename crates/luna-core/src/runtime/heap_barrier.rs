//! Write barriers.

use super::*;

impl Heap {
    /// Forward write barrier: when a BLACK `parent` acquires a fresh reference
    /// to a WHITE `child`, gray the child (strings go straight to BLACK as
    /// leaves) and push onto the persistent gray queue so the next propagate
    /// step traces it. Mirrors PUC `luaC_barrier_`. No-op outside Propagate:
    /// a parent still black then is one the sweep has not reached, and with
    /// the marking over there is nothing to keep the child for.
    #[inline(always)]
    pub fn barrier_forward<T: GcObject>(&mut self, parent: Gc<T>, child: Value) {
        // SAFETY: `parent` is a handle, so its object is allocated, and a `GcObject` starts with its header
        unsafe { self.barrier_forward_header(parent.header(), child) }
    }

    /// [`Self::barrier_forward`] on the parent's header. One body for every
    /// object type, so callers inline only the call.
    ///
    /// # Safety
    /// `parent` is the header of an allocated object.
    unsafe fn barrier_forward_header(&mut self, parent: *mut GcHeader, child: Value) {
        // SAFETY: `parent` heads an allocated object (the caller's contract) and `child` holds a live handle; only flag bytes are read and written, no reference to either object is formed
        unsafe {
            if !is_black((*parent).flags) || self.phase != GcPhase::Propagate {
                return;
            }
            let ch = match child {
                Value::Str(s) => s.as_ptr() as *mut GcHeader,
                Value::Table(t) => t.as_ptr() as *mut GcHeader,
                Value::Closure(c) => c.as_ptr() as *mut GcHeader,
                Value::Native(n) => n.as_ptr() as *mut GcHeader,
                Value::Coro(c) => c.as_ptr() as *mut GcHeader,
                Value::Userdata(u) => u.as_ptr() as *mut GcHeader,
                _ => return,
            };
            let cf = (*ch).flags;
            if !is_white(cf) {
                return;
            }
            if (*ch).tag == ObjTag::Str {
                (*ch).flags = (*ch).with_slow((cf & !COLOR_BITS) | BLACK);
            } else {
                (*ch).flags = (*ch).with_slow(cf & !WHITE_BITS);
                self.push_gray(ch);
            }
        }
    }

    /// Backward write barrier for objects with many fields (tables, threads):
    /// demote the parent itself back to gray so propagate re-traces it.
    /// Mirrors PUC `luaC_barrierback_`. One call covers any number of
    /// subsequent stores until the next propagate finishes — much cheaper for
    /// tables than per-child forward barriers. Outside Propagate nothing is
    /// queued: a parent still black is one the sweep has not reached, and
    /// takes the colour the sweep would give it, so its next stores skip the
    /// barrier. An object queued then would be a root of the next
    /// collection, and keep what the program has dropped.
    #[inline(always)]
    pub fn barrier_back<T: GcObject>(&mut self, parent: Gc<T>) {
        // SAFETY: `parent` is a handle, so its object is allocated, and a `GcObject` starts with its header
        unsafe { self.barrier_back_header(parent.header()) }
    }

    /// The write barrier an in-place table store takes before it writes:
    /// `true` when the store may go ahead (after sending a black table back
    /// to gray, as [`Self::barrier_back`] does), `false`, having done
    /// nothing, when the table is read-only. One bit test covers both
    /// cases (`GcHeader::plain_store`).
    #[inline(always)]
    pub(crate) fn store_barrier(&mut self, t: Gc<crate::runtime::table::Table>) -> bool {
        if t.hdr.plain_store() {
            return true;
        }
        self.store_barrier_slow(t)
    }

    #[cold]
    #[inline(never)]
    fn store_barrier_slow(&mut self, t: Gc<crate::runtime::table::Table>) -> bool {
        if t.is_readonly() {
            return false;
        }
        self.barrier_back(t);
        true
    }

    /// [`Self::barrier_back`] on the parent's header, one body for every
    /// object type. Never inlined, so that a caller stays small enough for
    /// its own check of the stored value to be inlined.
    ///
    /// # Safety
    /// `parent` is the header of an allocated object.
    #[inline(never)]
    unsafe fn barrier_back_header(&mut self, parent: *mut GcHeader) {
        // SAFETY: `parent` heads an allocated object (the caller's contract); only its flag byte is read and written
        unsafe {
            let f = (*parent).flags;
            if !is_black(f) {
                return;
            }
            if self.phase != GcPhase::Propagate {
                (*parent).flags = (*parent).with_slow((f & !COLOR_BITS) | self.current_white);
                return;
            }
            (*parent).flags = (*parent).with_slow(f & !COLOR_BITS);
            self.push_gray(parent);
        }
    }

    /// Put `h`, already gray, on the persistent gray queue; when the queue
    /// cannot grow it stays gray and the next marker finds it by walking
    /// the object list.
    #[inline(always)]
    fn push_gray(&mut self, h: *mut GcHeader) {
        if self.gray.push(h).is_err() {
            self.gray_overflow = true;
        }
    }

    /// Every object's SLOW bit agrees with its BLACK bit and read-only mark
    /// (`GcHeader::with_slow`), which every colour change keeps: a missed
    /// one would let an interpreter store skip the write barrier or write
    /// into a read-only table. Checked in debug builds after each atomic
    /// step and at the end of each sweep and full collection.
    #[cfg(any(debug_assertions, feature = "gc-verify"))]
    pub(super) fn verify_slow_bits(&self, ctx: &str) {
        let check = |h: *mut GcHeader| {
            // SAFETY: `h` is on one of the heap's own lists, all of whose
            // elements are live allocations; only the header is read
            let (ok, flags) = unsafe { ((*h).slow_consistent(), (*h).flags) };
            assert!(ok, "[slow-bit] {ctx}: object {h:p} flags {flags:#x}");
        };
        for mut cur in [self.all, self.sweep_cur, self.fixed] {
            while !cur.is_null() {
                check(cur);
                // SAFETY: as above
                cur = unsafe { (*cur).next };
            }
        }
        for &h in self.finalize.iter().chain(&self.tobefnz) {
            check(h);
        }
    }
}
