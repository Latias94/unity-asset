#![cfg(all(feature = "decode", feature = "write"))]
use unity_asset::{
    decode::texture::{Texture2D, TextureFormat, decode_texture2d},
    *,
};
#[test]
fn replace_streamed_banner() -> Result<()> {
    let env = Environment::load(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/samples/banner_1"),
    )?;
    let id = env
        .objects()?
        .into_iter()
        .find(|&id| env.get_typed::<typed::Texture2DRef>(id).is_ok())
        .unwrap();
    let pixels: Vec<u8> = (0..64).collect();
    let image = decode_texture2d(&pixels, 4, 4, TextureFormat::RGBA32, false)?;
    let mut edit = env.edit();
    edit.edit_typed::<typed::Texture2DMut>(id, |texture| {
        texture
            .set_image(&image, TextureFormat::RGBA32, &Default::default())
            .map(|_| ())
    })?;
    let dir = tempfile::tempdir()?;
    let plan = env.plan_save(edit.changes(), SaveTarget::ExportDir(dir.path().into()))?;
    plan.write()?;
    let saved = Environment::load(plan.paths().next().unwrap())?;
    let texture = Texture2D::from_class(saved.get_object(id)?)?;
    assert_eq!(texture.stream_data.size, 0);
    assert_eq!(texture.decode_to_image(None)?, image);
    let ptr = typed::TypedPPtr::<typed::Texture2DRef>::from_pptr(PPtr::new(0, id.path_id().0));
    assert_eq!(ptr.resolve(&saved, id)?, Some(id));
    Ok(())
}
#[test]
fn switch_image_requires_layout() -> Result<()> {
    use decode::texture::TextureEncodeOptions;
    let mut class = UnityClass::new(28, "Texture2D");
    class.set("m_Width", 4);
    class.set("m_Height", 4);
    class.set("m_TextureFormat", 4);
    class.set("image data", UnityValue::Bytes(vec![42]));
    let mut blob = vec![0; 12];
    blob[8] = 1;
    class.set("m_PlatformBlob", UnityValue::Bytes(blob.clone()));
    let image = decode_texture2d(
        &(0..64).collect::<Vec<_>>(),
        4,
        4,
        TextureFormat::RGBA32,
        false,
    )?;
    let mut texture = typed::Texture2DMut::new(&mut class)?;
    assert!(
        texture
            .set_image(&image, TextureFormat::RGBA32, &Default::default())
            .is_err()
    );
    assert_eq!(
        texture.as_ref().image_data().unwrap().as_bytes(),
        Some(&[42][..])
    );
    let mut options = TextureEncodeOptions {
        platform: 38,
        platform_blob: Some(blob),
        ..Default::default()
    };
    texture.set_image(&image, TextureFormat::RGBA32, &options)?;
    options.platform_blob.as_mut().unwrap()[8] = 2;
    texture.set_image(&image, TextureFormat::RGBA32, &options)?;
    let decoded = Texture2D::from_class(&class)?.with_platform(38);
    assert_eq!(decoded.platform_blob, options.platform_blob);
    assert_eq!(decoded.decode_to_image(None)?, image);
    Ok(())
}
#[test]
fn renderer_links() -> Result<()> {
    let mut env = Environment::new();
    let scene = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &1
GameObject:
  m_Component:
  - component: {fileID: 2}
  - component: {fileID: 3}
--- !u!23 &2
MeshRenderer:
  m_GameObject: {fileID: 1}
  m_Materials: [{fileID: 5}, {fileID: 0}]
--- !u!33 &3
MeshFilter:
  m_Mesh: {fileID: 4}
--- !u!43 &4
Mesh:
  m_Name: Triangle
  m_VertexData:
    m_VertexCount: 3
    m_Channels: [{stream: 0, offset: 0, format: 0, dimension: 3}]
    m_DataSize: [0,0,0,0,0,0,0,0,0,0,0,0,0,0,128,63,0,0,0,0,0,0,0,0,0,0,0,0,0,0,128,63,0,0,0,0]
  m_IndexBuffer: [0,0,1,0,2,0]
  m_SubMeshes:
  - {firstByte: 0, indexCount: 3, topology: 0, vertexCount: 3}
  - {firstByte: 0, indexCount: 3, topology: 0, vertexCount: 3}
  - {firstByte: 0, indexCount: 3, topology: 0, vertexCount: 3}
--- !u!21 &5
Material:
  m_Name: Red
  m_SavedProperties:
    m_TexEnvs:
    - _MainTex: {m_Texture: {fileID: 6}}
--- !u!28 &6
Texture2D:
  m_Width: 1
  m_Height: 1
  m_TextureFormat: 4
  image data: [255,0,0,255]
"#;
    let source = env.load_bytes("scene.unity", scene.as_bytes().to_vec())?;
    let dir = tempfile::tempdir()?;
    let files = export_mesh_renderer(
        &env,
        ObjectId::Yaml {
            source,
            anchor: PathId(2),
        },
        dir.path(),
    )?;
    let obj = std::fs::read_to_string(files.obj)?;
    let mtl = std::fs::read_to_string(files.mtl)?;
    assert!(obj.contains("mtllib renderer.mtl\n") && obj.contains("f 3 2 1"));
    let material = obj
        .lines()
        .find_map(|line| line.strip_prefix("usemtl "))
        .unwrap();
    assert!(mtl.contains(&format!("newmtl {material}\n")));
    assert!(material.starts_with("Red_"));
    assert_eq!(mtl.matches("newmtl __default__\n").count(), 1);
    assert_eq!(obj.matches("usemtl __default__\nf 3 2 1").count(), 2);
    let png = mtl
        .lines()
        .find_map(|line| line.strip_prefix("map_Kd "))
        .unwrap();
    assert_eq!(files.textures, [dir.path().join(png)]);
    let exported = unity_asset::decode::image::open(&files.textures[0])
        .unwrap()
        .to_rgba8();
    assert_eq!(exported.dimensions(), (1, 1));
    assert_eq!(exported.into_raw(), vec![255, 0, 0, 255]);
    Ok(())
}
