use unity_asset_binary::*;
fn main() -> anyhow::Result<()> {
    let path = std::env::args_os()
        .nth(1)
        .ok_or_else(|| anyhow::anyhow!("expected input path"))?;
    match load_unity_file(path)? {
        UnityFile::AssetBundle(b) => {
            for n in b.nodes() {
                println!("{} {} {:#x}", n.name, n.size, n.flags)
            }
        }
        UnityFile::SerializedFile(f) => {
            for h in f.handles() {
                println!("{:?} {:?}", h.info().path_id, h.peek_name()?)
            }
        }
        UnityFile::WebFile(w) => {
            for f in w.files() {
                println!("{} {}", f.name, f.size)
            }
        }
    }
    Ok(())
}
