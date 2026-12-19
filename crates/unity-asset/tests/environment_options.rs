#![cfg(any(feature = "builtin-tpk", feature = "unitycn"))]
use unity_asset::*;
fn stripped() -> Vec<u8> {
    let mut meta = b"2020.3.0f1\0".to_vec();
    meta.extend(19i32.to_le_bytes());
    meta.push(0);
    meta.extend(1i32.to_le_bytes());
    meta.extend(49i32.to_le_bytes());
    meta.extend([0, 255, 255]);
    meta.extend([0; 16]);
    meta.extend(1i32.to_le_bytes());
    meta.resize(meta.len().next_multiple_of(4), 0);
    meta.extend((-42i64).to_le_bytes());
    meta.extend([0; 4]);
    meta.extend(16u32.to_le_bytes());
    meta.extend([0; 13]);
    let offset = (20 + meta.len()).next_multiple_of(16);
    let mut bytes = Vec::new();
    for number in [meta.len(), offset + 16, 17, offset] {
        bytes.extend((number as u32).to_be_bytes());
    }
    bytes.extend([0; 4]);
    bytes.extend(meta);
    bytes.resize(offset, 0);
    bytes.extend(b"\x03\0\0\0foo\0\x04\0\0\0text");
    bytes
}
#[cfg(feature = "builtin-tpk")]
#[test]
fn switch_builtin_cache() -> Result<()> {
    let mut env = Environment::new();
    env.load_bytes("text.assets", stripped())?;
    let id = env.objects()?[0];
    assert_eq!(env.get_object(id)?.name(), Some("foo"));
    env.set_use_builtin_tpk(false);
    assert!(env.get_object(id).is_err());
    env.set_use_builtin_tpk(true);
    assert_eq!(env.get_object(id)?.name(), Some("foo"));
    Ok(())
}
#[cfg(feature = "unitycn")]
#[test]
fn unitycn_key_before_loading() -> Result<()> {
    use binary::{ArchiveStorageDecryptor, BinaryReader, CompressionCodec, Endian};
    let key = *b"fixture-key-1234";
    let mut extension = 70u32.to_be_bytes().to_vec();
    extension.extend([
        145, 56, 104, 79, 231, 106, 98, 143, 152, 160, 138, 179, 45, 94, 207, 247,
    ]);
    extension.extend([7; 16]);
    extension.push(0);
    extension.extend([
        252, 114, 240, 74, 211, 43, 191, 47, 203, 90, 213, 152, 139, 122, 150, 205,
    ]);
    extension.extend([9; 16]);
    extension.push(0);
    let storage =
        ArchiveStorageDecryptor::parse(&mut BinaryReader::new(&extension, Endian::Big), Some(key))?;
    let asset = stripped();
    let encrypt = |data: &[u8]| storage.encrypt_block(&CompressionCodec::Lz4.compress(data)?, 0);
    let body = encrypt(&asset)?;
    let mut table = vec![0; 16];
    for number in [1, asset.len(), body.len()] {
        table.extend((number as u32).to_be_bytes());
    }
    table.extend(0x102u16.to_be_bytes());
    table.extend(1u32.to_be_bytes());
    table.extend(0u64.to_be_bytes());
    table.extend((asset.len() as u64).to_be_bytes());
    table.extend(4u32.to_be_bytes());
    table.extend(b"CAB-test\0");
    let info = encrypt(&table)?;
    let mut bundle = b"UnityFS\0\0\0\0\x07\x35.x.x\x002022.3.48f1\0".to_vec();
    let offset = bundle.len();
    bundle.extend([0; 8]);
    bundle.extend((info.len() as u32).to_be_bytes());
    bundle.extend((table.len() as u32).to_be_bytes());
    bundle.extend(0x542u32.to_be_bytes());
    bundle.extend(extension);
    bundle.resize(bundle.len().next_multiple_of(16), 0);
    bundle.extend(info);
    bundle.extend(body);
    let size = bundle.len() as u64;
    bundle[offset..offset + 8].copy_from_slice(&size.to_be_bytes());
    let mut env = Environment::new();
    assert!(env.load_bytes("sample.ab", bundle.clone()).is_err());
    env.set_unitycn_key(Some(key));
    env.load_bytes("sample.ab", bundle)?;
    assert_eq!(env.objects()?[0].path_id(), PathId(-42));
    Ok(())
}
