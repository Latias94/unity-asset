use crate::{ObjectId, ObjectView, PPtr, Result, UnityValue, YamlRef};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fmt::{Debug, Write},
};

type Edges<K, E> = BTreeMap<K, Vec<(K, E)>>;
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TraversalLimits {
    pub max_depth: Option<usize>,
    pub max_nodes: Option<usize>,
    pub max_edges: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TraversalLimit {
    Depth(usize),
    Nodes(usize),
    Edges(usize),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraversalResult<K> {
    pub nodes: BTreeSet<K>,
    pub truncated: bool,
    /// The first limit that prevented further traversal, if any.
    pub limit: Option<TraversalLimit>,
    pub edges_examined: usize,
}
#[derive(Debug, Clone)]
pub struct ReferenceGraph<K, E> {
    out: Edges<K, E>,
    incoming: Edges<K, E>,
}
impl<K, E> Default for ReferenceGraph<K, E> {
    fn default() -> Self {
        Self {
            out: BTreeMap::new(),
            incoming: BTreeMap::new(),
        }
    }
}
impl<K: Ord + Clone, E: Clone> ReferenceGraph<K, E> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn nodes(&self) -> impl ExactSizeIterator<Item = &K> {
        self.out.keys()
    }
    pub fn add_node(&mut self, k: K) {
        self.out.entry(k.clone()).or_default();
        self.incoming.entry(k).or_default();
    }
    pub fn add_edge(&mut self, a: K, b: K, edge: E) {
        self.add_node(a.clone());
        self.add_node(b.clone());
        self.out
            .get_mut(&a)
            .unwrap()
            .push((b.clone(), edge.clone()));
        self.incoming.get_mut(&b).unwrap().push((a, edge));
    }
    pub fn outgoing(&self, k: &K) -> &[(K, E)] {
        self.out.get(k).map_or(&[], Vec::as_slice)
    }
    pub fn incoming(&self, k: &K) -> &[(K, E)] {
        self.incoming.get(k).map_or(&[], Vec::as_slice)
    }
    pub fn roots(&self) -> Vec<K> {
        self.nodes()
            .filter(|k| self.incoming(k).is_empty())
            .cloned()
            .collect()
    }
    pub fn leaves(&self) -> Vec<K> {
        self.nodes()
            .filter(|k| self.outgoing(k).is_empty())
            .cloned()
            .collect()
    }
    fn reachable(edges: &Edges<K, E>, start: &K, seen: &mut BTreeSet<K>) -> BTreeSet<K> {
        let mut stack = vec![start];
        let mut result = BTreeSet::new();
        while let Some(k) = stack.pop() {
            if let Some(adj) = edges.get(k)
                && seen.insert(k.clone())
            {
                result.insert(k.clone());
                stack.extend(adj.iter().map(|(n, _)| n));
            }
        }
        result
    }
    /// Includes the start vertex when present.
    pub fn closure(&self, start: &K) -> BTreeSet<K> {
        Self::reachable(&self.out, start, &mut BTreeSet::new())
    }
    pub fn reverse_closure(&self, start: &K) -> BTreeSet<K> {
        Self::reachable(&self.incoming, start, &mut BTreeSet::new())
    }
    /// Breadth-first traversal. The start is at depth zero and counts toward
    /// the node limit. Every inspected edge counts, even when its target was seen.
    pub fn closure_with_limits(&self, start: &K, limits: TraversalLimits) -> TraversalResult<K> {
        Self::reachable_with_limits(&self.out, start, limits)
    }
    pub fn reverse_closure_with_limits(
        &self,
        start: &K,
        limits: TraversalLimits,
    ) -> TraversalResult<K> {
        Self::reachable_with_limits(&self.incoming, start, limits)
    }
    fn reachable_with_limits(
        edges: &Edges<K, E>,
        start: &K,
        limits: TraversalLimits,
    ) -> TraversalResult<K> {
        let mut nodes = BTreeSet::new();
        let mut edges_examined = 0;
        let limit = 'search: {
            if !edges.contains_key(start) {
                break 'search None;
            }
            if limits.max_nodes == Some(0) {
                break 'search Some(TraversalLimit::Nodes(0));
            }
            nodes.insert(start.clone());
            let mut queue = VecDeque::from([(start, 0)]);
            while let Some((node, depth)) = queue.pop_front() {
                for (neighbor, _) in &edges[node] {
                    if let Some(max) = limits.max_edges
                        && edges_examined == max
                    {
                        break 'search Some(TraversalLimit::Edges(max));
                    }
                    edges_examined += 1;
                    if nodes.contains(neighbor) {
                        continue;
                    }
                    if let Some(max) = limits.max_depth
                        && depth == max
                    {
                        break 'search Some(TraversalLimit::Depth(max));
                    }
                    if let Some(max) = limits.max_nodes
                        && nodes.len() == max
                    {
                        break 'search Some(TraversalLimit::Nodes(max));
                    }
                    nodes.insert(neighbor.clone());
                    queue.push_back((neighbor, depth + 1));
                }
            }
            None
        };
        TraversalResult {
            nodes,
            truncated: limit.is_some(),
            limit,
            edges_examined,
        }
    }
    /// Cyclic strongly connected components, including self-loops. Iterative Kosaraju
    /// avoids exhausting the thread stack on large scene hierarchies.
    pub fn cycles(&self) -> Vec<Vec<K>> {
        let mut seen = BTreeSet::new();
        let mut order = Vec::new();
        for k in self.nodes() {
            let mut stack = vec![(k, false)];
            while let Some((v, done)) = stack.pop() {
                if done {
                    order.push(v)
                } else if seen.insert(v) {
                    stack.push((v, true));
                    stack.extend(self.outgoing(v).iter().map(|(n, _)| (n, false)));
                }
            }
        }
        let mut assigned = BTreeSet::new();
        let mut cycles = vec![];
        for k in order.into_iter().rev() {
            if assigned.contains(k) {
                continue;
            }
            let group = Self::reachable(&self.incoming, k, &mut assigned);
            if group.len() > 1 || self.outgoing(k).iter().any(|(n, _)| n == k) {
                cycles.push(group.into_iter().collect());
            }
        }
        cycles
    }
    pub fn to_dot(&self) -> String
    where
        K: Debug,
        E: Debug,
    {
        let mut dot = String::from("digraph references {\n");
        for (k, edges) in &self.out {
            let label = format!("{k:?}");
            writeln!(dot, "  {label:?};").unwrap();
            for (target, edge) in edges {
                writeln!(
                    dot,
                    "  {label:?} -> {:?} [label={:?}];",
                    format!("{target:?}"),
                    format!("{edge:?}")
                )
                .unwrap();
            }
        }
        dot.push_str("}\n");
        dot
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reference {
    Binary(PPtr),
    Yaml(YamlRef),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Resolved(ObjectId),
    Null,
    /// No eligible external file is loaded.
    Unloaded,
    /// A loaded file does not contain the referenced object.
    Missing,
    Ambiguous,
    Invalid,
}
impl Resolution {
    pub fn target(self) -> Option<ObjectId> {
        match self {
            Self::Resolved(id) => Some(id),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReferenceIssue {
    pub from: ObjectId,
    pub reference: Reference,
    pub resolution: Resolution,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReferenceCounts {
    pub resolved: usize,
    pub null: usize,
    pub unloaded: usize,
    pub missing: usize,
    pub ambiguous: usize,
    pub invalid: usize,
}
#[derive(Debug, Default, Clone)]
pub struct ReferenceReport {
    pub graph: ObjectGraph,
    pub issues: Vec<ReferenceIssue>,
    pub counts: ReferenceCounts,
}
pub type ObjectGraph = ReferenceGraph<ObjectId, Reference>;
impl ObjectGraph {
    pub fn project(view: &dyn ObjectView) -> Result<Self> {
        Ok(ReferenceReport::build(view, false, false)?.graph)
    }
    pub fn binary(view: &dyn ObjectView) -> Result<Self> {
        Ok(ReferenceReport::build(view, true, false)?.graph)
    }
}
impl ReferenceReport {
    pub fn project(view: &dyn ObjectView) -> Result<Self> {
        Self::build(view, false, true)
    }
    /// Count references originating in binary objects; graph edges remain binary-only.
    pub fn binary(view: &dyn ObjectView) -> Result<Self> {
        Self::build(view, true, true)
    }
    fn record(
        &mut self,
        from: ObjectId,
        reference: Reference,
        resolution: Resolution,
        binary_only: bool,
        diagnostics: bool,
    ) {
        if let Resolution::Resolved(target) = resolution
            && (!binary_only || matches!(target, ObjectId::Binary { .. }))
        {
            self.graph.add_edge(from, target, reference);
        }
        if diagnostics {
            let count = match resolution {
                Resolution::Resolved(_) => &mut self.counts.resolved,
                Resolution::Null => &mut self.counts.null,
                Resolution::Unloaded => &mut self.counts.unloaded,
                Resolution::Missing => &mut self.counts.missing,
                Resolution::Ambiguous => &mut self.counts.ambiguous,
                Resolution::Invalid => &mut self.counts.invalid,
            };
            *count += 1;
            if !matches!(resolution, Resolution::Resolved(_) | Resolution::Null) {
                self.issues.push(ReferenceIssue {
                    from,
                    reference,
                    resolution,
                });
            }
        }
    }
    fn build(view: &dyn ObjectView, binary_only: bool, diagnostics: bool) -> Result<Self> {
        let mut report = Self::default();
        for src in view.environment().sources() {
            if !binary_only && src.kind == crate::FileKind::Yaml {
                for e in src.document()?.entries() {
                    report.graph.add_node(ObjectId::Yaml {
                        source: src.id,
                        anchor: e.anchor,
                    });
                }
            }
            for (file_index, f) in src.serialized_files() {
                for o in f.objects() {
                    report.graph.add_node(ObjectId::Binary {
                        source: src.id,
                        file_index,
                        path_id: o.path_id,
                    });
                }
            }
        }
        for id in report.graph.nodes().copied().collect::<Vec<_>>() {
            if let ObjectId::Binary {
                source,
                file_index,
                path_id,
            } = id
            {
                let projected;
                let pointers = match view.scanned_pptrs(id)? {
                    Some(pointers) => pointers,
                    None => {
                        let env = view.environment();
                        let file = env.source(source)?.serialized_file(file_index)?;
                        let handle = file
                            .object(path_id)
                            .ok_or_else(|| crate::Error::not_found("object"))?;
                        let schema = handle.schema(env.options())?;
                        projected = schema.tree.scan_pptrs_value_with_options(
                            view.get_object(id)?,
                            crate::binary::typetree::DecodeOptions {
                                ref_types: Some(file.ref_lookup()),
                                ..Default::default()
                            },
                        )?;
                        &projected
                    }
                };
                for &p in pointers {
                    let resolution = if diagnostics {
                        view.resolve_pptr_detailed(id, p)?
                    } else {
                        view.resolve_pptr(id, p)?
                            .map_or(Resolution::Null, Resolution::Resolved)
                    };
                    report.record(
                        id,
                        Reference::Binary(p),
                        resolution,
                        binary_only,
                        diagnostics,
                    );
                }
                continue;
            }
            let class = view.get_object(id)?;
            let mut values: Vec<_> = class.properties().values().collect();
            while let Some(v) = values.pop() {
                if let Some(r) = YamlRef::from_unity_value(v) {
                    let resolution = if diagnostics {
                        view.resolve_yaml_ref_detailed(id.source(), r)?
                    } else {
                        view.resolve_yaml_ref(id.source(), r)?
                            .map_or(Resolution::Null, Resolution::Resolved)
                    };
                    report.record(id, Reference::Yaml(r), resolution, binary_only, diagnostics);
                } else {
                    match v {
                        UnityValue::Array(a) => values.extend(a),
                        UnityValue::Object(m) => values.extend(m.values()),
                        _ => {}
                    }
                }
            }
        }
        Ok(report)
    }
}
