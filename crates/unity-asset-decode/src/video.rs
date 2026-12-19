//! Streamed or embedded video container extraction.
use crate::{ResourceResolver, Result, StreamingInfo, UnityAssetError as Error, bytes, uint};
use std::borrow::Cow;
use unity_asset_core::UnityClass;
#[derive(Clone, Debug)]
pub struct VideoClip {
    pub name: String,
    pub original_path: String,
    pub external_resources: StreamingInfo,
    pub width: u32,
    pub height: u32,
    pub frame_rate: f64,
    pub frame_count: u64,
    pub video_data: Vec<u8>,
}
impl VideoClip {
    pub fn from_class(c: &UnityClass) -> Result<Self> {
        let field = |key, alias| {
            c.get(key)
                .or_else(|| c.get(alias))
                .map_or(Ok(0), |value| uint(Some(value), key))
        };
        Ok(Self {
            name: c.name().unwrap_or_default().into(),
            original_path: c
                .get("m_OriginalPath")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .into(),
            external_resources: StreamingInfo::parse(
                c.get("m_ExternalResources")
                    .or_else(|| c.get("m_StreamData")),
            )?,
            width: field("Width", "m_Width")?,
            height: field("Height", "m_Height")?,
            frame_rate: c.get("m_FrameRate").and_then(|v| v.as_f64()).unwrap_or(0.),
            frame_count: c.get("m_FrameCount").and_then(|v| v.as_u64()).unwrap_or(0),
            video_data: bytes(c.get("m_VideoData").or_else(|| c.get("m_Data")))?,
        })
    }
    pub fn data(&self, resolver: Option<&dyn ResourceResolver>) -> Result<Cow<'_, [u8]>> {
        let data = self.external_resources.data(&self.video_data, resolver)?;
        if data.is_empty() {
            return Err(Error::not_found("empty VideoClip"));
        }
        Ok(data)
    }
    pub fn extension(&self, data: &[u8]) -> &str {
        if data.get(4..8) == Some(b"ftyp") {
            return if data.get(8..12) == Some(b"qt  ") {
                "mov"
            } else {
                "mp4"
            };
        }
        if data.starts_with(b"\x1a\x45\xdf\xa3") {
            return "webm";
        }
        if data.starts_with(b"OggS") {
            return "ogv";
        }
        if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"AVI ") {
            return "avi";
        }
        self.original_path
            .rsplit_once('.')
            .map(|(_, s)| s)
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("bin")
    }
}
#[test]
fn video_dimensions_and_large_stream_metadata() {
    use unity_asset_core::UnityValue;
    let mut class = UnityClass::new(329, "VideoClip");
    class.set("Width", 1920);
    class.set("Height", 1080);
    class.set("m_Width", 0);
    class.set("m_Height", 0);
    let size = (1u64 << 32) + 17;
    class.set(
        "m_ExternalResources",
        UnityValue::object(
            [
                ("m_Source".into(), "movie.resource".into()),
                ("m_Size".into(), size.into()),
            ]
            .into(),
        ),
    );
    let clip = VideoClip::from_class(&class).unwrap();
    assert_eq!((clip.width, clip.height), (1920, 1080));
    assert_eq!(clip.external_resources.size, size);
    assert!(clip.external_resources.is_streamed());
}
#[test]
fn video_stream_and_signatures() {
    use unity_asset_core::UnityValue as V;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("movie.resource"), b"xx0000ftypqt  ").unwrap();
    let mut c = UnityClass::new(329, "VideoClip");
    c.set("m_OriginalPath", "movie.m4v");
    c.set("m_FrameRate", 29.97);
    c.set("m_FrameCount", 1u64 << 33);
    c.set("m_Width", 640);
    c.set("m_Height", 480);
    c.set(
        "m_ExternalResources",
        V::object(
            [
                ("m_Source".into(), "movie.resource".into()),
                ("m_Offset".into(), 2.into()),
                ("m_Size".into(), 12.into()),
            ]
            .into(),
        ),
    );
    let clip = VideoClip::from_class(&c).unwrap();
    assert_eq!(
        (clip.width, clip.height, clip.frame_rate, clip.frame_count),
        (640, 480, 29.97, 1u64 << 33)
    );
    let data = clip
        .data(Some(&crate::DirResourceResolver::new(dir.path())))
        .unwrap();
    assert_eq!(data.as_ref(), b"0000ftypqt  ");
    assert_eq!(clip.extension(&data), "mov");
    for (data, ext) in [
        (b"0000ftypisom".as_slice(), "mp4"),
        (b"RIFF0000AVI ", "avi"),
        (b"OggS", "ogv"),
        (b"\x1a\x45\xdf\xa3", "webm"),
        (b"?", "m4v"),
    ] {
        assert_eq!(clip.extension(data), ext)
    }
}
