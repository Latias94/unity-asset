#![cfg(feature = "write")]
use unity_asset::{editors::*, typed::*, *};
#[test]
fn borrowed_views_keep_extra_fields_and_z() -> Result<()> {
    let mut c = UnityClass::new(224, "RectTransform");
    c.set(
        "m_AnchoredPosition",
        Vec3 {
            x: 1.,
            y: 2.,
            z: 7.,
        },
    );
    c.set("future", 42);
    let mut t = RectTransformMut::new(&mut c)?;
    t.set_anchored_position(Vec2 { x: 3., y: 4. })?;
    assert_eq!(t.as_ref().anchored_position(), Some(Vec2 { x: 3., y: 4. }));
    assert_eq!(
        t.get("m_AnchoredPosition.z").and_then(UnityValue::as_f64),
        Some(7.)
    );
    assert!(matches!(
        t.set_offset_min(Vec2::default()),
        Err(UnityAssetError::NotFound(_))
    ));
    assert!(!c.has_property("m_OffsetMin"));
    assert_eq!(c.get("future"), Some(&42.into()));
    let doc = YamlDocument::parse(
        "--- !u!21 &9\nMaterial:\n  m_SavedProperties:\n    m_Floats: [{first: _Gloss, second: 0.25}]\n    m_Ints: [{_Mode: 3}]\n",
    )?;
    let mut class = doc.entries()[0].class.clone();
    let mut m = MaterialMut::new(&mut class)?;
    m.set_int("_Mode", 6)?;
    m.set_float("_Gloss", 0.5)?;
    assert_eq!(m.as_ref().int("_Mode"), Some(&6.into()));
    assert_eq!(m.as_ref().float("_Gloss"), Some(&0.5.into()));
    Ok(())
}
fn scene(text: &str) -> Result<Environment> {
    let mut env = Environment::new();
    env.load_bytes("scene.prefab", text.as_bytes().to_vec())?;
    Ok(env)
}
#[test]
fn hierarchy_reparents_atomically_and_rejects_cycles() -> Result<()> {
    let env = scene(
        "--- !u!1 &1
GameObject:
  m_Name: Root
  m_Component: [{component: {fileID: 2}}]
--- !u!4 &2
Transform:
  m_Father: {fileID: 0}
  m_Children: [{fileID: 4}]
--- !u!1 &3
GameObject:
  m_Name: Child
  m_Component: [{component: {fileID: 4}}]
--- !u!4 &4
Transform:
  m_GameObject: {fileID: 3}
  m_Father: {fileID: 2}
  m_Children: []
--- !u!1 &5
GameObject:
  m_Name: Other
  m_Component: [{component: {fileID: 6}}]
--- !u!224 &6
RectTransform:
  m_Father: {fileID: 0}
  m_Children: []
--- !u!4 &7
Transform:
  m_Father: {fileID: 0}
",
    )?;
    let ids = env.objects()?;
    let mut edit = env.edit();
    assert_eq!(
        Hierarchy::find_child(&edit.view(), ids[0], "Child")?,
        ids[2]
    );
    assert!(Hierarchy::reparent(&mut edit, ids[2], Some(ids[6])).is_err());
    assert!(edit.changes().is_empty());
    Hierarchy::reparent(&mut edit, ids[2], Some(ids[4]))?;
    assert!(Hierarchy::find_child(&edit.view(), ids[0], "Child").is_err());
    assert_eq!(
        Hierarchy::find_child(&edit.view(), ids[4], "Child")?,
        ids[2]
    );
    assert_eq!(
        edit.view().get_object(ids[3])?.get_path("m_Father.fileID"),
        Some(&6.into())
    );
    assert!(Hierarchy::reparent(&mut edit, ids[4], Some(ids[2])).is_err());
    assert_eq!(edit.changes().changed_objects().count(), 3);
    Ok(())
}
#[test]
fn slider_and_dropdown_are_independent_and_event_uses_existing_paths() -> Result<()> {
    let env = scene(
        "--- !u!1 &1
GameObject:
  m_Component: [{component: {fileID: 2}}, {component: {fileID: 3}}, {component: {fileID: 4}}]
--- !u!114 &2
MonoBehaviour:
  m_Value: 1
  m_Options: []
  m_Template: {fileID: 0}
--- !u!114 &3
MonoBehaviour:
  m_Value: 2
  m_MinValue: 0
  m_MaxValue: 10
  m_HandleRect: {fileID: 0}
--- !u!114 &4
MonoBehaviour:
  m_OnClick:
    m_PersistentCalls:
      m_Calls: []
",
    )?;
    let ids = env.objects()?;
    let mut edit = env.edit();
    let go = ids[0];
    Ui::set_slider_value(&mut edit, go, 4.5)?;
    assert_eq!(
        edit.view().get_object(ids[1])?.get("m_Value"),
        Some(&1.into())
    );
    Ui::set_dropdown_value(&mut edit, go, 7)?;
    assert_eq!(
        edit.view().get_object(ids[2])?.get("m_Value"),
        Some(&4.5.into())
    );
    assert_eq!(
        edit.view().get_object(ids[1])?.get("m_Value"),
        Some(&7.into())
    );
    assert!(matches!(
        Ui::set(&mut edit, go, UiKind::Slider, "m_Options", 9),
        Err(UnityAssetError::NotFound(_))
    ));
    assert!(!edit.view().get_object(ids[2])?.has_property("m_Options"));
    let button = Ui::component(&edit.view(), go, UiKind::Button)?;
    edit.edit_object(button, |c| {
        let mut event = UnityEvent::new(c, "m_OnClick")?;
        event.push(PersistentCall::new(YamlRef::local(2), "Open"));
        event.set_method(0, "Close")
    })?;
    assert_eq!(
        edit.view()
            .get_object(button)?
            .get_path("m_OnClick.m_PersistentCalls.m_Calls[0].m_MethodName")
            .and_then(UnityValue::as_str),
        Some("Close")
    );
    Ok(())
}

#[test]
fn component_signatures_do_not_match_other_controls() {
    use UiKind::*;
    let controls: &[(UiKind, i32, &[&str])] = &[
        (Canvas, 223, &["m_SortingOrder"]),
        (CanvasScaler, 114, &["m_UiScaleMode", "m_ScaleFactor"]),
        (CanvasGroup, 225, &["m_Alpha"]),
        (Image, 114, &["m_Sprite"]),
        (RawImage, 114, &["m_Texture"]),
        (Text, 114, &["m_Text", "m_FontData"]),
        (TmpText, 114, &["m_text", "m_fontAsset"]),
        (Button, 114, &["m_OnClick"]),
        (Toggle, 114, &["m_IsOn"]),
        (ToggleGroup, 114, &["m_AllowSwitchOff"]),
        (Slider, 114, &["m_Value", "m_FillRect", "m_HandleRect"]),
        (Dropdown, 114, &["m_Value", "m_CaptionText", "m_Template"]),
        (
            InputField,
            114,
            &["m_Text", "m_TextComponent", "m_CharacterLimit"],
        ),
        (
            TmpInputField,
            114,
            &["m_Text", "m_TextComponent", "m_TextViewport"],
        ),
        (ScrollRect, 114, &["m_Content", "m_Viewport"]),
        (Scrollbar, 114, &["m_Value", "m_Size", "m_HandleRect"]),
        (LayoutGroup, 114, &["m_Padding", "m_ChildAlignment"]),
        (ContentSizeFitter, 114, &["m_HorizontalFit"]),
        (LayoutElement, 114, &["m_PreferredWidth"]),
    ];
    for &(expected, id, fields) in controls {
        let mut c = UnityClass::new(id, class_name(id).unwrap());
        for &field in fields {
            c.set(field, 0);
        }
        let matches: Vec<_> = controls
            .iter()
            .map(|row| row.0)
            .filter(|kind| kind.matches(&c))
            .collect();
        assert_eq!(matches, [expected]);
    }
}

#[test]
fn scene_roots_follow_parenting_and_detaching() -> Result<()> {
    let env = scene(
        "--- !u!4 &1
Transform:
  m_Father: {fileID: 0}
  m_Children: []
--- !u!4 &2
Transform:
  m_Father: {fileID: 0}
  m_Children: []
--- !u!1660057539 &3
SceneRoots:
  m_Roots: [{fileID: 1}, {fileID: 2}]
",
    )?;
    let ids = env.objects()?;
    let mut edit = env.edit();
    Hierarchy::reparent(&mut edit, ids[1], Some(ids[0]))?;
    let view = edit.view();
    let roots = view
        .get_object(ids[2])?
        .get("m_Roots")
        .unwrap()
        .as_array()
        .unwrap();
    assert_eq!(roots, &[YamlRef::local(1).to_unity_value()]);
    Hierarchy::reparent(&mut edit, ids[1], None)?;
    assert!(edit.changes().is_empty());
    Ok(())
}
