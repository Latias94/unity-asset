use super::{
    inspect::unique,
    registry::{Resolver, environment},
};
use crate::cli::{Graph, GraphFormat};
use anyhow::{Result, ensure};
use serde_json::json;
use std::fs;
use unity_asset::{ObjectGraph, ObjectView};

pub fn run(args: Graph, binary: bool, resolver: Resolver) -> Result<()> {
    let env = environment(args.input.path(), resolver)?;
    let view = env.snapshot();
    let mut graph = if binary {
        ObjectGraph::binary(&view)?
    } else {
        env.build_graph()?
    };
    if let Some(n) = args.path_id {
        let root = unique(&env, n)?;
        let mut sub = ObjectGraph::new();
        let reachable = graph.closure(&root);
        ensure!(!reachable.is_empty(), "object absent from graph");
        for id in reachable {
            sub.add_node(id);
            for &(target, edge) in graph.outgoing(&id) {
                sub.add_edge(id, target, edge)
            }
        }
        graph = sub;
    }
    let text = match args.format {
        GraphFormat::Dot => graph.to_dot(),
        GraphFormat::Summary => {
            let edges: usize = graph.nodes().map(|n| graph.outgoing(n).len()).sum();
            let mut text = format!(
                "nodes={} edges={edges} roots={} leaves={} cycles={}\n",
                graph.nodes().len(),
                graph.roots().len(),
                graph.leaves().len(),
                graph.cycles().len()
            );
            for &id in graph.nodes() {
                if binary {
                    for p in view.scanned_pptrs(id)?.unwrap_or_default() {
                        text.push_str(&format!("{id:?} -> {p:?}\n"))
                    }
                } else {
                    for (to, _) in graph.outgoing(&id) {
                        text.push_str(&format!("{id:?} -> {to:?}\n"))
                    }
                }
            }
            text
        }
        GraphFormat::Json => {
            let mut nodes = vec![];
            let mut edges = vec![];
            for &id in graph.nodes() {
                let mut node = json!({"id":id,"key":env.locator(id)?.to_string()});
                if binary {
                    node["pointers"] = json!(view.scanned_pptrs(id)?)
                }
                nodes.push(node);
                for (target, reference) in graph.outgoing(&id) {
                    edges.push(json!({"from":id,"to":target,"reference":format!("{reference:?}")}))
                }
            }
            json!({"nodes":nodes,"edges":edges,"cycles":graph.cycles()}).to_string()
        }
    };
    if let Some(path) = args.output {
        fs::write(path, text)?
    } else {
        println!("{text}")
    }
    Ok(())
}
