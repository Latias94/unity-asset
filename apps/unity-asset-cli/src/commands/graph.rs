use super::{
    inspect::unique,
    registry::{Resolver, environment},
    write_json_stdout, write_stdout,
};
use crate::cli::{Graph, GraphFormat};
use anyhow::{Result, ensure};
use serde_json::json;
use std::fmt::Write;
use unity_asset::{ObjectGraph, ObjectView, ReferenceReport, TraversalLimits, atomic_write};

pub fn run(args: Graph, binary: bool, resolver: Resolver) -> Result<()> {
    let env = environment(args.input.path(), resolver)?;
    let view = env.snapshot();
    let (mut graph, diagnostics) = if args.diagnostics {
        let report = if binary {
            ReferenceReport::binary(&view)?
        } else {
            ReferenceReport::project(&view)?
        };
        (report.graph, Some((report.counts, report.issues)))
    } else if binary {
        (ObjectGraph::binary(&view)?, None)
    } else {
        (env.build_graph()?, None)
    };
    let mut traversal = None;
    if let Some(n) = args.path_id {
        let root = unique(&env, n)?;
        ensure!(
            graph.nodes().any(|id| *id == root),
            "object absent from graph"
        );
        let mut sub = ObjectGraph::new();
        let reachable = graph.closure_with_limits(
            &root,
            TraversalLimits {
                max_depth: args.max_depth,
                max_nodes: args.max_nodes,
                ..Default::default()
            },
        );
        if args.max_depth.is_some() || args.max_nodes.is_some() {
            traversal = Some((
                reachable.truncated,
                reachable.limit,
                reachable.edges_examined,
            ));
        }
        for &id in &reachable.nodes {
            sub.add_node(id);
            for &(target, edge) in graph.outgoing(&id) {
                if reachable.nodes.contains(&target) {
                    sub.add_edge(id, target, edge);
                }
            }
        }
        graph = sub;
    }
    let mut text = match args.format {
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
            let mut document = json!({"nodes":nodes,"edges":edges,"cycles":graph.cycles()});
            if let Some((truncated, limit, edges_examined)) = traversal {
                document["traversal"] =
                    json!({"truncated":truncated,"limit":limit,"edges_examined":edges_examined});
            }
            if let Some((counts, issues)) = diagnostics {
                document["diagnostics"] = json!({"counts":counts,"issues":issues});
            }
            return match args.output {
                Some(path) => Ok(atomic_write(&path, &serde_json::to_vec(&document)?)?),
                None => write_json_stdout(&document),
            };
        }
    };
    let prefix = if matches!(args.format, GraphFormat::Dot) {
        "// "
    } else {
        ""
    };
    if let Some((truncated, limit, edges_examined)) = traversal {
        writeln!(
            text,
            "{prefix}truncated={truncated} limit={limit:?} edges_examined={edges_examined}"
        )?;
    }
    if let Some((counts, issues)) = diagnostics {
        writeln!(text, "{prefix}input references: {counts:?}")?;
        for issue in issues {
            writeln!(
                text,
                "{prefix}{:?} -> {:?}: {:?}",
                issue.from, issue.reference, issue.resolution
            )?;
        }
    }
    if let Some(path) = args.output {
        Ok(atomic_write(&path, text.as_bytes())?)
    } else {
        write_stdout(text)
    }
}
