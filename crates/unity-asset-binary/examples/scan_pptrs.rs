use unity_asset_binary::*;
fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("expected SerializedFile"))?;
    let f = SerializedFile::from_bytes(std::fs::read(path)?)?;
    for h in f.handles() {
        println!("{:?} {:?}", h.info().path_id, h.scan_pptrs()?)
    }
    Ok(())
}
