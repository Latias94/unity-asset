use unity_asset::{Environment, ObjectView, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let name = std::env::args().nth(2).unwrap_or_default();
    let view = env.snapshot();
    for id in view.objects()? {
        let c = view.get_object(id)?;
        if c.name().is_some_and(|n| n.contains(&name)) {
            println!("{} {:#?}", env.locator(id)?, c);
        }
    }
    Ok(())
}
