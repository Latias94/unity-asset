#![cfg(feature = "write")]
use std::fs;
use unity_asset::{editors::PrefabInstance, *};
#[test]
fn surgical_patch_and_consecutive_commits() -> Result<()> {
    for ending in ["\n", "\r\n"] {
        let original="%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &-7\nGameObject:\n  m_Name: Before # preserve\n  m_Layer: 2\n--- !u!4 &8 stripped\nTransform:\n  m_GameObject: {fileID: -7} # unchanged\n".replace('\n',ending);
        let d = tempfile::tempdir()?;
        let p = d.path().join("fixture.prefab");
        fs::write(&p, &original)?;
        let mut env = Environment::load(&p)?;
        let ids = env.objects()?;
        let mut edit = env.edit();
        assert!(edit.view().is_stripped(ids[1])?);
        edit.set_path(ids[0], "m_Name", "After")?;
        edit.set_path(ids[0], "m_Layer", 3)?;
        assert_eq!(edit.view().get_object(ids[0])?.name(), Some("After"));
        assert_eq!(env.snapshot().get_object(ids[0])?.name(), Some("Before"));
        assert!(
            edit.edit_object(ids[0], |c| {
                c.set("m_Name", "bad");
                Err(UnityAssetError::invalid_data("rollback"))
            })
            .is_err()
        );
        edit.set_path(ids[0], "m_Layer", 2)?;
        env.commit_in_place(&edit.finish())?;
        let expected = original.replace("Before", "After");
        assert_eq!(fs::read_to_string(&p)?, expected);
        let mut edit = env.edit();
        edit.set_path(ids[0], "m_Layer", 4)?;
        env.commit_in_place(&edit.finish())?;
        assert_eq!(
            fs::read_to_string(&p)?,
            expected.replace("Layer: 2", "Layer: 4")
        );
    }
    Ok(())
}
#[test]
fn prefab_targeted_override_roundtrip() -> Result<()> {
    let d = tempfile::tempdir()?;
    let path = d.path().join("variant.prefab");
    fs::write(
        &path,
        "--- !u!1001 &7\nPrefabInstance:\n  m_Modification:\n    m_Modifications: []\n--- !u!1 &9 stripped\nGameObject:\n  m_PrefabInstance: {fileID: 7}\n",
    )?;
    let mut env = Environment::load(&path)?;
    let ids = env.objects()?;
    let target = YamlRef::external(-12, Guid([171; 16]), 3);
    let mut tx = env.edit();
    assert!(
        PrefabInstance::upsert(&mut tx, ids[1], target, "m_Name", "Ignored", YamlRef::NULL)
            .is_err()
    );
    for name in ["A", "B"] {
        PrefabInstance::upsert(&mut tx, ids[0], target, "m_Name", name, YamlRef::NULL)?;
    }
    PrefabInstance::upsert(&mut tx, ids[0], target, "m_TagString", "tag", YamlRef::NULL)?;
    PrefabInstance::remove(&mut tx, ids[0], target, "m_TagString")?;
    env.commit_in_place(&tx.finish())?;
    let view = env.snapshot();
    let c = view.get_object(ids[0])?;
    assert_eq!(PrefabInstance::modifications(c)?.len(), 1);
    assert_eq!(
        PrefabInstance::get(c, target, "m_Name")?
            .unwrap()
            .get("value")
            .and_then(UnityValue::as_str),
        Some("B")
    );
    assert!(view.is_stripped(ids[1])?);
    Ok(())
}

#[test]
fn empty_key_edit_matches_direct_yaml() -> Result<()> {
    let text =
        "--- !u!114 &1\nMonoBehaviour:\n  defines:\n    \"\": Old # keep\n    Android: Other\n";
    let mut doc = YamlDocument::parse(text)?;
    doc.set_path(1, "defines.", "New")?;
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.asset");
    fs::write(&path, text)?;
    let mut env = Environment::load(&path)?;
    let mut edit = env.edit();
    edit.set_path(env.objects()?[0], "defines.", "New")?;
    env.commit_in_place(&edit.finish())?;
    assert_eq!(doc.to_yaml_string(), text.replace("Old", "New"));
    assert_eq!(fs::read(path)?, doc.to_yaml_string().as_bytes());
    Ok(())
}
