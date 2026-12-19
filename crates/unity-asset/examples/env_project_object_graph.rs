use unity_asset::{Environment, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples".into());
    let env = Environment::load(input)?;
    print!("{}", env.build_graph()?.to_dot());
    Ok(())
}
