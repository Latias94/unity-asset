use crate::{ObjectId, ObjectView, PPtr, Result, UnityValue, YamlRef};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{Debug, Write},
};

type Edges<K, E> = BTreeMap<K, Vec<(K, E)>>;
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reference {
    Binary(PPtr),
    Yaml(YamlRef),
}
pub type ObjectGraph = ReferenceGraph<ObjectId, Reference>;
impl ObjectGraph {
    pub fn project(view: &dyn ObjectView) -> Result<Self> {
        Self::build(view, false)
    }
    pub fn binary(view: &dyn ObjectView) -> Result<Self> {
        Self::build(view, true)
    }
    fn build(view: &dyn ObjectView, binary_only: bool) -> Result<Self> {
        let mut graph = Self::new();
        for src in view.environment().sources() {
            if !binary_only && src.kind == crate::FileKind::Yaml {
                for e in src.document()?.entries() {
                    graph.add_node(ObjectId::Yaml {
                        source: src.id,
                        anchor: e.anchor,
                    });
                }
            }
            for (file_index, f) in src.serialized_files() {
                for o in f.objects() {
                    graph.add_node(ObjectId::Binary {
                        source: src.id,
                        file_index,
                        path_id: o.path_id,
                    });
                }
            }
        }
        for id in graph.nodes().copied().collect::<Vec<_>>() {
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
                    if let Some(target) = view
                        .resolve_pptr(id, p)?
                        .filter(|t| !binary_only || matches!(t, ObjectId::Binary { .. }))
                    {
                        graph.add_edge(id, target, Reference::Binary(p));
                    }
                }
                continue;
            }
            let class = view.get_object(id)?;
            let mut values: Vec<_> = class.properties().values().collect();
            while let Some(v) = values.pop() {
                if let Some(r) = YamlRef::from_unity_value(v) {
                    if let Some(t) = view.resolve_yaml_ref(id.source(), r)? {
                        graph.add_edge(id, t, Reference::Yaml(r))
                    }
                } else {
                    match v {
                        UnityValue::Array(a) => values.extend(a),
                        UnityValue::Object(m) => values.extend(m.values()),
                        _ => {}
                    }
                }
            }
        }
        Ok(graph)
    }
}
