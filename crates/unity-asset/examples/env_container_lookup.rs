use unity_asset::{Environment, ObjectView, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let pattern = std::env::args().nth(2).unwrap_or_else(|| "*".into());
    for item in env.snapshot().find_by_container(&pattern)? {
        println!(
            "{} -> {:?} ({} preloaded)",
            item.path,
            item.asset,
            item.preload.len()
        );
    }
    Ok(())
}
