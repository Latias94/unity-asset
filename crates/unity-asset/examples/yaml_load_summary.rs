use unity_asset::{Result, YamlDocument};
fn main() -> Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        "crates/unity-asset-yaml/tests/fixtures/MinimalGameObjectTransform.prefab".into()
    });
    let doc = YamlDocument::load(path)?;
    for e in doc.entries() {
        println!(
            "{} {} stripped={}",
            e.anchor, e.class.class_name, e.stripped
        );
    }
    Ok(())
}
