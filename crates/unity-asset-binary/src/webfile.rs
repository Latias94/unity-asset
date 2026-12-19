use crate::{
    BinaryReader, CompressionCodec as Codec, DataView, DirectoryNode, Endian, Error, Result, add,
    check_limit,
};
#[derive(Debug)]
pub struct WebFile {
    pub signature: String,
    pub compression: Codec,
    files: Vec<DirectoryNode>,
    data: DataView,
}
fn valid(s: &[u8]) -> bool {
    s.starts_with(b"UnityWebData") || s.starts_with(b"TuanjieWebData")
}
/// Brotli has no magic. Bound both compressed input and decoded output during discovery.
pub(crate) fn brotli_prefix(bytes: &[u8]) -> bool {
    use std::io::Read;
    if bytes.len() < 4 {
        return false;
    }
    let mut decoder = brotli::Decompressor::new(&bytes[..bytes.len().min(64)], 64);
    let mut header = [0; 18];
    decoder.read_exact(&mut header[..16]).is_ok()
        && (header.starts_with(b"UnityWebData1.0\0")
            || (header.starts_with(b"TuanjieWebData1.")
                && decoder.read_exact(&mut header[16..]).is_ok()
                && &header[16..] == b"0\0"))
}
impl WebFile {
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        Self::from_view(data.into())
    }
    pub fn from_view(view: DataView) -> Result<Self> {
        let compression = if valid(&view) {
            Codec::None
        } else if view.starts_with(&[31, 139]) {
            Codec::Gzip
        } else {
            Codec::Brotli
        };
        let data = if compression == Codec::None {
            view
        } else {
            compression
                .decode(&view, None, crate::compression::MAX_OUTPUT, false)?
                .into()
        };
        if !valid(&data) {
            return Err(Error::format("invalid WebFile signature"));
        }
        let mut r = BinaryReader::new(&data, Endian::Little);
        let signature = r.cstring()?;
        let header = r.u32()? as usize;
        let mut r = BinaryReader::new(
            data.get(r.position()..header)
                .ok_or_else(|| Error::format("invalid WebFile header length"))?,
            Endian::Little,
        );
        let mut files = vec![];
        while r.remaining() != 0 {
            let offset = r.u32()? as usize;
            let size = r.u32()? as usize;
            let len = check_limit("path length", r.u32()? as usize, 16384)?;
            let name = r.string(len)?;
            if offset < header || add(offset, size)? > data.len() {
                return Err(Error::format("invalid WebFile entry range"));
            }
            files.push(DirectoryNode {
                name,
                offset,
                size,
                flags: 0,
            })
        }
        Ok(Self {
            signature,
            files,
            compression,
            data,
        })
    }
    pub fn files(&self) -> &[DirectoryNode] {
        &self.files
    }
    pub fn entry(&self, i: usize) -> Result<DataView> {
        let n = self
            .files
            .get(i)
            .ok_or_else(|| Error::not_found("WebFile entry"))?;
        self.data.subview(n.offset..add(n.offset, n.size)?)
    }
}
#[cfg(feature = "write")]
pub use writer::*;
#[cfg(feature = "write")]
mod writer {
    use super::*;
    use crate::{BinaryWriter, narrow};
    use std::collections::HashMap;
    #[derive(Default)]
    pub struct WebFileEdits {
        by_index: HashMap<usize, Vec<u8>>,
        added: Vec<(String, Vec<u8>)>,
    }
    impl WebFileEdits {
        pub fn new() -> Self {
            Self::default()
        }
        pub fn replace(&mut self, index: usize, data: Vec<u8>) {
            self.by_index.insert(index, data);
        }
        pub fn add(&mut self, name: impl Into<String>, data: Vec<u8>) {
            self.added.push((name.into(), data))
        }
    }
    #[derive(Debug, Clone, Copy)]
    pub enum WebFilePacker {
        Original,
        None,
        Gzip,
        Brotli,
    }
    struct Segments<'a>(std::collections::VecDeque<&'a [u8]>);
    impl std::io::Read for Segments<'_> {
        fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
            while let Some(bytes) = self.0.front_mut() {
                if !bytes.is_empty() {
                    return bytes.read(dst);
                }
                self.0.pop_front();
            }
            Ok(0)
        }
    }
    pub struct WebFileWriter;
    impl WebFileWriter {
        pub fn save(
            web: &WebFile,
            edits: &WebFileEdits,
            packer: WebFilePacker,
            signature: Option<&str>,
        ) -> Result<Vec<u8>> {
            let mut out = Vec::new();
            Self::write_to(web, edits, packer, signature, &mut out)?;
            Ok(out)
        }
        pub fn write_to(
            web: &WebFile,
            edits: &WebFileEdits,
            packer: WebFilePacker,
            signature: Option<&str>,
            mut out: impl std::io::Write,
        ) -> Result<()> {
            let sig = signature.unwrap_or(&web.signature);
            if !valid(sig.as_bytes()) {
                return Err(Error::format("invalid WebFile signature"));
            }
            if edits.by_index.keys().any(|&i| i >= web.files.len()) {
                return Err(Error::not_found("WebFile entry"));
            }
            let mut files = vec![];
            for (i, f) in web.files.iter().enumerate() {
                files.push((
                    &f.name,
                    edits
                        .by_index
                        .get(&i)
                        .map(Vec::as_slice)
                        .unwrap_or(&web.data[f.offset..f.offset + f.size]),
                ))
            }
            files.extend(edits.added.iter().map(|(s, b)| (s, b.as_slice())));
            let mut w = BinaryWriter::new(Endian::Little);
            w.cstring(sig)?;
            let mut pos = files
                .iter()
                .try_fold(sig.len() + 5, |pos, (s, _)| add(pos, s.len() + 12))?;
            w.u32(narrow(pos)?)?;
            for (s, b) in &files {
                check_limit("path length", s.len(), 16384)?;
                w.u32(narrow(pos)?)?;
                w.u32(narrow(b.len())?)?;
                w.u32(narrow(s.len())?)?;
                w.write(s.as_bytes())?;
                pos = add(pos, b.len())?
            }
            let header = w.into_bytes();
            let emit = |writer: &mut dyn std::io::Write| -> Result<()> {
                writer.write_all(&header)?;
                for (_, b) in &files {
                    writer.write_all(b)?
                }
                Ok(())
            };
            let codec = match packer {
                WebFilePacker::Original => web.compression,
                WebFilePacker::None => Codec::None,
                WebFilePacker::Brotli => Codec::Brotli,
                WebFilePacker::Gzip => Codec::Gzip,
            };
            match codec {
                Codec::None => emit(&mut out),
                Codec::Gzip => {
                    let mut encoder =
                        flate2::write::GzEncoder::new(out, flate2::Compression::best());
                    emit(&mut encoder)?;
                    encoder.finish()?;
                    Ok(())
                }
                Codec::Brotli => {
                    let mut input = Segments(
                        std::iter::once(header.as_slice())
                            .chain(files.iter().map(|(_, b)| *b))
                            .collect(),
                    );
                    brotli::BrotliCompress(
                        &mut input,
                        &mut out,
                        &brotli::enc::BrotliEncoderParams {
                            quality: 6,
                            ..Default::default()
                        },
                    )?;
                    Ok(())
                }
                _ => Err(Error::unsupported("WebFile compression")),
            }
        }
    }
}
