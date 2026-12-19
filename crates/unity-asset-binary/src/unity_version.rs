use crate::{Error, Result};
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnityVersion {
    pub major: u16,
    pub minor: u16,
    pub build: u16,
    pub channel: Option<char>,
    pub type_number: u8,
    pub postfix: String,
}
impl UnityVersion {
    pub fn parse(s: &str) -> Result<Self> {
        let bad = || Error::format(format!("invalid Unity version {s:?}"));
        let mut parts = s.splitn(3, '.');
        let major = parts.next().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
        let minor = parts.next().and_then(|s| s.parse().ok()).ok_or_else(bad)?;
        let rest = parts.next().ok_or_else(bad)?;
        let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
        let (build, rest) = rest.split_at(digits(rest));
        let build = build.parse().map_err(|_| bad())?;
        let channel = rest.chars().next().filter(char::is_ascii_alphabetic);
        let rest = &rest[usize::from(channel.is_some())..];
        let (n, postfix) = rest.split_at(digits(rest));
        let type_number = if n.is_empty() {
            0
        } else {
            n.parse().map_err(|_| bad())?
        };
        Ok(Self {
            major,
            minor,
            build,
            channel,
            type_number,
            postfix: postfix.into(),
        })
    }
    pub fn supports_unity_fs(&self) -> bool {
        (self.major, self.minor) >= (5, 3)
    }
    pub fn packed(&self) -> u64 {
        let kind = match self.channel.unwrap_or('f').to_ascii_lowercase() {
            'a' => 0,
            'b' => 1,
            'c' => 2,
            'f' => 3,
            'p' => 4,
            'x' => 5,
            _ => 255,
        };
        (u64::from(self.major) << 48)
            | (u64::from(self.minor) << 32)
            | (u64::from(self.build) << 16)
            | (kind << 8)
            | u64::from(self.type_number)
    }
}
