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

/// For each pc some path reaches, the registers that may hold nil when
/// that op runs, on some path through the chunk's blocks (`None` for code
/// no path reaches). The kind sweep walks the code in pc order, so a
/// write it passes on the way (`r = i` inside an `if`) would otherwise
/// count as done on every path, and a register still nil on the path that
/// skips it would be read as the number 0.
///
/// A local starts nil (only parameters come in with values), `LoadNil`
/// makes registers nil, `Move` copies the source's state, and any other
/// write clears it. Blocks join with "may be nil on any incoming path".
pub(super) fn may_nil_by_pc(
    code: &[Inst],
    num_params: usize,
    max_stack: usize,
    bb_pcs: &[usize],
    bb_successors: &[Vec<usize>],
) -> Vec<Option<Vec<bool>>> {
    let n = code.len();
    let num_bbs = bb_pcs.len();
    let step = |state: &mut Vec<bool>, ins: Inst| match ins.op() {
        Op::LoadNil => {
            let a = ins.a() as usize;
            for r in a..=a + ins.b() as usize {
                if let Some(s) = state.get_mut(r) {
                    *s = true;
                }
            }
        }
        Op::Move => {
            let (a, b) = (ins.a() as usize, ins.b() as usize);
            if a < state.len() && b < state.len() {
                state[a] = state[b];
            }
        }
        _ => {
            let (_, writes) = trace::op_reads_writes(ins);
            for r in writes {
                if let Some(s) = state.get_mut(r as usize) {
                    *s = false;
                }
            }
        }
    };
    let bb_end = |bb: usize| bb_pcs.get(bb + 1).copied().unwrap_or(n);
    let mut entry: Vec<Option<Vec<bool>>> = vec![None; num_bbs];
    entry[0] = Some((0..max_stack).map(|r| r >= num_params).collect());
    let mut changed = true;
    while changed {
        changed = false;
        for bb in 0..num_bbs {
            let Some(mut state) = entry[bb].clone() else {
                continue;
            };
            for &ins in &code[bb_pcs[bb]..bb_end(bb)] {
                step(&mut state, ins);
            }
            for &succ in &bb_successors[bb] {
                match &mut entry[succ] {
                    Some(e) => {
                        for (x, &y) in e.iter_mut().zip(&state) {
                            if y && !*x {
                                *x = true;
                                changed = true;
                            }
                        }
                    }
                    slot @ None => {
                        *slot = Some(state.clone());
                        changed = true;
                    }
                }
            }
        }
    }
    let mut out = vec![None; n];
    for bb in 0..num_bbs {
        let Some(mut state) = entry[bb].clone() else {
            continue;
        };
        for pc in bb_pcs[bb]..bb_end(bb) {
            out[pc] = Some(state.clone());
            step(&mut state, code[pc]);
        }
    }
    out
}
