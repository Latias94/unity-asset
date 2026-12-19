use crate::{BinaryReader, Error, Result, UnityVersion};
#[derive(Clone, Debug)]
pub struct BundleHeader {
    pub signature: String,
    pub version: u32,
    pub unity_version: String,
    pub unity_revision: String,
    pub flags: u32,
    pub extra: u8,
    pub hash: [u8; 16],
    pub crc: u32,
}
impl BundleHeader {
    pub fn parse(r: &mut BinaryReader) -> Result<Self> {
        let signature = r.cstring()?;
        let version = r.u32()?;
        match signature.as_str() {
            "UnityFS" if (6..=9).contains(&version) => {}
            "UnityRaw" | "UnityWeb" if (1..=6).contains(&version) => {}
            _ => return Err(Error::unsupported(format!("bundle {signature} v{version}"))),
        }
        Ok(Self {
            signature,
            version,
            unity_version: r.cstring()?,
            unity_revision: r.cstring()?,
            flags: 0,
            extra: 0,
            hash: [0; 16],
            crc: 0,
        })
    }
    fn revision(&self) -> (u16, u16, u16) {
        UnityVersion::parse(&self.unity_revision)
            .or_else(|_| UnityVersion::parse(&self.unity_version))
            .map(|v| (v.major, v.minor, v.build))
            .unwrap_or_default()
    }
    pub fn aligned_header(&self) -> bool {
        let (y, m, b) = self.revision();
        self.version >= 7 || y == 2019 && (m, b) >= (4, 15)
    }
    pub fn encryption_mask(&self) -> u32 {
        let (y, m, b) = self.revision();
        let old = match y {
            0..2020 => true,
            2020 => (m, b) < (3, 34),
            2021 => (m, b) < (3, 2),
            2022 => (m, b) < (1, 1),
            _ => false,
        };
        if old { 0x200 } else { 0x1400 }
    }
    pub fn padded(&self) -> bool {
        self.encryption_mask() != 0x200 && self.flags & 0x200 != 0
    }
}
