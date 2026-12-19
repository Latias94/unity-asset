use std::{collections::BTreeSet, fs};
use unity_asset::*;
#[test]
fn generic_graph_cycles_closure_and_dot() {
    let mut g = ReferenceGraph::new();
    for (a, b) in [(1, 2), (2, 3), (3, 2), (3, 4), (5, 5)] {
        g.add_edge(a, b, "link");
    }
    g.add_node(6);
    assert_eq!(g.roots(), [1, 6]);
    assert_eq!(g.leaves(), [4, 6]);
    assert_eq!(g.closure(&2), BTreeSet::from([2, 3, 4]));
    assert_eq!(g.reverse_closure(&3), BTreeSet::from([1, 2, 3]));
    let mut cycles = g.cycles();
    cycles.sort();
    assert_eq!(cycles, [vec![2, 3], vec![5]]);
    assert!(g.to_dot().contains("\"1\" -> \"2\""));
}
#[test]
fn bounded_closures_are_breadth_first_and_report_actual_truncation() {
    let mut graph = ReferenceGraph::new();
    for (from, to) in [(1, 2), (1, 3), (2, 4), (2, 1), (4, 5)] {
        graph.add_edge(from, to, "link");
    }
    let depth = TraversalLimits {
        max_depth: Some(1),
        ..Default::default()
    };
    let forward = graph.closure_with_limits(&1, depth);
    assert_eq!(forward.nodes, BTreeSet::from([1, 2, 3]));
    assert!(forward.truncated);
    assert_eq!(forward.limit, Some(TraversalLimit::Depth(1)));
    let reverse = graph.reverse_closure_with_limits(&5, depth);
    assert_eq!(reverse.nodes, BTreeSet::from([4, 5]));
    assert_eq!(reverse.limit, Some(TraversalLimit::Depth(1)));

    let nodes = TraversalLimits {
        max_nodes: Some(3),
        ..Default::default()
    };
    let limited = graph.closure_with_limits(&1, nodes);
    assert_eq!(limited.nodes, BTreeSet::from([1, 2, 3]));
    assert_eq!(limited.limit, Some(TraversalLimit::Nodes(3)));
    let edges = TraversalLimits {
        max_edges: Some(4),
        ..Default::default()
    };
    let limited = graph.closure_with_limits(&1, edges);
    assert_eq!(limited.nodes, BTreeSet::from([1, 2, 3, 4]));
    assert_eq!(limited.edges_examined, 4);
    assert_eq!(limited.limit, Some(TraversalLimit::Edges(4)));

    let leaf = graph.closure_with_limits(
        &5,
        TraversalLimits {
            max_depth: Some(0),
            max_nodes: Some(1),
            max_edges: Some(0),
        },
    );
    assert_eq!(leaf.nodes, BTreeSet::from([5]));
    assert!(!leaf.truncated);
    assert_eq!(leaf.limit, None);
    assert!(!graph.closure_with_limits(&0, nodes).truncated);
}
#[test]
fn yaml_and_binary_share_one_graph_with_negative_ids() -> Result<()> {
    let d = tempfile::tempdir()?;
    let root = d.path();
    let guid = Guid([171; 16]);
    let binary_path = root.join("shared.assets");
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/samples/banner_1");
    let bundle = binary::AssetBundle::from_bytes(fs::read(src)?)?;
    let i = bundle
        .nodes()
        .iter()
        .position(|n| n.is_serialized_file())
        .unwrap();
    fs::write(&binary_path, bundle.node_bytes(i)?)?;
    fs::write(
        root.join("shared.assets.meta"),
        format!("guid: {}", guid.to_hex()),
    )?;
    fs::write(
        root.join("scene.prefab"),
        format!(
            "--- !u!1 &-1\nGameObject:\n  target: {{fileID: -3875358842991402074, guid: {}, type: 3}}\n  missing: {{fileID: -2, guid: {}, type: 3}}\n--- !u!1 &-2\nGameObject:\n  back: {{fileID: -1}}\n",
            guid.to_hex(),
            Guid([205; 16]).to_hex()
        ),
    )?;
    let env = Environment::load(root)?;
    let ids = env.objects()?;
    let id = |n| *ids.iter().find(|id| id.path_id() == PathId(n)).unwrap();
    let (a, b, texture) = (id(-1), id(-2), id(-3875358842991402074));
    assert_eq!(
        env.snapshot()
            .resolve_yaml_ref(a.source(), YamlRef::external(-2, Guid([205; 16]), 3))?,
        None
    );
    let g = env.build_graph()?;
    let report = ReferenceReport::project(&env.snapshot())?;
    assert_eq!(report.graph.outgoing(&a), g.outgoing(&a));
    assert!(report.issues.contains(&ReferenceIssue {
        from: a,
        reference: Reference::Yaml(YamlRef::external(-2, Guid([205; 16]), 3)),
        resolution: Resolution::Unloaded,
    }));
    assert_eq!(
        env.resolve_yaml_ref_detailed(a.source(), YamlRef::local(-3))?,
        Resolution::Missing
    );
    assert_eq!(
        env.resolve_yaml_ref_detailed(a.source(), YamlRef::NULL)?,
        Resolution::Null
    );
    assert_eq!(g.outgoing(&a).len(), 1);
    assert_eq!(g.outgoing(&a)[0].0, texture);
    assert!(g.closure(&b).contains(&texture));
    assert!(g.reverse_closure(&texture).contains(&b));
    assert!(g.to_dot().contains("-3875358842991402074"));
    assert!(
        !ObjectGraph::binary(&env.snapshot())?
            .nodes()
            .any(|n| *n == a)
    );
    #[cfg(feature = "write")]
    {
        let mut edit = env.edit();
        edit.set_path(a, "missing", YamlRef::local(-2).to_unity_value())?;
        let pending = ObjectGraph::project(&edit.view())?;
        assert!(
            pending
                .cycles()
                .iter()
                .any(|cycle| cycle.contains(&a) && cycle.contains(&b))
        );
        assert!(!g.closure(&a).contains(&b));
    }
    Ok(())
}
