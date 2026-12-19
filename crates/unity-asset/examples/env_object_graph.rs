use unity_asset::{Environment, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let graph = env.build_graph()?;
    println!(
        "{} objects, {} roots, {} leaves, {} cycles",
        graph.nodes().len(),
        graph.roots().len(),
        graph.leaves().len(),
        graph.cycles().len()
    );
    if let Some(id) = graph.roots().first() {
        println!("{} reachable from {:?}", graph.closure(id).len(), id);
    }
    Ok(())
}
