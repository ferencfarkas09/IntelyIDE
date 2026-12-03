//! Derived stages: the run view groups steps into columns by their topological layer. A step's layer is the length of the
//! longest path of forward edges from the start to it, so parallel branches share a stage and a join sits after them all.
//! Return edges are ignored. Stages are never stored; they follow from the graph.

use serde::{Deserialize, Serialize};

use crate::graph::Graph;
use crate::model::LoopDef;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    pub index: u32,
    /// Step ids, in the order the loop lists them.
    pub nodes: Vec<String>,
}

/// The stages of a loop, or `None` when the forward edges contain a cycle (the loop is not valid).
pub fn derive_stages(def: &LoopDef) -> Option<Vec<Stage>> {
    let g = Graph::new(def);
    let order = g.topo().ok()?;
    let mut layer = vec![0u32; g.len()];
    for &n in &order {
        for &(_, t) in &g.succ[n] {
            layer[t] = layer[t].max(layer[n] + 1);
        }
    }
    let max = layer.iter().copied().max()?;
    Some(
        (0..=max)
            .map(|l| Stage {
                index: l,
                nodes: (0..g.len())
                    .filter(|&i| layer[i] == l)
                    .map(|i| g.id(i).to_string())
                    .collect(),
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{EdgeKind, JoinMode};
    use crate::testkit::*;

    fn ids(s: &[Stage]) -> Vec<Vec<&str>> {
        s.iter()
            .map(|x| x.nodes.iter().map(String::as_str).collect())
            .collect()
    }

    #[test]
    fn a_chain_has_one_step_per_stage() {
        let s = derive_stages(&simple()).unwrap();
        assert_eq!(ids(&s), vec![vec!["build"], vec!["review"], vec!["ship"]]);
        assert_eq!(s[2].index, 2);
    }

    #[test]
    fn parallel_branches_share_a_stage_and_the_join_follows() {
        let d = def(
            vec![
                agent("plan"),
                agent("a"),
                agent("b"),
                join("m", JoinMode::All),
                gate("g"),
            ],
            vec![
                edge("e1", "plan", "a", EdgeKind::Success),
                edge("e2", "plan", "b", EdgeKind::Success),
                edge("e3", "a", "m", EdgeKind::Success),
                edge("e4", "b", "m", EdgeKind::Success),
                edge("e5", "m", "g", EdgeKind::Success),
            ],
        );
        assert_eq!(
            ids(&derive_stages(&d).unwrap()),
            vec![vec!["plan"], vec!["a", "b"], vec!["m"], vec!["g"]]
        );
    }

    #[test]
    fn the_longest_path_decides_and_return_edges_are_ignored() {
        let d = def(
            vec![agent("a"), agent("b"), agent("c"), gate("g")],
            vec![
                edge("e1", "a", "b", EdgeKind::Success),
                edge("e2", "b", "c", EdgeKind::Success),
                edge("e3", "a", "c", EdgeKind::Failure),
                edge("e4", "c", "g", EdgeKind::Success),
                ret("e5", "c", "a", 2),
            ],
        );
        assert_eq!(
            ids(&derive_stages(&d).unwrap()),
            vec![vec!["a"], vec!["b"], vec!["c"], vec!["g"]]
        );
    }

    #[test]
    fn a_cycle_has_no_stages_and_layout_does_not_matter() {
        let d = def(
            vec![agent("a"), agent("b")],
            vec![
                edge("e1", "a", "b", EdgeKind::Success),
                edge("e2", "b", "a", EdgeKind::Success),
            ],
        );
        assert!(derive_stages(&d).is_none());
        let mut s = simple();
        let before = derive_stages(&s);
        s.nodes[0].layout.x = 99.0;
        assert_eq!(derive_stages(&s), before);
    }
}
