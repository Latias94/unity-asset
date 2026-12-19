//! Export all Texture2D objects in a bundle to PNG, named by node and path ID.
//! Run with --features texture-advanced and pass a bundle and output directory.
#[cfg(feature = "texture")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, fs, path::PathBuf};
    use unity_asset_binary::AssetBundle;
    use unity_asset_core::class_ids::ids;
    use unity_asset_decode::{BundleResourceResolver, texture::Texture2D};

    let mut args = env::args_os().skip(1);
    let input = args.next().ok_or("missing bundle path")?;
    let output = PathBuf::from(args.next().ok_or("missing output directory")?);
    let bundle = AssetBundle::from_bytes(fs::read(input)?)?;
    let resolver = BundleResourceResolver::new(&bundle);
    fs::create_dir_all(&output)?;
    for (index, node) in bundle.nodes().iter().enumerate() {
        if !node.is_serialized_file() {
            continue;
        }
        let file = bundle.serialized_file(index)?;
        for handle in file.handles() {
            if handle.info().class_id.as_i32() != ids::TEXTURE_2D {
                continue;
            }
            let texture =
                Texture2D::from_class(&handle.read()?.class)?.with_version(file.unity_version())?;
            let id = handle.info().path_id.as_i64();
            let path = output.join(format!("{index}_{id}.png"));
            texture.save_png(&path, Some(&resolver))?;
            println!("{} -> {}", texture.name, path.display());
        }
    }
    Ok(())
}

#[cfg(not(feature = "texture"))]
fn main() -> Result<(), &'static str> {
    Err("enable the texture or texture-advanced feature")
}
