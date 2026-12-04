//! Graph helpers over the forward edges of a loop (return edges are left out: they are the bounded back-edges). Nodes are
//! addressed by their index in `LoopDef::nodes`. Edges with an unknown endpoint are ignored here; validation reports them.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{EdgeKind, LoopDef};

pub struct Graph<'a> {
    pub def: &'a LoopDef,
    idx: BTreeMap<&'a str, usize>,
    /// Forward successors: (edge index in `def.edges`, target node).
    pub succ: Vec<Vec<(usize, usize)>>,
    /// Forward predecessors: (edge index, source node).
    pub pred: Vec<Vec<(usize, usize)>>,
}

impl<'a> Graph<'a> {
    pub fn new(def: &'a LoopDef) -> Self {
        let mut idx = BTreeMap::new();
        for (i, n) in def.nodes.iter().enumerate() {
            idx.entry(n.id.as_str()).or_insert(i);
        }
        let mut succ = vec![Vec::new(); def.nodes.len()];
        let mut pred = vec![Vec::new(); def.nodes.len()];
        for (ei, e) in def.edges.iter().enumerate() {
            if e.kind == EdgeKind::Return {
                continue;
            }
            if let (Some(&f), Some(&t)) = (idx.get(e.from.as_str()), idx.get(e.to.as_str())) {
                succ[f].push((ei, t));
                pred[t].push((ei, f));
            }
        }
        Graph {
            def,
            idx,
            succ,
            pred,
        }
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.idx.get(id).copied()
    }

    pub fn id(&self, i: usize) -> &str {
        &self.def.nodes[i].id
    }

    pub fn len(&self) -> usize {
        self.def.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.def.nodes.is_empty()
    }

    /// Nodes without an incoming forward edge.
    pub fn starts(&self) -> Vec<usize> {
        (0..self.len())
            .filter(|&i| self.pred[i].is_empty())
            .collect()
    }

    /// Topological order (Kahn, smallest index first), or the nodes that sit on a cycle.
    pub fn topo(&self) -> Result<Vec<usize>, Vec<usize>> {
        let mut indeg: Vec<usize> = self.pred.iter().map(|p| p.len()).collect();
        let mut ready: BTreeSet<usize> = (0..self.len()).filter(|&i| indeg[i] == 0).collect();
        let mut out = Vec::new();
        while let Some(&n) = ready.iter().next() {
            ready.remove(&n);
            out.push(n);
            for &(_, t) in &self.succ[n] {
                indeg[t] -= 1;
                if indeg[t] == 0 {
                    ready.insert(t);
                }
            }
        }
        if out.len() == self.len() {
            return Ok(out);
        }
        let mut done = vec![false; self.len()];
        for &n in &out {
            done[n] = true;
        }
        let left: Vec<usize> = (0..self.len()).filter(|&i| !done[i]).collect();
        let on_cycle: Vec<usize> = left
            .iter()
            .copied()
            .filter(|&n| self.reach(n).contains(&n))
            .collect();
        Err(on_cycle)
    }

    /// Nodes reachable from `from` over forward edges, `from` itself only when it lies on a cycle.
    pub fn reach(&self, from: usize) -> BTreeSet<usize> {
        self.reach_until(from, None)
    }

    /// Like [`Graph::reach`], but a walk stops at `stop` (which is not part of the result).
    pub fn reach_until(&self, from: usize, stop: Option<usize>) -> BTreeSet<usize> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<usize> = self.succ[from].iter().map(|&(_, t)| t).collect();
        while let Some(n) = stack.pop() {
            if Some(n) == stop || !seen.insert(n) {
                continue;
            }
            stack.extend(self.succ[n].iter().map(|&(_, t)| t));
        }
        seen
    }

    /// Nodes reachable from the given starts, the starts included.
    pub fn reach_from_all(&self, starts: &[usize]) -> BTreeSet<usize> {
        let mut seen: BTreeSet<usize> = starts.iter().copied().collect();
        let mut stack: Vec<usize> = starts.to_vec();
        while let Some(n) = stack.pop() {
            for &(_, t) in &self.succ[n] {
                if seen.insert(t) {
                    stack.push(t);
                }
            }
        }
        seen
    }

    /// Post-dominator sets over an acyclic graph: `pdom[n]` holds `n` and every node all of whose paths to an end pass through.
    /// `order` is a topological order.
    pub fn post_dominators(&self, order: &[usize]) -> Vec<BTreeSet<usize>> {
        let mut pdom: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); self.len()];
        for &n in order.iter().rev() {
            let mut set: Option<BTreeSet<usize>> = None;
            for &(_, t) in &self.succ[n] {
                set = Some(match set {
                    None => pdom[t].clone(),
                    Some(s) => s.intersection(&pdom[t]).copied().collect(),
                });
            }
            let mut set = set.unwrap_or_default();
            set.insert(n);
            pdom[n] = set;
        }
        pdom
    }
}
