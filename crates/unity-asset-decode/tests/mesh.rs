#![cfg(feature = "mesh")]
use unity_asset_core::{TypedArray, UnityClass, UnityValue as V};
use unity_asset_decode::{DirResourceResolver, UnityAssetError, mesh::Mesh};
fn object<const N: usize>(pairs: [(&str, V); N]) -> V {
    V::object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}
fn channel(stream: u64, offset: u64, format: u64, dimension: u64) -> V {
    object([
        ("stream", V::UInt(stream)),
        ("offset", V::UInt(offset)),
        ("format", V::UInt(format)),
        ("dimension", V::UInt(dimension)),
    ])
}
fn mesh(count: u64, channels: Vec<V>, data: Vec<u8>) -> UnityClass {
    let mut c = UnityClass::new(43, "Mesh");
    c.set(
        "m_VertexData",
        object([
            ("m_VertexCount", V::UInt(count)),
            ("m_Channels", V::Array(channels)),
            ("m_DataSize", V::Bytes(data)),
        ]),
    );
    c
}
#[test]
fn aligned_streams_and_typed_indices_with_base_vertex() {
    let mut c = mesh(
        4,
        vec![
            channel(0, 0, 1, 0x83),
            channel(1, 0, 3, 3),
            channel(1, 0, 255, 0),
            channel(1, 4, 2, 4),
            channel(1, 8, 4, 2),
        ],
        vec![],
    );
    let dir = tempfile::tempdir().unwrap();
    let mut data = [0, 60, 0, 56, 0, 188].repeat(4);
    data.resize(32, 0xcc);
    data.extend([127, 128, 0, 0, 255, 0, 255, 255, 0, 0, 255, 255].repeat(4));
    std::fs::write(dir.path().join("mesh.resS"), &data).unwrap();
    c.set(
        "m_StreamData",
        object([
            ("path", V::String("mesh.resS".into())),
            ("size", V::UInt(data.len() as u64)),
        ]),
    );
    c.set("m_IndexFormat", V::Int(1));
    c.set(
        "m_IndexBuffer",
        V::typed_array(TypedArray::U32(vec![123, 0, 1, 2])),
    );
    c.set(
        "m_SubMeshes",
        V::Array(vec![object([
            ("firstByte", V::UInt(4)),
            ("indexCount", V::UInt(3)),
            ("baseVertex", V::UInt(1)),
        ])]),
    );
    let resolver = DirResourceResolver::new(dir.path());
    let m = Mesh::from_class(&c, "2021.3.0f1", Some(&resolver)).unwrap();
    assert_eq!(m.vertices[3], [1., 0.5, -1.]);
    assert_eq!(m.normals[3], [1., -1., 0.]);
    assert_eq!(m.colors[1], [1., 0., 1., 1.]);
    assert_eq!(m.uv[0][2], [0., 1., 0., 1.]);
    assert_eq!(m.sub_meshes[0].triangles, [[1, 2, 3]]);
    let obj = m.to_obj().unwrap();
    assert!(obj.contains("vn -1 -1 0"));
    assert!(obj.contains("f 4/4/4 3/3/3 2/2/2"));
    c.set(
        "m_IndexBuffer",
        V::typed_array(TypedArray::U32(vec![0, 0, 1])),
    );
    assert!(Mesh::from_class(&c, "2021.3.0f1", Some(&resolver)).is_err());
    c.set(
        "m_IndexBuffer",
        V::typed_array(TypedArray::U32(vec![0, 0, 1, u32::MAX])),
    );
    assert!(Mesh::from_class(&c, "2021.3.0f1", Some(&resolver)).is_err());
}
#[test]
fn modern_channels_cover_every_component_type_and_uv_set() {
    let mut data = Vec::new();
    let mut channels = Vec::new();
    for (id, bytes) in [
        3.5f32.to_le_bytes().to_vec(),
        vec![0, 56],
        vec![255],
        vec![128],
        vec![255, 255],
        vec![0, 128],
        vec![203],
        vec![248],
        vec![0, 2],
        vec![0, 255],
        vec![0, 0, 1, 0],
        vec![0, 0, 255, 255],
    ]
    .into_iter()
    .enumerate()
    {
        channels.push(channel(0, data.len() as u64, id as u64, 1));
        data.extend(bytes);
    }
    let c = mesh(1, channels, data);
    let m = Mesh::from_class(&c, "2019.4.1f1", None).unwrap();
    assert_eq!(m.vertices[0][0], 3.5);
    assert_eq!(m.normals[0][0], 0.5);
    assert_eq!(m.tangents[0][0], 1.);
    assert_eq!(m.colors[0][0], -1.);
    assert_eq!(
        m.uv.each_ref().map(|v| v[0][0]),
        [1., -1., 203., -8., 512., -256., 65536., -65536.]
    );
}
#[test]
fn legacy_color_and_empty_triangle_list() {
    let c = mesh(
        1,
        vec![
            channel(0, 0, 7, 3),
            channel(0, 0, 0, 0),
            channel(0, 3, 2, 1),
            channel(0, 7, 3, 2),
        ],
        vec![10, 20, 30, 255, 0, 255, 0, 0, 255],
    );
    let m = Mesh::from_class(&c, "2017.4.0", None).unwrap();
    assert_eq!(m.vertices, [[10., 20., 30.]]);
    assert_eq!(m.colors, [[1., 0., 1., 0.]]);
    assert_eq!(m.uv[0][0][1], 1.);
    assert_eq!(m.triangles().count(), 0);
}
#[test]
fn compressed_or_truncated_geometry_never_becomes_placeholders() {
    let mut c = mesh(4, vec![channel(0, 0, 0, 3)], vec![]);
    assert!(Mesh::from_class(&c, "2022.1.0", None).is_err());
    c.set(
        "m_CompressedMesh",
        object([("m_Vertices", object([("m_NumItems", V::UInt(12))]))]),
    );
    assert!(
        matches!(Mesh::from_class(&c,"2022.1.0",None),Err(UnityAssetError::Unsupported(msg)) if msg=="CompressedMesh unpacking not implemented")
    );
}

#[test]
fn unity_four_uses_explicit_padded_streams_and_tangent_slot() {
    let mut channels = vec![channel(0, 0, 0, 3)];
    channels.resize(5, channel(0, 0, 0, 0));
    channels.push(channel(1, 0, 0, 4));
    let data = [
        99f32, 1., 2., 3., 99., 4., 5., 6., 99., 99., 1., 0., 0., -1., 0., 1., 0., 1.,
    ]
    .into_iter()
    .flat_map(f32::to_le_bytes)
    .collect();
    let mut c = mesh(2, channels, data);
    let read = |c: &UnityClass| Mesh::from_class(c, "4.7.2f1", None);
    assert!(matches!(read(&c), Err(UnityAssetError::Unsupported(_))));
    let stream =
        |offset, stride| object([("offset", V::UInt(offset)), ("stride", V::UInt(stride))]);
    c.get_mut("m_VertexData")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert(
            "m_Streams".into(),
            V::Array(vec![stream(4, 16), stream(40, 16)]),
        );
    let m = read(&c).unwrap();
    assert_eq!(m.vertices, [[1., 2., 3.], [4., 5., 6.]]);
    assert_eq!(m.tangents, [[1., 0., 0., -1.], [0., 1., 0., 1.]]);
    assert!(m.uv[2].is_empty());
    *c.get_path_mut("m_VertexData.m_Streams[1].stride").unwrap() = V::UInt(12);
    assert!(matches!(read(&c), Err(UnityAssetError::Unsupported(_))));
}
