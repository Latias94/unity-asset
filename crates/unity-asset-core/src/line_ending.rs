//! Line-ending preservation helpers.

/// Line ending style detected from or written to text Unity assets.
///
/// Defaults to `Lf` (Unity's cross-platform canonical format), never platform-dependent CRLF.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }

    /// Detect the first line ending present in `bytes`, falling back to `Lf`.
    pub fn detect(bytes: &[u8]) -> Self {
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                b'\r' => {
                    if bytes.get(i + 1) == Some(&b'\n') {
                        return Self::CrLf;
                    }
                    return Self::Cr;
                }
                b'\n' => return Self::Lf,
                _ => i += 1,
            }
        }
        Self::Lf
    }
}
