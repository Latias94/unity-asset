#![cfg(feature = "texture")]
use image::RgbaImage;
use unity_asset_core::{UnityClass, UnityValue as V};
use unity_asset_decode::{
    DirResourceResolver, UnityAssetError,
    texture::{TextureFormat::*, *},
};
fn pixel(f: TextureFormat, bytes: &[u8]) -> [u8; 4] {
    decode_texture2d(bytes, 1, 1, f, false)
        .unwrap()
        .get_pixel(0, 0)
        .0
}
#[cfg(feature = "texture-advanced")]
#[test]
fn compressed_channels_are_rgba() {
    assert_eq!(pixel(PVRTC_RGB2, &[0; 32]), [0, 0, 0, 255]);
    assert_eq!(pixel(PVRTC_RGBA4, &[0; 32]), [0, 0, 0, 0]);
    assert_eq!(pixel(DXT1, &[0, 248, 0, 0, 0, 0, 0, 0]), [255, 0, 0, 255]);
    assert_eq!(pixel(BC4, &[203, 0, 0, 0, 0, 0, 0, 0]), [203, 0, 0, 255]);
    assert_eq!(
        pixel(BC5, &[211, 0, 0, 0, 0, 0, 0, 0, 37, 0, 0, 0, 0, 0, 0, 0]),
        [211, 37, 0, 255]
    );
    assert!(decode_texture2d(&[0; 7], 4, 4, DXT1, false).is_err());
}

#[cfg(feature = "texture-advanced")]
#[test]
fn array_graphics_format_selects_astc_layer() {
    let mut class = UnityClass::new(187, "Texture2DArray");
    for (key, value) in [
        ("m_Width", 6),
        ("m_Height", 6),
        ("m_Depth", 2),
        ("m_Format", 134),
    ] {
        class.set(key, V::Int(value));
    }
    let mut data = vec![
        0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255,
    ];
    data.extend([
        0xfc, 0xfd, 255, 255, 255, 255, 255, 255, 0, 0, 0, 0, 255, 255, 255, 255,
    ]);
    class.set("image data", V::Bytes(data));
    let array = Texture2DArray::from_class(&class).unwrap();
    assert_eq!(array.texture.format, ASTC_RGBA_6x6);
    assert_eq!(
        array.decode_layer(0, None).unwrap().get_pixel(5, 5).0,
        [255, 0, 0, 255]
    );
    assert_eq!(
        array.decode_layer(1, None).unwrap().get_pixel(5, 5).0,
        [0, 0, 255, 255]
    );
}
#[test]
fn little_endian_hdr_and_normalized_values() {
    assert_eq!(
        pixel(RGBAHalf, &[0, 60, 0, 56, 1, 126, 0, 64]),
        [255, 128, 0, 255]
    );
    assert_eq!(pixel(RGHalf, &[0, 188, 0, 124]), [0, 255, 0, 255]);
    assert_eq!(pixel(RHalf, &[1, 0]), [0, 0, 0, 255]);
    let float = [1f32, 0.5, -1., f32::NAN]
        .into_iter()
        .flat_map(f32::to_le_bytes)
        .collect::<Vec<_>>();
    assert_eq!(pixel(RGBAFloat, &float), [255, 128, 0, 0]);
    assert_eq!(pixel(RGFloat, &float), [255, 128, 0, 255]);
    assert_eq!(pixel(RFloat, &float), [255, 0, 0, 255]);
    let word = 256u32 | (128 << 9) | (64 << 18) | (16 << 27);
    assert_eq!(pixel(RGB9e5Float, &word.to_le_bytes()), [255, 128, 64, 255]);
    let bytes = [0, 128, 255, 255, 0, 64, 0, 0];
    assert_eq!(pixel(R16, &bytes), [128, 0, 0, 255]);
    assert_eq!(pixel(RG32, &bytes), [128, 255, 0, 255]);
    assert_eq!(pixel(TextureFormat::from(73), &bytes), [128, 255, 64, 255]);
    assert_eq!(pixel(TextureFormat::from(74), &bytes), [128, 255, 64, 0]);
    assert_eq!(pixel(ARGB4444, &[0x34, 0x12]), [34, 51, 68, 17]);
}
#[test]
fn encoders_write_unity_order_and_flip_rows() {
    let img = RgbaImage::from_raw(1, 2, vec![255, 0, 0, 17, 0, 255, 255, 204]).unwrap();
    for (format, bytes, top, bottom) in [
        (
            RGBA32,
            vec![0, 255, 255, 204, 255, 0, 0, 17],
            [255, 0, 0, 17],
            [0, 255, 255, 204],
        ),
        (
            BGRA32,
            vec![255, 255, 0, 204, 0, 0, 255, 17],
            [255, 0, 0, 17],
            [0, 255, 255, 204],
        ),
        (
            ARGB32,
            vec![204, 0, 255, 255, 17, 255, 0, 0],
            [255, 0, 0, 17],
            [0, 255, 255, 204],
        ),
        (
            RGB24,
            vec![0, 255, 255, 255, 0, 0],
            [255, 0, 0, 255],
            [0, 255, 255, 255],
        ),
        (
            RGB565,
            vec![255, 7, 0, 248],
            [255, 0, 0, 255],
            [0, 255, 255, 255],
        ),
        (
            RGBA4444,
            vec![252, 15, 1, 240],
            [255, 0, 0, 17],
            [0, 255, 255, 204],
        ),
        (
            Alpha8,
            vec![204, 17],
            [255, 255, 255, 17],
            [255, 255, 255, 204],
        ),
        (R8, vec![0, 255], [255, 0, 0, 255], [0, 0, 0, 255]),
        (R16, vec![0, 0, 255, 255], [255, 0, 0, 255], [0, 0, 0, 255]),
        (
            RG16,
            vec![0, 255, 255, 0],
            [255, 0, 0, 255],
            [0, 255, 0, 255],
        ),
    ] {
        let encoded = encode_texture2d(&img, format, true).unwrap();
        assert_eq!(encoded, bytes);
        let decoded = decode_texture2d(&encoded, 1, 2, format, true).unwrap();
        assert_eq!(decoded.get_pixel(0, 0).0, top);
        assert_eq!(decoded.get_pixel(0, 1).0, bottom);
    }
    assert!(matches!(
        encode_texture2d(&img, DXT1, false),
        Err(UnityAssetError::Unsupported(_))
    ));
    assert!(matches!(
        decode_texture2d(&[], 1, 1, YUY2, false),
        Err(UnityAssetError::Unsupported(_))
    ));
    assert_eq!(DXT1.can_decode(), cfg!(feature = "texture-advanced"));
    assert!(decode_texture2d(&[1, 2], 1, 1, RGBA32, false).is_err());
}
#[test]
fn streamed_array_reads_only_requested_layer() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("array.resS"), [42, 1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let resolver = DirResourceResolver::new(dir.path());
    let mut c = UnityClass::new(187, "Texture2DArray");
    for (key, n) in [
        ("m_Width", 1),
        ("m_Height", 1),
        ("m_Depth", 2),
        ("m_GraphicsFormat", 8),
    ] {
        c.set(key, V::Int(n));
    }
    c.set(
        "m_StreamData",
        V::object(
            [
                ("offset".into(), V::UInt(1)),
                ("size".into(), V::UInt(8)),
                ("path".into(), V::String("array.resS".into())),
            ]
            .into(),
        ),
    );
    let array = Texture2DArray::from_class(&c).unwrap();
    assert_eq!(array.layer_data(0, Some(&resolver)).unwrap(), [1, 2, 3, 4]);
    assert_eq!(
        array.decode_layer(1, Some(&resolver)).unwrap().into_raw(),
        [5, 6, 7, 8]
    );
    assert!(array.layer_data(2, Some(&resolver)).is_err());
}
#[cfg(feature = "sprite")]
#[test]
fn cropped_alpha_and_packed_orientation() {
    use unity_asset_core::PPtr;
    use unity_asset_decode::sprite::*;
    let texture = RgbaImage::from_fn(3, 3, |x, y| image::Rgba([(3 * y + x) as u8, 0, 0, 255]));
    let alpha = RgbaImage::from_fn(3, 3, |x, y| {
        image::Rgba([(3 * y + x + 50) as u8, 0, 0, 255])
    });
    let mut data = SpriteAtlasData {
        texture: PPtr::new(0, 1),
        alpha_texture: Some(PPtr::new(0, -1)),
        texture_rect: Rect {
            x: 0.,
            y: 0.,
            width: 3.,
            height: 2.,
        },
        texture_rect_offset: [0.; 2],
        settings_raw: 0,
    };
    assert!(data.crop(&texture, None).is_err());
    for (rotation, expected) in [
        (0, [3, 4, 5, 6, 7, 8]),
        (1, [5, 4, 3, 8, 7, 6]),
        (2, [6, 7, 8, 3, 4, 5]),
        (3, [8, 7, 6, 5, 4, 3]),
        (4, [5, 8, 4, 7, 3, 6]),
    ] {
        data.settings_raw = 67 | (rotation << 2);
        let crop = data.crop(&texture, Some(&alpha)).unwrap();
        assert_eq!(
            crop.dimensions(),
            if rotation == 4 { (2, 3) } else { (3, 2) }
        );
        assert_eq!(
            crop.into_raw(),
            expected
                .into_iter()
                .flat_map(|v| [v, 0, 0, v + 50])
                .collect::<Vec<_>>()
        );
    }
}

#[test]
fn array_format_numbering_depends_on_version() {
    let mut c = UnityClass::new(187, "Texture2DArray");
    for (key, n) in [
        ("m_Width", 1),
        ("m_Height", 1),
        ("m_Depth", 2),
        ("m_Format", 5),
    ] {
        c.set(key, n);
    }
    c.set("image data", V::Bytes(vec![23, 47]));
    let array = Texture2DArray::from_class(&c).unwrap();
    assert_eq!(array.texture.format, R8);
    for (index, red) in [(0, 23), (1, 47)] {
        assert_eq!(
            array.decode_layer(index, None).unwrap().into_raw(),
            [red, 0, 0, 255]
        );
    }
    c.set("image data", V::Bytes((1..=8).collect()));
    let legacy = Texture2DArray::from_class_with_version(&c, "2018.4.0f1").unwrap();
    assert_eq!(legacy.texture.format, ARGB32);
    assert_eq!(
        legacy.decode_layer(1, None).unwrap().into_raw(),
        [6, 7, 8, 5]
    );
    c.set("m_Format", 8);
    let array = Texture2DArray::from_class_with_version(&c, "2019.1.0f1").unwrap();
    assert_eq!(array.texture.format, RGBA32);
    assert_eq!(
        array.decode_layer(0, None).unwrap().into_raw(),
        [1, 2, 3, 4]
    );
    assert_eq!(
        array.decode_layer(1, None).unwrap().into_raw(),
        [5, 6, 7, 8]
    );
}

#[cfg(feature = "texture-advanced")]
#[test]
fn bc3_four_colors_and_both_alpha_palettes() {
    // RGB selectors 2 and 3. Alpha selectors 2, 3, 6, 7.
    let mut b = [0u8; 16];
    b[2..4].copy_from_slice(&0x0f9au16.to_le_bytes());
    b[12] = 0xee;
    b[1] = 250;
    b[10..12].fill(255);
    let img = decode_texture2d(&b, 4, 1, DXT5, false).unwrap();
    assert_eq!(
        img.into_raw(),
        [
            85, 85, 85, 50, 170, 170, 170, 100, 85, 85, 85, 0, 170, 170, 170, 255
        ]
    );
    b[..2].copy_from_slice(&[210, 0]);
    b[8..12].copy_from_slice(&[0, 248, 31, 0]); // red > blue
    let img = decode_texture2d(&b, 4, 1, DXT5, false).unwrap();
    assert_eq!(
        img.into_raw(),
        [
            170, 0, 85, 180, 85, 0, 170, 150, 170, 0, 85, 60, 85, 0, 170, 30
        ]
    );
}
