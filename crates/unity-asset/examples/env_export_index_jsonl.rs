use unity_asset::{Environment, ObjectView, Result};
fn main() -> Result<()> {
    let input = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "tests/samples/banner_1".into());
    let env = Environment::load(input)?;
    let view = env.snapshot();
    for id in view.objects()? {
        let c = view.get_object(id)?;
        println!(
            "{}",
            serde_json::json!({"locator":env.locator(id)?.to_string(),"class":c.class_name,"name":c.name()})
        );
    }
    Ok(())
}
