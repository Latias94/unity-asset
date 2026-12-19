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
    #[cfg(not(feature = "texture-encode"))]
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

#[cfg(feature = "texture-advanced")]
#[test]
fn wire_formats_and_explicit_alpha() {
    assert_eq!(
        TextureFormat::ALL.iter().filter(|f| f.can_decode()).count(),
        76
    );
    assert_eq!(pixel(TextureFormat::from(8), &[3, 2, 1]), [1, 2, 3, 255]);
    assert_eq!(
        pixel(
            ARGBFloat,
            &[0.5f32, 1., 0., 0.25]
                .into_iter()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>()
        ),
        [255, 0, 64, 128]
    );
    assert_eq!(
        pixel(
            TextureFormat::from(11),
            &[5, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 248, 3, 0, 0, 0]
        ),
        [170, 0, 0, 85]
    );
    assert_eq!(
        pixel(ATC_RGB4, &[0, 124, 0, 0, 0, 0, 0, 0]),
        [255, 0, 0, 255]
    );
    assert_eq!(
        pixel(
            ATC_RGBA8,
            &[51, 0, 0, 0, 0, 0, 0, 0, 31, 0, 0, 0, 0, 0, 0, 0]
        ),
        [0, 0, 255, 51]
    );
    assert_eq!(pixel(ETC_RGB4_3DS, &[0; 8]), [2, 2, 2, 255]);
    for i in 0..8 {
        let bytes = if i < 4 {
            vec![128, 0, 127, 192]
        } else {
            vec![0, 128, 0, 0, 255, 127, 0, 192]
        };
        let mut p = [0, 0, 0, 255];
        let n = (i % 4 + 1) as usize;
        p[..n].copy_from_slice(&[0, 128, 255, 64][..n]);
        assert_eq!(pixel(TextureFormat::from(75 + i), &bytes), p);
    }
    assert_eq!(
        pixel(EAC_R, &[100, 16, 0xe0, 0, 0, 0, 0, 0]),
        [114, 0, 0, 255]
    );
}
#[cfg(all(feature = "texture-advanced", feature = "texture-encode"))]
#[test]
fn compressed_gradient_and_edges() {
    let img = RgbaImage::from_fn(51, 39, |x, y| {
        image::Rgba([
            (5 * x) as u8,
            (6 * y) as u8,
            if x < 25 { 35 } else { 220 },
            if y < 19 { 0 } else { 255 },
        ])
    });
    for f in [
        DXT1,
        DXT5,
        BC4,
        BC5,
        BC6H,
        BC7,
        ETC_RGB4,
        ETC2_RGB,
        ETC2_RGBA1,
        ETC2_RGBA8,
        EAC_R,
        EAC_R_SIGNED,
        EAC_RG,
        EAC_RG_SIGNED,
        ASTC_RGB_4x4,
        ASTC_RGB_5x5,
        ASTC_RGB_6x6,
        ASTC_RGB_8x8,
        ASTC_RGB_10x10,
        ASTC_RGB_12x12,
        ASTC_RGBA_4x4,
        ASTC_RGBA_5x5,
        ASTC_RGBA_6x6,
        ASTC_RGBA_8x8,
        ASTC_RGBA_10x10,
        ASTC_RGBA_12x12,
    ] {
        assert!(f.can_encode());
        let (encoded, format) = encode_texture_image(&img, f, &Default::default()).unwrap();
        assert_eq!(format, f);
        let decoded = decode_texture2d(&encoded, 51, 39, f, true).unwrap();
        assert_eq!(decoded.dimensions(), img.dimensions());
        if f == ETC2_RGBA1 {
            assert!(
                decoded
                    .pixels()
                    .zip(img.pixels())
                    .all(|(a, b)| a[3] == b[3])
            );
        }
        let n = match f {
            BC4 | EAC_R | EAC_R_SIGNED => 1,
            BC5 | EAC_RG | EAC_RG_SIGNED => 2,
            DXT5 | BC7 | ETC2_RGBA1 | ETC2_RGBA8 => 4,
            _ if f as i32 >= 54 => 4,
            _ => 3,
        };
        for c in 0..n {
            let mut sum = 0.;
            let mut count = 0.;
            for (a, b) in img.pixels().zip(decoded.pixels()) {
                if f == ETC2_RGBA1 && a[3] == 0 && c < 3 {
                    continue;
                }
                sum += a[c].abs_diff(b[c]) as f32;
                count += 1.;
            }
            let mae = sum / count;
            assert!(mae < 20., "{f:?} channel {c} MAE {mae}");
        }
    }
}
#[cfg(all(feature = "texture-advanced", feature = "texture-encode"))]
#[test]
fn platform_layout_roundtrip() {
    let img = RgbaImage::from_fn(37, 29, |x, y| {
        image::Rgba([(x * 6) as u8, (y * 8) as u8, 31, 255])
    });
    for (platform, f) in [
        (38, RGBA32),
        (38, BC7),
        (38, ASTC_RGBA_6x6),
        (11, RGB565),
        (11, DXT1),
        (11, DXT5),
    ] {
        let mut blob = vec![0; 12];
        blob[8] = 1;
        let options = TextureEncodeOptions {
            flip: true,
            platform,
            platform_blob: Some(blob.clone()),
        };
        let (bytes, _) = encode_texture_image(&img, f, &options).unwrap();
        let linear = encode_texture2d(&img, f, true).unwrap();
        assert_ne!(bytes, linear);
        let mut class = UnityClass::new(28, "Texture2D");
        for (key, n) in [
            ("m_Width", 37),
            ("m_Height", 29),
            ("m_TextureFormat", f as i32),
        ] {
            class.set(key, V::Int(n.into()));
        }
        class.set("m_PlatformBlob", V::Bytes(blob));
        class.set("image data", V::Bytes(bytes));
        let decoded = Texture2D::from_class(&class)
            .unwrap()
            .with_platform(platform)
            .decode_to_image(None)
            .unwrap();
        assert_eq!(decoded, decode_texture2d(&linear, 37, 29, f, true).unwrap());
    }
}

#[cfg(feature = "sprite")]
#[test]
fn legacy_sprite_requires_and_masks_tight_geometry() {
    use unity_asset_core::{PPtr, TypedArray};
    use unity_asset_decode::{UnityAssetError, sprite::Sprite};
    fn obj<const N: usize>(entries: [(&str, V); N]) -> V {
        V::object(
            entries
                .into_iter()
                .map(|(key, value)| (key.into(), value))
                .collect(),
        )
    }
    let rect = obj([
        ("x", 0.into()),
        ("y", 0.into()),
        ("width", 4.into()),
        ("height", 4.into()),
    ]);
    let vertex = |horizontal: i32, vertical: i32| {
        obj([
            (
                "pos",
                obj([
                    ("x", (horizontal * 4 - 2).into()),
                    ("y", (vertical * 4 - 2).into()),
                    ("z", 0.into()),
                ]),
            ),
            (
                "uv",
                obj([("x", horizontal.into()), ("y", vertical.into())]),
            ),
        ])
    };
    let texture = RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
    let mut class = UnityClass::new(213, "Sprite");
    class.set("m_Rect", rect.clone());
    class.set("m_PixelsToUnits", 1);
    for indices in [
        V::Array(vec![0.into(), 1.into(), 2.into()]),
        V::typed_array(TypedArray::U16(vec![0, 1, 2])),
    ] {
        class.set(
            "m_RD",
            obj([
                ("texture", PPtr::new(0, 1).to_unity_value()),
                ("textureRect", rect.clone()),
                ("settingsRaw", 1.into()),
                (
                    "vertices",
                    V::Array(vec![vertex(0, 0), vertex(1, 0), vertex(0, 1)]),
                ),
                ("indices", indices),
            ]),
        );
        let sprite = Sprite::from_class(&class).unwrap();
        let output = sprite.decode_to_image(None, |_| Ok(&texture)).unwrap();
        assert_eq!(output.get_pixel(0, 3).0, [10, 20, 30, 255]);
        assert_eq!(output.get_pixel(3, 0)[3], 0);
    }
    class.set(
        "m_RD",
        obj([
            ("texture", PPtr::new(0, 1).to_unity_value()),
            ("textureRect", rect),
            ("settingsRaw", 1.into()),
        ]),
    );
    let sprite = Sprite::from_class(&class).unwrap();
    assert!(matches!(sprite.decode_to_image(None, |_| Ok(&texture)),
        Err(UnityAssetError::Unsupported(message)) if message == "tight-packed sprite is missing render mesh geometry"));
}

#[cfg(feature = "sprite")]
#[test]
fn tight_triangle_masks_and_interpolates_atlas_uvs() {
    use unity_asset_core::PPtr;
    use unity_asset_decode::sprite::Sprite;
    fn obj<const N: usize>(entries: [(&str, V); N]) -> V {
        V::object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }
    let rect = obj([
        ("x", V::Int(0)),
        ("y", V::Int(0)),
        ("width", V::Int(4)),
        ("height", V::Int(4)),
    ]);
    let img = RgbaImage::from_fn(8, 4, |x, y| {
        image::Rgba([20 * x as u8, 10 * y as u8, 55, 255])
    });
    for affine in [false, true] {
        let mut c = UnityClass::new(213, "Sprite");
        c.set("m_Rect", rect.clone());
        c.set("m_PixelsToUnits", V::Int(2));
        c.set("m_Pivot", obj([("x", V::Float(0.5)), ("y", V::Float(0.5))]));
        let ch = |d, o| {
            obj([
                ("dimension", V::Int(d)),
                ("format", V::Int(0)),
                ("stream", V::Int(0)),
                ("offset", V::Int(o)),
            ])
        };
        let mut channels = vec![ch(3, 0)];
        if affine {
            channels.resize(4, ch(0, 0));
            channels.push(ch(2, 12));
        }
        let mut bytes = vec![];
        for p in [
            [-1f32, -1., 0., 1., 0.],
            [1., -1., 0., 0.5, 0.],
            [-1., 1., 0., 1., 1.],
        ] {
            bytes.extend(
                p.into_iter()
                    .take(if affine { 5 } else { 3 })
                    .flat_map(f32::to_le_bytes),
            );
        }
        let vertex = obj([
            ("m_VertexCount", V::Int(3)),
            ("m_Channels", V::Array(channels)),
            ("m_DataSize", V::Bytes(bytes)),
        ]);
        c.set(
            "m_RD",
            obj([
                ("texture", PPtr::new(0, 1).to_unity_value()),
                ("textureRect", rect.clone()),
                ("settingsRaw", V::Int(1)),
                ("m_VertexData", vertex),
                (
                    "m_SubMeshes",
                    V::Array(vec![obj([("indexCount", V::Int(3))])]),
                ),
                ("m_IndexBuffer", V::Bytes(vec![0, 0, 1, 0, 2, 0])),
            ]),
        );
        let out = Sprite::from_class(&c)
            .unwrap()
            .decode_to_image(None, |_| Ok(&img))
            .unwrap();
        assert_eq!(out.dimensions(), (4, 4));
        assert_eq!(
            out.get_pixel(1, 3).0,
            [if affine { 120 } else { 20 }, 30, 55, 255]
        );
        assert_eq!(out.get_pixel(3, 0)[3], 0);
    }
}

#[test]
fn tegra_gob_order_and_padding() {
    use swizzle::*;
    let (w, h) = get_padded_texture_size(21, 11, 4, 1, 2).unwrap();
    assert_eq!((w, h), (32, 16));
    let data: Vec<u8> = (0..128).flat_map(|i| [i; 16]).collect();
    let tiled = swizzle(&data, w, h, 4, 1, 2).unwrap();
    assert_eq!(
        tiled
            .iter()
            .step_by(16)
            .take(8)
            .copied()
            .collect::<Vec<_>>(),
        [0, 8, 1, 9, 16, 24, 17, 25]
    );
    assert_eq!(tiled[512], 64);
    assert_eq!(tiled[1024], 4);
    assert_eq!(deswizzle(&tiled, w, h, 4, 1, 2).unwrap(), data);
    assert!(deswizzle(&tiled[..130], w, h, 4, 1, 2).is_err());
    assert!(get_switch_gobs_per_block(&[255; 12]).is_err());
}
#[cfg(all(feature = "texture-encode", feature = "texture-advanced"))]
#[test]
fn modern_astc_rgb_ids_preserve_transparency() {
    for (format, side) in [(ASTC_RGB_4x4, 4), (ASTC_RGB_6x6, 6)] {
        let image = RgbaImage::from_fn(side, side, |column, _| {
            image::Rgba([10, 80, 120, if column < side / 2 { 0 } else { 255 }])
        });
        let encoded = encode_texture2d(&image, format, false).unwrap();
        let decoded = decode_texture2d(&encoded, side, side, format, false).unwrap();
        for row in 0..side {
            assert!(decoded.get_pixel(0, row)[3] < 30);
            assert!(decoded.get_pixel(side - 1, row)[3] > 225);
        }
    }
}

#[cfg(feature = "texture-advanced")]
#[test]
fn etc1a4_column_major_alpha() {
    let block = [
        0x10, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0x11, 0x44, 0x99, 0, 0, 0, 0, 0,
    ];
    let decoded = decode_texture2d(&block, 4, 4, ETC_RGBA8_3DS, false).unwrap();
    for (column, row, pixel) in decoded.enumerate_pixels() {
        assert_eq!(pixel.0, [19, 70, 155, (column * 4 + row) as u8 * 17]);
    }
    assert!(decode_texture2d(&block[..8], 4, 4, ETC_RGBA8_3DS, false).is_err());
}

#[cfg(feature = "texture-advanced")]
#[test]
fn atc_palettes_and_alpha_modes() {
    use unity_asset_decode::texture::{AtcAlpha, decode_atc_rgba8_block};
    let color = [0, 0xfc, 0, 0, 1, 0, 0, 0];
    assert_eq!(pixel(ATC_RGB4, &color), [255, 0, 0, 255]);
    let mut block = [0; 16];
    block[8..].copy_from_slice(&color);
    block[..3].copy_from_slice(&[210, 0, 2]);
    assert_eq!(pixel(ATC_RGBA8, &block), [255, 0, 0, 180]);
    block[..3].copy_from_slice(&[0, 200, 2]);
    assert_eq!(pixel(ATC_RGBA8, &block), [255, 0, 0, 40]);
    block[0] = 0xa3;
    let explicit = decode_atc_rgba8_block(&block, AtcAlpha::Explicit);
    assert_eq!(explicit[0], [255, 0, 0, 51]);
    assert_eq!(explicit[1], [0, 0, 0, 170]);
    let mode_zero = [0, 0x7c, 31, 0, 0xe4, 0, 0, 0];
    let decoded = decode_texture2d(&mode_zero, 4, 1, ATC_RGB4, false).unwrap();
    assert_eq!(decoded.get_pixel(1, 0).0, [159, 0, 95, 255]);
    assert_eq!(decoded.get_pixel(2, 0).0, [95, 0, 159, 255]);
}

#[cfg(all(feature = "texture-encode", feature = "texture-advanced"))]
#[test]
fn astc_uniform_and_translucent_blocks() {
    let solid = RgbaImage::from_pixel(5, 5, image::Rgba([33, 95, 155, 119]));
    let encoded = encode_texture2d(&solid, ASTC_RGBA_5x5, false).unwrap();
    assert_eq!(encoded[..8], [252, 253, 255, 255, 255, 255, 255, 255]);
    assert_eq!(
        decode_texture2d(&encoded, 5, 5, ASTC_RGBA_5x5, false).unwrap(),
        solid
    );
    let ramp = RgbaImage::from_fn(4, 4, |x, _| image::Rgba([20, 30, 40, 85 * x as u8]));
    let encoded = encode_texture2d(&ramp, ASTC_RGBA_4x4, false).unwrap();
    let out = decode_texture2d(&encoded, 4, 4, ASTC_RGBA_4x4, false).unwrap();
    assert!(
        out.pixels()
            .zip(ramp.pixels())
            .all(|(a, b)| a[3].abs_diff(b[3]) < 3)
    );
}
