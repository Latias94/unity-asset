use unity_asset::{Environment, ObjectView, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let view = env.snapshot();
    for id in view.objects()? {
        let class = view.get_object(id)?;
        println!(
            "{} {} {}",
            env.locator(id)?,
            class.class_name,
            class.name().unwrap_or_default()
        );
    }
    Ok(())
}
