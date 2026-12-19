#![cfg(any(feature = "mesh", feature = "audio", feature = "texture-advanced"))]
use std::path::{Path, PathBuf};
use unity_asset_binary::{AssetBundle, SerializedFile};
use unity_asset_core::UnityClass;
fn sample(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/samples")
        .join(name)
}
fn load(name: &str) -> (AssetBundle, SerializedFile) {
    let path = sample(name);
    let bundle = AssetBundle::from_bytes(
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap();
    let i = bundle
        .nodes()
        .iter()
        .position(|n| n.is_serialized_file())
        .unwrap();
    let file = bundle.serialized_file(i).unwrap();
    (bundle, file)
}
fn class(file: &SerializedFile, name: &str) -> UnityClass {
    file.handles()
        .map(|h| h.read().unwrap().class)
        .find(|c| c.class_name == name)
        .unwrap_or_else(|| panic!("missing {name}"))
}
#[cfg(any(feature = "audio", feature = "texture-advanced"))]
use unity_asset_decode::BundleResourceResolver;
#[cfg(feature = "texture-advanced")]
use unity_asset_decode::texture::{Texture2D, TextureFormat};

#[cfg(feature = "texture-advanced")]
#[test]
fn banner_astc_and_etc2_texture_pixels() {
    for (name, format, size, center) in [
        (
            "banner_1",
            TextureFormat::ASTC_RGBA_6x6,
            (492, 180),
            [203, 7, 7, 255],
        ),
        (
            "xinzexi_2_n_tex",
            TextureFormat::ETC2_RGBA8,
            (2048, 976),
            [187, 221, 234, 255],
        ),
    ] {
        let (b, f) = load(name);
        let t = Texture2D::from_class(&class(&f, "Texture2D"))
            .unwrap()
            .with_version(f.unity_version())
            .unwrap();
        assert_eq!(t.format, format);
        assert!(
            b.nodes()
                .iter()
                .any(|n| n.flags == 0 && t.stream_data.path.ends_with(&n.name))
        );
        let resolver = BundleResourceResolver::new(&b);
        let img = t.decode_to_image(Some(&resolver)).unwrap();
        assert_eq!(img.dimensions(), size);
        assert_eq!(img.get_pixel(size.0 / 2, size.1 / 2).0, center);
        if name == "banner_1" {
            assert_eq!(img.get_pixel(31, 18).0, [147, 22, 22, 255]);
            let raw = t.decode_with_flip(Some(&resolver), false).unwrap();
            assert_eq!(raw.get_pixel(31, 161).0, [147, 22, 22, 255]);
        }
    }
}
#[cfg(feature = "mesh")]
#[test]
fn mesh_matches_reference_geometry() {
    use unity_asset_decode::mesh::Mesh;
    let (_, f) = load("xinzexi_2_n_tex");
    let mesh = Mesh::from_class(&class(&f, "Mesh"), f.unity_version(), None).unwrap();
    assert_eq!(mesh.vertices.len(), 724);
    assert_eq!(mesh.vertices[0], [1152., 671., 0.]);
    assert_eq!(mesh.uv[0].len(), 724);
    assert_eq!(mesh.triangles().count(), 362);
    assert_eq!(
        mesh.sub_meshes[0].local_aabb.as_ref().unwrap().center,
        [968.5, 1023.5, 0.]
    );
    let obj = mesh.to_obj().unwrap();
    let reference = std::fs::read_to_string(sample("xinzexi_2_n_tex_mesh")).unwrap();
    assert_eq!(obj.lines().count(), reference.lines().count());
    for (actual, expected) in obj.lines().zip(reference.lines()) {
        if expected.starts_with("f ") {
            // The reference repeats an index for absent normals. Compare
            // all vertex/UV pairs without emitting dangling normal references.
            let pairs: Vec<_> = expected
                .split_whitespace()
                .skip(1)
                .map(|s| s.rsplit_once('/').unwrap().0)
                .collect();
            assert_eq!(actual, format!("f {}", pairs.join(" ")));
        } else if expected.starts_with("g ") {
            assert_eq!(actual, expected)
        } else {
            let mut a = actual.split_whitespace();
            let mut b = expected.split_whitespace();
            assert_eq!(a.next(), b.next());
            let coords = |iter: std::str::SplitWhitespace<'_>| {
                iter.map(|s| s.parse::<f32>().unwrap()).collect::<Vec<_>>()
            };
            assert_eq!(coords(a), coords(b));
        }
    }
}
#[cfg(feature = "audio")]
#[test]
fn native_vorbis_bank_is_extractable_but_never_ogg() {
    use unity_asset_decode::{UnityAssetError, audio::*};
    let (b, f) = load("char_118_yuki.ab");
    let resolver = BundleResourceResolver::new(&b);
    let clip = AudioClip::from_class(&class(&f, "AudioClip")).unwrap();
    let data = clip.data(Some(&resolver)).unwrap();
    assert_eq!(sniff_audio_container(&data), AudioContainer::Fsb5);
    let bank = inspect_fsb5(&data).unwrap();
    assert_eq!(bank.header.num_samples, 1);
    assert_eq!(bank.header.mode, Fsb5Codec::Vorbis);
    let sub = extract_fsb5(&data, 0).unwrap();
    assert_eq!(
        (sub.frequency, sub.channels, sub.samples),
        (44100, 1, 24977)
    );
    assert_eq!(sub.vorbis_crc, Some(0xd6e0bbd4));
    assert_eq!(sub.payload.len(), 4000);
    assert_eq!(&sub.payload[..4], &[0x27, 0, 0x8c, 0xfd]);
    assert!(
        matches!(clip.decode(Some(&resolver)),Err(UnityAssetError::Unsupported(msg)) if msg=="FSB5 Vorbis decoding requires FMOD Vorbis setup reconstruction")
    );
}
#[cfg(all(feature = "sprite", feature = "texture-advanced"))]
#[test]
fn atlas_key_resolves_even_without_atlas_pointer() {
    use unity_asset_decode::sprite::*;
    let (b, f) = load("atlas_test");
    let atlas = SpriteAtlas::from_class(&class(&f, "SpriteAtlas")).unwrap();
    assert_eq!(atlas.render_data_map.len(), 7);
    let s = Sprite::from_class(&class(&f, "Sprite")).unwrap();
    assert!(s.sprite_atlas.is_none());
    assert!(s.render_data.texture.is_null());
    let rd = s.resolve(Some(&atlas)).unwrap();
    let t = Texture2D::from_class(&f.object(rd.texture.path_id).unwrap().read().unwrap().class)
        .unwrap();
    assert_eq!(t.format, TextureFormat::ETC2_RGBA8Crunched);
    let img = t
        .decode_to_image(Some(&BundleResourceResolver::new(&b)))
        .unwrap();
    let crop = s
        .decode_to_image(Some(&atlas), |p| {
            assert_eq!(p, rd.texture);
            Ok(&img)
        })
        .unwrap();
    assert_eq!(crop.dimensions(), (121, 221));
    assert_eq!(crop.get_pixel(60, 110).0, [115, 57, 32, 255]);
    assert_eq!(crop.get_pixel(60, 110), img.get_pixel(811, 401));
}
#[cfg(all(feature = "sprite", feature = "texture-advanced"))]
#[test]
fn standalone_sprite_crops_render_rect_instead_of_logical_size() {
    use unity_asset_decode::sprite::Sprite;
    let (b, f) = load("xinzexi_2_n_tex");
    let s = Sprite::from_class(&class(&f, "Sprite")).unwrap();
    assert_eq!(s.rect.width, 2048.);
    let t = Texture2D::from_class(&class(&f, "Texture2D")).unwrap();
    let img = t
        .decode_to_image(Some(&BundleResourceResolver::new(&b)))
        .unwrap();
    let texture_id = f
        .objects()
        .iter()
        .find(|o| o.class_id.0 == 28)
        .unwrap()
        .path_id;
    let crop = s
        .decode_to_image(None, |ptr| {
            assert_eq!(ptr.file_id, 0);
            assert_eq!(ptr.path_id, texture_id);
            Ok(&img)
        })
        .unwrap();
    assert_eq!(crop.dimensions(), (2038, 976));
    assert_eq!(crop.get_pixel(420, 16).0, [23, 74, 159, 255]);
}
