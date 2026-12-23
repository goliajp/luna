//! Automatic and explicit collections seen from a program: what one explicit collection
//! frees.

use super::*;

/// Runs `body` under `pause` and returns the number it returns. `body`
/// starts with `seen`, `cycles` and `n` at 0: an object whose finalizer
/// makes the next one sees every collection, and adds `n` to `seen`.
fn under_pause(version: LuaVersion, pause: i64, body: &str) -> f64 {
    let set_pause = if version == LuaVersion::Lua55 {
        "collectgarbage('param', 'pause', PAUSE)"
    } else {
        "collectgarbage('setpause', PAUSE)"
    };
    let src = format!(
        "{set_pause} \
         local seen, cycles, n = 0, 0, 0 \
         local again \
         local function fin() cycles = cycles + 1 seen = seen + n again() end \
         local function watch() \
             if newproxy then getmetatable(newproxy(true)).__gc = fin \
             else setmetatable({{}}, {{__gc = fin}}) end \
         end \
         again = watch \
         watch() \
         {body}"
    )
    .replace("PAUSE", &pause.to_string());
    let mut vm = Vm::new(version);
    match vm.eval(&src) {
        Ok(v) => match v[0] {
            Value::Int(n) => n as f64,
            Value::Float(n) => n,
            v => panic!("{version:?} pause {pause}: {v:?}"),
        },
        Err(e) => panic!("{version:?} pause {pause}: {}", vm.error_text(&e)),
    }
}

const DIALECTS: [LuaVersion; 5] = [
    LuaVersion::Lua51,
    LuaVersion::Lua52,
    LuaVersion::Lua53,
    LuaVersion::Lua54,
    LuaVersion::Lua55,
];

#[test]
fn one_collection_frees_tables_stored_into_in_mid_cycle() {
    // a step is 32 objects, so 3000 of them take the heap through two
    // cycles, and the stores between them fall in each phase. The six
    // counts leave the collector at six places of a cycle, in its sweep
    // too, when the full collection comes: it starts from the roots, not
    // from what the barrier saw
    for version in DIALECTS {
        for pause in [200] {
            let body = "local function build(rounds) \
                     local keep = {} \
                     for i = 1, 20000 do keep[i] = {i} end \
                     for round = 1, rounds do \
                         collectgarbage('step', 1) \
                         keep[round][1] = round \
                         keep.round = round \
                     end \
                     return collectgarbage('count') \
                 end \
                 local worst = 0 \
                 for rounds = 3000, 4250, 250 do \
                     collectgarbage() \
                     local base = collectgarbage('count') \
                     local full = build(rounds) \
                     collectgarbage() \
                     local left = (collectgarbage('count') - base) / (full - base) \
                     if left > worst then worst = left end \
                 end \
                 return worst";
            let left = under_pause(version, pause, body);
            assert!(left < 0.25, "{version:?} pause {pause}: {left} is left");
        }
    }
}

#[test]
fn one_collection_clears_weak_entries_and_runs_finalizers_in_mid_cycle() {
    for version in DIALECTS {
        for pause in [200] {
            let body = "local weak = setmetatable({}, {__mode = 'v'}) \
                 local ran = 0 \
                 local function build(rounds) \
                     local keep = {} \
                     for i = 1, 20000 do keep[i] = {i} weak[i] = keep[i] end \
                     if newproxy then \
                         keep.last = newproxy(true) \
                         getmetatable(keep.last).__gc = function() ran = ran + 1 end \
                     else \
                         keep.last = setmetatable({}, {__gc = function() ran = ran + 1 end}) \
                     end \
                     for round = 1, rounds do \
                         collectgarbage('step', 1) \
                         keep[round][1] = round \
                         keep.round = round \
                     end \
                 end \
                 local held, runs = 0, 0 \
                 for rounds = 3000, 4250, 250 do \
                     build(rounds) \
                     collectgarbage() \
                     runs = runs + 1 \
                     for i = 1, 20000 do if weak[i] then held = held + 1 end end \
                 end \
                 return held + (runs - ran) * 1000000";
            let left = under_pause(version, pause, body);
            assert!(
                left < 1000000.0,
                "{version:?} pause {pause}: a finalizer did not run"
            );
            assert_eq!(left, 0.0, "{version:?} pause {pause}: weak entries left");
        }
    }
}

#[test]
fn stores_across_a_sweep_lose_no_object() {
    // tables on both sides of where the sweep is, stored into each other
    // and given new tables after a number of small steps that differs from
    // round to round: all of it is still there after two more collections
    for version in DIALECTS {
        for pause in [200] {
            let body = "local keep = {} \
                 for i = 1, 4000 do keep[i] = {i} end \
                 for round = 1, 80 do \
                     for s = 1, round * 37 % 300 do collectgarbage('step', 1) end \
                     for i = 1, 4000 do \
                         keep[i].peer = keep[4001 - i] \
                         keep[i].new = {i + round} \
                     end \
                 end \
                 collectgarbage() \
                 collectgarbage() \
                 local ok = 0 \
                 for i = 1, 4000 do \
                     if keep[i].peer[1] == 4001 - i and keep[i].new[1] == i + 80 then ok = ok + 1 end \
                 end \
                 return ok";
            assert_eq!(
                under_pause(version, pause, body),
                4000.0,
                "{version:?} {pause}"
            );
        }
    }
}
