use super::*;

/// Whether the blocks reachable from the entry return none (`Return0`)
/// and one (`Return1`) value.
pub(super) fn reachable_returns(
    code: &[Inst],
    pc_to_bb: &[usize],
    bb_successors: &[Vec<usize>],
) -> (bool, bool) {
    let mut reachable = vec![false; bb_successors.len()];
    let mut work = vec![0];
    while let Some(b) = work.pop() {
        if !std::mem::replace(&mut reachable[b], true) {
            work.extend(&bb_successors[b]);
        }
    }
    let mut returns = (false, false);
    for (p, ins) in code.iter().enumerate() {
        if reachable[pc_to_bb[p]] {
            returns.0 |= ins.op() == Op::Return0;
            returns.1 |= ins.op() == Op::Return1;
        }
    }
    returns
}
