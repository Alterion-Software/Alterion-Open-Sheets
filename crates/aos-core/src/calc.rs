//! The dependency graph: which formulas read which cells, and the order to
//! recalculate them in after a change.
//!
//! A formula's precedents are registered three ways. A single cell goes in a
//! hash map from that cell to its dependents. A range up to 64 columns wide
//! is registered as a row interval in each column it covers, so a change in
//! A5 finds SUM(A1:A100000) by a binary search in column A's intervals rather
//! than by scanning formulas. Anything wider (whole rows, huge blocks) sits in
//! a short per-sheet list checked on every lookup.
//!
//! Recalculation collects the dirty set (changed formulas, everything that
//! transitively depends on a changed cell, and every volatile formula), then
//! runs Tarjan's algorithm over just those formulas. Strongly connected
//! components come out in reverse topological order, so evaluating them in
//! reverse visits every formula after its precedents, and any component with
//! more than one member (or a formula that reads itself) is a cycle: every
//! formula in it is marked circular.
//!
//! Entries are never removed eagerly. Each slot has a generation, entries
//! carry the generation they were made with, and stale ones are skipped and
//! compacted away once they outnumber the live ones.

use std::collections::{HashMap, HashSet};

use crate::addr::{CellRef, Range};
use crate::formula::parser::{Expr, Parsed};

pub(crate) type Fid = u32;

/// Ranges wider than this many columns go in the per-sheet list.
const MAX_INDEXED_COLS: u32 = 64;
/// Intervals at least this tall are kept apart from the short ones, so one
/// SUM(A:A) does not slow down the search for every short window.
const LONG_ROWS: u32 = 4096;

fn cell_key(sheet: usize, c: CellRef) -> u64 {
    ((sheet as u64) << 34) | ((c.row as u64) << 14) | c.col as u64
}

fn col_key(sheet: usize, col: u32) -> u64 {
    ((sheet as u64) << 14) | col as u64
}

struct Slot {
    epoch: u32,
    live: bool,
    sheet: usize,
    cell: CellRef,
    expr: Expr,
    volatile: bool,
    deps: Vec<(usize, Range)>,
}

#[derive(Default)]
struct Intervals {
    /// (first row, last row, formula, generation), sorted by first row when
    /// `sorted` is set.
    short: Vec<(u32, u32, Fid, u32)>,
    long: Vec<(u32, u32, Fid, u32)>,
    sorted: bool,
    max_short: u32,
}

impl Intervals {
    fn add(&mut self, r0: u32, r1: u32, fid: Fid, epoch: u32) {
        if r1 - r0 >= LONG_ROWS {
            self.long.push((r0, r1, fid, epoch));
        } else {
            self.short.push((r0, r1, fid, epoch));
            self.sorted = false;
            self.max_short = self.max_short.max(r1 - r0);
        }
    }

    /// Every interval containing row `r`.
    fn stab(&mut self, r: u32, out: &mut Vec<(Fid, u32)>) {
        if !self.sorted {
            self.short.sort_unstable_by_key(|e| e.0);
            self.sorted = true;
        }
        let hi = self.short.partition_point(|e| e.0 <= r);
        let lo = self.short.partition_point(|e| e.0 < r.saturating_sub(self.max_short));
        out.extend(self.short[lo..hi].iter().filter(|e| e.1 >= r).map(|e| (e.2, e.3)));
        out.extend(self.long.iter().filter(|e| e.0 <= r && r <= e.1).map(|e| (e.2, e.3)));
    }
}

/// One step of a recalculation plan.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Step {
    Eval(Fid),
    Circular(Fid),
}

#[derive(Default)]
pub(crate) struct Calc {
    slots: Vec<Slot>,
    free: Vec<Fid>,
    by_cell: HashMap<u64, Fid>,
    cell_deps: HashMap<u64, Vec<(Fid, u32)>>,
    cols: HashMap<u64, Intervals>,
    wide: HashMap<usize, Vec<(Range, Fid, u32)>>,
    volatile: HashSet<Fid>,
    live_regs: usize,
    dead_regs: usize,
}

impl Calc {
    pub fn clear(&mut self) {
        *self = Calc::default();
    }

    pub fn len(&self) -> usize {
        self.by_cell.len()
    }

    /// The formula at a cell, replacing whatever was there. None removes it.
    pub fn set(&mut self, sheet: usize, cell: CellRef, parsed: Option<Parsed>) {
        self.remove(sheet, cell);
        let Some(p) = parsed else { return };
        let mut deps = Vec::new();
        p.expr.refs(&mut deps);
        deps.sort_unstable_by_key(|(s, r)| (*s, r.start, r.end));
        deps.dedup();
        let fid = match self.free.pop() {
            Some(f) => {
                let s = &mut self.slots[f as usize];
                s.epoch = s.epoch.wrapping_add(1);
                s.live = true;
                s.sheet = sheet;
                s.cell = cell;
                s.expr = p.expr;
                s.volatile = p.volatile;
                s.deps = deps;
                f
            }
            None => {
                self.slots.push(Slot { epoch: 0, live: true, sheet, cell, expr: p.expr, volatile: p.volatile, deps });
                (self.slots.len() - 1) as Fid
            }
        };
        self.by_cell.insert(cell_key(sheet, cell), fid);
        if p.volatile {
            self.volatile.insert(fid);
        }
        self.register(fid);
    }

    fn register(&mut self, fid: Fid) {
        let slot = &self.slots[fid as usize];
        let epoch = slot.epoch;
        let deps = slot.deps.clone();
        for (s, r) in deps {
            self.live_regs += 1;
            if r.area() == 1 {
                self.cell_deps.entry(cell_key(s, r.start)).or_default().push((fid, epoch));
            } else if r.cols() <= MAX_INDEXED_COLS {
                for c in r.start.col..=r.end.col {
                    self.cols.entry(col_key(s, c)).or_default().add(r.start.row, r.end.row, fid, epoch);
                }
                self.live_regs += r.cols() as usize - 1;
            } else {
                self.wide.entry(s).or_default().push((r, fid, epoch));
            }
        }
    }

    pub fn remove(&mut self, sheet: usize, cell: CellRef) {
        let Some(fid) = self.by_cell.remove(&cell_key(sheet, cell)) else { return };
        let slot = &mut self.slots[fid as usize];
        slot.live = false;
        slot.epoch = slot.epoch.wrapping_add(1);
        let regs: usize = slot.deps.iter().map(|(_, r)| if r.area() > 1 && r.cols() <= MAX_INDEXED_COLS { r.cols() as usize } else { 1 }).sum();
        slot.deps.clear();
        slot.expr = Expr::Missing;
        self.volatile.remove(&fid);
        self.free.push(fid);
        self.live_regs -= regs.min(self.live_regs);
        self.dead_regs += regs;
        if self.dead_regs > 4 * self.live_regs + 100_000 {
            self.compact();
        }
    }

    /// Rebuild every index from the live slots, dropping stale entries.
    fn compact(&mut self) {
        self.cell_deps.clear();
        self.cols.clear();
        self.wide.clear();
        self.live_regs = 0;
        self.dead_regs = 0;
        let live: Vec<Fid> = self.by_cell.values().copied().collect();
        for fid in live {
            self.register(fid);
        }
    }

    pub fn formula_at(&self, sheet: usize, cell: CellRef) -> Option<Fid> {
        self.by_cell.get(&cell_key(sheet, cell)).copied()
    }

    /// Where a formula lives and what it computes.
    pub fn slot(&self, fid: Fid) -> (usize, CellRef, &Expr) {
        let s = &self.slots[fid as usize];
        (s.sheet, s.cell, &s.expr)
    }

    fn alive(&self, fid: Fid, epoch: u32) -> bool {
        let s = &self.slots[fid as usize];
        s.live && s.epoch == epoch
    }

    /// Every formula that reads the cell.
    fn dependents(&mut self, sheet: usize, cell: CellRef, out: &mut Vec<Fid>) {
        let mut found: Vec<(Fid, u32)> = Vec::new();
        if let Some(v) = self.cell_deps.get(&cell_key(sheet, cell)) {
            found.extend_from_slice(v);
        }
        if let Some(iv) = self.cols.get_mut(&col_key(sheet, cell.col)) {
            iv.stab(cell.row, &mut found);
        }
        if let Some(w) = self.wide.get(&sheet) {
            found.extend(w.iter().filter(|(r, _, _)| r.contains(cell)).map(|(_, f, g)| (*f, *g)));
        }
        out.extend(found.into_iter().filter(|&(f, g)| self.alive(f, g)).map(|(f, _)| f));
    }

    /// The order to evaluate formulas in after `changed` cells changed (their
    /// own formulas included). `all` plans every formula, as a full
    /// recalculation does; volatile formulas are always included.
    pub fn plan(&mut self, changed: &[(usize, CellRef)], all: bool) -> Vec<Step> {
        let mut local: HashMap<Fid, usize> = HashMap::new();
        let mut nodes: Vec<Fid> = Vec::new();
        let mut adj: Vec<Vec<usize>> = Vec::new();
        let mut seeds: Vec<Fid> = Vec::new();
        let mut scratch = Vec::new();
        if all {
            seeds.extend(self.by_cell.values().copied());
        } else {
            for &(s, c) in changed {
                if let Some(f) = self.formula_at(s, c) {
                    seeds.push(f);
                }
                self.dependents(s, c, &mut seeds);
            }
            seeds.extend(self.volatile.iter().copied());
        }
        let add = |f: Fid, local: &mut HashMap<Fid, usize>, nodes: &mut Vec<Fid>, adj: &mut Vec<Vec<usize>>| -> usize {
            *local.entry(f).or_insert_with(|| {
                nodes.push(f);
                adj.push(Vec::new());
                nodes.len() - 1
            })
        };
        for f in seeds {
            add(f, &mut local, &mut nodes, &mut adj);
        }
        // Breadth-first over dependents; every node's edges are found once.
        let mut i = 0;
        while i < nodes.len() {
            let (s, c, _) = self.slot(nodes[i]);
            scratch.clear();
            self.dependents(s, c, &mut scratch);
            for &d in &scratch {
                let j = add(d, &mut local, &mut nodes, &mut adj);
                adj[i].push(j);
            }
            i += 1;
        }
        let mut steps = Vec::with_capacity(nodes.len());
        for scc in tarjan(&adj).into_iter().rev() {
            let cyclic = scc.len() > 1 || adj[scc[0]].contains(&scc[0]);
            for n in scc {
                steps.push(if cyclic { Step::Circular(nodes[n]) } else { Step::Eval(nodes[n]) });
            }
        }
        steps
    }
}

/// Strongly connected components, iteratively (a 100,000-formula chain would
/// overflow the stack recursively). Components come out in reverse
/// topological order of the edges.
fn tarjan(adj: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: u32 = u32::MAX;
    let n = adj.len();
    let mut index = vec![UNSEEN; n];
    let mut low = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut call: Vec<(usize, usize)> = Vec::new();
    let mut out = Vec::new();
    let mut next = 0u32;
    for root in 0..n {
        if index[root] != UNSEEN {
            continue;
        }
        index[root] = next;
        low[root] = next;
        next += 1;
        stack.push(root);
        on_stack[root] = true;
        call.push((root, 0));
        while let Some(&(v, ei)) = call.last() {
            if ei < adj[v].len() {
                if let Some(top) = call.last_mut() {
                    top.1 += 1;
                }
                let w = adj[v][ei];
                if index[w] == UNSEEN {
                    index[w] = next;
                    low[w] = next;
                    next += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    call.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
            } else {
                call.pop();
                if let Some(&(u, _)) = call.last() {
                    low[u] = low[u].min(low[v]);
                }
                if low[v] == index[v] {
                    let mut scc = Vec::new();
                    while let Some(w) = stack.pop() {
                        on_stack[w] = false;
                        scc.push(w);
                        if w == v {
                            break;
                        }
                    }
                    out.push(scc);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tarjan_orders_and_finds_cycles() {
        // 0 -> 1 -> 2, 3 <-> 4, 4 -> 0
        let adj = vec![vec![1], vec![2], vec![], vec![4], vec![3, 0]];
        let sccs: Vec<Vec<usize>> = tarjan(&adj).into_iter().rev().collect();
        let pos = |n: usize| sccs.iter().position(|s| s.contains(&n)).unwrap();
        assert!(pos(3) < pos(0) && pos(0) < pos(1) && pos(1) < pos(2));
        assert_eq!(sccs[pos(3)].len(), 2);
        assert_eq!(pos(3), pos(4));
    }

    #[test]
    fn interval_stabbing() {
        let mut iv = Intervals::default();
        iv.add(0, 9, 1, 0);
        iv.add(5, 5000, 2, 0);
        iv.add(8, 12, 3, 0);
        iv.add(20, 30, 4, 0);
        let mut out = Vec::new();
        iv.stab(9, &mut out);
        let mut f: Vec<Fid> = out.iter().map(|e| e.0).collect();
        f.sort();
        assert_eq!(f, vec![1, 2, 3]);
        out.clear();
        iv.stab(25, &mut out);
        let mut f: Vec<Fid> = out.iter().map(|e| e.0).collect();
        f.sort();
        assert_eq!(f, vec![2, 4]);
    }
}
