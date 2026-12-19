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
            let bytes =
                self.0
                    .snapshot()
                    .read_stream_data(self.1, &info.path, info.offset, info.size)?;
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
    audio_format: crate::cli::AudioFormat,
    options: unity_asset_binary::ReadOptions<'_>,
) -> Result<Option<Artifact>> {
    let view = env.snapshot();
    let resolver = Resources(env, id, streams);
    let texture = |target| -> Result<_> {
        let c = view.get_object(target)?;
        ensure!(c.class_id.0 == TEXTURE_2D, "expected Texture2D");
        Ok(Texture2D::from_class(c)?
            .with_version(version(env, target)?)?
            .with_platform(
                env.source(target.source())?
                    .serialized_file(target.file()?.1)?
                    .target_platform(),
            )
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
                let main = resolve(rd.texture)?;
                let alpha = rd.alpha_texture.map(resolve).transpose()?;
                sprite.decode_to_image(atlas.as_ref().map(|(_, atlas)| atlas), |pointer| {
                    if pointer == rd.texture {
                        Ok(&main)
                    } else {
                        alpha
                            .as_ref()
                            .ok_or_else(|| UnityAssetError::not_found("alpha texture"))
                    }
                })?
            };
            let mut png = std::io::Cursor::new(Vec::new());
            image.write_to(&mut png, unity_asset_decode::image::ImageFormat::Png)?;
            Artifact::bytes("png", Status::Decoded, png.into_inner())
        }
        23 | 137 => {
            let plan = unity_asset::export_renderer::plan_mesh_renderer(env, id, |target| {
                Resources(env, target, streams)
            })?;
            let mut artifact = Artifact::bytes("obj", Status::Decoded, plan.obj);
            artifact.related = plan.textures;
            artifact
                .related
                .insert("renderer.mtl".into(), plan.mtl.into_bytes());
            artifact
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
        48 => Artifact::bytes(
            "shader",
            Status::Decoded,
            unity_asset_decode::shader::Shader::from_class(view.get_object(id)?)?
                .export_shaderlab()?,
        ),
        128 => {
            let font = unity_asset_decode::font::Font::from_class(view.get_object(id)?)?;
            ensure!(!font.data.is_empty(), "font has no embedded data");
            Artifact::bytes(font.extension(), Status::Decoded, font.data)
        }
        329 => {
            let video = unity_asset_decode::video::VideoClip::from_class(view.get_object(id)?)?;
            let data = video.data(Some(&resolver))?;
            let ext = match video.extension(&data) {
                "mp4" => "mp4",
                "webm" => "webm",
                "ogv" => "ogv",
                "mov" => "mov",
                "avi" => "avi",
                _ => "bin",
            };
            let payload = data.into_owned();
            Artifact::bytes(ext, Status::Decoded, payload)
        }
        114 => {
            let (source, file_index) = id.file()?;
            let object = env
                .source(source)?
                .serialized_file(file_index)?
                .object(id.path_id())
                .context("missing MonoBehaviour")?
                .read_with_options(options)?;
            let mut json = Artifact::bytes(
                "json",
                Status::Decoded,
                serde_json::to_vec_pretty(object.class.properties())?,
            );
            if object.coverage != unity_asset_binary::typetree::SchemaCoverage::Complete {
                json.status = Status::Partial;
                json.reason = Some(
                    "partial script schema: only resolved MonoBehaviour fields exported".into(),
                );
            }
            json
        }
        1 => Artifact::bytes(
            "json",
            Status::Decoded,
            serde_json::to_vec_pretty(view.get_object(id)?.properties())?,
        ),
        AUDIO_CLIP => {
            let clip = AudioClip::from_class(view.get_object(id)?)?;
            let data = clip.data(Some(&resolver))?;
            let container = sniff_audio_container(&data);
            use unity_asset_decode::audio::{Fsb5Codec, extract_fsb5, extract_fsb5_vorbis_ogg};
            let index = clip.subsound_index as usize;
            let decoded = (|| -> unity_asset::Result<_> {
                if audio_format == crate::cli::AudioFormat::Ogg
                    && container == AudioContainer::Fsb5
                    && extract_fsb5(&data, index)?.codec == Fsb5Codec::Vorbis
                {
                    return Ok(("ogg", extract_fsb5_vorbis_ogg(&data, index)?));
                }
                Ok(("wav", decode_audio(&data, index)?.to_wav(WavFormat::Pcm16)?))
            })();
            match decoded {
                Ok((extension, data)) => Artifact::bytes(extension, Status::Decoded, data),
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
