//! Sprite render data, atlas lookup and top-left-origin image extraction.
mod render;
use crate::{Result, UnityAssetError as Error, mesh::Mesh, uint};
use image::{RgbaImage, imageops};
use indexmap::IndexMap;
use unity_asset_core::{Guid, PPtr, UnityClass, UnityValue as Value};

pub type RenderDataKey = (Guid, i64);
fn key(v: &Value) -> Result<RenderDataKey> {
    let first = v
        .get("first")
        .ok_or_else(|| Error::invalid_data("missing sprite GUID"))?;
    let mut data = [0; 16];
    for (i, chunk) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let field = format!("data[{i}]");
        chunk.copy_from_slice(&uint(first.get(&field), &field)?.to_le_bytes());
    }
    let id = v
        .get("second")
        .and_then(Value::as_i64)
        .ok_or_else(|| Error::invalid_data("missing sprite key ID"))?;
    Ok((Guid(data), id))
}
fn component(v: &Value, k: &str) -> Result<f32> {
    v.get(k)
        .and_then(Value::as_f64)
        .map(|n| n as f32)
        .filter(|n| n.is_finite())
        .ok_or_else(|| Error::invalid_data(format!("invalid sprite {k}")))
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}
impl Rect {
    fn parse(v: Option<&Value>) -> Result<Self> {
        let v = v.ok_or_else(|| Error::invalid_data("missing sprite rectangle"))?;
        Ok(Self {
            x: component(v, "x")?,
            y: component(v, "y")?,
            width: component(v, "width")?,
            height: component(v, "height")?,
        })
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackingRotation {
    None,
    FlipHorizontal,
    FlipVertical,
    Rotate180,
    Rotate90,
    Unknown(u32),
}
#[derive(Debug, Clone, Copy)]
pub struct SpriteSettings {
    pub packed: bool,
    pub packing_mode: u32,
    pub packing_rotation: PackingRotation,
    pub mesh_type: u32,
}
impl From<u32> for SpriteSettings {
    fn from(raw: u32) -> Self {
        use PackingRotation::*;
        Self {
            packed: raw & 1 != 0,
            packing_mode: (raw >> 1) & 1,
            packing_rotation: match (raw >> 2) & 15 {
                0 => None,
                1 => FlipHorizontal,
                2 => FlipVertical,
                3 => Rotate180,
                4 => Rotate90,
                n => Unknown(n),
            },
            mesh_type: (raw >> 6) & 1,
        }
    }
}
fn pointer(v: Option<&Value>) -> Option<PPtr> {
    v.and_then(PPtr::from_unity_value).filter(|p| !p.is_null())
}
#[derive(Debug, Clone)]
pub struct SpriteAtlasData {
    pub texture: PPtr,
    pub alpha_texture: Option<PPtr>,
    pub texture_rect: Rect,
    pub texture_rect_offset: [f32; 2],
    pub settings_raw: u32,
}
impl SpriteAtlasData {
    fn parse(v: &Value) -> Result<Self> {
        let texture_rect_offset = match v.get("textureRectOffset") {
            Some(p) => [component(p, "x")?, component(p, "y")?],
            None => [0.; 2],
        };
        Ok(Self {
            texture: v
                .get("texture")
                .and_then(PPtr::from_unity_value)
                .ok_or_else(|| Error::invalid_data("missing sprite texture pointer"))?,
            alpha_texture: pointer(v.get("alphaTexture")),
            texture_rect: Rect::parse(v.get("textureRect"))?,
            texture_rect_offset,
            settings_raw: uint(v.get("settingsRaw"), "settingsRaw")?,
        })
    }
    pub fn settings(&self) -> SpriteSettings {
        self.settings_raw.into()
    }
    /// Inputs use the same orientation as Texture2D::decode_to_image. Unity
    /// rectangles measure from the lower left. Round both edges independently.
    pub fn crop(&self, texture: &RgbaImage, alpha: Option<&RgbaImage>) -> Result<RgbaImage> {
        let r = self.texture_rect;
        let (x, y, right, top) = (
            r.x.round(),
            r.y.round(),
            (r.x + r.width).round(),
            (r.y + r.height).round(),
        );
        if !(x >= 0.
            && y >= 0.
            && right > x
            && top > y
            && right <= texture.width() as f32
            && top <= texture.height() as f32)
        {
            return Err(Error::invalid_data("invalid sprite textureRect"));
        }
        let (left, upper) = (x as u32, texture.height() - top as u32);
        let mut img =
            imageops::crop_imm(texture, left, upper, (right - x) as u32, (top - y) as u32)
                .to_image();
        if self.alpha_texture.is_some() {
            let alpha = alpha.ok_or_else(|| Error::not_found("sprite alphaTexture"))?;
            if alpha.dimensions() != texture.dimensions() {
                return Err(Error::invalid_data("alphaTexture size mismatch"));
            }
            for (x, y, p) in img.enumerate_pixels_mut() {
                p[3] = alpha.get_pixel(left + x, upper + y)[0]
            }
        }
        let settings = self.settings();
        if !settings.packed {
            return Ok(img);
        }
        use PackingRotation::*;
        Ok(match settings.packing_rotation {
            None => img,
            FlipHorizontal => imageops::flip_horizontal(&img),
            FlipVertical => imageops::flip_vertical(&img),
            Rotate180 => imageops::rotate180(&img),
            // Undo clockwise atlas packing in top-left image coordinates.
            Rotate90 => imageops::rotate270(&img),
            Unknown(n) => return Err(Error::unsupported(format!("sprite packing rotation {n}"))),
        })
    }
}
#[derive(Debug, Clone)]
pub struct SpriteAtlas {
    pub name: String,
    pub render_data_map: IndexMap<RenderDataKey, SpriteAtlasData>,
}
impl SpriteAtlas {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        let mut render_data_map = IndexMap::new();
        for entry in c
            .get("m_RenderDataMap")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::invalid_data("missing m_RenderDataMap"))?
        {
            let get = |k| {
                entry
                    .get(k)
                    .ok_or_else(|| Error::invalid_data("invalid atlas map pair"))
            };
            if render_data_map
                .insert(key(get("first")?)?, SpriteAtlasData::parse(get("second")?)?)
                .is_some()
            {
                return Err(Error::conflict("duplicate sprite key"));
            }
        }
        Ok(Self {
            name: c.name().unwrap_or_default().into(),
            render_data_map,
        })
    }
}
#[derive(Debug, Clone)]
pub struct Sprite {
    pub name: String,
    pub rect: Rect,
    pub pivot: [f32; 2],
    pub pixels_to_units: f32,
    pub mesh: Option<Mesh>,
    pub render_data: SpriteAtlasData,
    pub sprite_atlas: Option<PPtr>,
    pub render_data_key: Option<RenderDataKey>,
}
impl Sprite {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        let rd = c
            .get("m_RD")
            .ok_or_else(|| Error::invalid_data("missing m_RD"))?;
        let render_data = SpriteAtlasData::parse(rd)?;
        let render_data_key = c.get("m_RenderDataKey").map(key).transpose()?;
        let mesh = if render_data.settings().packing_mode == 0 || render_data_key.is_some() {
            Mesh::sprite(rd)?
        } else {
            None
        };
        Ok(Self {
            name: c.name().unwrap_or_default().into(),
            rect: Rect::parse(c.get("m_Rect"))?,
            pivot: match c.get("m_Pivot") {
                Some(v) => [component(v, "x")?, component(v, "y")?],
                None => [0.5; 2],
            },
            pixels_to_units: c
                .get("m_PixelsToUnits")
                .and_then(Value::as_f64)
                .unwrap_or(100.) as f32,
            mesh,
            render_data,
            sprite_atlas: pointer(c.get("m_SpriteAtlas")),
            render_data_key,
        })
    }
    /// Some bundles link sprites by render key even with a null atlas PPtr.
    pub fn resolve<'a>(&'a self, atlas: Option<&'a SpriteAtlas>) -> Result<&'a SpriteAtlasData> {
        if let Some(data) = atlas.and_then(|a| a.render_data_map.get(&self.render_data_key?)) {
            return Ok(data);
        }
        if self.sprite_atlas.is_some() || self.render_data.texture.is_null() {
            return Err(Error::not_found("sprite atlas render data"));
        }
        Ok(&self.render_data)
    }
    pub fn decode_to_image<'a>(
        &self,
        atlas: Option<&SpriteAtlas>,
        mut lookup: impl FnMut(PPtr) -> Result<&'a RgbaImage>,
    ) -> Result<RgbaImage> {
        let data = self.resolve(atlas)?;
        let texture = lookup(data.texture)?;
        let alpha = data.alpha_texture.map(lookup).transpose()?;
        let cropped = data.crop(texture, alpha)?;
        if data.settings().packing_mode == 0 {
            if let Some(mesh) = self
                .mesh
                .as_ref()
                .filter(|mesh| mesh.triangles().next().is_some())
            {
                return self.render(mesh, data, texture, alpha, &cropped);
            }
            if data.settings().packed {
                return Err(Error::unsupported(
                    "tight-packed sprite is missing render mesh geometry",
                ));
            }
        }
        Ok(cropped)
    }
}
