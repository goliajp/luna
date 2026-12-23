//! The write barriers once the marking of a cycle is over.

use super::*;

/// A heap whose cycle has marked `root` and not yet swept it.
fn marked_not_swept(heap: &mut Heap, root: Gc<Table>) {
    heap.gc_start_propagate(&[Value::Table(root)], &[]);
    while !heap.gc_step_propagate(usize::MAX) {}
    heap.gc_finish_atomic();
    assert!(heap.gc_phase_is_sweep());
}

#[test]
fn a_store_during_the_sweep_makes_no_root() {
    let mut heap = Heap::new();
    let table = heap.new_table();
    marked_not_swept(&mut heap, table);
    // the program stores into the table, then drops it
    heap.barrier_back(table);
    assert!(heap.collect(&[]) >= 1);
    // one collection freed it: nothing is left for a second
    assert_eq!(heap.collect(&[]), 0);
}

#[test]
fn a_new_object_stored_during_the_sweep_makes_no_root() {
    let mut heap = Heap::new();
    let table = heap.new_table();
    marked_not_swept(&mut heap, table);
    let new = heap.new_table();
    heap.barrier_forward(table, Value::Table(new));
    // neither is held: one collection frees both
    assert!(heap.collect(&[]) >= 2);
    assert_eq!(heap.collect(&[]), 0);
}

#[test]
fn a_new_object_stored_during_the_sweep_is_traced_when_held() {
    let mut heap = Heap::new();
    let table = heap.new_table();
    marked_not_swept(&mut heap, table);
    let new = heap.new_table();
    heap.barrier_forward(table, Value::Table(new));
    // it stays white, so the next collection marks it from the root
    assert!(heap.collect(&[Value::Table(new)]) >= 1);
    assert_eq!(heap.collect(&[Value::Table(new)]), 0);
    assert_eq!(heap.collect(&[]), 1);
}

#[test]
fn a_store_during_the_sweep_leaves_the_table_to_the_sweep() {
    let mut heap = Heap::new();
    let table = heap.new_table();
    marked_not_swept(&mut heap, table);
    let live = heap.live;
    heap.barrier_back(table);
    // the sweep keeps what the cycle marked, stored into or not
    heap.gc_finish_sweep();
    assert_eq!(heap.live, live);
    assert_eq!(heap.collect(&[Value::Table(table)]), 0);
}
