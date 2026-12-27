use std::collections::{BTreeMap, BTreeSet};

use crate::hash::ContentHash;

/// Shared trait for hash-linked Merkle DAG nodes (`MessageBlock` and `AccountStateEntry`).
pub(crate) trait DagNode {
    fn node_id(&self) -> ContentHash;
    fn node_parents(&self) -> &[ContentHash];
    fn node_lamport_clock(&self) -> u64;
}

/// Compute the sorted parent heads and next Lamport clock value for a new local DAG node.
pub(crate) fn next_parents_and_clock<N: DagNode>(
    nodes: &BTreeMap<ContentHash, N>,
    heads: &BTreeSet<ContentHash>,
) -> (Vec<ContentHash>, u64) {
    let parents: Vec<ContentHash> = heads.iter().copied().collect();
    let max_parent_clock = parents
        .iter()
        .filter_map(|h| nodes.get(h))
        .map(DagNode::node_lamport_clock)
        .max()
        .unwrap_or(0);
    (parents, max_parent_clock + 1)
}

/// Insert a verified DAG node into `nodes` and update the frontier `heads` set.
pub(crate) fn insert_dag_node<N: DagNode>(
    nodes: &mut BTreeMap<ContentHash, N>,
    heads: &mut BTreeSet<ContentHash>,
    node: N,
) {
    let id = node.node_id();
    let parents: Vec<ContentHash> = node.node_parents().to_vec();
    nodes.insert(id, node);

    for parent in &parents {
        heads.remove(parent);
    }

    let already_referenced = nodes.values().any(|n| n.node_parents().contains(&id));
    if !already_referenced {
        heads.insert(id);
    }
}

/// Return all hashes referenced by `remote_heads` or local parents that are missing from `nodes`.
pub(crate) fn missing_dag_hashes<N: DagNode>(
    nodes: &BTreeMap<ContentHash, N>,
    remote_heads: &[ContentHash],
) -> Vec<ContentHash> {
    let mut missing = BTreeSet::new();
    for h in remote_heads {
        if !nodes.contains_key(h) {
            missing.insert(*h);
        }
    }
    for node in nodes.values() {
        for p in node.node_parents() {
            if !nodes.contains_key(p) {
                missing.insert(*p);
            }
        }
    }
    missing.into_iter().collect()
}

/// Collect clones of every node present in `nodes` matching `wanted`.
pub(crate) fn collect_dag_nodes<N: Clone>(
    nodes: &BTreeMap<ContentHash, N>,
    wanted: &[ContentHash],
) -> Vec<N> {
    wanted
        .iter()
        .filter_map(|h| nodes.get(h).cloned())
        .collect()
}
