use unity_asset::{Environment, ObjectGraph, ReferenceGraph, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let mut graph = ReferenceGraph::new();
    for s in env.sources() {
        graph.add_node(s.id);
    }
    let objects = ObjectGraph::binary(&env.snapshot())?;
    for id in objects.nodes() {
        for (target, _) in objects.outgoing(id) {
            if id.source() != target.source() {
                graph.add_edge(id.source(), target.source(), id.path_id());
            }
        }
    }
    print!("{}", graph.to_dot());
    Ok(())
}
