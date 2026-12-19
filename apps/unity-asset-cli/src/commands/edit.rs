use super::{
    inspect::unique,
    registry::{Resolver, environment},
};
use crate::{
    cli::{Kind, Packer, Repack, TextEdit, YamlEdit},
    scan,
};
use anyhow::{Context, Result, bail, ensure};
use std::{collections::BTreeSet, fs, path::Path};
use unity_asset::save::{atomic_write, destination_key};
use unity_asset::{ObjectId, PathId, UnityValue, YamlDocument, class_ids::ids::TEXT_ASSET};
use unity_asset_binary::{
    AssetBundle, BundleEdits, BundleWriter, PackerOptions, ReadOptions, SerializedFile,
    SerializedFileEditSession, SerializedFileWriter, UnityPyPacker,
};

impl From<Packer> for PackerOptions {
    fn from(p: Packer) -> Self {
        Self {
            packer: match p {
                Packer::None => UnityPyPacker::None,
                Packer::Lz4 => UnityPyPacker::Lz4,
                Packer::Lz4hc => UnityPyPacker::Lz4Hc,
                Packer::Lzma => UnityPyPacker::Lzma,
                Packer::Original => UnityPyPacker::Original,
            },
        }
    }
}
fn write(input: &Path, output: &Path, data: &[u8]) -> Result<()> {
    if output.exists() {
        ensure!(
            output.canonicalize()? != input.canonicalize()?,
            "output would overwrite input"
        )
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?
    }
    atomic_write(output, data).with_context(|| output.display().to_string())
}
fn verify_nodes(
    old: &AssetBundle,
    new: &AssetBundle,
    replacement: Option<(usize, &[u8])>,
) -> Result<()> {
    ensure!(
        old.nodes().len() == new.nodes().len(),
        "directory length changed"
    );
    for (i, (a, b)) in old.nodes().iter().zip(new.nodes()).enumerate() {
        ensure!(
            a.name == b.name && a.flags == b.flags,
            "directory entry {i} changed"
        );
        let data = new.node_bytes(i)?;
        let matches = match replacement {
            Some((index, bytes)) if i == index => data == bytes,
            _ => data == old.node_bytes(i)?,
        };
        ensure!(matches, "node {i} content mismatch");
    }
    Ok(())
}
pub fn repack(a: Repack, limits: unity_asset_binary::BundleLimits) -> Result<()> {
    let input = a.input.path();
    let recursive = input.is_dir();
    if recursive && let Some(out) = &a.output {
        ensure!(
            !destination_key(out)?.starts_with(destination_key(input)?),
            "recursive output must be outside input directory"
        );
    }
    let files = scan::binary(input, Kind::Bundle)?;
    let inputs = files
        .iter()
        .map(|p| destination_key(p))
        .collect::<unity_asset::Result<BTreeSet<_>>>()?;
    let mut outputs = BTreeSet::new();
    let mut plan = Vec::new();
    for p in files {
        let mut output = a.output.clone();
        if let Some(out) = &mut output {
            if recursive {
                out.push(p.strip_prefix(input)?);
            } else if out.is_dir() {
                out.push(p.file_name().context("missing filename")?);
            }
            let key = destination_key(out)?;
            ensure!(
                !inputs.contains(&key),
                "output would overwrite input {}",
                out.display()
            );
            ensure!(outputs.insert(key), "duplicate output {}", out.display());
        }
        plan.push((p, output));
    }
    for key in &outputs {
        ensure!(
            !key.ancestors()
                .skip(1)
                .any(|parent| outputs.contains(parent)),
            "conflicting output {}",
            key.display()
        );
    }
    for (p, output) in plan {
        let b = AssetBundle::from_bytes_with_limits(fs::read(&p)?, limits)
            .with_context(|| p.display().to_string())?;
        let bytes = BundleWriter::save(&b, &BundleEdits::new(), a.packer.into())?;
        super::write_stdout(format!(
            "{}: {} nodes, {} bytes\n",
            p.display(),
            b.nodes().len(),
            bytes.len()
        ))?;
        if a.verify {
            verify_nodes(
                &b,
                &AssetBundle::from_bytes_with_limits(bytes.clone(), limits)?,
                None,
            )?
        }
        if !a.dry_run {
            write(&p, output.as_deref().context("missing output")?, &bytes)?;
        }
    }
    Ok(())
}
pub fn yaml(a: YamlEdit) -> Result<()> {
    let input = a.input.path();
    ensure!(input.is_file(), "edit-yaml requires a single YAML file");
    let bytes = fs::read(input)?;
    ensure!(
        unity_asset_binary::sniff_unity_file_kind_with_len(&bytes, bytes.len() as u64).is_none()
            && !bytes.contains(&0),
        "expected YAML, found binary input"
    );
    let mut doc = YamlDocument::from_bytes(&bytes)?;
    let value = serde_json::from_str::<UnityValue>(&a.value).unwrap_or_else(|_| a.value.into());
    doc.set_path(PathId(a.anchor), &a.field, value)?;
    let text = doc.to_yaml_string();
    if a.dry_run {
        super::write_stdout(text)?;
    } else if a.in_place {
        atomic_write(&input.canonicalize()?, text.as_bytes())?;
    } else {
        write(
            input,
            a.output.as_deref().context("missing output")?,
            text.as_bytes(),
        )?;
    }
    Ok(())
}
pub fn script(value: &UnityValue) -> Result<&[u8]> {
    value
        .as_bytes()
        .context("expected string or bytes in m_Script")
}
pub fn text(a: TextEdit, resolver: Resolver) -> Result<()> {
    let input = a.input.path();
    ensure!(input.is_file(), "expected a bundle or serialized file");
    let data = match a.text {
        Some(s) => s.into_bytes(),
        None => fs::read(a.from_file.context("missing text input")?)?,
    };
    let env = environment(input, resolver.clone())?;
    let ObjectId::Binary {
        source,
        file_index,
        path_id,
    } = unique(&env, a.path_id)?
    else {
        bail!("expected binary TextAsset")
    };
    let src = env.source(source)?;
    ensure!(
        src.origin.entry().is_none(),
        "extract the nested file before editing"
    );
    let f = src.serialized_file(file_index)?;
    let opts = ReadOptions {
        resolver: resolver.schema.as_deref(),
        use_builtin_tpk: resolver.builtin,
        ..Default::default()
    };
    let mut session = SerializedFileEditSession::with_options(f, opts);
    session.edit_object(path_id, |c| {
        if c.class_id.0 != TEXT_ASSET || !c.has_property("m_Script") {
            return Err(unity_asset::UnityAssetError::invalid_data(
                "expected TextAsset.m_Script",
            ));
        }
        c.set("m_Script", UnityValue::Bytes(data.clone()));
        Ok(())
    })?;
    let bytes = SerializedFileWriter::save(f, session.edits())?;
    if a.verify {
        let check = SerializedFile::from_bytes(bytes.clone())?;
        let object = check
            .object(path_id)
            .context("edited object missing")?
            .read_with_options(opts)?;
        ensure!(
            script(object.class.get("m_Script").context("missing m_Script")?)? == data,
            "TextAsset verification failed"
        );
    }
    let out = if let Some(b) = src.bundle() {
        let mut edits = BundleEdits::new();
        edits.replace_file_bytes(&b.nodes()[file_index].name, bytes.clone());
        let out = BundleWriter::save(b, &edits, a.packer.into())?;
        if a.verify {
            verify_nodes(
                b,
                &AssetBundle::from_bytes_with_limits(out.clone(), resolver.limits)?,
                Some((file_index, &bytes)),
            )?
        }
        out
    } else {
        bytes
    };
    write(input, &a.output, &out)
}
#[cfg(feature = "decode")]
pub fn texture(args: crate::cli::TextureEdit, resolver: Resolver) -> Result<()> {
    use unity_asset::{ObjectView, SaveTarget, typed::Texture2DMut};
    use unity_asset_decode::texture::{Texture2D, TextureEncodeOptions, TextureFormat};
    let input = args.input.path();
    ensure!(input.is_file(), "expected a bundle or serialized file");
    let env = environment(input, resolver.clone())?;
    let id = unique(&env, args.path_id)?;
    let (source, index) = id.file()?;
    let file = env.source(source)?.serialized_file(index)?;
    let original = Texture2D::from_class(env.get_object(id)?)?;
    let target = match args.format {
        Some(name) => TextureFormat::ALL
            .iter()
            .copied()
            .find(|format| format!("{format:?}").eq_ignore_ascii_case(&name))
            .context("unknown texture format")?,
        None if original.format.can_encode() => original.format,
        None => TextureFormat::RGBA32,
    };
    let options = TextureEncodeOptions {
        platform: file.target_platform(),
        platform_blob: original.platform_blob,
        ..Default::default()
    };
    let image = unity_asset_decode::image::open(&args.image)
        .with_context(|| format!("failed to open image {}", args.image.display()))?
        .to_rgba8();
    let mut session = env.edit();
    session.edit_typed::<Texture2DMut>(id, |texture| {
        texture.set_image(&image, target, &options).map(|_| ())
    })?;
    let plan = env.plan_save_with_packer(
        session.changes(),
        SaveTarget::ExportDir(args.output.with_extension("stage")),
        args.packer.into(),
    )?;
    let bytes = match plan.paths().next() {
        Some(path) => plan.bytes(path).context("missing saved data")?,
        None => return write(input, &args.output, &fs::read(input)?),
    };
    if args.verify {
        let mut check = unity_asset::Environment::new();
        check.set_schema_resolver(resolver.schema);
        check.set_use_builtin_tpk(resolver.builtin);
        check.set_unitycn_key(resolver.limits.unitycn_key);
        check.load_bytes(&args.output, bytes.to_vec())?;
        let updated = Texture2D::from_class(check.get_object(unique(&check, args.path_id)?)?)?
            .with_platform(file.target_platform());
        ensure!(
            updated.decode_to_image(None)?.dimensions() == image.dimensions(),
            "texture verification failed"
        );
    }
    write(input, &args.output, bytes)
}
