use unity_asset_yaml::{
    Guid, LineEnding, NodeKind, PathId, UnityClass, UnityValue as V, YamlDocument, YamlEntry,
    YamlRef,
};

const PREFAB: &str = "\u{feff}# scene\n%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 & -1234567890123456789\nGameObject:\n  m_Name: Old # not this one\n  m_Component:\n  - component: {fileID: 7}\n--- !u!114 &3126906273433738648 stripped  # preserve\nMonoBehaviour:\n  m_Name: 'Old'   # 中文\n  m_EditorClassIdentifier:\n  empty:  # comment\n  pos: {x: 1, y: 2, z: 3}\n  color: {r: 1, g: 1, b: 1, a: 1}\n  ref: {fileID: -7}\n  text: |\n    --- !u!1 &99\n    ---\n  after: ok\n--- !u!4 &9223372036854775807\nTransform:\n  m_GameObject: {fileID: -1234567890123456789}";
const ID: PathId = PathId(3126906273433738648);
const GO: PathId = PathId(-1234567890123456789);

#[test]
fn one_scalar_or_reference_only_changes_its_own_span() {
    for ending in [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr] {
        let input = PREFAB.replace('\n', ending.as_str());
        let doc = YamlDocument::parse(&input).unwrap();
        assert_eq!(doc.to_yaml_string(), input);
        assert_eq!(doc.entries().len(), 3);
        assert_eq!(doc.entries()[0].anchor, GO);
        assert_eq!(doc.entries()[2].anchor, PathId(i64::MAX));
        let entry = doc.get(ID).unwrap();
        assert!(entry.stripped);
        assert_eq!(entry.extra_header, "stripped");
        assert_eq!(
            entry.class.get("text"),
            Some(&V::from("--- !u!1 &99\n---\n"))
        );
        let name = entry.properties_node().unwrap().get("m_Name").unwrap();
        assert_eq!(name.raw(doc.source()), "'Old'");
        assert!(matches!(name.kind,NodeKind::Scalar{style,..} if style.is_single_quoted()));
        for (path, value, from, to) in [
            ("m_Name", V::from("新名字"), "'Old'", "新名字"),
            (
                "ref",
                YamlRef::local(-987).to_unity_value(),
                "{fileID: -7}",
                "{fileID: -987}",
            ),
            (
                "ref",
                YamlRef::external(42, Guid([0x12; 16]), 3).to_unity_value(),
                "{fileID: -7}",
                "{fileID: 42, guid: 12121212121212121212121212121212, type: 3}",
            ),
            ("pos.y", V::Int(20), "y: 2", "y: 20"),
            ("empty", V::from("abc"), "empty:  #", "empty: abc  #"),
            (
                "m_EditorClassIdentifier",
                V::from("Editor"),
                "m_EditorClassIdentifier:",
                "m_EditorClassIdentifier: Editor",
            ),
        ] {
            let mut edited = doc.clone();
            edited.set_path(ID, path, value.clone()).unwrap();
            let output = edited.to_yaml_string();
            assert_eq!(output, input.replace(from, to));
            assert_eq!(
                YamlDocument::parse(&output)
                    .unwrap()
                    .get(ID)
                    .unwrap()
                    .class
                    .get_path(path),
                Some(&value)
            );
        }
        let mut edited = doc.clone();
        edited.set_field(ID, "text", "simpler").unwrap();
        assert_eq!(
            edited.to_yaml_string(),
            input.replace(
                &"|\n    --- !u!1 &99\n    ---".replace('\n', ending.as_str()),
                "simpler"
            )
        );
    }
}

#[test]
fn overlapping_edits_revert_and_bad_paths() {
    let mut doc = YamlDocument::parse(PREFAB).unwrap();
    assert!(doc.set_path(GO, "m_Component[9]", 9).is_err());
    assert!(doc.set_field(0, "invalid", 0).is_err());
    assert!(!doc.get(GO).unwrap().is_dirty());
    let span = doc
        .get(GO)
        .unwrap()
        .field_span("m_Component[0].component.fileID")
        .unwrap();
    assert_eq!(&PREFAB[span], "7");
    doc.set_path(
        GO,
        "m_Component[0].component",
        YamlRef::local(100).to_unity_value(),
    )
    .unwrap();
    doc.set_path(GO, "m_Component[0].component.fileID", -11)
        .unwrap();
    doc.edit_entry(ID, |class| class.set("m_Name", "Another"))
        .unwrap();
    doc.set_field(ID, "m_Name", "Old").unwrap();
    assert_eq!(
        doc.to_yaml_string(),
        PREFAB.replace("{fileID: 7}", "{fileID: -11}")
    );
}

#[test]
fn structural_edits_preserve_other_documents_and_original_header() {
    let input = PREFAB.replace('\n', "\r\n");
    let mut doc = YamlDocument::parse(&input).unwrap();
    let end = doc.get(i64::MAX).unwrap().source_range.clone();
    doc.edit_entry(ID, |c| {
        c.remove("pos");
        c.set("added", true);
    })
    .unwrap();
    let output = doc.to_yaml_string();
    assert!(output.starts_with(&input[..input.find("MonoBehaviour:").unwrap()]));
    assert!(output.ends_with(&input[end.clone()]));
    assert!(!output.replace("\r\n", "").contains('\n'));
    let check = YamlDocument::parse(&output).unwrap();
    assert_eq!(check.get(ID).unwrap().class, doc.get(ID).unwrap().class);
    doc.remove_entry(ID).unwrap();
    assert_eq!(
        doc.to_yaml_string(),
        input.replace(&input[doc.get(GO).unwrap().source_range.end..end.start], "")
    );
    assert!(
        doc.add_entry(YamlEntry::new(GO, UnityClass::new(1, "GameObject")))
            .is_err()
    );
    doc.add_entry(YamlEntry::new(8, UnityClass::new(1, "GameObject")))
        .unwrap();
    assert!(
        doc.to_yaml_string()
            .ends_with("\r\n--- !u!1 &8\r\nGameObject: {}\r\n")
    );
}

#[test]
fn canonical_unity_round_trip() {
    let mut class = UnityClass::new(1, "GameObject");
    class.set("m_Name", V::Null);
    class.set("empty", "");
    class.set("zero", 0);
    class.set("float", 0.0);
    class.set("max", u64::MAX);
    class.set("plus", f64::INFINITY);
    class.set("minus", f64::NEG_INFINITY);
    let texts = [
        "123",
        "0001",
        "true",
        "false",
        "null",
        "~",
        "yes",
        "no",
        "A # B",
        "x: y",
        "line1\nline2",
        " head",
        "tail ",
        "\"quoted\"",
        "'single'",
        "a\tb",
        "1e-05",
        ".inf",
        "off",
        "[x]",
        "a\\b",
    ];
    class.set("texts", texts.map(V::from).to_vec());
    let mut component = V::empty_object();
    component
        .as_object_mut()
        .unwrap()
        .insert("component".into(), YamlRef::local(-42).to_unity_value());
    class.set("m_Component", vec![component]);
    class.set(
        "m_Script",
        YamlRef::external(11500000, Guid([0xab; 16]), 3).to_unity_value(),
    );
    class.set("nested", vec![V::Array(vec![V::Null, V::Int(1)])]);
    let mut doc = YamlDocument::new();
    doc.line_ending = LineEnding::CrLf;
    doc.has_bom = true;
    doc.add_entry(YamlEntry::new(-99, class.clone()).with_stripped(true))
        .unwrap();
    let output = doc.to_yaml_string();
    assert!(output.starts_with("\u{feff}%YAML 1.1\r\n%TAG !u! tag:unity3d.com,2011:\r\n--- !u!1 &-99 stripped\r\nGameObject:\r\n  m_Name:\r\n  empty: \"\"\r\n  zero: 0\r\n  float: 0.0\r\n"));
    assert!(output.contains("  m_Component:\r\n  - component: {fileID: -42}\r\n"));
    assert!(output.contains("  plus: .inf\r\n  minus: -.inf\r\n"));
    assert!(!output.contains("{fileID: 0}"));
    for s in &texts[..10] {
        assert!(output.contains(&format!("\"{s}\"")));
    }
    let parsed = YamlDocument::parse(&output).unwrap();
    assert!(parsed.get(-99).unwrap().stripped);
    assert_eq!(parsed.get(-99).unwrap().class, class);
    doc.set_field(-99, "nan", f64::NAN).unwrap();
    assert!(doc.to_yaml_string().ends_with("  nan: .nan\r\n"));
}

#[test]
fn omitted_values_and_block_comments_stay_in_place() {
    for nl in ["\n", "\r\n", "\r"] {
        let source="a: |-  # keep this |\n\n  old\n  text  \n\nlist:\n-\n- > # note\n    folded\n- next\nobj: {empty, other: 2}\n".replace('\n',nl);
        let mut doc = YamlDocument::parse(&source).unwrap();
        let node = doc.get(0).unwrap().properties_node().unwrap();
        assert_eq!(node.get("a").unwrap().line, 1);
        assert_eq!(node.get_path("list[1]").unwrap().line, 8);
        assert!(node.get("list").unwrap().raw(&source).starts_with('-'));
        doc.set_field(0, "a", "new").unwrap();
        doc.set_path(0, "list[0]", 12).unwrap();
        doc.set_path(0, "list[1]", "again").unwrap();
        doc.set_path(0, "obj.empty", 7).unwrap();
        let expected="a: new  # keep this |\n\nlist:\n- 12\n- again # note\n- next\nobj: {empty: 7, other: 2}\n".replace('\n',nl);
        assert_eq!(doc.to_yaml_string(), expected);
        assert_eq!(
            YamlDocument::parse(&expected)
                .unwrap()
                .get(0)
                .unwrap()
                .class,
            doc.get(0).unwrap().class
        );
    }
}

#[test]
fn large_prefab_keeps_every_byte_outside_the_name() {
    let mut source = String::from("--- !u!114 &1\nMonoBehaviour:\n  data: ");
    source.extend(std::iter::repeat_n('0', 17 * 1024 * 1024));
    source.push_str("\n  m_Name: Old # keep\n--- !u!1 &-2 stripped\nGameObject:\n  m_Name: Old\n");
    let mut doc = YamlDocument::from_string(source).unwrap();
    doc.set_field(1, "m_Name", "New").unwrap();
    let output = doc.to_yaml_string();
    let original = doc.source();
    let start = original.find("Old").unwrap();
    assert!(output[..start] == original[..start]);
    assert_eq!(&output[start..start + 3], "New");
    assert_eq!(&output[start + 3..], &original[start + 3..]);
}

#[test]
fn edit_empty_key_in_settings_and_reparse() {
    let source = "--- !u!129 &1\nPlayerSettings:\n  defines:\n    : TextMeshPro;UNITY_POST_PROCESSING_STACK_V2\n    Android: OTHER\n";
    let mut doc = YamlDocument::parse(source).unwrap();
    assert_eq!(
        &source[doc.get(1).unwrap().field_span("defines.").unwrap()],
        "TextMeshPro;UNITY_POST_PROCESSING_STACK_V2"
    );
    doc.set_path(1, "defines.", "NEW").unwrap();
    let output = doc.to_yaml_string();
    assert_eq!(
        output,
        source.replace("TextMeshPro;UNITY_POST_PROCESSING_STACK_V2", "NEW")
    );
    assert_eq!(
        YamlDocument::parse(&output).unwrap().get(1).unwrap().class,
        doc.get(1).unwrap().class
    );
}
