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
        match self.data.get(..4) {
            Some(b"OTTO") => "otf",
            Some(b"ttcf") => "ttc",
            Some(b"wOFF") => "woff",
            Some(b"wOF2") => "woff2",
            _ => "ttf",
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
        (b"misc", "ttf"),
    ] {
        c.set("m_FontData", magic.to_vec());
        let f = Font::from_class(&c).unwrap();
        assert_eq!(f.extension(), ext);
        assert_eq!(f.name, "Interface");
        assert_eq!(f.data, magic);
    }
}
