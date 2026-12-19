//! UnityCN archive storage for bundles opened with a caller-supplied key.
use crate::{BinaryReader, Error, Result, add};
use aes::{
    Aes128,
    cipher::{BlockCipherEncrypt, KeyInit},
};

pub const UNITYCN_SIGNATURE: &[u8; 16] = b"#$unity3dchina!@";

fn hex16(bytes: &[u8; 16]) -> String {
    let mut output = String::with_capacity(32);
    for byte in bytes {
        output.push_str(&format!("{byte:02x}"));
    }
    output
}

pub struct ArchiveStorageDecryptor {
    index: [u8; 16],
    inverse: [u8; 16],
    substitute: [u8; 16],
}
impl std::fmt::Debug for ArchiveStorageDecryptor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveStorageDecryptor")
            .finish_non_exhaustive()
    }
}
impl ArchiveStorageDecryptor {
    /// Read the 70-byte extension immediately before header alignment.
    pub fn parse(r: &mut BinaryReader, user_key: Option<[u8; 16]>) -> Result<Self> {
        r.u32()?;
        let mut vector = || -> Result<([u8; 16], [u8; 16])> {
            let pair = (r.array()?, r.array()?);
            r.u8()?;
            Ok(pair)
        };
        let data = vector()?;
        let signature = vector()?;
        let user_key = user_key.ok_or_else(|| {
            Error::not_found(format!(
                "UnityCN key missing, supply BundleLimits::with_unitycn_key (key_sig={}, data_sig={})",
                hex16(&signature.0),
                hex16(&data.0)
            ))
        })?;
        let aes = Aes128::new(&user_key.into());
        let unpack = |(mut bytes, key): ([u8; 16], [u8; 16])| {
            let mut block = key.into();
            aes.encrypt_block(&mut block);
            for (b, mask) in bytes.iter_mut().zip(block) {
                *b ^= mask;
            }
            bytes
        };
        if unpack(signature) != *UNITYCN_SIGNATURE {
            return Err(Error::invalid_data(format!(
                "invalid UnityCN key or signature (key_sig={}, data_sig={})",
                hex16(&signature.0),
                hex16(&data.0)
            )));
        }
        let bytes = unpack(data);
        let nibble = |i: usize| (bytes[i / 2] >> (4 * (1 - i % 2))) & 15;
        let index = std::array::from_fn(nibble);
        let mut inverse = [u8::MAX; 16];
        for (i, &v) in index.iter().enumerate() {
            if inverse[v as usize] != u8::MAX {
                return Err(Error::format("invalid UnityCN index permutation"));
            }
            inverse[v as usize] = i as u8;
        }
        let substitute = std::array::from_fn(|i| nibble(16 + i % 4 * 4 + i / 4));
        Ok(Self {
            index,
            inverse,
            substitute,
        })
    }
    pub fn decrypt_block(&self, data: &[u8], block_index: usize) -> Result<Vec<u8>> {
        self.transform(data, block_index, false)
    }
    pub fn encrypt_block(&self, data: &[u8], block_index: usize) -> Result<Vec<u8>> {
        self.transform(data, block_index, true)
    }
    // Each sequence restarts the control-byte counter. Literal bytes are untouched.
    fn transform(&self, data: &[u8], block_index: usize, encrypt: bool) -> Result<Vec<u8>> {
        let mut out = data.to_vec();
        let mut pos = 0;
        let mut sequence = block_index as u8;
        while pos < data.len() {
            let mut counter = sequence;
            sequence = sequence.wrapping_add(1);
            let mut control = |pos: &mut usize| -> Result<u8> {
                let byte = out
                    .get_mut(*pos)
                    .ok_or_else(|| Error::format("truncated UnityCN control byte"))?;
                let shift: u8 = (0..4)
                    .map(|i| self.substitute[4 * i + usize::from((counter >> (2 * i)) & 3)])
                    .sum();
                counter = counter.wrapping_add(1);
                *pos += 1;
                let map = |x: u8| {
                    if encrypt {
                        self.inverse[usize::from((x + shift) & 15)]
                    } else {
                        self.index[x as usize].wrapping_sub(shift) & 15
                    }
                };
                let old = *byte;
                *byte = map(old >> 4) << 4 | map(old & 15);
                Ok(if encrypt { old } else { *byte })
            };
            let token = control(&mut pos)?;
            let mut literals = usize::from(token >> 4);
            if literals == 15 {
                loop {
                    let extra = control(&mut pos)?;
                    literals = add(literals, extra.into())?;
                    if extra != 255 {
                        break;
                    }
                }
            }
            pos = add(pos, literals)?;
            if pos > data.len() {
                return Err(Error::format("truncated UnityCN literals"));
            }
            if pos < data.len() {
                control(&mut pos)?;
                control(&mut pos)?;
                if token & 15 == 15 {
                    while control(&mut pos)? == 255 {}
                }
            }
        }
        Ok(out)
    }
}
