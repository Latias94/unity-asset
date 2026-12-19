use unity_asset_binary::{typetree::JsonTypeTreeRegistry, *};
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let f = SerializedFile::from_bytes(std::fs::read(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("expected SerializedFile"))?,
    )?)?;
    let registry = JsonTypeTreeRegistry::from_path(
        args.next()
            .ok_or_else(|| anyhow::anyhow!("expected JSON registry"))?,
    )?;
    for h in f.handles() {
        let obj = h.read_with_options(ReadOptions {
            resolver: Some(&registry),
            ..Default::default()
        })?;
        println!("{:?} {:?}", h.info().path_id, obj.class.name())
    }
    Ok(())
}
