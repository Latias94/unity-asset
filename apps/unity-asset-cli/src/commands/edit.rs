use super::{
    inspect::unique,
    registry::{Resolver, environment},
};
use crate::{
    cli::{Kind, Packer, Repack, TextEdit, YamlEdit},
    scan,
};
use anyhow::{Context, Result, bail, ensure};
use std::{fs, path::Path};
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
    fs::write(output, data).with_context(|| output.display().to_string())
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
pub fn repack(a: Repack) -> Result<()> {
    let input = a.input.path();
    for p in scan::binary(input, Kind::Bundle)? {
        let b = AssetBundle::from_bytes(fs::read(&p)?).with_context(|| p.display().to_string())?;
        let bytes = BundleWriter::save(&b, &BundleEdits::new(), a.packer.into())?;
        println!(
            "{}: {} nodes, {} bytes",
            p.display(),
            b.nodes().len(),
            bytes.len()
        );
        if a.verify {
            verify_nodes(&b, &AssetBundle::from_bytes(bytes.clone())?, None)?
        }
        if !a.dry_run {
            let mut out = a.output.clone().context("missing output")?;
            if input.is_dir() {
                out.push(p.strip_prefix(input)?)
            } else if out.is_dir() {
                out.push(p.file_name().context("missing filename")?)
            }
            write(&p, &out, &bytes)?;
        }
    }
    Ok(())
}
pub fn yaml(a: YamlEdit) -> Result<()> {
    let input = a.input.path();
    let value = serde_json::from_str::<UnityValue>(&a.value).unwrap_or_else(|_| a.value.into());
    if a.in_place && !a.dry_run {
        let mut env = unity_asset::Environment::load(input)?;
        let id = unique(&env, a.anchor)?;
        let mut session = env.edit();
        session.set_path(id, &a.field, value)?;
        let changes = session.finish();
        env.commit_in_place(&changes)?;
    } else {
        let mut doc = YamlDocument::load(input)?;
        doc.set_path(PathId(a.anchor), &a.field, value)?;
        let text = doc.to_yaml_string();
        if a.dry_run {
            print!("{text}")
        } else {
            write(
                input,
                a.output.as_deref().context("missing output")?,
                text.as_bytes(),
            )?
        }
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
        resolver: resolver.as_deref(),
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
                &AssetBundle::from_bytes(out.clone())?,
                Some((file_index, &bytes)),
            )?
        }
        out
    } else {
        bytes
    };
    write(input, &a.output, &out)
}
