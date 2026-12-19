use crate::{Error, Result, add};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Endian {
    Little,
    Big,
}
pub(crate) fn aligned(pos: usize, n: usize) -> Result<usize> {
    if !n.is_power_of_two() {
        return Err(Error::invalid_data("invalid alignment"));
    }
    Ok(add(pos, n - 1)? & !(n - 1))
}
#[derive(Clone, Copy)]
pub struct BinaryReader<'a> {
    data: &'a [u8],
    pos: usize,
    pub endian: Endian,
}
macro_rules! numbers {
    ($($t:ident),*) => {$(
        pub fn $t(&mut self) -> Result<$t> {
            let b = self.array()?;
            Ok(match self.endian {
                Endian::Little => $t::from_le_bytes(b),
                Endian::Big => $t::from_be_bytes(b),
            })
        }
    )*};
}
impl<'a> BinaryReader<'a> {
    pub fn new(data: &'a [u8], endian: Endian) -> Self {
        Self {
            data,
            endian,
            pos: 0,
        }
    }
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    pub fn position(&self) -> usize {
        self.pos
    }
    pub(crate) fn eof(&self, n: usize) -> Error {
        Error::out_of_bounds(self.pos as u64, n as u64, self.remaining() as u64)
    }
    pub fn seek(&mut self, pos: usize) -> Result<()> {
        if pos > self.data.len() {
            return Err(self.eof(pos - self.pos));
        }
        self.pos = pos;
        Ok(())
    }
    pub fn align(&mut self, n: usize) -> Result<()> {
        self.seek(aligned(self.pos, n)?)
    }
    pub fn read_slice(&mut self, n: usize) -> Result<&'a [u8]> {
        let start = self.pos;
        if n > self.remaining() {
            return Err(self.eof(n));
        }
        self.pos += n;
        Ok(&self.data[start..self.pos])
    }
    pub fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.read_slice(N)?.try_into().unwrap())
    }
    pub fn cstring(&mut self) -> Result<String> {
        let n = self.data[self.pos..]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| self.eof(self.remaining() + 1))?;
        let s = self.string(n)?;
        self.pos += 1;
        Ok(s)
    }
    pub fn string(&mut self, n: usize) -> Result<String> {
        std::str::from_utf8(self.read_slice(n)?)
            .map(str::to_owned)
            .map_err(|_| Error::format("invalid UTF-8 metadata"))
    }
    pub(crate) fn count(&mut self, min: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        if n > self.remaining() / min {
            return Err(self.eof(n.saturating_mul(min)));
        }
        Ok(n)
    }
    numbers!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);
}
#[cfg(feature = "write")]
pub use output::*;
#[cfg(feature = "write")]
mod output {
    use super::*;
    use std::io::{Cursor, Seek, SeekFrom, Write};
    pub struct BinaryWriter<W = Cursor<Vec<u8>>> {
        inner: W,
        pub endian: Endian,
    }
    impl<W: Write> Write for BinaryWriter<W> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.inner.write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    impl BinaryWriter {
        pub fn new(endian: Endian) -> Self {
            Self::with_stream(Cursor::new(Vec::new()), endian)
        }
        pub fn into_bytes(self) -> Vec<u8> {
            self.inner.into_inner()
        }
    }
    macro_rules! write_numbers {
        ($($t:ident),*) => {$(
            pub fn $t(&mut self, value: $t) -> Result<()> {
                self.write(&match self.endian {
                    Endian::Little => value.to_le_bytes(),
                    Endian::Big => value.to_be_bytes(),
                })
            }
        )*};
    }
    impl<W: Write + Seek> BinaryWriter<W> {
        pub fn with_stream(inner: W, endian: Endian) -> Self {
            Self { inner, endian }
        }
        pub fn into_inner(self) -> W {
            self.inner
        }
        pub fn position(&mut self) -> Result<usize> {
            crate::size(self.inner.stream_position()?)
        }
        pub fn seek(&mut self, p: usize) -> Result<()> {
            self.inner.seek(SeekFrom::Start(p as u64))?;
            Ok(())
        }
        pub fn write(&mut self, b: &[u8]) -> Result<()> {
            self.inner.write_all(b)?;
            Ok(())
        }
        pub fn cstring(&mut self, s: &str) -> Result<()> {
            if s.contains(char::default()) {
                return Err(Error::format("embedded NUL"));
            }
            self.write(s.as_bytes())?;
            self.u8(0)
        }
        pub fn align(&mut self, n: usize) -> Result<()> {
            let p = self.position()?;
            self.zeros(aligned(p, n)? - p)
        }
        pub fn zeros(&mut self, mut n: usize) -> Result<()> {
            while n > 0 {
                let chunk = n.min(4096);
                self.write(&[0; 4096][..chunk])?;
                n -= chunk;
            }
            Ok(())
        }
        write_numbers!(u8, i8, u16, i16, u32, i32, u64, i64, f32, f64);
    }
}
