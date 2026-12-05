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
        let left: Vec<bool> = done.iter().map(|d| !d).collect();
        Err(self.cycle_nodes(&left))
    }

    /// The nodes of `within` that lie on a cycle of forward edges: those in a strongly connected component of more than one
    /// node, or with an edge to themselves. Tarjan's algorithm, iterative (a deep chain must not overflow the stack), linear in
    /// nodes plus edges. The result is in ascending node order.
    fn cycle_nodes(&self, within: &[bool]) -> Vec<usize> {
        let n = self.len();
        const NONE: usize = usize::MAX;
        let mut index = vec![NONE; n];
        let mut low = vec![0usize; n];
        let mut on_stack = vec![false; n];
        let mut stack: Vec<usize> = Vec::new();
        let mut next = 0usize;
        let mut on_cycle = vec![false; n];
        for root in 0..n {
            if !within[root] || index[root] != NONE {
                continue;
            }
            // (node, position in its successor list)
            let mut work: Vec<(usize, usize)> = vec![(root, 0)];
            index[root] = next;
            low[root] = next;
            next += 1;
            stack.push(root);
            on_stack[root] = true;
            while let Some(&(v, pos)) = work.last() {
                if let Some(&(_, w)) = self.succ[v].get(pos) {
                    if let Some(top) = work.last_mut() {
                        top.1 += 1;
                    }
                    if !within[w] {
                        continue;
                    }
                    if w == v {
                        on_cycle[v] = true;
                    }
                    if index[w] == NONE {
                        index[w] = next;
                        low[w] = next;
                        next += 1;
                        stack.push(w);
                        on_stack[w] = true;
                        work.push((w, 0));
                    } else if on_stack[w] {
                        low[v] = low[v].min(index[w]);
                    }
                } else {
                    work.pop();
                    if let Some(&(parent, _)) = work.last() {
                        low[parent] = low[parent].min(low[v]);
                    }
                    if low[v] == index[v] {
                        let mut comp = Vec::new();
                        while let Some(w) = stack.pop() {
                            on_stack[w] = false;
                            comp.push(w);
                            if w == v {
                                break;
                            }
                        }
                        if comp.len() > 1 {
                            for w in comp {
                                on_cycle[w] = true;
                            }
                        }
                    }
                }
            }
        }
        (0..n).filter(|&i| on_cycle[i]).collect()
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
