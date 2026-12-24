//! What pays for the automatic steps of a collection.

use super::*;

#[test]
fn two_gigabytes_pay_for_a_quarter_of_that_in_objects() {
    // a product in `usize` stops at 42,949,672 objects on a 32-bit target
    let mut heap = Heap::new();
    let boot = heap.bytes;
    for bytes in [1usize << 31, 3 << 30, u32::MAX as usize] {
        for stepmul in [1, 100, 1_000_000, i32::MAX as usize, usize::MAX] {
            heap.bytes = bytes;
            heap.cycle_ended();
            heap.paid_from = 0;
            let want = bytes / 2;
            assert_eq!(
                heap.take_step(want, stepmul),
                Some(want),
                "{bytes} {stepmul}"
            );
            // and a second step: the first took all that 100 pays for
            let more = heap.take_step(want, stepmul);
            assert_eq!(more.is_some(), stepmul > 100, "{bytes} {stepmul}");
        }
    }
    // the objects the heap was made with are freed against this
    heap.bytes = boot;
}

#[test]
fn a_cycle_that_ends_drops_the_wait_of_an_unpaid_step() {
    let mut heap = Heap::new();
    let boot = heap.bytes;
    heap.bytes = GC_MIN_THRESHOLD;
    heap.cycle_ended();
    assert!(heap.gc_due());
    // nothing allocated since the cycle ended: the step waits
    assert_eq!(heap.take_step(64_000, 100), None);
    assert!(!heap.gc_due());
    heap.bytes += 8 << 10;
    assert!(heap.gc_due());
    assert_eq!(heap.take_step(64_000, 100), Some(4096));
    assert_eq!(heap.take_step(64_000, 100), None);
    // an explicit collection ends the cycle: due at the pause's target again
    heap.bytes = 2 * GC_MIN_THRESHOLD;
    heap.collect(&[]);
    assert!(heap.gc_due());
    assert_eq!(heap.take_step(64_000, 100), None);
    // the objects the heap was made with are freed against this
    heap.bytes = boot;
}

#[test]
fn what_the_sweep_frees_was_allocated_all_the_same() {
    let mut heap = Heap::new();
    let boot = heap.bytes;
    heap.bytes = 64 << 20;
    heap.cycle_ended();
    heap.bytes += 1 << 20;
    // the sweep gave 32 MB back: the megabyte allocated still pays
    heap.bytes -= 32 << 20;
    heap.step_swept = 32 << 20;
    assert_eq!(heap.take_step(64_000, 100), Some(64_000));
    // the objects the heap was made with are freed against this
    heap.bytes = boot;
}

#[test]
fn a_cycle_its_steps_cannot_end_is_no_longer_held() {
    let mut heap = Heap::new();
    let boot = heap.bytes;
    heap.bytes = GC_MIN_THRESHOLD;
    heap.cycle_ended();
    assert_eq!(heap.take_step(64_000, 100), None);
    heap.step_taken = 4 * (64_000 + heap.live_objects());
    assert_eq!(heap.take_step(64_000, 100), Some(64_000));
    // the objects the heap was made with are freed against this
    heap.bytes = boot;
}

#[test]
fn a_sweep_step_leaves_no_wait_behind() {
    let mut heap = Heap::new();
    let boot = heap.bytes;
    heap.bytes = 4 * GC_MIN_THRESHOLD;
    heap.cycle_ended();
    assert_eq!(heap.take_step(64_000, 100), None);
    heap.bytes += 8 << 10;
    assert_eq!(heap.take_step(64_000, 100), Some(4096));
    // the step swept a megabyte: still over the threshold, so still due
    heap.bytes -= GC_MIN_THRESHOLD;
    heap.step_swept = GC_MIN_THRESHOLD;
    heap.swept_some();
    let due = heap.gc_due();
    // the objects the heap was made with are freed against this
    heap.bytes = boot;
    assert!(due);
}

/// One automatic or explicit step as the VM drives it, on `roots`; `true`
/// when it ended the cycle.
fn step(heap: &mut Heap, roots: &[Value], budget: usize) -> bool {
    if heap.gc_phase_is_pause() {
        heap.gc_start_propagate(roots, &[]);
    }
    if heap.gc_phase_is_propagate() {
        if !heap.gc_step_propagate(budget) {
            return false;
        }
        heap.gc_finish_atomic();
    }
    heap.gc_sweep_step(budget)
}

/// A safe point after an allocation; `true` when a cycle ended there.
fn safe_point(heap: &mut Heap, roots: &[Value], pause: i64) -> bool {
    if !heap.gc_due() {
        return false;
    }
    let want = (heap.live_objects() / 4).max(64_000);
    let Some(budget) = heap.take_step(want, 100) else {
        return false;
    };
    let ended = step(heap, roots, budget);
    if ended {
        heap.rearm_gc_pause(pause);
    }
    ended
}

#[test]
#[cfg_attr(miri, ignore)]
fn automatic_collection_comes_back_after_any_history() {
    // whatever a program did before (kept, dropped, stored into what it
    // keeps, stepped or collected by hand, stopped and restarted, changed
    // the pause), a cycle ends
    // once it has allocated up to the pause's threshold and then what pays
    // for the cycle: three visits an object, and a few waits
    let mut seed = 0x9E37_79B9_u32;
    let mut rand = |n: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % n
    };
    for _ in 0..8 {
        let mut heap = Heap::new();
        // a heap counts no bytes until it has made what a new state holds
        heap.acct_boot().expect("memory");
        let mut roots: Vec<Value> = Vec::new();
        let mut pause = [0, 50, 100, 200][rand(4) as usize];
        for _ in 0..25 {
            match rand(9) {
                0 | 1 => {
                    for _ in 0..rand(12_000) {
                        roots.push(Value::Table(heap.new_table()));
                        safe_point(&mut heap, &roots, pause);
                    }
                }
                2 => {
                    for _ in 0..rand(12_000) {
                        heap.new_table();
                        safe_point(&mut heap, &roots, pause);
                    }
                }
                3 => roots.truncate(rand(roots.len() as u32 + 1) as usize),
                4 => {
                    heap.collect(&roots);
                }
                5 => {
                    step(&mut heap, &roots, 1 + rand(8_000) as usize);
                }
                6 => {
                    heap.gc_set_stopped(true);
                    for _ in 0..rand(8_000) {
                        heap.new_table();
                        safe_point(&mut heap, &roots, pause);
                    }
                    heap.gc_set_stopped(false);
                }
                7 => {
                    // stores, in whatever phase the cycle is
                    for _ in 0..rand(2_000) {
                        if let Some(&Value::Table(t)) =
                            roots.get(rand(roots.len() as u32 + 1) as usize)
                        {
                            heap.barrier_back(t);
                        }
                        safe_point(&mut heap, &roots, pause);
                    }
                }
                _ => pause = [0, 50, 100, 200][rand(4) as usize],
            }
            // two bytes a visit, and eight waits of 8 KB
            let allowed = heap.bytes.max(heap.next_gc) + 2 * 3 * heap.live_objects() + (64 << 10);
            while !{
                heap.new_table();
                safe_point(&mut heap, &roots, pause)
            } {
                assert!(
                    heap.bytes <= allowed,
                    "no cycle ended: {} bytes, {allowed} allowed, pause {pause}",
                    heap.bytes
                );
            }
        }
        // and one collection frees all of it, stored into or not
        heap.collect(&[]);
        assert_eq!(heap.collect(&[]), 0);
    }
}
