use super::*;
views!(TextAssetRef, TextAssetMut, "TextAsset");
views!(Texture2DRef, Texture2DMut, "Texture2D");
views!(AudioClipRef, AudioClipMut, "AudioClip");
views!(MeshRef, MeshMut, "Mesh");
views!(SpriteRef, SpriteMut, "Sprite");
views!(SpriteAtlasRef, SpriteAtlasMut, "SpriteAtlas");
views!(MaterialRef, MaterialMut, "Material");
views!(VideoClipRef, VideoClipMut, "VideoClip");
field!(TextAssetRef, TextAssetMut, script, set_script, "m_Script");
field!(
    Texture2DRef,
    Texture2DMut,
    image_data,
    set_image_data,
    "image data"
);
field!(
    Texture2DRef,
    Texture2DMut,
    stream_data,
    set_stream_data,
    "m_StreamData"
);
#[cfg(feature = "decode")]
impl Texture2DMut<'_> {
    pub fn set_image(
        &mut self,
        image: &unity_asset_decode::image::RgbaImage,
        target: unity_asset_decode::texture::TextureFormat,
        options: &unity_asset_decode::texture::TextureEncodeOptions,
    ) -> Result<unity_asset_decode::texture::TextureFormat> {
        let blob = options.platform_blob.as_deref();
        let stored = self.0.get("m_PlatformBlob");
        let has_blob = stored.is_some_and(|value| {
            !value.as_raw_bytes().is_some_and(<[u8]>::is_empty)
                && !value.as_array().is_some_and(<[V]>::is_empty)
        });
        let supplied = blob.is_some_and(|data| !data.is_empty());
        if (has_blob && !supplied) || (supplied && options.platform != 38) {
            return Err(Error::invalid_data(
                "pass matching Switch platform (38) and platform_blob, or clear m_PlatformBlob explicitly for linear encoding",
            ));
        }
        if stored.is_none() && supplied {
            return Err(Error::invalid_data("texture has no m_PlatformBlob field"));
        }
        let (bytes, format) =
            unity_asset_decode::texture::encode_texture_image(image, target, options)?;
        let size =
            u32::try_from(bytes.len()).map_err(|_| Error::invalid_data("texture exceeds u32"))?;
        let data_key = if self.0.get("image data").is_some() {
            "image data"
        } else {
            "m_ImageData"
        };
        for key in [data_key, "m_Width", "m_Height", "m_TextureFormat"] {
            if self.0.get(key).is_none() {
                return Err(Error::not_found(key));
            }
        }
        if let Some(stream) = self.0.get_mut("m_StreamData") {
            for key in ["offset", "size", "path"] {
                if stream.get(key).is_none() {
                    return Err(Error::not_found(key));
                }
            }
            *stream.get_mut("offset").unwrap() = 0u64.into();
            *stream.get_mut("size").unwrap() = 0u32.into();
            *stream.get_mut("path").unwrap() = "".into();
        }
        if let (Some(data), Some(field)) = (blob, self.0.get_mut("m_PlatformBlob")) {
            *field = V::Bytes(data.to_vec());
        }
        for (key, value) in [
            (data_key, V::Bytes(bytes)),
            ("m_Width", image.width().into()),
            ("m_Height", image.height().into()),
            ("m_TextureFormat", (format as i32).into()),
            ("m_CompleteImageSize", size.into()),
            ("m_MipCount", 1.into()),
            ("m_ImageCount", 1.into()),
            ("m_MipMap", false.into()),
        ] {
            if let Some(dest) = self.0.get_mut(key) {
                *dest = value;
            }
        }
        Ok(format)
    }
}
impl Texture2DRef<'_> {
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        Some((
            self.get("m_Width")?.as_u64()?.try_into().ok()?,
            self.get("m_Height")?.as_u64()?.try_into().ok()?,
        ))
    }
}
field!(
    AudioClipRef,
    AudioClipMut,
    resource,
    set_resource,
    "m_Resource"
);
field!(
    AudioClipRef,
    AudioClipMut,
    audio_data,
    set_audio_data,
    "m_AudioData"
);
field!(
    MeshRef,
    MeshMut,
    vertex_data,
    set_vertex_data,
    "m_VertexData"
);
field!(
    MeshRef,
    MeshMut,
    index_buffer,
    set_index_buffer,
    "m_IndexBuffer"
);
field!(SpriteRef, SpriteMut, texture, set_texture, "m_RD.texture");
field!(SpriteRef, SpriteMut, rect, set_rect, "m_Rect");
vector_field!(SpriteRef, SpriteMut, pivot, set_pivot, "m_Pivot", Vec2);
field!(
    SpriteAtlasRef,
    SpriteAtlasMut,
    packed_sprites,
    set_packed_sprites,
    "m_PackedSprites"
);
field!(
    VideoClipRef,
    VideoClipMut,
    external_resources,
    set_external_resources,
    "m_ExternalResources"
);
field!(MaterialRef, MaterialMut, shader, set_shader, "m_Shader");

// YAML uses single-key maps. Binary TypeTrees expose first/second pairs.
fn slot<'a>(entry: &V, name: &'a str) -> Option<&'a str> {
    if entry.get("first").and_then(V::as_str) == Some(name) {
        Some("second")
    } else {
        entry.get(name).map(|_| name)
    }
}
macro_rules! property {
    ($get:ident,$set:ident,$path:literal) => {
        impl MaterialRef<'_> {
            pub fn $get(&self, name: &str) -> Option<&V> {
                self.get($path)?
                    .as_array()?
                    .iter()
                    .find_map(|v| v.get(slot(v, name)?))
            }
        }
        impl MaterialMut<'_> {
            pub fn $set(&mut self, name: &str, value: impl Into<V>) -> Result<()> {
                let entries = self
                    .0
                    .get_path_mut($path)
                    .and_then(V::as_array_mut)
                    .ok_or_else(|| Error::not_found($path))?;
                let dest = entries
                    .iter_mut()
                    .find_map(|v| {
                        let key = slot(v, name)?;
                        v.get_mut(key)
                    })
                    .ok_or_else(|| Error::not_found(name))?;
                *dest = value.into();
                Ok(())
            }
        }
    };
}
property!(tex_env, set_tex_env, "m_SavedProperties.m_TexEnvs");
property!(float, set_float, "m_SavedProperties.m_Floats");
property!(color, set_color, "m_SavedProperties.m_Colors");
property!(int, set_int, "m_SavedProperties.m_Ints");
