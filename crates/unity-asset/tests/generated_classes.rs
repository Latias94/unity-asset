#![cfg(feature = "generated-classes")]
use unity_asset::{generated::*, *};
#[test]
fn coverage() {
    const { assert!(CLASS_COUNT >= 350) };
    assert_eq!(
        [
            GameObjectRef::CLASS_ID,
            TransformRef::CLASS_ID,
            Texture2DRef::CLASS_ID,
            MaterialRef::CLASS_ID,
            ShaderRef::CLASS_ID,
            AudioClipRef::CLASS_ID,
            MeshRef::CLASS_ID,
            SpriteRef::CLASS_ID,
            MonoBehaviourRef::CLASS_ID,
            AssetBundleRef::CLASS_ID,
            CameraRef::CLASS_ID,
            AnimatorRef::CLASS_ID
        ],
        [1, 4, 28, 21, 48, 83, 43, 213, 114, 142, 20, 95]
    );
}
#[cfg(feature = "write")]
#[test]
fn typed_overlay() -> Result<()> {
    let mut env = Environment::new();
    env.load_bytes(
        "object.prefab",
        b"%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &-42\nGameObject:\n  m_Name: First\n"
            .to_vec(),
    )?;
    let id = env.objects()?[0];
    let mut edit = env.edit();
    edit.edit_typed::<GameObjectMut>(id, |object| object.set_m_name("Second"))?;
    assert_eq!(
        edit.view()
            .get_typed::<GameObjectRef>(id)?
            .m_name()
            .and_then(UnityValue::as_str),
        Some("Second")
    );
    assert_eq!(
        env.get_typed::<GameObjectRef>(id)?
            .m_name()
            .and_then(UnityValue::as_str),
        Some("First")
    );
    assert!(env.get_typed::<Texture2DRef>(id).is_err());
    Ok(())
}
