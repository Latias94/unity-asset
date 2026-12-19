use super::{Artifact, Status};
use crate::commands::edit::script;
use anyhow::{Context, Result, bail, ensure};
use unity_asset::{Environment, ObjectId, ObjectView, PPtr, UnityAssetError, class_ids::ids::*};
use unity_asset_decode::{
    BundleResourceResolver, DirResourceResolver, ResourceResolver, StreamingInfo,
    audio::{AudioClip, AudioContainer, WavFormat, decode_audio, sniff_audio_container},
    mesh::Mesh,
    sprite::{Sprite, SpriteAtlas},
    texture::Texture2D,
};

use std::{cell::RefCell, collections::BTreeSet, path::PathBuf};
type Streams = RefCell<BTreeSet<PathBuf>>;
struct Resources<'a>(&'a Environment, ObjectId, &'a Streams);
impl ResourceResolver for Resources<'_> {
    fn resolve(&self, info: &StreamingInfo) -> unity_asset::Result<Vec<u8>> {
        let src = self.0.source(self.1.source())?;
        if let Some(bundle) = src.bundle() {
            match BundleResourceResolver::new(bundle).resolve(info) {
                Err(UnityAssetError::NotFound(_)) => {}
                result => return result,
            }
        }
        if src.origin.entry().is_some() {
            let bytes = self.0.snapshot().read_stream_data(
                self.1,
                &info.path,
                info.offset,
                info.size.into(),
            )?;
            let name = info.path.rsplit(['/', '\\']).next().unwrap_or_default();
            let sibling = src.origin.path().with_file_name(name);
            if sibling.is_file() {
                self.2.borrow_mut().insert(sibling);
            }
            return Ok(bytes);
        }
        let dir = src
            .origin
            .path()
            .parent()
            .ok_or_else(|| UnityAssetError::not_found("resource directory"))?;
        let bytes = DirResourceResolver::new(dir).resolve(info)?;
        let path = if info.path.starts_with("archive:/") {
            info.path
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .into()
        } else {
            info.path.replace('\\', "/")
        };
        self.2.borrow_mut().insert(dir.join(path));
        Ok(bytes)
    }
}
fn version(env: &Environment, id: ObjectId) -> Result<&str> {
    let ObjectId::Binary {
        source, file_index, ..
    } = id
    else {
        bail!("expected binary media")
    };
    Ok(env
        .source(source)?
        .serialized_file(file_index)?
        .unity_version())
}
fn atlas(
    env: &Environment,
    id: ObjectId,
    sprite: &Sprite,
) -> Result<Option<(ObjectId, SpriteAtlas)>> {
    let view = env.snapshot();
    if let Some(p) = sprite.sprite_atlas {
        let target = view.resolve_pptr(id, p)?.context("missing SpriteAtlas")?;
        return Ok(Some((
            target,
            SpriteAtlas::from_class(view.get_object(target)?)?,
        )));
    }
    // A null atlas pointer can still have a valid render key in a packed atlas.
    let Some(key) = sprite.render_data_key else {
        return Ok(None);
    };
    let mut found = None;
    for src in env.sources() {
        for (file_index, file) in src.serialized_files() {
            for o in file
                .objects()
                .iter()
                .filter(|o| o.class_id.0 == SPRITE_ATLAS)
            {
                let target = ObjectId::Binary {
                    source: src.id,
                    file_index,
                    path_id: o.path_id,
                };
                let atlas = SpriteAtlas::from_class(view.get_object(target)?)?;
                if atlas.render_data_map.contains_key(&key) {
                    ensure!(found.is_none(), "ambiguous SpriteAtlas render key");
                    found = Some((target, atlas));
                }
            }
        }
    }
    Ok(found)
}
/// None means this class has no media adapter. Codec errors propagate separately.
pub(super) fn decode(
    env: &Environment,
    id: ObjectId,
    cid: i32,
    streams: &Streams,
) -> Result<Option<Artifact<'static>>> {
    let view = env.snapshot();
    let resolver = Resources(env, id, streams);
    let texture = |target| -> Result<_> {
        let c = view.get_object(target)?;
        ensure!(c.class_id.0 == TEXTURE_2D, "expected Texture2D");
        Ok(Texture2D::from_class(c)?
            .with_version(version(env, target)?)?
            .decode_to_image(Some(&Resources(env, target, streams)))?)
    };
    let artifact = match cid {
        TEXTURE_2D | SPRITE => {
            let image = if cid == TEXTURE_2D {
                texture(id)?
            } else {
                let sprite = Sprite::from_class(view.get_object(id)?)?;
                let atlas = atlas(env, id, &sprite)?;
                let context = atlas.as_ref().map_or(id, |(target, _)| *target);
                let rd = sprite.resolve(atlas.as_ref().map(|(_, a)| a))?;
                let resolve = |p: PPtr| {
                    texture(
                        view.resolve_pptr(context, p)?
                            .with_context(|| format!("missing sprite texture {p:?}"))?,
                    )
                };
                rd.crop(
                    &resolve(rd.texture)?,
                    rd.alpha_texture.map(resolve).transpose()?.as_ref(),
                )?
            };
            Artifact {
                extension: "png",
                status: Status::Decoded,
                save: Box::new(move |path| Ok(image.save(path)?)),
                reason: None,
            }
        }
        MESH => {
            let mesh = Mesh::from_class(view.get_object(id)?, version(env, id)?, Some(&resolver))?;
            Artifact::bytes("obj", Status::Decoded, mesh.to_obj()?)
        }
        TEXT_ASSET => {
            let bytes = script(
                view.get_object(id)?
                    .get("m_Script")
                    .context("missing m_Script")?,
            )?;
            let ext = if std::str::from_utf8(bytes).is_ok() {
                "txt"
            } else {
                "bytes"
            };
            let payload = bytes.to_vec();
            Artifact::bytes(ext, Status::Decoded, payload)
        }
        AUDIO_CLIP => {
            let clip = AudioClip::from_class(view.get_object(id)?)?;
            let data = clip.data(Some(&resolver))?;
            let container = sniff_audio_container(&data);
            match decode_audio(&data, clip.subsound_index as usize) {
                Ok(decoded) => {
                    Artifact::bytes("wav", Status::Decoded, decoded.to_wav(WavFormat::Pcm16)?)
                }
                Err(e @ UnityAssetError::Unsupported(_)) if container == AudioContainer::Fsb5 => {
                    let payload = data.into_owned();
                    let mut bank = Artifact::bytes("fsb", Status::ExtractedContainer, payload);
                    bank.reason = Some(e.to_string());
                    bank
                }
                Err(e) => return Err(e.into()),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(artifact))
}
