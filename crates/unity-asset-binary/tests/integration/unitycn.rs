use super::*;
use aes::{
    Aes128,
    cipher::{BlockCipherEncrypt, KeyInit},
};

const KEY: [u8; 16] = *b"fixture-key-1234";

fn encrypted_bundle(asset: &[u8]) -> Result<Vec<u8>> {
    let mut extension = 70u32.to_be_bytes().to_vec();
    let cipher = Aes128::new(&KEY.into());
    let permutation = [
        0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd,
        0xef,
    ];
    for (plain, nonce) in [(permutation, [7; 16]), (*UNITYCN_SIGNATURE, [9; 16])] {
        let mut block = nonce.into();
        cipher.encrypt_block(&mut block);
        extension.extend(plain.iter().zip(block).map(|(a, b)| a ^ b));
        extension.extend(nonce);
        extension.push(0);
    }
    let storage =
        ArchiveStorageDecryptor::parse(&mut BinaryReader::new(&extension, Endian::Big), Some(KEY))?;
    let mut table = vec![0; 16];
    table.extend(2u32.to_be_bytes());
    let mut body = Vec::new();
    for (i, chunk) in asset.chunks(asset.len().div_ceil(2)).enumerate() {
        let compressed = lz4_flex::block::compress(chunk);
        let encrypted = storage.encrypt_block(&compressed, i)?;
        assert_ne!(encrypted, compressed);
        table.extend((chunk.len() as u32).to_be_bytes());
        table.extend((encrypted.len() as u32).to_be_bytes());
        table.extend(0x102u16.to_be_bytes());
        body.extend(encrypted);
    }
    table.extend(1u32.to_be_bytes());
    table.extend(0u64.to_be_bytes());
    table.extend((asset.len() as u64).to_be_bytes());
    table.extend(4u32.to_be_bytes());
    table.extend(b"CAB-test\0");
    let info = storage.encrypt_block(&lz4_flex::block::compress(&table), 0)?;
    let mut bundle = b"UnityFS\0\0\0\0\x07\x35.x.x\x002022.3.48f1\0".to_vec();
    let size_offset = bundle.len();
    bundle.extend([0; 8]);
    bundle.extend((info.len() as u32).to_be_bytes());
    bundle.extend((table.len() as u32).to_be_bytes());
    bundle.extend(0x542u32.to_be_bytes());
    bundle.extend(extension);
    bundle.resize(bundle.len().next_multiple_of(16), 0);
    bundle.extend(info);
    bundle.extend(body);
    let size = bundle.len() as u64;
    bundle[size_offset..size_offset + 8].copy_from_slice(&size.to_be_bytes());
    Ok(bundle)
}

#[test]
fn encrypted_unityfs_requires_supplied_key() -> Result<()> {
    let asset = super::serialized::fixture(22, true);
    let bytes = encrypted_bundle(&asset)?;
    let missing = AssetBundle::from_bytes(bytes.clone())
        .unwrap_err()
        .to_string();
    assert!(missing.contains("UnityCN key missing") && missing.contains("with_unitycn_key"));
    for label in ["key_sig=", "data_sig="] {
        let value = missing
            .split_once(label)
            .unwrap()
            .1
            .split([',', ')'])
            .next()
            .unwrap();
        assert_eq!(value.len(), 32);
        assert!(value.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    let wrong = BundleLimits::default().with_unitycn_key([4; 16]);
    let error = AssetBundle::from_bytes_with_limits(bytes.clone(), wrong).unwrap_err();
    assert!(error.to_string().contains("invalid UnityCN key"));
    let limits = BundleLimits::default().with_unitycn_key(KEY);
    let UnityFile::AssetBundle(bundle) = load_view_with_options(bytes.into(), limits)? else {
        panic!("expected UnityFS")
    };
    assert_eq!(bundle.node_bytes(0)?, asset);
    let file = bundle.serialized_file(0)?;
    assert_eq!(file.objects().len(), 2);
    for id in [8, -42] {
        let h = file.object(id).unwrap();
        let obj = h.read()?;
        assert_eq!(obj.bytes_read, h.raw_data().len());
        assert_eq!(obj.class.get("a").unwrap().as_i64(), Some(id));
    }
    Ok(())
}
