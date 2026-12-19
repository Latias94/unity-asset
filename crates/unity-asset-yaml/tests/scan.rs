use unity_asset_yaml::{
    ClassId, Guid, PathId, UnityValue as V, YamlDocument, YamlRef, YamlScanner,
};

fn collect_refs(path: &str, value: &V, refs: &mut Vec<(String, YamlRef)>) {
    if let Some(r) = YamlRef::from_unity_value(value) {
        refs.push((path.to_owned(), r));
    }
    if let Some(map) = value.as_object() {
        for (key, item) in map {
            collect_refs(&format!("{path}.{key}"), item, refs);
        }
    } else if let Some(items) = value.as_array() {
        for (i, item) in items.iter().enumerate() {
            collect_refs(&format!("{path}[{i}]"), item, refs);
        }
    }
}

#[test]
fn hierarchy_paths_lines_and_references_match_full_projection() {
    let scene = "\u{feff}# {fileID: 555}
%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &-1234567890123456789
GameObject:
  m_Name: \"玩家 #1\" # {fileID: 123}
  m_TagString: MainCamera
  m_Component:
  - component: {fileID: 10}
  - component: {fileID: -11}
  ignored: '{fileID: 456}'
  nested:
    m_Name: ignore
    m_TagString: ignore
--- !u!4 &10
Transform:
  m_GameObject: {fileID: -1234567890123456789}
  m_Father: {fileID: 0}
  m_Children:
  - {fileID: 12}
  - {fileID: 13}
--- !u!224 &12
RectTransform:
  m_Father: {fileID: 10}
  m_GameObject: {fileID: 14}
  m_Children: []
--- !u!114 &-11 stripped
MonoBehaviour:
  m_Name:
  m_Script: {type: 3, guid: 00000000000000001000000000000000, fileID: 11500000}
  nested: [{object: {fileID: -19}}, {object: {fileID: 0}}]
  block:
    fileID: -9223372036854775808
    type: 2
  invalid: {fileID: 2, guid: nope}
  quoted: {fileID: '6'}
  emptyKey:
    : {fileID: 100}
  notes: |-
    --- !u!4 &999
    commented: {fileID: 777}
";
    for nl in ["\n", "\r\n", "\r"] {
        let input = scene.replace('\n', nl);
        let scanned = YamlScanner::scan_bytes(input.as_bytes()).unwrap();
        assert_eq!(scanned.len(), 4);
        let go = &scanned[0];
        assert_eq!(
            (go.line, go.class_id, go.file_id),
            (4, ClassId(1), PathId(-1234567890123456789))
        );
        assert_eq!(go.name.as_deref(), Some("玩家 #1"));
        assert_eq!(go.tag.as_deref(), Some("MainCamera"));
        assert_eq!(go.components, [PathId(10), PathId(-11)]);
        assert_eq!(go.references[0].path, "m_Component[0].component");
        assert_eq!(go.references[0].line, 9);
        let tr = &scanned[1];
        assert_eq!(tr.game_object, Some(go.file_id));
        assert_eq!(tr.father, Some(PathId::NULL));
        assert_eq!(tr.children, [PathId(12), PathId(13)]);
        assert_eq!(scanned[2].father, Some(tr.file_id));
        assert_eq!(scanned[2].game_object, Some(PathId(14)));
        let mono = &scanned[3];
        assert!(mono.stripped);
        assert_eq!(mono.file_id, PathId(-11));
        assert_eq!(mono.name.as_deref(), Some(""));
        assert_eq!(
            mono.script_guid,
            Some(Guid::from_hex("00000000000000001000000000000000").unwrap())
        );
        assert_eq!(
            mono.references.iter().map(|r| r.line).collect::<Vec<_>>(),
            [30, 31, 31, 33, 38]
        );
        assert_eq!(mono.references[1].path, "nested[0].object");
        assert_eq!(mono.references[3].reference.file_id, PathId(i64::MIN));
        let doc = YamlDocument::parse(&input).unwrap();
        for (entry, scan) in doc.entries().iter().zip(scanned) {
            let mut expected = Vec::new();
            for (name, value) in entry.class.properties() {
                collect_refs(name, value, &mut expected);
            }
            assert_eq!(
                scan.references
                    .into_iter()
                    .map(|r| (r.path, r.reference))
                    .collect::<Vec<_>>(),
                expected
            );
        }
    }
}

#[test]
fn no_size_cutoff_or_lookahead_into_later_errors() {
    let input = format!(
        "--- !u!1 &1\nGameObject:\n  blob: {}\n  m_Name: Late\n  late: {{fileID: -7}}\n--- !u!4 &10\nTransform:\n  m_GameObject: {{fileID: 1}}\n--- !u!1 &bad\n",
        "0".repeat(2 * 1024 * 1024 + 1)
    );
    let mut iter = YamlScanner::iter(&input);
    let a = iter.next().unwrap().unwrap();
    assert_eq!(a.name.as_deref(), Some("Late"));
    assert_eq!(a.references[0].reference, YamlRef::local(-7));
    assert_eq!(a.references[0].line, 5);
    assert_eq!(iter.next().unwrap().unwrap().game_object, Some(PathId(1)));
    assert!(iter.next().unwrap().is_err());
    assert!(iter.next().is_none());
}

#[test]
fn tagged_and_untagged_scans_keep_the_right_property_root() {
    let source = "GameObject:\n  m_Name: Root\n  ref: {fileID: -1}\n";
    let go = YamlScanner::scan(source).unwrap().remove(0);
    assert_eq!(go.class_id, ClassId(1));
    assert_eq!(go.name.as_deref(), Some("Root"));
    assert_eq!(go.references[0].path, "ref");
    let multiple = format!("{source}second: 1\n");
    let flat = YamlScanner::scan(&multiple).unwrap().remove(0);
    assert_eq!(flat.class_id, ClassId(0));
    assert_eq!(flat.name, None);
    assert_eq!(flat.references[0].path, "GameObject.ref");
}
