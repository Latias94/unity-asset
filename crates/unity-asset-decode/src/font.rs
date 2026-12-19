//! Embedded Unity font files.
use crate::{Result, bytes};
use unity_asset_core::UnityClass;
#[derive(Clone, Debug)]
pub struct Font {
    pub name: String,
    pub data: Vec<u8>,
}
impl Font {
    pub fn from_class(class: &UnityClass) -> Result<Self> {
        Ok(Self {
            name: class.name().unwrap_or_default().into(),
            data: bytes(class.get("m_FontData"))?,
        })
    }
    pub fn extension(&self) -> &'static str {
        self.detected_extension().unwrap_or("bin")
    }
    pub fn detected_extension(&self) -> Option<&'static str> {
        match self.data.get(..4)? {
            b"\0\x01\0\0" | b"true" => Some("ttf"),
            b"OTTO" => Some("otf"),
            b"ttcf" => Some("ttc"),
            b"wOFF" => Some("woff"),
            b"wOF2" => Some("woff2"),
            _ => None,
        }
    }
}
#[test]
fn font_containers() {
    let mut c = UnityClass::new(128, "Font");
    c.set("m_Name", "Interface");
    for (magic, ext) in [
        (b"\0\x01\0\0", "ttf"),
        (b"true", "ttf"),
        (b"OTTO", "otf"),
        (b"ttcf", "ttc"),
        (b"wOFF", "woff"),
        (b"wOF2", "woff2"),
    ] {
        c.set("m_FontData", magic.to_vec());
        let f = Font::from_class(&c).unwrap();
        assert_eq!(f.extension(), ext);
        assert_eq!(f.detected_extension(), Some(ext));
        assert_eq!(f.name, "Interface");
        assert_eq!(f.data, magic);
    }
    for data in [b"".as_slice(), b"misc"] {
        c.set("m_FontData", data.to_vec());
        let font = Font::from_class(&c).unwrap();
        assert_eq!(font.extension(), "bin");
        assert_eq!(font.detected_extension(), None);
    }
}
