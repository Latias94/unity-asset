//! Synchronous Unity media codecs. All codecs share the same streamed resource API.

pub mod resource;
pub use resource::{BundleResourceResolver, DirResourceResolver, ResourceResolver, StreamingInfo};
pub use unity_asset_core::{Result, UnityAssetError};

#[cfg(feature = "audio")]
pub mod audio;
#[cfg(feature = "font")]
pub mod font;
#[cfg(feature = "mesh")]
pub mod mesh;
#[cfg(feature = "shader")]
pub mod shader;
#[cfg(feature = "sprite")]
pub mod sprite;
#[cfg(feature = "texture")]
pub use image;
#[cfg(feature = "texture")]
pub mod texture;
#[cfg(feature = "video")]
pub mod video;

#[cfg(any(feature = "texture", feature = "mesh"))]
fn half(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = (bits >> 10) & 31;
    let fraction = u32::from(bits & 1023);
    match exponent {
        0 => (if sign == 0 { 1.0 } else { -1.0 }) * fraction as f32 / 16777216.0,
        31 => f32::from_bits(sign | 0x7f800000 | fraction << 13),
        _ => f32::from_bits(sign | ((u32::from(exponent) + 112) << 23) | fraction << 13),
    }
}

#[cfg(any(
    feature = "texture",
    feature = "mesh",
    feature = "audio",
    feature = "video",
    feature = "shader"
))]
fn uint(value: Option<&unity_asset_core::UnityValue>, field: &str) -> Result<u32> {
    value
        .and_then(|v| v.as_u64())
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| UnityAssetError::invalid_data(format!("invalid or missing {field}")))
}

#[cfg(any(
    feature = "texture",
    feature = "mesh",
    feature = "audio",
    feature = "font",
    feature = "shader",
    feature = "video"
))]
fn bytes(value: Option<&unity_asset_core::UnityValue>) -> Result<Vec<u8>> {
    use unity_asset_core::TypedArray;
    let Some(v) = value else {
        return Ok(Vec::new());
    };
    if let Some(slice) = v.as_raw_bytes() {
        return Ok(slice.to_vec());
    }
    if let Some(a) = v.as_array() {
        return a
            .iter()
            .map(|x| {
                x.as_u64()
                    .and_then(|b| b.try_into().ok())
                    .ok_or_else(|| UnityAssetError::invalid_data("invalid byte"))
            })
            .collect();
    }
    match v.as_typed_array() {
        Some(TypedArray::I8(a)) => Ok(a.iter().map(|&b| b as u8).collect()),
        Some(TypedArray::U16(a)) => Ok(a.iter().flat_map(|n| n.to_le_bytes()).collect()),
        Some(TypedArray::U32(a)) => Ok(a.iter().flat_map(|n| n.to_le_bytes()).collect()),
        Some(TypedArray::I16(a)) => Ok(a.iter().flat_map(|n| n.to_le_bytes()).collect()),
        Some(TypedArray::I32(a)) => Ok(a.iter().flat_map(|n| n.to_le_bytes()).collect()),
        _ => Err(UnityAssetError::type_mismatch("byte buffer", v.kind_name())),
    }
}
