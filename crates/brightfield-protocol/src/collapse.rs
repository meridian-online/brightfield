//! Parameterised family collapse, plumbing drawers, topological stage banding,
//! and unified 3-layer graph folding.
//!
//! These passes are pure, deterministic transforms over [`AssetGraph`] backed by
//! `BTreeMap` and `BTreeSet`, with no pixel or UI framework dependencies
//! (checked by `fold_graph_is_deterministic_and_idempotent`).

use std::collections::{BTreeMap, BTreeSet};

use crate::cte::explode_ctes;
use crate::graph::{AssetGraph, AssetId, AssetKind, AssetNode, Edge, Seam, SeamKind, StepId};
use crate::stage::{
    classify_graph, ClassificationInput, GraphClassification, KindBadge, ResolvedStage,
};

/// Non-plumbing step count above which `Acquire` and `Shape` stage bands
/// default to collapsed at rest.
pub const AUTO_FOLD_STEP_THRESHOLD: usize = 8;

/// User-controlled fold state across all graph folding layers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoldState {
    /// `StageBand::id` values currently expanded.
    pub open_stages: BTreeSet<String>,
    /// `GroupBand::id` values currently expanded.
    pub open_groups: BTreeSet<String>,
    /// Parameterised `FamilyTile::id` values currently expanded.
    pub open_families: BTreeSet<String>,
    /// Outcome anchor `AssetId` values whose plumbing drawer is expanded.
    pub open_drawers: BTreeSet<AssetId>,
    /// SQL `StepId` values whose top-level CTEs are expanded.
    pub cte_expanded: BTreeSet<StepId>,
}

/// An authored group of nodes inside one [`StageBand`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupBand {
    /// Stable protocol-namespaced group tile id.
    pub id: String,
    /// Authored group name.
    pub name: String,
    /// Enclosing [`StageBand::id`].
    pub stage_band_id: String,
    /// Constituent step ids in manifest order.
    pub step_ids: Vec<StepId>,
    /// Constituent node ids in topological order.
    pub node_ids: Vec<AssetId>,
}

/// One topologically ordered analytical stage band.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageBand {
    /// Stable protocol-namespaced stage tile id.
    pub id: String,
    /// Resolved stage for every node in this band.
    pub stage: ResolvedStage,
    /// Zero-based position in topological band order.
    pub ordinal: usize,
    /// Constituent step ids in manifest order.
    pub step_ids: Vec<StepId>,
    /// Constituent node ids in topological order.
    pub node_ids: Vec<AssetId>,
    /// Authored groups contained in this band.
    pub groups: Vec<GroupBand>,
}

/// Result of running the 3-layer fold pipeline over an uncollapsed graph.
#[derive(Debug, Clone, PartialEq)]
pub struct FoldedGraph {
    /// The folded asset graph ready for layout and rendering.
    pub graph: AssetGraph,
    /// Topological stage bands computed before Layer 3 tile replacement.
    pub bands: Vec<StageBand>,
    /// Stage, badge, and plumbing-drawer classification of the graph.
    pub classification: GraphClassification,
    /// Mapping from every uncollapsed node id to its visible node or tile id.
    pub full_to_visible: BTreeMap<AssetId, AssetId>,
    /// Mapping from every step id to its visible node or tile id.
    pub step_to_visible: BTreeMap<StepId, AssetId>,
    /// Count of steps not folded into a plumbing drawer.
    pub non_plumbing_step_count: usize,
    /// All stage band ids across both the current fold and the fully unfolded graph.
    pub(crate) all_stage_ids: BTreeSet<String>,
    /// All group band ids across both the current fold and the fully unfolded graph.
    pub(crate) all_group_ids: BTreeSet<String>,
    /// All non-plumbing family tile ids on the working graph.
    pub(crate) all_family_ids: BTreeSet<String>,
    /// Pre-fold working graph when CTEs were expanded, so filtering evaluates CTE nodes too.
    pub(crate) cte_working_graph: Option<AssetGraph>,
}

impl FoldedGraph {
    /// Pre-fold working graph containing expanded CTE nodes, when any SQL step
    /// currently has its CTEs expanded.
    #[must_use]
    pub fn cte_working_graph(&self) -> Option<&AssetGraph> {
        self.cte_working_graph.as_ref()
    }
}

/// A detected name-cycle is only a genuine parameterised family when its
/// instances are parameter-variants of one another — here: the external SOURCE
/// hosts the member steps fetch from must be the SAME across the whole family.
/// Two different external systems that merely share the fetch/extract naming
/// shape (`fetch_edgar` from one host, `fetch_gleif` from another) are NOT one
/// family: collapsing them would erase which systems feed the pipeline — the
/// exact information the card exists to show. Families with no SOURCE members
/// (e.g. a pure transform cycle) carry no such signal and pass.
fn is_parameter_variant(family: &Family, graph: &AssetGraph) -> bool {
    let members: BTreeSet<&StepId> = family.members.iter().collect();
    let hosts: BTreeSet<&str> = graph
        .nodes
        .values()
        .filter(|n| {
            n.kind == AssetKind::Source && n.step.as_ref().is_some_and(|s| members.contains(s))
        })
        .map(|n| n.label.as_str())
        .collect();
    hosts.len() <= 1
}

/// The cycle-matching signature of a seam: op steps must repeat the same
/// operator; sql/command/opaque steps match their own class.
fn seam_signature(seam: &Seam) -> (u8, &str) {
    match &seam.kind {
        SeamKind::Op { name, .. } => (0, name.as_str()),
        SeamKind::Sql { .. } | SeamKind::Check { .. } | SeamKind::Measure { .. } => (1, ""),
        SeamKind::Command => (2, ""),
        SeamKind::Opaque => (3, ""),
    }
}

/// `fetch_ncen_2026q2` -> `("fetch_ncen", "2026q2")`; `None` for names
/// without a `_`-separated trailing token.
fn strip_tail(name: &str) -> Option<(&str, &str)> {
    name.rsplit_once('_')
}

/// One detected family: the member steps (in manifest order), the cycle's
/// stripped names, and the instance count.
struct Family {
    members: Vec<StepId>,
    cycle_names: Vec<String>,
    count: usize,
}

/// Detect parameterised families over the seams in manifest order.
fn detect_families(ordered: &[&Seam]) -> Vec<Family> {
    let n = ordered.len();
    let mut families = Vec::new();
    let mut i = 0;
    while i < n {
        let mut found: Option<(usize, usize)> = None; // (cycle len k, repeats r)
                                                      // Smallest viable cycle wins; k starts at 2 (a single repeated step
                                                      // is not a *pair* family — `fetch_edgar`/`fetch_gleif` must survive).
        let max_k = (n - i) / 2;
        'k: for k in 2..=max_k {
            // Every step of an instance must strip and share one tail.
            let Some(instance_tail) = common_tail(&ordered[i..i + k]) else {
                continue 'k;
            };
            let pattern: Vec<(String, (u8, String))> = ordered[i..i + k]
                .iter()
                .map(|s| {
                    let (stripped, _) = strip_tail(&s.step).expect("common_tail checked");
                    let (class, op) = seam_signature(s);
                    (stripped.to_string(), (class, op.to_string()))
                })
                .collect();
            let mut tails = vec![instance_tail.to_string()];
            let mut r = 1;
            while i + (r + 1) * k <= n {
                let block = &ordered[i + r * k..i + (r + 1) * k];
                let Some(tail) = common_tail(block) else {
                    break;
                };
                let matches = block
                    .iter()
                    .zip(pattern.iter())
                    .all(|(s, (stripped, sig))| {
                        strip_tail(&s.step).is_some_and(|(st, _)| st == stripped) && {
                            let (class, op) = seam_signature(s);
                            (class, op.to_string()) == *sig
                        }
                    });
                if !matches {
                    break;
                }
                tails.push(tail.to_string());
                r += 1;
            }
            let distinct: BTreeSet<&String> = tails.iter().collect();
            if r >= 2 && distinct.len() == tails.len() {
                found = Some((k, r));
                break 'k;
            }
        }
        if let Some((k, r)) = found {
            families.push(Family {
                members: ordered[i..i + k * r]
                    .iter()
                    .map(|s| s.step.clone())
                    .collect(),
                cycle_names: ordered[i..i + k]
                    .iter()
                    .map(|s| strip_tail(&s.step).expect("checked").0.to_string())
                    .collect(),
                count: r,
            });
            i += k * r;
        } else {
            i += 1;
        }
    }
    families
}

/// The tail shared by every step in `block`, if they all strip to one.
fn common_tail<'a>(block: &[&'a Seam]) -> Option<&'a str> {
    let mut tail: Option<&str> = None;
    for seam in block {
        let (_, t) = strip_tail(&seam.step)?;
        match tail {
            None => tail = Some(t),
            Some(prev) if prev == t => {}
            Some(_) => return None,
        }
    }
    tail
}

/// The id of the `Family` tile `family` folds to in `graph`.
fn tile_id(graph: &AssetGraph, family: &Family) -> String {
    format!("family.{}.{}", graph.protocol, family.cycle_names.join("+"))
}

/// The parameterised families of `graph`, in manifest order: each one's tile
/// id, as [`collapse_families`] names it, and its member steps.
fn parameter_families(graph: &AssetGraph) -> Vec<(String, Family)> {
    let mut ordered: Vec<&Seam> = graph.seams.values().collect();
    ordered.sort_by_key(|s| s.index);
    detect_families(&ordered)
        .into_iter()
        .filter(|f| is_parameter_variant(f, graph))
        .map(|f| (tile_id(graph, &f), f))
        .collect()
}

/// One parameterised family of a graph, as [`families`] lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FamilyTile {
    /// The id of the tile [`collapse_families`] folds it to.
    pub id: String,
    /// The member steps, in manifest order.
    pub members: Vec<StepId>,
    /// How many instances the family repeats.
    pub count: usize,
}

/// The parameterised families of the uncollapsed `graph`, in manifest order.
#[must_use]
pub fn families(graph: &AssetGraph) -> Vec<FamilyTile> {
    parameter_families(graph)
        .into_iter()
        .map(|(id, f)| FamilyTile {
            id,
            members: f.members,
            count: f.count,
        })
        .collect()
}

/// Fold every detected parameterised family to one `Family` tile.
/// Pure and idempotent: collapsing an already-collapsed graph is a no-op.
#[must_use]
pub fn collapse_families(graph: &AssetGraph) -> AssetGraph {
    collapse_families_except(graph, &BTreeSet::new())
}

/// Fold each detected parameterised family to one `Family` tile, except the
/// families whose tile id is in `open`, which keep their members.
#[must_use]
pub fn collapse_families_except(graph: &AssetGraph, open: &BTreeSet<String>) -> AssetGraph {
    let families: Vec<(String, Family)> = parameter_families(graph)
        .into_iter()
        .filter(|(id, _)| !open.contains(id))
        .collect();
    if families.is_empty() {
        return graph.clone();
    }

    let mut nodes = graph.nodes.clone();
    let mut seams = graph.seams.clone();
    // member step -> its family's tile id.
    let mut member_tile: BTreeMap<StepId, String> = BTreeMap::new();
    for (tile_id, family) in &families {
        let anchor_index = seams[&family.members[0]].index;
        for member in &family.members {
            member_tile.insert(member.clone(), tile_id.clone());
            seams.remove(member);
        }
        nodes.retain(|_, n| n.step.as_ref().is_none_or(|s| !member_tile.contains_key(s)));
        nodes.insert(
            tile_id.clone(),
            AssetNode {
                id: tile_id.clone(),
                kind: AssetKind::Family,
                label: family.cycle_names.join(" \u{b7} "),
                step: None,
                family_count: Some(family.count),
                issue: None,
                stage: None,
                group: None,
                kinds: Vec::new(),
                plumbing_drawer: None,
                tile_steps: family.members.clone(),
                tile_group_count: None,
            },
        );
        // The tile keeps the family's place in manifest order for any later
        // collapse pass over the folded graph.
        seams.insert(
            tile_id.clone(),
            Seam {
                step: tile_id.clone(),
                index: anchor_index,
                kind: SeamKind::Opaque,
                gate: false,
                description: None,
                stage: None,
                stage_authored: false,
                group: None,
                tags: Vec::new(),
                command: None,
                gate_target: None,
            },
        );
    }

    // Re-target edges: an endpoint owned by a member step moves to its tile;
    // edges wholly inside a family vanish; duplicates fold away.
    let removed: BTreeSet<&String> = graph
        .nodes
        .iter()
        .filter(|(_, n)| n.step.as_ref().is_some_and(|s| member_tile.contains_key(s)))
        .map(|(id, _)| id)
        .collect();
    let mut edges = Vec::new();
    let mut seen: BTreeSet<(String, String, Option<String>, bool)> = BTreeSet::new();
    for edge in &graph.edges {
        let retarget = |id: &String| -> String {
            if removed.contains(id) {
                let node = &graph.nodes[id];
                let step = node.step.as_ref().expect("removed nodes have steps");
                member_tile[step].clone()
            } else {
                id.clone()
            }
        };
        let from = retarget(&edge.from);
        let to = retarget(&edge.to);
        if from == to && (edge.from != edge.to || removed.contains(&edge.from)) {
            continue; // wholly inside the family
        }
        let via = edge.via.clone().filter(|v| !member_tile.contains_key(v));
        let key = (from.clone(), to.clone(), via.clone(), edge.shield);
        if seen.insert(key) {
            edges.push(Edge {
                from,
                to,
                via,
                shield: edge.shield,
            });
        }
    }

    let first_producers = graph
        .first_producers
        .iter()
        .filter(|(id, step)| nodes.contains_key(*id) && seams.contains_key(*step))
        .map(|(id, step)| (id.clone(), step.clone()))
        .collect();

    AssetGraph {
        protocol: graph.protocol.clone(),
        nodes,
        seams,
        edges,
        first_producers,
    }
}

fn toggle_set(set: &mut BTreeSet<String>, key: &str) -> bool {
    if set.remove(key) {
        false
    } else {
        set.insert(key.to_string());
        true
    }
}

fn authored_group_for_step(seam: &Seam, classification: &GraphClassification) -> Option<String> {
    let group = seam
        .group
        .as_deref()
        .map(str::trim)
        .filter(|g| !g.is_empty())?;
    if (group.starts_with("ingest/") || group.starts_with("join/"))
        && classification
            .step_to_drawer_anchor
            .contains_key(&seam.step)
    {
        return None;
    }
    Some(group.to_string())
}

fn push_dedup_edge(
    edges: &mut Vec<Edge>,
    index_by_key: &mut BTreeMap<(AssetId, AssetId, Option<StepId>), usize>,
    edge: Edge,
) {
    let key = (edge.from.clone(), edge.to.clone(), edge.via.clone());
    if let Some(&idx) = index_by_key.get(&key) {
        edges[idx].shield |= edge.shield;
    } else {
        let idx = edges.len();
        index_by_key.insert(key, idx);
        edges.push(edge);
    }
}

fn node_stage_of(
    graph: &AssetGraph,
    classification: &GraphClassification,
    node_id: &AssetId,
) -> ResolvedStage {
    if let Some(stage) = graph.nodes.get(node_id).and_then(|n| n.stage.as_ref()) {
        return stage.clone();
    }
    if let Some(stage) = classification.node_stages.get(node_id) {
        return stage.clone();
    }
    if let Some(step) = graph.earliest_producer(node_id) {
        if let Some(stage) = classification.step_stages.get(step) {
            return stage.clone();
        }
    }
    ResolvedStage::Shape
}

fn node_group_of(
    graph: &AssetGraph,
    classification: &GraphClassification,
    node_id: &AssetId,
) -> Option<String> {
    if let Some(group) = graph.nodes.get(node_id).and_then(|n| n.group.as_ref()) {
        return Some(group.clone());
    }
    let step = graph.earliest_producer(node_id)?;
    let seam = graph.seams.get(step)?;
    authored_group_for_step(seam, classification)
}

fn collect_steps_for_nodes(graph: &AssetGraph, node_ids: &[AssetId]) -> Vec<StepId> {
    let mut seen: BTreeSet<StepId> = BTreeSet::new();
    let mut ordered: Vec<(usize, usize, StepId)> = Vec::new();
    let mut push_step = |step: &StepId, fallback_idx: Option<usize>| {
        if seen.insert(step.clone()) {
            let manifest_idx = graph
                .seams
                .get(step)
                .map(|s| s.index)
                .or(fallback_idx)
                .unwrap_or(usize::MAX);
            let seq = ordered.len();
            ordered.push((manifest_idx, seq, step.clone()));
        }
    };

    for node_id in node_ids {
        let Some(node) = graph.nodes.get(node_id) else {
            continue;
        };
        let tile_idx = graph.seams.get(node_id).map(|s| s.index);
        if !node.tile_steps.is_empty() {
            for step in &node.tile_steps {
                push_step(step, tile_idx);
            }
        }
        if let Some(drawer) = &node.plumbing_drawer {
            for step in &drawer.steps {
                push_step(step, tile_idx);
            }
        }
        if let Some(step) = &node.step {
            push_step(step, tile_idx);
        }
    }

    ordered.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    ordered.into_iter().map(|(_, _, step)| step).collect()
}

/// Partition the grouped nodes of one `StageBand` into contiguous, convex,
/// topologically ordered [`GroupBand`] slices so collapsing groups cannot
/// introduce a cycle in the folded graph (checked by
/// `non_convex_group_around_ungrouped_node_splits_without_cycle` and
/// `interleaved_groups_split_into_strictly_acyclic_group_bands`).
///
/// Uses Kahn topological sorting over the intra-band DAG:
/// 1. Drain ready ungrouped nodes first so they do not split a group
///    needlessly and unlock downstream grouped nodes early.
/// 2. Among groups with ready nodes, prefer one whose remaining unvisited
///    nodes can be drained right now (no unvisited predecessor outside
///    the group), tie-breaking by earliest manifest index then group name.
/// 3. Drain the ready nodes of the chosen group, emit one [`GroupBand`],
///    and assign `group.{stage_band_id}.{name}` for the first occurrence
///    (`occ == 0`) and `group.{stage_band_id}.{name}.{occ}` for any split
///    occurrence (`occ > 0`).
fn partition_group_bands(
    graph: &AssetGraph,
    classification: &GraphClassification,
    stage_band_id: &str,
    band_nodes: &[AssetId],
    succs: &BTreeMap<AssetId, BTreeSet<AssetId>>,
) -> Vec<GroupBand> {
    let mut node_group: BTreeMap<&AssetId, Option<String>> = BTreeMap::new();
    let mut has_any_group = false;
    let mut band_pos: BTreeMap<&AssetId, usize> = BTreeMap::new();
    for (pos, id) in band_nodes.iter().enumerate() {
        band_pos.insert(id, pos);
        let group = node_group_of(graph, classification, id);
        if group.is_some() {
            has_any_group = true;
        }
        node_group.insert(id, group);
    }
    if !has_any_group {
        return Vec::new();
    }

    let mut band_succs: BTreeMap<&AssetId, Vec<&AssetId>> = BTreeMap::new();
    let mut indeg: BTreeMap<&AssetId, usize> = BTreeMap::new();
    let mut remaining_by_group: BTreeMap<String, usize> = BTreeMap::new();
    let mut group_node_manifest_idx: BTreeMap<&AssetId, usize> = BTreeMap::new();

    for id in band_nodes {
        band_succs.insert(id, Vec::new());
        indeg.insert(id, 0);
        if let Some(group_name) = node_group[id].as_ref() {
            *remaining_by_group.entry(group_name.clone()).or_insert(0) += 1;
            let step_ids = collect_steps_for_nodes(graph, std::slice::from_ref(id));
            let idx = step_ids
                .iter()
                .chain(std::iter::once(id))
                .filter_map(|sid| graph.seams.get(sid).map(|seam| seam.index))
                .min()
                .unwrap_or(usize::MAX);
            group_node_manifest_idx.insert(id, idx);
        }
    }

    for u in band_nodes {
        if let Some(u_succs) = succs.get(u) {
            for v in u_succs {
                if let Some(deg) = indeg.get_mut(v) {
                    band_succs.get_mut(u).expect("u is in band_nodes").push(v);
                    *deg += 1;
                }
            }
        }
    }

    let mut ready: BTreeSet<&AssetId> = indeg
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(&id, _)| id)
        .collect();
    let mut visited: BTreeSet<&AssetId> = BTreeSet::new();
    let mut remaining = band_nodes.len();
    let mut group_occurrences: BTreeMap<String, usize> = BTreeMap::new();
    let mut groups: Vec<GroupBand> = Vec::new();

    let can_complete_group = |group_name: &str,
                              ready: &BTreeSet<&AssetId>,
                              visited: &BTreeSet<&AssetId>,
                              indeg: &BTreeMap<&AssetId, usize>,
                              remaining_count: usize|
     -> bool {
        let mut queue: Vec<&AssetId> = ready
            .iter()
            .copied()
            .filter(|id| node_group[id].as_deref() == Some(group_name))
            .collect();
        let mut sim_seen: BTreeSet<&AssetId> = queue.iter().copied().collect();
        let mut sim_indeg: BTreeMap<&AssetId, usize> = BTreeMap::new();
        let mut popped = 0usize;
        let mut head = 0usize;
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            popped += 1;
            for &v in &band_succs[u] {
                if sim_seen.contains(v)
                    || visited.contains(v)
                    || node_group[v].as_deref() != Some(group_name)
                {
                    continue;
                }
                let deg = sim_indeg.entry(v).or_insert_with(|| indeg[v]);
                *deg = deg.saturating_sub(1);
                if *deg == 0 && sim_seen.insert(v) {
                    queue.push(v);
                }
            }
        }
        popped == remaining_count
    };

    while remaining > 0 {
        let mut drained_ungrouped = false;
        loop {
            let ungrouped_wave: Vec<&AssetId> = ready
                .iter()
                .copied()
                .filter(|id| node_group[id].is_none())
                .collect();
            if ungrouped_wave.is_empty() {
                break;
            }
            drained_ungrouped = true;
            for u in ungrouped_wave {
                ready.remove(u);
                if !visited.insert(u) {
                    continue;
                }
                remaining -= 1;
                for &v in &band_succs[u] {
                    if !visited.contains(v) {
                        let deg = indeg.get_mut(v).expect("v is in band_nodes");
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.insert(v);
                        }
                    }
                }
            }
        }
        if remaining == 0 {
            break;
        }
        if drained_ungrouped && ready.iter().any(|id| node_group[id].is_none()) {
            continue;
        }

        if ready.is_empty() {
            let next = band_nodes
                .iter()
                .filter(|id| !visited.contains(*id))
                .min_by(|a, b| (indeg[*a], (*a).as_str()).cmp(&(indeg[*b], (*b).as_str())))
                .expect("remaining > 0 guarantees an unvisited node");
            ready.insert(next);
            if node_group[next].is_none() {
                continue;
            }
        }

        let mut candidate_groups: BTreeMap<&str, usize> = BTreeMap::new();
        for &id in &ready {
            if let Some(group_name) = node_group[id].as_deref() {
                let idx = group_node_manifest_idx
                    .get(id)
                    .copied()
                    .unwrap_or(usize::MAX);
                candidate_groups
                    .entry(group_name)
                    .and_modify(|cur| *cur = (*cur).min(idx))
                    .or_insert(idx);
            }
        }

        let chosen_group = candidate_groups
            .into_iter()
            .min_by(|(name_a, idx_a), (name_b, idx_b)| {
                let complete_a = can_complete_group(
                    name_a,
                    &ready,
                    &visited,
                    &indeg,
                    remaining_by_group[*name_a],
                );
                let complete_b = can_complete_group(
                    name_b,
                    &ready,
                    &visited,
                    &indeg,
                    remaining_by_group[*name_b],
                );
                (!complete_a, *idx_a, *name_a).cmp(&(!complete_b, *idx_b, *name_b))
            })
            .expect("ready contains at least one grouped node")
            .0
            .to_string();

        let mut group_nodes: Vec<AssetId> = Vec::new();
        loop {
            let wave: Vec<&AssetId> = ready
                .iter()
                .copied()
                .filter(|id| node_group[id].as_deref() == Some(chosen_group.as_str()))
                .collect();
            if wave.is_empty() {
                break;
            }
            for u in wave {
                ready.remove(u);
                if !visited.insert(u) {
                    continue;
                }
                remaining -= 1;
                if let Some(rem) = remaining_by_group.get_mut(&chosen_group) {
                    *rem = rem.saturating_sub(1);
                }
                group_nodes.push(u.clone());
                for &v in &band_succs[u] {
                    if !visited.contains(v) {
                        let deg = indeg.get_mut(v).expect("v is in band_nodes");
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.insert(v);
                        }
                    }
                }
            }
        }

        group_nodes.sort_by_key(|id| band_pos[id]);
        let occ = {
            let entry = group_occurrences.entry(chosen_group.clone()).or_insert(0);
            let current = *entry;
            *entry += 1;
            current
        };
        let id = if occ == 0 {
            format!("group.{stage_band_id}.{chosen_group}")
        } else {
            format!("group.{stage_band_id}.{chosen_group}.{occ}")
        };
        let step_ids = collect_steps_for_nodes(graph, &group_nodes);
        groups.push(GroupBand {
            id,
            name: chosen_group,
            stage_band_id: stage_band_id.to_string(),
            step_ids,
            node_ids: group_nodes,
        });
    }

    groups
}

/// Partition `graph` into topologically ordered stage bands without ever
/// inverting a directed edge.
///
/// Uses Kahn topological sorting with [`ResolvedStage::canonical_rank`] and
/// stage name as tie-breaker so same-stage nodes batch together while a stage
/// re-entered downstream splits into a distinct later band.
#[must_use]
pub fn topological_stage_bands(
    graph: &AssetGraph,
    classification: &GraphClassification,
) -> Vec<StageBand> {
    if graph.nodes.is_empty() {
        return Vec::new();
    }

    let mut node_stage: BTreeMap<AssetId, ResolvedStage> = BTreeMap::new();
    let mut succs: BTreeMap<AssetId, BTreeSet<AssetId>> = BTreeMap::new();
    let mut indeg: BTreeMap<AssetId, usize> = BTreeMap::new();
    for id in graph.nodes.keys() {
        node_stage.insert(id.clone(), node_stage_of(graph, classification, id));
        succs.insert(id.clone(), BTreeSet::new());
        indeg.insert(id.clone(), 0);
    }

    let mut seen_pairs: BTreeSet<(AssetId, AssetId)> = BTreeSet::new();
    for edge in &graph.edges {
        if edge.from == edge.to
            || !graph.nodes.contains_key(&edge.from)
            || !graph.nodes.contains_key(&edge.to)
        {
            continue;
        }
        if seen_pairs.insert((edge.from.clone(), edge.to.clone())) {
            succs
                .get_mut(&edge.from)
                .expect("from node exists")
                .insert(edge.to.clone());
            *indeg.get_mut(&edge.to).expect("to node exists") += 1;
        }
    }

    let mut ready: BTreeSet<AssetId> = indeg
        .iter()
        .filter(|&(_, &deg)| deg == 0)
        .map(|(id, _)| id.clone())
        .collect();
    let mut visited: BTreeSet<AssetId> = BTreeSet::new();
    let mut remaining = graph.nodes.len();
    let mut bands: Vec<StageBand> = Vec::new();
    let mut stage_occurrences: BTreeMap<ResolvedStage, usize> = BTreeMap::new();

    while remaining > 0 {
        if ready.is_empty() {
            // Defensive cycle breaker: pick the unvisited node with smallest
            // residual in-degree, then canonical stage order, then node id.
            let next = graph
                .nodes
                .keys()
                .filter(|id| !visited.contains(*id))
                .min_by(|a, b| {
                    let key_a = (
                        indeg[*a],
                        node_stage[*a].canonical_rank(),
                        node_stage[*a].display_label().into_owned(),
                        (*a).as_str(),
                    );
                    let key_b = (
                        indeg[*b],
                        node_stage[*b].canonical_rank(),
                        node_stage[*b].display_label().into_owned(),
                        (*b).as_str(),
                    );
                    key_a.cmp(&key_b)
                })
                .expect("remaining > 0 guarantees an unvisited node")
                .clone();
            ready.insert(next);
        }

        let chosen_stage = ready
            .iter()
            .map(|id| &node_stage[id])
            .min_by(|a, b| {
                (a.canonical_rank(), a.display_label().as_ref())
                    .cmp(&(b.canonical_rank(), b.display_label().as_ref()))
            })
            .expect("ready is non-empty")
            .clone();

        let mut band_nodes: Vec<AssetId> = Vec::new();
        loop {
            let wave: Vec<AssetId> = ready
                .iter()
                .filter(|id| node_stage[*id] == chosen_stage)
                .cloned()
                .collect();
            if wave.is_empty() {
                break;
            }
            for u in wave {
                ready.remove(&u);
                if !visited.insert(u.clone()) {
                    continue;
                }
                band_nodes.push(u.clone());
                remaining -= 1;
                for v in &succs[&u] {
                    if !visited.contains(v) {
                        let deg = indeg.get_mut(v).expect("succ exists");
                        *deg = deg.saturating_sub(1);
                        if *deg == 0 {
                            ready.insert(v.clone());
                        }
                    }
                }
            }
        }

        let ordinal = bands.len();
        let occurrence = {
            let entry = stage_occurrences.entry(chosen_stage.clone()).or_insert(0);
            let occ = *entry;
            *entry += 1;
            occ
        };
        let stage_band_id = format!(
            "stage.{}.{}.{}",
            graph.protocol,
            chosen_stage.palette_key(),
            occurrence
        );

        let groups =
            partition_group_bands(graph, classification, &stage_band_id, &band_nodes, &succs);

        let step_ids = collect_steps_for_nodes(graph, &band_nodes);
        bands.push(StageBand {
            id: stage_band_id,
            stage: chosen_stage,
            ordinal,
            step_ids,
            node_ids: band_nodes,
            groups,
        });
    }

    // Attach steps that produce no asset nodes (for example validation gates,
    // checks, or measures) to the band containing their target asset.
    let mut node_to_band: BTreeMap<AssetId, usize> = BTreeMap::new();
    let mut assigned_steps: BTreeSet<StepId> = BTreeSet::new();
    for (idx, band) in bands.iter().enumerate() {
        for nid in &band.node_ids {
            node_to_band.insert(nid.clone(), idx);
        }
        for s in &band.step_ids {
            assigned_steps.insert(s.clone());
        }
    }

    let mut unattached: Vec<&Seam> = graph
        .seams
        .values()
        .filter(|s| !assigned_steps.contains(&s.step) && !graph.nodes.contains_key(&s.step))
        .collect();
    unattached.sort_by_key(|s| (s.index, s.step.as_str()));

    for seam in unattached {
        let explicit_anchor = seam
            .gate_target
            .as_ref()
            .filter(|id| node_to_band.contains_key(*id))
            .or_else(|| {
                classification
                    .step_to_drawer_anchor
                    .get(&seam.step)
                    .filter(|id| node_to_band.contains_key(*id))
            });
        let target_node = explicit_anchor.or_else(|| {
            graph.edges.iter().find_map(|e| {
                (e.via.as_deref() == Some(seam.step.as_str()) && node_to_band.contains_key(&e.to))
                    .then_some(&e.to)
            })
        });

        let target_band = explicit_anchor
            .and_then(|id| node_to_band.get(id).copied())
            .or_else(|| {
                let stage = classification.step_stages.get(&seam.step)?;
                graph
                    .edges
                    .iter()
                    .find_map(|e| {
                        (e.via.as_deref() == Some(seam.step.as_str()))
                            .then(|| node_to_band.get(&e.to).copied())
                            .flatten()
                            .filter(|&idx| bands[idx].stage == *stage)
                    })
                    .or_else(|| bands.iter().position(|b| &b.stage == stage))
            })
            .or_else(|| target_node.and_then(|id| node_to_band.get(id).copied()));

        if let Some(band_idx) = target_band {
            let band = &mut bands[band_idx];
            if !band.step_ids.contains(&seam.step) {
                band.step_ids.push(seam.step.clone());
                band.step_ids.sort_by_key(|s| {
                    (
                        graph.seams.get(s).map_or(usize::MAX, |sm| sm.index),
                        s.clone(),
                    )
                });
            }
            if let Some(group_name) = authored_group_for_step(seam, classification) {
                let target_group_idx = target_node
                    .and_then(|nid| {
                        band.groups
                            .iter()
                            .position(|g| g.name == group_name && g.node_ids.contains(nid))
                    })
                    .or_else(|| band.groups.iter().position(|g| g.name == group_name));
                if let Some(group_idx) = target_group_idx {
                    let group = &mut band.groups[group_idx];
                    if !group.step_ids.contains(&seam.step) {
                        group.step_ids.push(seam.step.clone());
                        group.step_ids.sort_by_key(|s| {
                            (
                                graph.seams.get(s).map_or(usize::MAX, |sm| sm.index),
                                s.clone(),
                            )
                        });
                    }
                }
            }
        }
    }

    bands
}

fn prepare_working_graph(
    graph_full: &AssetGraph,
    input: &ClassificationInput<'_>,
    cte_expanded: &BTreeSet<StepId>,
) -> (AssetGraph, GraphClassification, usize) {
    let mut working = if cte_expanded.is_empty() {
        graph_full.clone()
    } else {
        let subset: BTreeMap<StepId, String> = cte_expanded
            .iter()
            .filter_map(|step| {
                input
                    .sql_sources
                    .get(step)
                    .map(|sql| (step.clone(), sql.clone()))
            })
            .collect();
        if subset.is_empty() {
            graph_full.clone()
        } else {
            explode_ctes(graph_full, &subset)
        }
    };

    let classification = classify_graph(&working, input);
    let non_plumbing_step_count = working
        .seams
        .len()
        .saturating_sub(classification.step_to_drawer_anchor.len());

    for (id, node) in &mut working.nodes {
        let is_tile = matches!(
            node.kind,
            AssetKind::Family | AssetKind::StageTile | AssetKind::GroupTile
        );
        if node.stage.is_none() {
            node.stage = classification.node_stages.get(id).cloned();
        }
        if node.group.is_none() && !is_tile {
            let producer = working
                .first_producers
                .get(id)
                .map(String::as_str)
                .or(node.step.as_deref());
            node.group = producer
                .and_then(|s| working.seams.get(s))
                .and_then(|seam| authored_group_for_step(seam, &classification));
        }
        if node.kinds.is_empty() && !is_tile {
            node.kinds = classification
                .node_kinds
                .get(id)
                .cloned()
                .unwrap_or_default();
        }
    }

    (working, classification, non_plumbing_step_count)
}

fn apply_layer1_families(
    graph: &AssetGraph,
    classification: &GraphClassification,
    open_families: &BTreeSet<String>,
) -> (
    AssetGraph,
    BTreeMap<AssetId, AssetId>,
    BTreeMap<StepId, AssetId>,
) {
    // Plumbing-drawer steps (for example paired `load_<a>/silver_<a>/failed_<a>`
    // and `load_<b>/silver_<b>/failed_<b>` ingest chains for distinct tables)
    // belong to Layer 2 drawers, never Layer 1 parameterised families.
    let selected: Vec<(String, Family)> = parameter_families(graph)
        .into_iter()
        .filter(|(id, fam)| {
            !open_families.contains(id)
                && !fam
                    .members
                    .iter()
                    .any(|m| classification.step_to_drawer_anchor.contains_key(m))
        })
        .collect();
    if selected.is_empty() {
        return (graph.clone(), BTreeMap::new(), BTreeMap::new());
    }

    let mut nodes = graph.nodes.clone();
    let mut seams = graph.seams.clone();
    let mut member_tile: BTreeMap<StepId, String> = BTreeMap::new();
    let mut node_map: BTreeMap<AssetId, AssetId> = BTreeMap::new();

    for (tile_id, family) in &selected {
        let anchor_index = seams[&family.members[0]].index;
        let tile_stage = classification
            .step_stages
            .get(&family.members[0])
            .cloned()
            .unwrap_or(ResolvedStage::Shape);

        // Share group only when every member carries the same authored group.
        let mut member_groups = family.members.iter().map(|m| {
            graph
                .seams
                .get(m)
                .and_then(|seam| authored_group_for_step(seam, classification))
        });
        let first_group = member_groups.next().flatten();
        let tile_group =
            first_group.filter(|g| member_groups.all(|other| other.as_deref() == Some(g.as_str())));

        let mut kind_set: BTreeSet<KindBadge> = BTreeSet::new();
        for member in &family.members {
            member_tile.insert(member.clone(), tile_id.clone());
            if let Some(sk) = classification.step_kinds.get(member) {
                kind_set.extend(sk.iter().copied());
            }
            seams.remove(member);
        }

        let family_members: BTreeSet<&StepId> = family.members.iter().collect();
        for (id, node) in &graph.nodes {
            if node
                .step
                .as_ref()
                .is_some_and(|s| family_members.contains(s))
            {
                node_map.insert(id.clone(), tile_id.clone());
                kind_set.extend(node.kinds.iter().copied());
                if let Some(nk) = classification.node_kinds.get(id) {
                    kind_set.extend(nk.iter().copied());
                }
            }
        }
        nodes.retain(|id, _| !node_map.contains_key(id));

        nodes.insert(
            tile_id.clone(),
            AssetNode {
                id: tile_id.clone(),
                kind: AssetKind::Family,
                label: family.cycle_names.join(" \u{b7} "),
                step: None,
                family_count: Some(family.count),
                issue: None,
                stage: Some(tile_stage.clone()),
                group: tile_group.clone(),
                kinds: kind_set.into_iter().collect(),
                plumbing_drawer: None,
                tile_steps: family.members.clone(),
                tile_group_count: None,
            },
        );
        seams.insert(
            tile_id.clone(),
            Seam {
                step: tile_id.clone(),
                index: anchor_index,
                kind: SeamKind::Opaque,
                gate: false,
                description: None,
                stage: Some(tile_stage.palette_key().to_string()),
                stage_authored: true,
                group: tile_group,
                tags: Vec::new(),
                command: None,
                gate_target: None,
            },
        );
    }

    let mut edges = Vec::new();
    let mut index_by_key: BTreeMap<(AssetId, AssetId, Option<StepId>), usize> = BTreeMap::new();
    for edge in &graph.edges {
        let from = node_map
            .get(&edge.from)
            .cloned()
            .unwrap_or_else(|| edge.from.clone());
        let to = node_map
            .get(&edge.to)
            .cloned()
            .unwrap_or_else(|| edge.to.clone());
        if from == to && (edge.from != edge.to || node_map.contains_key(&edge.from)) {
            continue;
        }
        let via = edge.via.clone().filter(|v| !member_tile.contains_key(v));
        push_dedup_edge(
            &mut edges,
            &mut index_by_key,
            Edge {
                from,
                to,
                via,
                shield: edge.shield,
            },
        );
    }

    let first_producers = graph
        .first_producers
        .iter()
        .filter(|(id, step)| nodes.contains_key(*id) && seams.contains_key(*step))
        .map(|(id, step)| (id.clone(), step.clone()))
        .collect();

    (
        AssetGraph {
            protocol: graph.protocol.clone(),
            nodes,
            seams,
            edges,
            first_producers,
        },
        node_map,
        member_tile,
    )
}

fn apply_layer2_drawers(
    graph: &AssetGraph,
    classification: &GraphClassification,
    open_drawers: &BTreeSet<AssetId>,
) -> (
    AssetGraph,
    BTreeMap<AssetId, AssetId>,
    BTreeMap<StepId, AssetId>,
) {
    let mut nodes = graph.nodes.clone();
    let mut seams = graph.seams.clone();
    let mut node_map: BTreeMap<AssetId, AssetId> = BTreeMap::new();
    let mut step_map: BTreeMap<StepId, AssetId> = BTreeMap::new();

    for (anchor, drawer) in &classification.drawers {
        if open_drawers.contains(anchor) {
            if let Some(node) = nodes.get_mut(anchor) {
                node.plumbing_drawer = None;
            }
            continue;
        }
        if !nodes.contains_key(anchor) {
            continue;
        }
        if let Some(node) = nodes.get_mut(anchor) {
            node.plumbing_drawer = Some(drawer.clone());
        }
        for hidden_id in &drawer.hidden_nodes {
            if hidden_id != anchor && nodes.contains_key(hidden_id) {
                nodes.remove(hidden_id);
                node_map.insert(hidden_id.clone(), anchor.clone());
            }
        }
        for step_id in &drawer.steps {
            seams.remove(step_id);
            step_map.insert(step_id.clone(), anchor.clone());
        }
    }

    if node_map.is_empty() && step_map.is_empty() {
        return (
            AssetGraph {
                protocol: graph.protocol.clone(),
                nodes,
                seams,
                edges: graph.edges.clone(),
                first_producers: graph.first_producers.clone(),
            },
            node_map,
            step_map,
        );
    }

    let mut edges = Vec::new();
    let mut index_by_key: BTreeMap<(AssetId, AssetId, Option<StepId>), usize> = BTreeMap::new();
    for edge in &graph.edges {
        let from = node_map
            .get(&edge.from)
            .cloned()
            .unwrap_or_else(|| edge.from.clone());
        let to = node_map
            .get(&edge.to)
            .cloned()
            .unwrap_or_else(|| edge.to.clone());
        if from == to && (edge.from != edge.to || node_map.contains_key(&edge.from)) {
            continue;
        }
        let via = match &edge.via {
            Some(v) if step_map.contains_key(v) => {
                // When a pre-join intermediate redirects into its join anchor,
                // keep the surviving anchor producer step as the seam if present.
                if node_map.contains_key(&edge.to) {
                    nodes
                        .get(&to)
                        .and_then(|n| n.step.as_ref())
                        .filter(|s| seams.contains_key(*s))
                        .cloned()
                } else {
                    None
                }
            }
            other => other.clone(),
        };
        push_dedup_edge(
            &mut edges,
            &mut index_by_key,
            Edge {
                from,
                to,
                via,
                shield: edge.shield,
            },
        );
    }

    let first_producers = graph
        .first_producers
        .iter()
        .filter(|(id, step)| nodes.contains_key(*id) && seams.contains_key(*step))
        .map(|(id, step)| (id.clone(), step.clone()))
        .collect();

    (
        AssetGraph {
            protocol: graph.protocol.clone(),
            nodes,
            seams,
            edges,
            first_producers,
        },
        node_map,
        step_map,
    )
}

fn rollup_tile_kinds(
    graph: &AssetGraph,
    classification: &GraphClassification,
    node_ids: &[AssetId],
    step_ids: &[StepId],
) -> Vec<KindBadge> {
    let mut kinds = BTreeSet::new();
    for nid in node_ids {
        if let Some(node) = graph.nodes.get(nid) {
            kinds.extend(node.kinds.iter().copied());
            if let Some(drawer) = &node.plumbing_drawer {
                kinds.extend(drawer.kinds.iter().copied());
            }
        }
        if let Some(nk) = classification.node_kinds.get(nid) {
            kinds.extend(nk.iter().copied());
        }
    }
    for step in step_ids {
        if let Some(sk) = classification.step_kinds.get(step) {
            kinds.extend(sk.iter().copied());
        }
    }
    kinds.into_iter().collect()
}

fn apply_layer3_bands(
    graph: &AssetGraph,
    classification: &GraphClassification,
    bands: &[StageBand],
    state: &FoldState,
) -> (
    AssetGraph,
    BTreeMap<AssetId, AssetId>,
    BTreeMap<StepId, AssetId>,
) {
    let mut nodes = graph.nodes.clone();
    let mut seams = graph.seams.clone();
    let mut node_map: BTreeMap<AssetId, AssetId> = BTreeMap::new();
    let mut step_map: BTreeMap<StepId, AssetId> = BTreeMap::new();

    for band in bands {
        if !state.open_stages.contains(&band.id) {
            // Re-folding an already collapsed StageTile is a no-op.
            if band.node_ids.len() == 1
                && band.node_ids[0] == band.id
                && nodes
                    .get(&band.id)
                    .is_some_and(|n| n.kind == AssetKind::StageTile)
            {
                continue;
            }
            let kinds = rollup_tile_kinds(graph, classification, &band.node_ids, &band.step_ids);
            for nid in &band.node_ids {
                nodes.remove(nid);
                seams.remove(nid);
                node_map.insert(nid.clone(), band.id.clone());
            }
            for step in &band.step_ids {
                seams.remove(step);
                step_map.insert(step.clone(), band.id.clone());
            }
            nodes.insert(
                band.id.clone(),
                AssetNode {
                    id: band.id.clone(),
                    kind: AssetKind::StageTile,
                    label: band.stage.display_label().into_owned(),
                    step: None,
                    family_count: None,
                    issue: None,
                    stage: Some(band.stage.clone()),
                    group: None,
                    kinds,
                    plumbing_drawer: None,
                    tile_steps: band.step_ids.clone(),
                    tile_group_count: (!band.groups.is_empty()).then_some(band.groups.len()),
                },
            );
        } else {
            for group in &band.groups {
                if state.open_groups.contains(&group.id) {
                    continue;
                }
                if group.node_ids.len() == 1
                    && group.node_ids[0] == group.id
                    && nodes
                        .get(&group.id)
                        .is_some_and(|n| n.kind == AssetKind::GroupTile)
                {
                    continue;
                }
                let kinds =
                    rollup_tile_kinds(graph, classification, &group.node_ids, &group.step_ids);
                for nid in &group.node_ids {
                    nodes.remove(nid);
                    seams.remove(nid);
                    node_map.insert(nid.clone(), group.id.clone());
                }
                for step in &group.step_ids {
                    seams.remove(step);
                    step_map.insert(step.clone(), group.id.clone());
                }
                nodes.insert(
                    group.id.clone(),
                    AssetNode {
                        id: group.id.clone(),
                        kind: AssetKind::GroupTile,
                        label: group.name.clone(),
                        step: None,
                        family_count: None,
                        issue: None,
                        stage: Some(band.stage.clone()),
                        group: Some(group.name.clone()),
                        kinds,
                        plumbing_drawer: None,
                        tile_steps: group.step_ids.clone(),
                        tile_group_count: None,
                    },
                );
            }
        }
    }

    if node_map.is_empty() && step_map.is_empty() {
        return (
            AssetGraph {
                protocol: graph.protocol.clone(),
                nodes,
                seams,
                edges: graph.edges.clone(),
                first_producers: graph.first_producers.clone(),
            },
            node_map,
            step_map,
        );
    }

    let mut edges = Vec::new();
    let mut index_by_key: BTreeMap<(AssetId, AssetId, Option<StepId>), usize> = BTreeMap::new();
    for edge in &graph.edges {
        let from = node_map
            .get(&edge.from)
            .cloned()
            .unwrap_or_else(|| edge.from.clone());
        let to = node_map
            .get(&edge.to)
            .cloned()
            .unwrap_or_else(|| edge.to.clone());
        if from == to && (edge.from != edge.to || node_map.contains_key(&edge.from)) {
            continue;
        }
        let via = edge.via.clone().filter(|v| seams.contains_key(v));
        push_dedup_edge(
            &mut edges,
            &mut index_by_key,
            Edge {
                from,
                to,
                via,
                shield: edge.shield,
            },
        );
    }

    let first_producers = graph
        .first_producers
        .iter()
        .filter(|(id, step)| nodes.contains_key(*id) && seams.contains_key(*step))
        .map(|(id, step)| (id.clone(), step.clone()))
        .collect();

    (
        AssetGraph {
            protocol: graph.protocol.clone(),
            nodes,
            seams,
            edges,
            first_producers,
        },
        node_map,
        step_map,
    )
}

fn primary_node_for_step(
    graph: &AssetGraph,
    classification: &GraphClassification,
    step_id: &StepId,
) -> Option<AssetId> {
    let mut produced: Vec<&AssetNode> = graph
        .nodes
        .values()
        .filter(|n| {
            n.step.as_deref() == Some(step_id.as_str())
                || graph.earliest_producer(&n.id) == Some(step_id.as_str())
        })
        .collect();
    produced.sort_by_key(|n| {
        let rank = match n.kind {
            AssetKind::Dataset => 0,
            AssetKind::Table => 1,
            AssetKind::File => 2,
            AssetKind::Internal => 3,
            AssetKind::Opaque => 4,
            _ => 5,
        };
        (rank, n.id.as_str())
    });
    if let Some(node) = produced.first() {
        return Some(node.id.clone());
    }
    if let Some(target) = graph
        .seams
        .get(step_id)
        .and_then(|s| s.gate_target.as_ref())
    {
        if graph.nodes.contains_key(target) {
            return Some(target.clone());
        }
    }
    if let Some(anchor) = classification.step_to_drawer_anchor.get(step_id) {
        if graph.nodes.contains_key(anchor) {
            return Some(anchor.clone());
        }
    }
    graph.edges.iter().find_map(|e| {
        (e.via.as_deref() == Some(step_id) && graph.nodes.contains_key(&e.to)).then(|| e.to.clone())
    })
}

impl FoldState {
    /// Compute the resting fold state for `graph_full`:
    /// - Plumbing drawers always start collapsed.
    /// - When `non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD`, every
    ///   stage and group opens expanded.
    /// - Above the threshold, `Acquire` and `Shape` stage bands (and their
    ///   groups) start collapsed while `Join`, `Model`, `Publish`, and custom
    ///   stages start open.
    #[must_use]
    pub fn default_for(graph_full: &AssetGraph, input: &ClassificationInput<'_>) -> Self {
        let empty = BTreeSet::new();
        let (working, classification, non_plumbing_step_count) =
            prepare_working_graph(graph_full, input, &empty);
        let (g1, _, _) = apply_layer1_families(&working, &classification, &empty);
        let (g2, _, _) = apply_layer2_drawers(&g1, &classification, &empty);
        let bands = topological_stage_bands(&g2, &classification);

        let mut state = Self::default();
        if non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD {
            let (g_open_families, _, _) = apply_layer2_drawers(&working, &classification, &empty);
            for band in bands
                .into_iter()
                .chain(topological_stage_bands(&g_open_families, &classification))
                .chain(topological_stage_bands(&working, &classification))
            {
                state.open_stages.insert(band.id);
                for group in band.groups {
                    state.open_groups.insert(group.id);
                }
            }
        } else {
            for band in bands {
                if !matches!(band.stage, ResolvedStage::Acquire | ResolvedStage::Shape) {
                    state.open_stages.insert(band.id);
                    for group in band.groups {
                        state.open_groups.insert(group.id);
                    }
                }
            }
        }
        state
    }

    /// Return a fold state that expands every stage, group, family, and drawer
    /// present in `folded` or revealed when cross-stage families and drawers
    /// open (checked by
    /// `expand_all_leaves_zero_tiles_or_drawers_with_cross_stage_family_and_mixed_groups`).
    #[must_use]
    pub fn expand_all(folded: &FoldedGraph) -> Self {
        Self {
            open_stages: folded.all_stage_ids.clone(),
            open_groups: folded.all_group_ids.clone(),
            open_families: folded.all_family_ids.clone(),
            open_drawers: folded.classification.drawers.keys().cloned().collect(),
            cte_expanded: BTreeSet::new(),
        }
    }

    /// Return the default compact resting fold state for `graph_full`.
    #[must_use]
    pub fn reset_compact(graph_full: &AssetGraph, input: &ClassificationInput<'_>) -> Self {
        Self::default_for(graph_full, input)
    }

    /// Expand collapsed families, plumbing drawers, stage bands, and group bands
    /// enclosing steps in `failed_steps` (checked by
    /// `auto_expand_failed_opens_enclosing_stage_group_family_and_drawer`).
    /// Returns `true` when state changed.
    pub fn auto_expand_failed(
        &mut self,
        graph_full: &AssetGraph,
        input: &ClassificationInput<'_>,
        failed_steps: &BTreeSet<StepId>,
    ) -> bool {
        if failed_steps.is_empty() {
            return false;
        }
        let mut changed = false;

        let classification = classify_graph(graph_full, input);
        for fam in families(graph_full) {
            if fam
                .members
                .iter()
                .any(|m| classification.step_to_drawer_anchor.contains_key(m))
            {
                continue;
            }
            if fam.members.iter().any(|s| failed_steps.contains(s)) {
                changed |= self.open_families.insert(fam.id);
            }
        }

        for step in failed_steps {
            if let Some(anchor) = classification.step_to_drawer_anchor.get(step) {
                changed |= self.open_drawers.insert(anchor.clone());
            }
        }

        // Re-fold with opened families and drawers so cross-stage members map
        // to their true stage and group bands.
        let folded = fold_graph(graph_full, input, self);
        for band in &folded.bands {
            let band_has_fail = band.step_ids.iter().any(|s| failed_steps.contains(s));
            if band_has_fail {
                changed |= self.open_stages.insert(band.id.clone());
            }
            for group in &band.groups {
                if group.step_ids.iter().any(|s| failed_steps.contains(s)) {
                    changed |= self.open_stages.insert(band.id.clone());
                    changed |= self.open_groups.insert(group.id.clone());
                }
            }
        }

        changed
    }

    /// Toggle whether `stage_band_id` is expanded; returns the new open state.
    pub fn toggle_stage(&mut self, stage_band_id: &str) -> bool {
        toggle_set(&mut self.open_stages, stage_band_id)
    }

    /// Toggle whether `group_band_id` is expanded; returns the new open state.
    pub fn toggle_group(&mut self, group_band_id: &str) -> bool {
        toggle_set(&mut self.open_groups, group_band_id)
    }

    /// Toggle whether `family_tile_id` is expanded; returns the new open state.
    pub fn toggle_family(&mut self, family_tile_id: &str) -> bool {
        toggle_set(&mut self.open_families, family_tile_id)
    }

    /// Toggle whether the plumbing drawer on `anchor` is expanded; returns the new open state.
    pub fn toggle_drawer(&mut self, anchor: &str) -> bool {
        toggle_set(&mut self.open_drawers, anchor)
    }

    /// Toggle whether SQL step `step` has its CTEs expanded; returns the new expanded state.
    pub fn toggle_cte(&mut self, step: &str) -> bool {
        toggle_set(&mut self.cte_expanded, step)
    }
}

/// Apply the 3-layer fold pipeline (parameterised families, plumbing drawers,
/// and topological stage/group tiles) to `graph_full` under `state`.
#[must_use]
pub fn fold_graph(
    graph_full: &AssetGraph,
    input: &ClassificationInput<'_>,
    state: &FoldState,
) -> FoldedGraph {
    let (working, classification, non_plumbing_step_count) =
        prepare_working_graph(graph_full, input, &state.cte_expanded);

    // Layer 1: parameterised families.
    let (g1, l1_nodes, l1_steps) =
        apply_layer1_families(&working, &classification, &state.open_families);

    // Layer 2: plumbing drawers.
    let (g2, l2_nodes, l2_steps) = apply_layer2_drawers(&g1, &classification, &state.open_drawers);

    // Layer 3: topological stage bands and stage/group tiles.
    let bands = topological_stage_bands(&g2, &classification);
    let (g3, l3_nodes, l3_steps) = apply_layer3_bands(&g2, &classification, &bands, state);

    let resolve_after_l1 = |id: &AssetId| -> AssetId {
        let v2 = l2_nodes.get(id).unwrap_or(id);
        l3_nodes.get(v2).unwrap_or(v2).clone()
    };

    let mut full_to_visible = BTreeMap::new();
    for id in working.nodes.keys() {
        let v1 = l1_nodes.get(id).unwrap_or(id);
        full_to_visible.insert(id.clone(), resolve_after_l1(v1));
    }

    let mut step_to_visible = BTreeMap::new();
    for step_id in working.seams.keys() {
        let visible = if let Some(fam_tile) = l1_steps.get(step_id) {
            Some(resolve_after_l1(fam_tile))
        } else if let Some(anchor) = l2_steps.get(step_id) {
            Some(l3_nodes.get(anchor).unwrap_or(anchor).clone())
        } else if let Some(tile) = l3_steps.get(step_id) {
            Some(tile.clone())
        } else {
            primary_node_for_step(&working, &classification, step_id)
                .and_then(|nid| full_to_visible.get(&nid).cloned())
        };
        if let Some(vis) = visible.filter(|v| g3.nodes.contains_key(v)) {
            step_to_visible.insert(step_id.clone(), vis);
        }
    }

    let mut all_stage_ids = BTreeSet::new();
    let mut all_group_ids = BTreeSet::new();
    for band in &bands {
        all_stage_ids.insert(band.id.clone());
        for group in &band.groups {
            all_group_ids.insert(group.id.clone());
        }
    }
    let unfolded_bands = topological_stage_bands(&working, &classification);
    for band in &unfolded_bands {
        all_stage_ids.insert(band.id.clone());
        for group in &band.groups {
            all_group_ids.insert(group.id.clone());
        }
    }

    let mut all_family_ids: BTreeSet<String> = parameter_families(&working)
        .into_iter()
        .filter(|(_, fam)| {
            !fam.members
                .iter()
                .any(|m| classification.step_to_drawer_anchor.contains_key(m))
        })
        .map(|(id, _)| id)
        .collect();
    for (id, node) in &working.nodes {
        if node.kind == AssetKind::Family {
            all_family_ids.insert(id.clone());
        }
    }

    let cte_working_graph = (!state.cte_expanded.is_empty()).then_some(working);

    FoldedGraph {
        graph: g3,
        bands,
        classification,
        full_to_visible,
        step_to_visible,
        non_plumbing_step_count,
        all_stage_ids,
        all_group_ids,
        all_family_ids,
        cte_working_graph,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::build_graph;
    use crate::manifest::parse_manifest_str;
    use std::collections::BTreeMap;

    /// Two fetch+extract pairs differing only in the trailing quarter token,
    /// followed by a loader that reads both extract dests.
    const FAMILY: &str = r"
name: fam
steps:
  - name: fetch_x_q1
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_x_q1
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/x/q1, members: [p.tsv] }
  - name: fetch_x_q2
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_x_q2
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/x/q2, members: [p.tsv] }
  - name: load
    sql: models/load.sql
    depends_on: [build/x/q1/p.tsv, build/x/q2/p.tsv]
";

    fn family_graph() -> AssetGraph {
        let manifest = parse_manifest_str(FAMILY).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load".to_string(),
            Ok("CREATE TABLE loaded AS SELECT * FROM read_csv('build/x/*/p.tsv');".to_string()),
        );
        build_graph(&manifest, &sources)
    }

    #[test]
    fn a_family_left_open_keeps_its_members_and_its_tile_id_is_the_collapses() {
        let full = family_graph();
        let listed = families(&full);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "family.fam.fetch_x+extract_x");
        assert_eq!(listed[0].count, 2);
        assert_eq!(
            listed[0].members,
            ["fetch_x_q1", "extract_x_q1", "fetch_x_q2", "extract_x_q2"]
        );
        let open = BTreeSet::from([listed[0].id.clone()]);
        assert_eq!(collapse_families_except(&full, &open), full);
        assert!(collapse_families(&full)
            .nodes
            .contains_key("family.fam.fetch_x+extract_x"));
    }

    #[test]
    fn pairs_collapse_to_one_tile() {
        let g = collapse_families(&family_graph());
        let tile = &g.nodes["family.fam.fetch_x+extract_x"];
        assert_eq!(tile.kind, AssetKind::Family);
        assert_eq!(tile.family_count, Some(2));
        assert_eq!(tile.label, "fetch_x \u{b7} extract_x");
        // Member-owned nodes (sources, zips, dests) are gone.
        assert!(!g.nodes.contains_key("file.fam.build/z/q1.zip"));
        assert!(!g.nodes.contains_key("file.fam.build/x/q2"));
        assert!(!g.nodes.keys().any(|k| k.starts_with("source.fam.")));
        // External edges re-target the tile, deduplicated: one tile->loaded.
        let tile_out: Vec<&Edge> = g.edges.iter().filter(|e| e.from == tile.id).collect();
        assert_eq!(tile_out.len(), 1);
        assert_eq!(tile_out[0].to, "asset.fam.loaded");
        // Member seams folded away.
        assert!(!g.seams.contains_key("fetch_x_q1"));
        assert!(g.seams.contains_key("load"));
    }

    #[test]
    fn collapse_is_pure_and_idempotent() {
        let g = family_graph();
        let once = collapse_families(&g);
        assert_eq!(once, collapse_families(&g), "pure: same input, same output");
        assert_eq!(once, collapse_families(&once), "idempotent");
    }

    #[test]
    fn distinct_singles_do_not_collapse() {
        // fetch_edgar/fetch_gleif strip to the same prefix with distinct
        // tails but form no >=2-step cycle — they must survive.
        let yaml = r"
name: nofam
steps:
  - name: fetch_edgar
    op: http_fetch@1
    with: { url: 'https://h.example/e.parquet', out: build/e.parquet }
  - name: fetch_gleif
    op: http_fetch@1
    with: { url: 'https://h.example/g.parquet', out: build/g.parquet }
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let g = build_graph(&manifest, &BTreeMap::new());
        let collapsed = collapse_families(&g);
        assert_eq!(collapsed, g, "no family, no fold");
    }

    #[test]
    fn repeated_tails_do_not_collapse() {
        // Instances must carry DISTINCT parameter tokens; a repeated tail is
        // not a parameterised family.
        let yaml = r"
name: rep
steps:
  - name: fetch_x_q1
    op: http_fetch@1
    with: { url: 'https://h.example/1', out: build/a1 }
  - name: extract_x_q1
    op: archive_extract@1
    with: { archive: z1.zip, dest: build/b1, members: [p.tsv] }
  - name: fetch_y_q1
    op: http_fetch@1
    with: { url: 'https://h.example/2', out: build/a2 }
  - name: extract_y_q1
    op: archive_extract@1
    with: { archive: z2.zip, dest: build/b2, members: [p.tsv] }
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let g = build_graph(&manifest, &BTreeMap::new());
        // fetch_x/extract_x vs fetch_y/extract_y: stripped names differ, so
        // the cycle does not repeat; tails are all q1 anyway.
        assert_eq!(collapse_families(&g), g);
    }

    #[test]
    fn pds_distinct_source_hosts_do_not_collapse() {
        // fetch_edgar/extract_edgar (one host) + fetch_gleif/extract_gleif (a
        // DIFFERENT host) share the fetch+extract naming shape and distinct
        // tails, so detect_families matches them — but they are genuinely
        // different sources and must NOT fold, or both external systems vanish
        // from the lineage.
        let yaml = r"
name: two
steps:
  - name: fetch_edgar
    op: http_fetch@1
    with: { url: 'https://edgar.example/e.zip', out: build/e.zip }
  - name: extract_edgar
    op: archive_extract@1
    with: { archive: build/e.zip, dest: build/edgar, members: [p.tsv] }
  - name: fetch_gleif
    op: http_fetch@1
    with: { url: 'https://gleif.example/g.zip', out: build/g.zip }
  - name: extract_gleif
    op: archive_extract@1
    with: { archive: build/g.zip, dest: build/gleif, members: [p.tsv] }
  - name: load
    sql: models/load.sql
    depends_on: [build/edgar, build/gleif]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut sources = BTreeMap::new();
        sources.insert(
            "load".to_string(),
            Ok("CREATE TABLE loaded AS SELECT 1;".to_string()),
        );
        let g = build_graph(&manifest, &sources);
        let collapsed = collapse_families(&g);
        assert!(
            !collapsed
                .nodes
                .values()
                .any(|n| n.kind == AssetKind::Family),
            "different-host sources are not one parameterised family"
        );
        assert!(collapsed
            .nodes
            .values()
            .any(|n| n.kind == AssetKind::Source && n.label == "edgar.example"));
        assert!(collapsed
            .nodes
            .values()
            .any(|n| n.kind == AssetKind::Source && n.label == "gleif.example"));
    }

    fn load_example(rel_dir: &str) -> (AssetGraph, BTreeMap<StepId, String>) {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel_dir);
        let yaml = std::fs::read_to_string(dir.join("arcform.yaml")).expect("manifest");
        let manifest = parse_manifest_str(&yaml).expect("parse manifest");
        let sources = crate::graph::load_model_sources(&manifest, &dir);
        let graph = build_graph(&manifest, &sources);
        (graph, crate::cte::manifest_sql(&sources))
    }

    #[test]
    fn edgar_gleif_default_fold_and_two_level_drilldown() {
        let (full, sql) = load_example("../../examples/protocol/edgar_gleif");
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let mut state = FoldState::default_for(&full, &input);
        let resting = fold_graph(&full, &input, &state);
        assert!(resting.non_plumbing_step_count > AUTO_FOLD_STEP_THRESHOLD);

        let acquire_band = resting
            .bands
            .iter()
            .find(|b| b.stage == crate::stage::ResolvedStage::Acquire)
            .expect("Acquire band");
        let shape_band = resting
            .bands
            .iter()
            .find(|b| b.stage == crate::stage::ResolvedStage::Shape)
            .expect("Shape band");
        assert_eq!(
            resting.graph.nodes.get(&acquire_band.id).map(|n| n.kind),
            Some(AssetKind::StageTile)
        );
        assert_eq!(
            resting.graph.nodes.get(&shape_band.id).map(|n| n.kind),
            Some(AssetKind::StageTile)
        );
        // Join, Model, Publish remain open.
        for open_stage in [
            crate::stage::ResolvedStage::Join,
            crate::stage::ResolvedStage::Model,
            crate::stage::ResolvedStage::Publish,
        ] {
            let band = resting
                .bands
                .iter()
                .find(|b| b.stage == open_stage)
                .expect("stage band");
            assert!(
                !resting.graph.nodes.contains_key(&band.id),
                "{open_stage:?} should be open at rest"
            );
        }
        let sink = "file.edgar_gleif.build/edgar_gleif.parquet".to_string();
        assert!(resting.graph.nodes.contains_key(&sink));
        assert!(resting.graph.nodes[&sink].plumbing_drawer.is_some());
        assert!(!resting
            .graph
            .nodes
            .contains_key("file.edgar_gleif.datapackage.json"));
        assert!(resting.graph.edges.iter().any(|e| e.to == sink && e.shield));

        // Drill level 1: open Acquire -> GroupTiles (sec_entities, gleif_register, sec_ncen).
        assert!(state.toggle_stage(&acquire_band.id));
        let open_acq = fold_graph(&full, &input, &state);
        assert!(!open_acq.graph.nodes.contains_key(&acquire_band.id));
        let group_tiles: BTreeSet<&str> = open_acq
            .graph
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::GroupTile)
            .map(|n| n.label.as_str())
            .collect();
        assert_eq!(
            group_tiles,
            BTreeSet::from(["sec_entities", "gleif_register", "sec_ncen"])
        );

        // Drill level 2: open sec_ncen -> cross-stage Family tile inheriting Acquire stage.
        let sec_ncen_id = open_acq
            .graph
            .nodes
            .values()
            .find(|n| n.kind == AssetKind::GroupTile && n.label == "sec_ncen")
            .expect("sec_ncen group tile")
            .id
            .clone();
        assert!(state.toggle_group(&sec_ncen_id));
        let open_ncen = fold_graph(&full, &input, &state);
        let fam_id = "family.edgar_gleif.fetch_ncen+extract_ncen";
        let fam = open_ncen
            .graph
            .nodes
            .get(fam_id)
            .expect("cross-stage Family tile");
        assert_eq!(fam.kind, AssetKind::Family);
        assert_eq!(fam.stage, Some(crate::stage::ResolvedStage::Acquire));
        assert_eq!(fam.group.as_deref(), Some("sec_ncen"));

        // Drill level 3: open Family -> individual fetch_ncen steps visible.
        assert!(state.toggle_family(fam_id));
        let open_fam = fold_graph(&full, &input, &state);
        assert!(!open_fam.graph.nodes.contains_key(fam_id));
        assert!(open_fam
            .graph
            .nodes
            .contains_key("file.edgar_gleif.build/ncen_zips/2026q2.zip"));

        // Open publish-gates drawer -> datapackage.json restored, finetype_validate stays edge shield.
        assert!(state.toggle_drawer(&sink));
        let open_drawer = fold_graph(&full, &input, &state);
        assert!(open_drawer
            .graph
            .nodes
            .contains_key("file.edgar_gleif.datapackage.json"));
        assert!(open_drawer.graph.nodes[&sink].plumbing_drawer.is_none());
        assert!(open_drawer
            .graph
            .edges
            .iter()
            .any(|e| e.to == sink && e.shield));
        assert!(!open_drawer
            .graph
            .nodes
            .values()
            .any(|n| n.step.as_deref() == Some("validate")));

        // expand_all opens every stage, group, family, and drawer; reset_compact restores rest.
        let all_open_state = FoldState::expand_all(&resting);
        let all_open = fold_graph(&full, &input, &all_open_state);
        assert!(!all_open.graph.nodes.values().any(|n| matches!(
            n.kind,
            AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family
        )));
        assert!(all_open
            .graph
            .nodes
            .contains_key("file.edgar_gleif.datapackage.json"));
        let compact_state = FoldState::reset_compact(&full, &input);
        assert_eq!(compact_state, FoldState::default_for(&full, &input));
    }

    #[test]
    fn large_synthetic_protocol_folds_acquire_and_shape_above_threshold() {
        let make_graph = |extra_steps: usize| {
            let mut yaml = String::from(
                "name: synth\nsteps:\n  - name: acq_1\n    stage: acquire\n    group: g_acq\n    sql: models/acq_1.sql\n  - name: acq_2\n    stage: acquire\n    group: g_acq\n    sql: models/acq_2.sql\n  - name: shp_1\n    stage: shape\n    group: g_shp\n    sql: models/shp_1.sql\n  - name: shp_2\n    stage: shape\n    group: g_shp\n    sql: models/shp_2.sql\n  - name: jn_1\n    stage: join\n    sql: models/jn_1.sql\n  - name: mdl_1\n    stage: model\n    sql: models/mdl_1.sql\n  - name: aud_1\n    stage: audit\n    sql: models/aud_1.sql\n  - name: pub_1\n    stage: publish\n    sql: models/pub_1.sql\n",
            );
            for i in 0..extra_steps {
                yaml.push_str(&format!(
                    "  - name: shp_extra_{i}\n    stage: shape\n    group: g_shp\n    sql: models/shp_extra_{i}.sql\n"
                ));
            }
            let manifest = parse_manifest_str(&yaml).unwrap();
            let mut raw = BTreeMap::new();
            raw.insert(
                "acq_1".to_string(),
                Ok("CREATE TABLE t_acq_1 AS SELECT 1 AS id;".to_string()),
            );
            raw.insert(
                "acq_2".to_string(),
                Ok("CREATE TABLE t_acq_2 AS SELECT 1 AS id;".to_string()),
            );
            raw.insert(
                "shp_1".to_string(),
                Ok("CREATE TABLE t_shp_1 AS SELECT * FROM t_acq_1;".to_string()),
            );
            raw.insert(
                "shp_2".to_string(),
                Ok("CREATE TABLE t_shp_2 AS SELECT * FROM t_acq_2;".to_string()),
            );
            for i in 0..extra_steps {
                raw.insert(
                    format!("shp_extra_{i}"),
                    Ok(format!(
                        "CREATE TABLE t_shp_extra_{i} AS SELECT * FROM t_shp_1;"
                    )),
                );
            }
            raw.insert(
                "jn_1".to_string(),
                Ok(
                    "CREATE TABLE t_jn_1 AS SELECT * FROM t_shp_1 JOIN t_shp_2 USING (id);"
                        .to_string(),
                ),
            );
            raw.insert(
                "mdl_1".to_string(),
                Ok("CREATE TABLE t_mdl_1 AS SELECT * FROM t_jn_1;".to_string()),
            );
            raw.insert(
                "aud_1".to_string(),
                Ok("CREATE TABLE t_aud_1 AS SELECT * FROM t_mdl_1;".to_string()),
            );
            raw.insert(
                "pub_1".to_string(),
                Ok("CREATE TABLE t_pub_1 AS SELECT * FROM t_aud_1;".to_string()),
            );
            let g = build_graph(&manifest, &raw);
            (g, crate::cte::manifest_sql(&raw))
        };

        // 10 non-plumbing steps -> Acquire and Shape fold; Join, Model, Publish, Custom("audit") open.
        let (g10, sql10) = make_graph(2);
        let source_steps = BTreeSet::new();
        let input10 = crate::stage::ClassificationInput {
            sql_sources: &sql10,
            source_steps: &source_steps,
        };
        let mut state10 = FoldState::default_for(&g10, &input10);
        let folded10 = fold_graph(&g10, &input10, &state10);
        assert_eq!(folded10.non_plumbing_step_count, 10);
        let stage_tiles: BTreeSet<crate::stage::ResolvedStage> = folded10
            .graph
            .nodes
            .values()
            .filter(|n| n.kind == AssetKind::StageTile)
            .filter_map(|n| n.stage.clone())
            .collect();
        assert_eq!(
            stage_tiles,
            BTreeSet::from([
                crate::stage::ResolvedStage::Acquire,
                crate::stage::ResolvedStage::Shape,
            ])
        );
        assert!(folded10.graph.nodes.contains_key("asset.synth.t_jn_1"));
        assert!(folded10.graph.nodes.contains_key("asset.synth.t_mdl_1"));
        assert!(folded10.graph.nodes.contains_key("asset.synth.t_aud_1"));
        assert!(folded10.graph.nodes.contains_key("asset.synth.t_pub_1"));
        // Opening Acquire lands on its GroupTile first.
        let acq_id = folded10
            .bands
            .iter()
            .find(|b| b.stage == crate::stage::ResolvedStage::Acquire)
            .unwrap()
            .id
            .clone();
        state10.toggle_stage(&acq_id);
        let open_acq = fold_graph(&g10, &input10, &state10);
        assert!(open_acq
            .graph
            .nodes
            .values()
            .any(|n| n.kind == AssetKind::GroupTile && n.label == "g_acq"));

        // 8 non-plumbing steps -> every stage and group opens expanded.
        let (g8, sql8) = make_graph(0);
        let input8 = crate::stage::ClassificationInput {
            sql_sources: &sql8,
            source_steps: &source_steps,
        };
        let state8 = FoldState::default_for(&g8, &input8);
        let folded8 = fold_graph(&g8, &input8, &state8);
        assert_eq!(folded8.non_plumbing_step_count, 8);
        assert!(!folded8
            .graph
            .nodes
            .values()
            .any(|n| matches!(n.kind, AssetKind::StageTile | AssetKind::GroupTile)));
    }

    #[test]
    fn multi_table_drop_collapses_plumbing_drawers_keeping_outcome_nodes() {
        let yaml = r"
name: drop_two
steps:
  - name: load_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: failed_orders
    group: ingest/orders
    tags: [plumbing]
    sql: models/failed_orders.sql
  - name: load_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/load_customers.sql
  - name: silver_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/silver_customers.sql
  - name: failed_customers
    group: ingest/customers
    tags: [plumbing]
    sql: models/failed_customers.sql
  - name: clean_orders
    tags: [pre-join]
    sql: models/clean_orders.sql
  - name: join_orders
    stage: join
    sql: models/join_orders.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT * FROM read_csv('data/orders.csv');".to_string()),
        );
        raw.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw.insert(
            "failed_orders".to_string(),
            Ok("CREATE TABLE orders__failed AS SELECT * FROM raw_orders WHERE false;".to_string()),
        );
        raw.insert(
            "load_customers".to_string(),
            Ok(
                "CREATE TABLE raw_customers AS SELECT * FROM read_csv('data/customers.csv');"
                    .to_string(),
            ),
        );
        raw.insert(
            "silver_customers".to_string(),
            Ok("CREATE TABLE customers AS SELECT * FROM raw_customers;".to_string()),
        );
        raw.insert(
            "failed_customers".to_string(),
            Ok(
                "CREATE TABLE customers__failed AS SELECT * FROM raw_customers WHERE false;"
                    .to_string(),
            ),
        );
        raw.insert(
            "clean_orders".to_string(),
            Ok("-- brightfield-clean-keys: orders\nCREATE TABLE orders_clean AS SELECT * FROM orders;".to_string()),
        );
        raw.insert(
            "join_orders".to_string(),
            Ok("-- brightfield-join: orders_customers\nCREATE TABLE orders_joined AS SELECT * FROM orders_clean JOIN customers USING (id);".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);

        assert!(folded.non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD);
        assert!(!folded
            .graph
            .nodes
            .values()
            .any(|n| matches!(n.kind, AssetKind::StageTile | AssetKind::GroupTile)));
        assert!(folded.graph.nodes.contains_key("asset.drop_two.orders"));
        assert!(folded.graph.nodes.contains_key("asset.drop_two.customers"));
        assert!(folded
            .graph
            .nodes
            .contains_key("asset.drop_two.orders_joined"));
        assert!(folded.graph.nodes["asset.drop_two.orders"]
            .plumbing_drawer
            .is_some());
        assert!(folded.graph.nodes["asset.drop_two.customers"]
            .plumbing_drawer
            .is_some());
        assert!(folded.graph.nodes["asset.drop_two.orders_joined"]
            .plumbing_drawer
            .is_some());
        assert!(!folded.graph.nodes.contains_key("asset.drop_two.raw_orders"));
        assert!(!folded
            .graph
            .nodes
            .contains_key("asset.drop_two.orders_clean"));
        // External lineage from orders -> orders_joined survives through collapsed pre-join drawer.
        assert!(folded
            .graph
            .edges
            .iter()
            .any(|e| e.from == "asset.drop_two.orders" && e.to == "asset.drop_two.orders_joined"));
    }

    #[test]
    fn small_getting_started_protocols_open_fully_expanded() {
        let (full, sql) = load_example("../../examples/starts/nyc-yellow-taxi");
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        assert!(folded.non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD);
        assert!(!folded.graph.nodes.values().any(|n| matches!(
            n.kind,
            AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family
        )));
    }

    #[test]
    fn topological_stage_bands_split_reentering_stage_without_inverting_edges() {
        let yaml = r"
name: reenter
steps:
  - name: a
    stage: acquire
    sql: models/a.sql
  - name: b
    stage: shape
    sql: models/b.sql
  - name: c
    stage: acquire
    sql: models/c.sql
  - name: d
    stage: publish
    sql: models/d.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "a".to_string(),
            Ok("CREATE TABLE a AS SELECT 1;".to_string()),
        );
        raw.insert(
            "b".to_string(),
            Ok("CREATE TABLE b AS SELECT * FROM a;".to_string()),
        );
        raw.insert(
            "c".to_string(),
            Ok("CREATE TABLE c AS SELECT * FROM b;".to_string()),
        );
        raw.insert(
            "d".to_string(),
            Ok("CREATE TABLE d AS SELECT * FROM c;".to_string()),
        );
        let g = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let classification = crate::stage::classify_graph(&g, &input);
        let bands = topological_stage_bands(&g, &classification);

        assert_eq!(bands.len(), 4);
        assert_eq!(bands[0].stage, crate::stage::ResolvedStage::Acquire);
        assert_eq!(bands[0].ordinal, 0);
        assert_eq!(bands[1].stage, crate::stage::ResolvedStage::Shape);
        assert_eq!(bands[1].ordinal, 1);
        assert_eq!(bands[2].stage, crate::stage::ResolvedStage::Acquire);
        assert_eq!(bands[2].ordinal, 2);
        assert_eq!(bands[3].stage, crate::stage::ResolvedStage::Publish);
        assert_eq!(bands[3].ordinal, 3);
        assert_ne!(bands[0].id, bands[2].id);

        let mut ordinal_of = BTreeMap::new();
        for band in &bands {
            for nid in &band.node_ids {
                ordinal_of.insert(nid.clone(), band.ordinal);
            }
        }
        for edge in &g.edges {
            assert!(
                ordinal_of[&edge.from] <= ordinal_of[&edge.to],
                "backward edge between bands: {} ({}) -> {} ({})",
                edge.from,
                ordinal_of[&edge.from],
                edge.to,
                ordinal_of[&edge.to]
            );
        }
    }

    #[test]
    fn auto_expand_failed_opens_enclosing_stage_group_family_and_drawer() {
        let yaml = r"
name: fail_expand
steps:
  - name: load_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: fetch_ncen_q1
    stage: acquire
    group: sec_ncen
    op: http_fetch@1
    with: { url: 'https://sec.example/q1.zip', out: build/z/q1.zip }
  - name: extract_ncen_q1
    stage: shape
    group: sec_ncen
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/ncen/q1, members: [p.tsv] }
  - name: fetch_ncen_q2
    stage: acquire
    group: sec_ncen
    op: http_fetch@1
    with: { url: 'https://sec.example/q2.zip', out: build/z/q2.zip }
  - name: extract_ncen_q2
    stage: shape
    group: sec_ncen
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/ncen/q2, members: [p.tsv] }
  - name: s1
    stage: shape
    sql: models/s1.sql
  - name: s2
    stage: shape
    sql: models/s2.sql
  - name: s3
    stage: join
    sql: models/s3.sql
  - name: s4
    stage: model
    sql: models/s4.sql
  - name: s5
    stage: publish
    sql: models/s5.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT * FROM read_csv('data/orders.csv');".to_string()),
        );
        raw.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw.insert(
            "s1".to_string(),
            Ok("CREATE TABLE t1 AS SELECT * FROM orders;".to_string()),
        );
        raw.insert(
            "s2".to_string(),
            Ok("CREATE TABLE t2 AS SELECT * FROM t1;".to_string()),
        );
        raw.insert(
            "s3".to_string(),
            Ok("CREATE TABLE t3 AS SELECT * FROM t2;".to_string()),
        );
        raw.insert(
            "s4".to_string(),
            Ok("CREATE TABLE t4 AS SELECT * FROM t3;".to_string()),
        );
        raw.insert(
            "s5".to_string(),
            Ok("CREATE TABLE t5 AS SELECT * FROM t4;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let mut state = FoldState::default_for(&full, &input);
        let resting = fold_graph(&full, &input, &state);
        assert!(!resting
            .graph
            .nodes
            .contains_key("asset.fail_expand.raw_orders"));
        assert!(!resting
            .graph
            .nodes
            .contains_key("file.fail_expand.build/z/q1.zip"));

        let failed = BTreeSet::from(["load_orders".to_string(), "fetch_ncen_q1".to_string()]);
        assert!(state.auto_expand_failed(&full, &input, &failed));
        let expanded = fold_graph(&full, &input, &state);
        assert!(expanded
            .graph
            .nodes
            .contains_key("asset.fail_expand.raw_orders"));
        assert!(expanded
            .graph
            .nodes
            .contains_key("file.fail_expand.build/z/q1.zip"));
        // Calling a second time is a no-op.
        assert!(!state.auto_expand_failed(&full, &input, &failed));
    }

    #[test]
    fn fold_graph_is_deterministic_and_idempotent() {
        let (full, sql) = load_example("../../examples/protocol/edgar_gleif");
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let first = fold_graph(&full, &input, &state);
        let second = fold_graph(&full, &input, &state);
        assert_eq!(
            first, second,
            "deterministic: identical input, identical output"
        );

        let refolded = fold_graph(&first.graph, &input, &state);
        assert_eq!(
            refolded.graph, first.graph,
            "idempotent: re-folding folded graph does not duplicate tiles or edges"
        );
    }

    #[test]
    fn opening_cross_stage_family_inserting_shape_band_keeps_downstream_join_open() {
        // Cross-stage family is the SOLE Shape producer in a >8-step protocol.
        // At rest, bands are [Acquire, Join, Publish] with Join and Publish open.
        // Opening the family introduces a new Shape band before Join; Join and
        // Publish must keep their fold-stable IDs and stay open.
        let yaml = r"
name: stable_ids
steps:
  - name: fetch_p_q1
    stage: acquire
    group: g_fam
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_p_q1
    stage: shape
    group: g_fam
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/p/q1, members: [d.tsv] }
  - name: fetch_p_q2
    stage: acquire
    group: g_fam
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_p_q2
    stage: shape
    group: g_fam
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/p/q2, members: [d.tsv] }
  - name: a1
    stage: acquire
    sql: models/a1.sql
  - name: a2
    stage: acquire
    sql: models/a2.sql
  - name: j1
    stage: join
    sql: models/j1.sql
    depends_on: [build/p/q1/d.tsv, build/p/q2/d.tsv]
  - name: j2
    stage: join
    sql: models/j2.sql
  - name: p1
    stage: publish
    sql: models/p1.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "a1".to_string(),
            Ok("CREATE TABLE ta1 AS SELECT 1;".to_string()),
        );
        raw.insert(
            "a2".to_string(),
            Ok("CREATE TABLE ta2 AS SELECT 1;".to_string()),
        );
        raw.insert(
            "j1".to_string(),
            Ok("CREATE TABLE tj1 AS SELECT * FROM ta1 JOIN ta2 ON true;".to_string()),
        );
        raw.insert(
            "j2".to_string(),
            Ok("CREATE TABLE tj2 AS SELECT * FROM tj1;".to_string()),
        );
        raw.insert(
            "p1".to_string(),
            Ok("CREATE TABLE tp1 AS SELECT * FROM tj2;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let mut state = FoldState::default_for(&full, &input);
        let resting = fold_graph(&full, &input, &state);
        assert!(resting.non_plumbing_step_count > AUTO_FOLD_STEP_THRESHOLD);
        assert!(!resting
            .bands
            .iter()
            .any(|b| b.stage == crate::stage::ResolvedStage::Shape));
        assert!(resting.graph.nodes.contains_key("asset.stable_ids.tj1"));
        assert!(resting.graph.nodes.contains_key("asset.stable_ids.tp1"));

        // Open Acquire, its group, and the cross-stage family -> Shape band appears ahead of Join.
        let acq_id = resting
            .bands
            .iter()
            .find(|b| b.stage == crate::stage::ResolvedStage::Acquire)
            .unwrap()
            .id
            .clone();
        state.toggle_stage(&acq_id);
        let after_acq = fold_graph(&full, &input, &state);
        let fam_group_id = after_acq
            .graph
            .nodes
            .values()
            .find(|n| n.kind == AssetKind::GroupTile && n.label == "g_fam")
            .unwrap()
            .id
            .clone();
        state.toggle_group(&fam_group_id);
        state.toggle_family("family.stable_ids.fetch_p+extract_p");

        let after_fam = fold_graph(&full, &input, &state);
        assert!(after_fam
            .bands
            .iter()
            .any(|b| b.stage == crate::stage::ResolvedStage::Shape));
        // Join and Publish must remain open rather than re-collapsing.
        assert!(after_fam.graph.nodes.contains_key("asset.stable_ids.tj1"));
        assert!(after_fam.graph.nodes.contains_key("asset.stable_ids.tj2"));
        assert!(after_fam.graph.nodes.contains_key("asset.stable_ids.tp1"));
        assert!(!after_fam.graph.nodes.values().any(|n| {
            n.kind == AssetKind::StageTile
                && matches!(
                    n.stage,
                    Some(crate::stage::ResolvedStage::Join | crate::stage::ResolvedStage::Publish)
                )
        }));
    }

    #[test]
    fn expand_all_leaves_zero_tiles_or_drawers_with_cross_stage_family_and_mixed_groups() {
        // Cross-stage family is the sole Shape producer AND its members carry
        // distinct authored groups (`g_fetch` vs `g_extract`), plus an ingest
        // plumbing drawer. Resting FoldedGraph has neither the Shape band nor
        // `g_fetch`/`g_extract` in `resting.bands`, yet expand_all must open them.
        let yaml = r"
name: expand_mix
steps:
  - name: load_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/load_orders.sql
  - name: silver_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: models/silver_orders.sql
  - name: fetch_p_q1
    stage: acquire
    group: g_fetch
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_p_q1
    stage: shape
    group: g_extract
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/p/q1, members: [d.tsv] }
  - name: fetch_p_q2
    stage: acquire
    group: g_fetch
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_p_q2
    stage: shape
    group: g_extract
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/p/q2, members: [d.tsv] }
  - name: j1
    stage: join
    sql: models/j1.sql
    depends_on: [build/p/q1/d.tsv, build/p/q2/d.tsv]
  - name: j2
    stage: join
    sql: models/j2.sql
  - name: m1
    stage: model
    sql: models/m1.sql
  - name: m2
    stage: model
    sql: models/m2.sql
  - name: p1
    stage: publish
    sql: models/p1.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT * FROM read_csv('data/orders.csv');".to_string()),
        );
        raw.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw.insert(
            "j1".to_string(),
            Ok("CREATE TABLE tj1 AS SELECT * FROM orders;".to_string()),
        );
        raw.insert(
            "j2".to_string(),
            Ok("CREATE TABLE tj2 AS SELECT * FROM tj1;".to_string()),
        );
        raw.insert(
            "m1".to_string(),
            Ok("CREATE TABLE tm1 AS SELECT * FROM tj2;".to_string()),
        );
        raw.insert(
            "m2".to_string(),
            Ok("CREATE TABLE tm2 AS SELECT * FROM tm1;".to_string()),
        );
        raw.insert(
            "p1".to_string(),
            Ok("CREATE TABLE tp1 AS SELECT * FROM tm2;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let resting_state = FoldState::default_for(&full, &input);
        let resting = fold_graph(&full, &input, &resting_state);
        assert!(resting.non_plumbing_step_count > AUTO_FOLD_STEP_THRESHOLD);

        let all_open_state = FoldState::expand_all(&resting);
        let expanded = fold_graph(&full, &input, &all_open_state);
        assert!(
            !expanded.graph.nodes.values().any(|n| matches!(
                n.kind,
                AssetKind::StageTile | AssetKind::GroupTile | AssetKind::Family
            )),
            "expand_all must leave zero collapsed tiles"
        );
        assert!(
            !expanded
                .graph
                .nodes
                .values()
                .any(|n| n.plumbing_drawer.is_some()),
            "expand_all must leave zero collapsed plumbing drawers"
        );
        assert!(expanded
            .graph
            .nodes
            .contains_key("asset.expand_mix.raw_orders"));
        assert!(expanded
            .graph
            .nodes
            .contains_key("file.expand_mix.build/p/q1"));
    }

    #[test]
    fn family_only_group_preserves_manifest_order_before_later_groups() {
        let yaml = r"
name: fam_order
steps:
  - name: fetch_z_q1
    stage: acquire
    group: z_family_first
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_z_q1
    stage: acquire
    group: z_family_first
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/z/q1, members: [p.tsv] }
  - name: fetch_z_q2
    stage: acquire
    group: z_family_first
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_z_q2
    stage: acquire
    group: z_family_first
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/z/q2, members: [p.tsv] }
  - name: fetch_a_later
    stage: acquire
    group: a_regular_second
    op: http_fetch@1
    with: { url: 'https://other.example/a.csv', out: build/a.csv }
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let full = build_graph(&manifest, &BTreeMap::new());
        let sql = BTreeMap::new();
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        let acq = folded
            .bands
            .iter()
            .find(|b| b.stage == crate::stage::ResolvedStage::Acquire)
            .expect("Acquire band");
        let group_names: Vec<&str> = acq.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(group_names, vec!["z_family_first", "a_regular_second"]);
    }

    #[test]
    fn small_protocol_opening_cross_stage_family_produces_zero_stage_tiles() {
        let yaml = r"
name: small_xstage
steps:
  - name: fetch_p_q1
    stage: acquire
    op: http_fetch@1
    with: { url: 'https://h.example/q1.zip', out: build/z/q1.zip }
  - name: extract_p_q1
    stage: shape
    op: archive_extract@1
    with: { archive: build/z/q1.zip, dest: build/p/q1, members: [p.tsv] }
  - name: fetch_p_q2
    stage: acquire
    op: http_fetch@1
    with: { url: 'https://h.example/q2.zip', out: build/z/q2.zip }
  - name: extract_p_q2
    stage: shape
    op: archive_extract@1
    with: { archive: build/z/q2.zip, dest: build/p/q2, members: [p.tsv] }
  - name: publish_out
    stage: publish
    sql: models/publish_out.sql
    depends_on: [build/p/q1/p.tsv, build/p/q2/p.tsv]
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "publish_out".to_string(),
            Ok("CREATE TABLE final_out AS SELECT * FROM read_csv('build/p/*/p.tsv');".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let mut state = FoldState::default_for(&full, &input);
        let resting = fold_graph(&full, &input, &state);
        assert!(resting.non_plumbing_step_count <= AUTO_FOLD_STEP_THRESHOLD);
        let fam_id = resting
            .graph
            .nodes
            .iter()
            .find(|(_, n)| n.kind == AssetKind::Family)
            .map(|(id, _)| id.clone())
            .expect("resting small protocol folds parameterised family");

        state.toggle_family(&fam_id);
        let opened = fold_graph(&full, &input, &state);
        assert!(
            !opened
                .graph
                .nodes
                .values()
                .any(|n| matches!(n.kind, AssetKind::StageTile | AssetKind::GroupTile)),
            "opening a cross-stage family in a <= 8-step Protocol must not create any StageTile or GroupTile: {:?}",
            opened.graph.nodes.keys().collect::<Vec<_>>()
        );
        assert!(
            opened
                .bands
                .iter()
                .any(|b| b.stage == crate::stage::ResolvedStage::Shape),
            "revealed Shape band from opened cross-stage family must be present and open"
        );
    }

    fn assert_graph_is_strictly_acyclic(graph: &AssetGraph) {
        let mut indeg: BTreeMap<&str, usize> =
            graph.nodes.keys().map(|id| (id.as_str(), 0)).collect();
        let mut succs: BTreeMap<&str, BTreeSet<&str>> = graph
            .nodes
            .keys()
            .map(|id| (id.as_str(), BTreeSet::new()))
            .collect();
        for edge in &graph.edges {
            assert_ne!(
                edge.from, edge.to,
                "folded graph must not contain self-loop on {}",
                edge.from
            );
            if succs
                .get_mut(edge.from.as_str())
                .expect("edge.from exists")
                .insert(edge.to.as_str())
            {
                *indeg.get_mut(edge.to.as_str()).expect("edge.to exists") += 1;
            }
        }
        let mut ready: Vec<&str> = indeg
            .iter()
            .filter_map(|(&id, &d)| (d == 0).then_some(id))
            .collect();
        let mut visited = 0usize;
        while let Some(u) = ready.pop() {
            visited += 1;
            for &v in &succs[u] {
                let d = indeg.get_mut(v).expect("v exists");
                *d -= 1;
                if *d == 0 {
                    ready.push(v);
                }
            }
        }
        assert_eq!(
            visited,
            graph.nodes.len(),
            "folded graph has a cycle: visited {visited}/{} nodes; edges={:?}",
            graph.nodes.len(),
            graph
                .edges
                .iter()
                .map(|e| (&e.from, &e.to))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn non_convex_group_around_ungrouped_node_splits_without_cycle() {
        let yaml = r"
name: nonconvex_grp
steps:
  - name: a1
    stage: shape
    group: grp_a
    sql: models/a1.sql
  - name: x_mid
    stage: shape
    sql: models/x_mid.sql
  - name: a2
    stage: shape
    group: grp_a
    sql: models/a2.sql
  - name: out_tbl
    stage: shape
    sql: models/out_tbl.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "a1".to_string(),
            Ok("CREATE TABLE ta1 AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "x_mid".to_string(),
            Ok("CREATE TABLE tx_mid AS SELECT * FROM ta1;".to_string()),
        );
        raw.insert(
            "a2".to_string(),
            Ok("CREATE TABLE ta2 AS SELECT * FROM tx_mid;".to_string()),
        );
        raw.insert(
            "out_tbl".to_string(),
            Ok("CREATE TABLE tout AS SELECT * FROM ta2;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        // Open the Shape stage while keeping every GroupBand collapsed.
        let mut state = FoldState::default();
        state
            .open_stages
            .insert("stage.nonconvex_grp.shape.0".to_string());
        let folded = fold_graph(&full, &input, &state);

        assert_graph_is_strictly_acyclic(&folded.graph);

        let shape_band = &folded.bands[0];
        let grp_ids: Vec<&str> = shape_band.groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(
            grp_ids,
            vec![
                "group.stage.nonconvex_grp.shape.0.grp_a",
                "group.stage.nonconvex_grp.shape.0.grp_a.1",
            ],
            "grp_a must split around x_mid with stable first id and suffixed second id"
        );

        let layout = crate::layout::layout(&folded.graph, &crate::layout::LayoutConfig::default());
        let out_id = "asset.nonconvex_grp.tout";
        let producer_id = "group.stage.nonconvex_grp.shape.0.grp_a.1";
        assert!(
            layout.positions[out_id].x > layout.positions[producer_id].x,
            "layout must place out strictly after its producer tile: out={:?}, producer={:?}",
            layout.positions[out_id],
            layout.positions[producer_id]
        );
    }

    #[test]
    fn interleaved_groups_split_into_strictly_acyclic_group_bands() {
        let yaml = r"
name: interleave_grp
steps:
  - name: a1
    stage: shape
    group: grp_a
    sql: models/a1.sql
  - name: b1
    stage: shape
    group: grp_b
    sql: models/b1.sql
  - name: a2
    stage: shape
    group: grp_a
    sql: models/a2.sql
  - name: b2
    stage: shape
    group: grp_b
    sql: models/b2.sql
  - name: out_tbl
    stage: shape
    sql: models/out_tbl.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "a1".to_string(),
            Ok("CREATE TABLE ta1 AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "b1".to_string(),
            Ok("CREATE TABLE tb1 AS SELECT * FROM ta1;".to_string()),
        );
        raw.insert(
            "a2".to_string(),
            Ok("CREATE TABLE ta2 AS SELECT * FROM tb1;".to_string()),
        );
        raw.insert(
            "b2".to_string(),
            Ok("CREATE TABLE tb2 AS SELECT * FROM ta2;".to_string()),
        );
        raw.insert(
            "out_tbl".to_string(),
            Ok("CREATE TABLE tout AS SELECT * FROM tb2;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let mut state = FoldState::default();
        state
            .open_stages
            .insert("stage.interleave_grp.shape.0".to_string());
        let folded = fold_graph(&full, &input, &state);

        assert_graph_is_strictly_acyclic(&folded.graph);

        let shape_band = &folded.bands[0];
        let grp_ids: Vec<&str> = shape_band.groups.iter().map(|g| g.id.as_str()).collect();
        assert_eq!(
            grp_ids,
            vec![
                "group.stage.interleave_grp.shape.0.grp_a",
                "group.stage.interleave_grp.shape.0.grp_b",
                "group.stage.interleave_grp.shape.0.grp_a.1",
                "group.stage.interleave_grp.shape.0.grp_b.1",
            ]
        );

        let layout = crate::layout::layout(&folded.graph, &crate::layout::LayoutConfig::default());
        let out_id = "asset.interleave_grp.tout";
        let producer_id = "group.stage.interleave_grp.shape.0.grp_b.1";
        assert!(
            layout.positions[out_id].x > layout.positions[producer_id].x,
            "layout must place out on a strictly later rank than its producer tile: out={:?}, producer={:?}",
            layout.positions[out_id],
            layout.positions[producer_id]
        );

        // Verify expand_all opens every split group id cleanly.
        let all_open = fold_graph(&full, &input, &FoldState::expand_all(&folded));
        assert!(
            !all_open
                .graph
                .nodes
                .values()
                .any(|n| matches!(n.kind, AssetKind::StageTile | AssetKind::GroupTile)),
            "expand_all opens all split GroupBands"
        );
    }

    #[test]
    fn opening_pre_join_drawer_above_auto_fold_threshold_reveals_clean_table_directly() {
        let mut yaml = String::from("name: large_pre_join\nsteps:\n");
        let mut raw = BTreeMap::new();
        for i in 0..9 {
            let name = format!("shape_{i}");
            yaml.push_str(&format!(
                "  - name: {name}\n    stage: shape\n    sql: sql/{name}.sql\n"
            ));
            raw.insert(
                name.clone(),
                Ok(format!("CREATE TABLE {name}_tbl AS SELECT {i} AS id;")),
            );
        }
        yaml.push_str(concat!(
            "  - name: clean_orders_key\n",
            "    stage: join\n",
            "    group: join/joined_orders\n",
            "    tags: [plumbing, pre-join]\n",
            "    sql: sql/clean_orders_key.sql\n",
            "  - name: joined_orders\n",
            "    stage: join\n",
            "    sql: sql/joined_orders.sql\n",
        ));
        raw.insert(
            "clean_orders_key".to_string(),
            Ok(
                "-- brightfield-clean-keys: joined_orders\nCREATE TABLE orders_clean AS SELECT * FROM shape_0_tbl;"
                    .to_string(),
            ),
        );
        raw.insert(
            "joined_orders".to_string(),
            Ok(
                "CREATE TABLE joined_orders AS SELECT * FROM orders_clean JOIN shape_1_tbl USING (id);"
                    .to_string(),
            ),
        );

        let manifest = parse_manifest_str(&yaml).unwrap();
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };

        let mut state = FoldState::default_for(&full, &input);
        let anchor = "asset.large_pre_join.joined_orders".to_string();
        let clean_tbl = "asset.large_pre_join.orders_clean".to_string();

        let resting = fold_graph(&full, &input, &state);
        assert!(
            resting
                .graph
                .nodes
                .get(&anchor)
                .and_then(|n| n.plumbing_drawer.as_ref())
                .is_some(),
            "joined_orders must carry a collapsed pre-join drawer at rest"
        );
        assert!(
            !resting.graph.nodes.contains_key(&clean_tbl),
            "clean table must be hidden while pre-join drawer is closed"
        );

        assert!(state.toggle_drawer(&anchor));
        let opened = fold_graph(&full, &input, &state);
        assert!(
            opened.graph.nodes.contains_key(&clean_tbl),
            "opening pre-join drawer above the auto-fold threshold must reveal orders_clean directly, not behind a collapsed join/ GroupTile"
        );
        assert!(
            !opened
                .graph
                .nodes
                .values()
                .any(|n| n.kind == AssetKind::GroupTile && n.label.contains("join/")),
            "pre-join drawer step must not create a join/ GroupTile when opened"
        );
    }

    #[test]
    fn pre_join_drawer_on_multi_statement_and_cte_join_stays_acyclic() {
        // Case 1: two-statement join (`CREATE TEMP TABLE m ...; CREATE TABLE joined ...`).
        let multi_yaml = r"
name: multi_stmt_join
steps:
  - name: orders_src
    stage: acquire
    sql: sql/orders_src.sql
  - name: customers_src
    stage: acquire
    sql: sql/customers_src.sql
  - name: clean_orders
    stage: join
    group: join/joined
    tags: [plumbing, pre-join]
    sql: sql/clean_orders.sql
  - name: joined
    stage: join
    sql: sql/joined.sql
";
        let manifest = parse_manifest_str(multi_yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "orders_src".to_string(),
            Ok("CREATE TABLE orders AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "customers_src".to_string(),
            Ok("CREATE TABLE customers AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "clean_orders".to_string(),
            Ok(
                "-- brightfield-clean-keys: joined\nCREATE TABLE orders_clean AS SELECT id FROM orders;"
                    .to_string(),
            ),
        );
        raw.insert(
            "joined".to_string(),
            Ok(
                "CREATE TEMP TABLE mid AS SELECT o.id FROM orders_clean o JOIN customers c USING (id);\nCREATE TABLE joined AS SELECT * FROM mid;"
                    .to_string(),
            ),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        assert_graph_is_strictly_acyclic(&folded.graph);
        let layout = crate::layout::layout(&folded.graph, &crate::layout::LayoutConfig::default());
        let orders_pos = &layout.positions["asset.multi_stmt_join.orders"];
        let joined_pos = &layout.positions["asset.multi_stmt_join.joined"];
        assert!(
            joined_pos.x > orders_pos.x,
            "multi-statement join output must sit strictly after its input: orders={orders_pos:?}, joined={joined_pos:?}"
        );

        // Case 2: single-statement CTE join with CTEs expanded and pre-join drawer closed.
        let cte_yaml = r"
name: cte_join
steps:
  - name: orders_src
    stage: acquire
    sql: sql/orders_src.sql
  - name: customers_src
    stage: acquire
    sql: sql/customers_src.sql
  - name: clean_orders
    stage: join
    group: join/joined
    tags: [plumbing, pre-join]
    sql: sql/clean_orders.sql
  - name: joined
    stage: join
    sql: sql/joined.sql
";
        let manifest_cte = parse_manifest_str(cte_yaml).unwrap();
        let mut raw_cte = BTreeMap::new();
        raw_cte.insert(
            "orders_src".to_string(),
            Ok("CREATE TABLE orders AS SELECT 1 AS id;".to_string()),
        );
        raw_cte.insert(
            "customers_src".to_string(),
            Ok("CREATE TABLE customers AS SELECT 1 AS id;".to_string()),
        );
        raw_cte.insert(
            "clean_orders".to_string(),
            Ok(
                "-- brightfield-clean-keys: joined\nCREATE TABLE orders_clean AS SELECT id FROM orders;"
                    .to_string(),
            ),
        );
        raw_cte.insert(
            "joined".to_string(),
            Ok(
                "CREATE TABLE joined AS WITH base AS (SELECT o.id FROM orders_clean o JOIN customers c USING (id)) SELECT * FROM base;"
                    .to_string(),
            ),
        );
        let full_cte = build_graph(&manifest_cte, &raw_cte);
        let sql_cte = crate::cte::manifest_sql(&raw_cte);
        let input_cte = crate::stage::ClassificationInput {
            sql_sources: &sql_cte,
            source_steps: &source_steps,
        };
        let mut state_cte = FoldState::default_for(&full_cte, &input_cte);
        state_cte.cte_expanded.insert("joined".to_string());
        let folded_cte = fold_graph(&full_cte, &input_cte, &state_cte);
        assert_graph_is_strictly_acyclic(&folded_cte.graph);
        let layout_cte =
            crate::layout::layout(&folded_cte.graph, &crate::layout::LayoutConfig::default());
        let orders_cte_pos = &layout_cte.positions["asset.cte_join.orders"];
        let joined_cte_pos = &layout_cte.positions["asset.cte_join.joined"];
        assert!(
            joined_cte_pos.x > orders_cte_pos.x,
            "CTE-expanded join with closed drawer must place joined strictly after orders: orders={orders_cte_pos:?}, joined={joined_cte_pos:?}"
        );
    }

    #[test]
    fn publish_gate_after_intermediate_step_does_not_create_cycle() {
        let yaml = r"
name: gate_after_mid
steps:
  - name: prep
    sql: sql/prep.sql
  - name: export_ds
    op: parquet_export@1
    with:
      input: prep
      dest: build/ds.parquet
  - name: score
    op: uv@1
    with:
      script: score.py
      sha256: '0000000000000000000000000000000000000000000000000000000000000000'
      reads: [build/ds.parquet]
      produces: [build/scores.parquet]
  - name: describe
    op: datapackage_describe@1
    with:
      parquet: build/scores.parquet
      overrides: overrides.yaml
      out: build/datapackage.json
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "prep".to_string(),
            Ok("CREATE TABLE prep AS SELECT 1 AS id;".to_string()),
        );
        let mut full = build_graph(&manifest, &raw);
        // Simulate a graph where the upstream export is marked AssetKind::Dataset
        // while a visible intermediate (`build/scores.parquet`) sits between it
        // and `datapackage_describe`.
        let ds_id = "file.gate_after_mid.build/ds.parquet".to_string();
        let scores_id = "file.gate_after_mid.build/scores.parquet".to_string();
        let desc_id = "file.gate_after_mid.build/datapackage.json".to_string();
        if let Some(n) = full.nodes.get_mut(&ds_id) {
            n.kind = AssetKind::Dataset;
        }
        assert!(full.nodes.contains_key(&scores_id));
        assert!(full.nodes.contains_key(&desc_id));

        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        assert_graph_is_strictly_acyclic(&folded.graph);
        assert!(
            folded.graph.nodes.contains_key(&desc_id),
            "descriptor downstream of visible intermediate must not fold back into upstream Dataset"
        );
        let layout = crate::layout::layout(&folded.graph, &crate::layout::LayoutConfig::default());
        assert!(
            layout.positions[&ds_id].x < layout.positions[&scores_id].x
                && layout.positions[&scores_id].x < layout.positions[&desc_id].x,
            "layout must keep strict left-to-right order: ds={:?}, scores={:?}, desc={:?}",
            layout.positions[&ds_id],
            layout.positions[&scores_id],
            layout.positions[&desc_id],
        );
    }

    #[test]
    fn ingest_drawer_prunes_upstream_intermediates_when_downstream_is_shared_outside() {
        // Case 1: outside step reads `orders__failed`; `raw_orders` stays
        // visible so Layer 2 does not fabricate a false `orders -> orders__failed` edge.
        let failed_yaml = r"
name: shared_quarantine
steps:
  - name: load_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/load_orders.sql
  - name: silver_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/silver_orders.sql
  - name: failed_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/failed_orders.sql
  - name: audit_quarantine
    stage: shape
    sql: sql/audit_quarantine.sql
";
        let manifest = parse_manifest_str(failed_yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT * FROM read_csv('orders.csv');".to_string()),
        );
        raw.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw.insert(
            "failed_orders".to_string(),
            Ok("CREATE TABLE orders__failed AS SELECT * FROM raw_orders WHERE false;".to_string()),
        );
        raw.insert(
            "audit_quarantine".to_string(),
            Ok("CREATE TABLE quarantine_report AS SELECT * FROM orders__failed;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        assert_graph_is_strictly_acyclic(&folded.graph);
        let orders_id = "asset.shared_quarantine.orders".to_string();
        let failed_id = "asset.shared_quarantine.orders__failed".to_string();
        let raw_id = "asset.shared_quarantine.raw_orders".to_string();
        assert!(
            folded.graph.nodes.contains_key(&raw_id),
            "raw_orders must stay visible when orders__failed is shared outside"
        );
        assert!(
            !folded
                .graph
                .edges
                .iter()
                .any(|e| e.from == orders_id && e.to == failed_id),
            "folded graph must not fabricate a false orders -> orders__failed edge: {:?}",
            folded.graph.edges
        );

        // Case 2: tagged `ingest/x` chain `raw_x -> typed_x -> x` with an
        // outside reader of `typed_x`; `raw_x` must stay visible so no
        // `x <-> typed_x` cycle forms.
        let chain_yaml = r"
name: shared_typed
steps:
  - name: load_x
    stage: acquire
    group: ingest/x
    tags: [plumbing]
    sql: sql/load_x.sql
  - name: type_x
    stage: acquire
    group: ingest/x
    tags: [plumbing]
    sql: sql/type_x.sql
  - name: clean_x
    stage: acquire
    group: ingest/x
    tags: [plumbing]
    sql: sql/clean_x.sql
  - name: audit_typed
    stage: shape
    sql: sql/audit_typed.sql
";
        let manifest2 = parse_manifest_str(chain_yaml).unwrap();
        let mut raw2 = BTreeMap::new();
        raw2.insert(
            "load_x".to_string(),
            Ok("CREATE TABLE raw_x AS SELECT 1 AS id;".to_string()),
        );
        raw2.insert(
            "type_x".to_string(),
            Ok("CREATE TABLE typed_x AS SELECT * FROM raw_x;".to_string()),
        );
        raw2.insert(
            "clean_x".to_string(),
            Ok("CREATE TABLE x AS SELECT * FROM typed_x;".to_string()),
        );
        raw2.insert(
            "audit_typed".to_string(),
            Ok("CREATE TABLE typed_audit AS SELECT * FROM typed_x;".to_string()),
        );
        let full2 = build_graph(&manifest2, &raw2);
        let sql2 = crate::cte::manifest_sql(&raw2);
        let input2 = crate::stage::ClassificationInput {
            sql_sources: &sql2,
            source_steps: &source_steps,
        };
        let state2 = FoldState::default_for(&full2, &input2);
        let folded2 = fold_graph(&full2, &input2, &state2);
        assert_graph_is_strictly_acyclic(&folded2.graph);
        assert!(
            folded2.graph.nodes.contains_key("asset.shared_typed.raw_x"),
            "raw_x must stay visible when typed_x is shared outside"
        );
    }

    #[test]
    fn ingest_drawer_keeps_quarantine_visible_when_built_from_node_downstream_of_anchor() {
        let yaml = r"
name: downstream_quarantine
steps:
  - name: load_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/load_orders.sql
  - name: silver_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/silver_orders.sql
  - name: find_bad
    stage: shape
    sql: sql/find_bad.sql
  - name: failed_orders
    stage: acquire
    group: ingest/orders
    tags: [plumbing]
    sql: sql/failed_orders.sql
";
        let manifest = parse_manifest_str(yaml).unwrap();
        let mut raw = BTreeMap::new();
        raw.insert(
            "load_orders".to_string(),
            Ok("CREATE TABLE raw_orders AS SELECT 1 AS id;".to_string()),
        );
        raw.insert(
            "silver_orders".to_string(),
            Ok("CREATE TABLE orders AS SELECT * FROM raw_orders;".to_string()),
        );
        raw.insert(
            "find_bad".to_string(),
            Ok("CREATE TABLE bad_ids AS SELECT * FROM orders WHERE false;".to_string()),
        );
        raw.insert(
            "failed_orders".to_string(),
            Ok("CREATE TABLE orders__failed AS SELECT * FROM bad_ids;".to_string()),
        );
        let full = build_graph(&manifest, &raw);
        let sql = crate::cte::manifest_sql(&raw);
        let source_steps = BTreeSet::new();
        let input = crate::stage::ClassificationInput {
            sql_sources: &sql,
            source_steps: &source_steps,
        };
        let state = FoldState::default_for(&full, &input);
        let folded = fold_graph(&full, &input, &state);
        assert_graph_is_strictly_acyclic(&folded.graph);
        let orders_id = "asset.downstream_quarantine.orders".to_string();
        let bad_ids = "asset.downstream_quarantine.bad_ids".to_string();
        let failed_id = "asset.downstream_quarantine.orders__failed".to_string();
        assert!(
            folded.graph.nodes.contains_key(&failed_id),
            "orders__failed built from a node downstream of orders must stay visible"
        );
        assert!(
            !folded
                .graph
                .edges
                .iter()
                .any(|e| e.from == bad_ids && e.to == orders_id),
            "folding must not create a bad_ids -> orders cycle: {:?}",
            folded.graph.edges
        );
    }
}
