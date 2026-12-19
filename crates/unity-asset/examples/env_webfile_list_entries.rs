use unity_asset::{Environment, Result, UnityAssetError};
fn main() -> Result<()> {
    let input = std::env::args_os()
        .nth(1)
        .ok_or_else(|| UnityAssetError::invalid_data("provide a WebFile path"))?;
    let env = Environment::load(input)?;
    for web in env.sources().iter().filter_map(|s| s.web_file()) {
        for entry in web.files() {
            println!("{} {}", entry.name, entry.size);
        }
    }
    Ok(())
}
