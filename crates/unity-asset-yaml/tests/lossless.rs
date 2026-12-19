use std::{fs, path::Path};
use unity_asset_yaml::{
    ClassId, LineEnding, NodeKind, PathId, StructureStyle, UnityValue as V, YamlDocument,
    YamlScanner,
};

fn fixture(file: &str) -> YamlDocument {
    YamlDocument::load(Path::new("tests/fixtures").join(file)).unwrap()
}

#[test]
fn every_fixture_is_byte_exact_and_scannable() {
    let mut count = 0;
    for file in fs::read_dir("tests/fixtures").unwrap() {
        let path = file.unwrap().path();
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let doc = YamlDocument::from_bytes(&bytes).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        assert_eq!(doc.to_yaml_string().as_bytes(), bytes, "{path:?}");
        assert!(!doc.entries().is_empty());
        let scan = YamlScanner::scan_bytes(&bytes).unwrap();
        assert_eq!(doc.entries().len(), scan.len());
        for (entry, summary) in doc.entries().iter().zip(scan) {
            assert_eq!(entry.anchor, summary.file_id);
            assert_eq!(entry.class.class_id, summary.class_id);
            assert_eq!(entry.class.class_name, summary.class_name);
            assert_eq!(entry.stripped, summary.stripped);
            for r in summary.references {
                let v = entry
                    .class
                    .get_path(&r.path)
                    .unwrap_or_else(|| panic!("{path:?}: {}", r.path));
                assert_eq!(
                    unity_asset_yaml::YamlRef::from_unity_value(v),
                    Some(r.reference)
                );
            }
        }
        count += 1;
    }
    assert!(count >= 9);
}

#[test]
fn real_prefab_anchors_queries_and_empty_values() {
    let doc = fixture("UnityExtraAnchorData.prefab");
    assert_eq!(doc.by_class_id(ClassId(114)).count(), 2);
    let id = PathId(3126906273433738648);
    let entry = doc.get(id).unwrap();
    assert!(entry.stripped);
    assert_eq!(entry.extra_header, "stripped");
    assert_eq!(
        doc.by_class_name("MonoBehaviour").last().unwrap().anchor,
        id
    );
    assert_eq!(doc.filter(|c| c.get("m_Name") == Some(&V::Null)).count(), 2);
    assert_eq!(
        fixture("MultiDoc.asset")
            .filter(|c| c.name() == Some("HealthPiece"))
            .next()
            .unwrap()
            .anchor,
        PathId(1158508787625206)
    );
    assert_eq!(
        fixture("SingleDoc.asset")
            .get(1)
            .unwrap()
            .class
            .get("productName"),
        Some(&V::from("TowerLoot"))
    );
}

#[test]
fn meta_inverted_and_omitted_scalars_are_distinct() {
    let doc = fixture("InvertedScalar.dll.meta");
    let class = &doc.entries()[0].class;
    assert_eq!(
        class
            .get_path("PluginImporter.platformData[0].first")
            .unwrap()
            .get(""),
        Some(&V::from("Any"))
    );
    assert_eq!(
        class.get_path("PluginImporter.platformData[1].first.Any"),
        Some(&V::Null)
    );
    let doc = fixture("MetaFileWithoutTags.meta");
    let cls = &doc.entries()[0].class;
    assert_eq!(cls.properties().len(), 3);
    assert_eq!(cls.get("fileFormatVersion"), Some(&V::Int(2)));
    assert_eq!(
        cls.get("guid"),
        Some(&V::from("7b042741569854557813adece4fc66e7"))
    );
    assert_eq!(
        cls.get_path("PluginImporter.serializedVersion"),
        Some(&V::Int(2))
    );
}

#[test]
fn meta_with_bom_duplicates_empty_key_and_long_numbers() {
    for nl in [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr] {
        let input="\u{feff}# top  \nfileFormatVersion: 2\nguid: 00000000000000001000000000000000\nNativeFormatImporter:\n  serializedVersion: 1\n  serializedVersion: 2 # last\n  defines:\n    : TextMeshPro;UNITY_POST_PROCESSING_STACK_V2\n  componentElementIdentifiers: 10000000110000001200000013000000\n  mask: 0000000001000000\n  userData: ".replace('\n',nl.as_str());
        let mut doc = YamlDocument::parse(&input).unwrap();
        assert!(doc.has_bom);
        assert_eq!(doc.line_ending, nl);
        assert_eq!(doc.header().preamble, format!("# top  {}", nl.as_str()));
        assert_eq!(doc.to_yaml_string(), input);
        assert_eq!(doc.warnings().len(), 1);
        assert_eq!(doc.warnings()[0].line, 6);
        assert_eq!(&input[doc.warnings()[0].span.clone()], "serializedVersion");
        let entry = doc.get(PathId::NULL).unwrap();
        assert!(entry.header.is_none());
        assert_eq!(entry.class.properties().len(), 3);
        assert_eq!(
            entry.class.get("guid"),
            Some(&V::from("00000000000000001000000000000000"))
        );
        let importer = entry.class.get("NativeFormatImporter").unwrap();
        assert_eq!(importer.get("serializedVersion"), Some(&V::Int(2)));
        assert_eq!(
            importer.get("componentElementIdentifiers"),
            Some(&V::from("10000000110000001200000013000000"))
        );
        assert_eq!(importer.get("mask"), Some(&V::from("0000000001000000")));
        assert_eq!(importer.get("userData"), Some(&V::Null));
        assert_eq!(
            importer.get("defines").unwrap().get(""),
            Some(&V::from("TextMeshPro;UNITY_POST_PROCESSING_STACK_V2"))
        );
        let fields = entry
            .properties_node()
            .unwrap()
            .get("NativeFormatImporter")
            .unwrap()
            .fields()
            .unwrap();
        assert_eq!(fields[0].0.text(), fields[1].0.text());
        doc.set_path(0, "NativeFormatImporter.serializedVersion", 3)
            .unwrap();
        assert_eq!(doc.to_yaml_string(), input.replace("2 # last", "3 # last"));
    }
}

#[test]
fn scalar_resolution_never_rounds_overflow_or_quoted_text() {
    let input = "ints: [0, 1, -9223372036854775808, 9223372036854775807, 18446744073709551615, 18446744073709551616]\nfloats: [0.0, -.5, 1e-05, .inf, -.Inf, .NaN]\nflags: [true, FALSE, yes, no, on, off]\nstrings: ['true', \"123\", 'null', 001, 1.0.0, 0x01004b9000490000, 01.00]\n";
    let doc = YamlDocument::parse(input).unwrap();
    let cls = &doc.entries()[0].class;
    assert_eq!(
        cls.get("ints").unwrap().as_array().unwrap(),
        [
            V::Int(0),
            V::Int(1),
            V::Int(i64::MIN),
            V::Int(i64::MAX),
            V::UInt(u64::MAX),
            V::from("18446744073709551616")
        ]
    );
    let floats = cls.get("floats").unwrap().as_array().unwrap();
    assert_eq!(
        &floats[..5],
        [
            V::Float(0.0),
            V::Float(-0.5),
            V::Float(1e-5),
            V::Float(f64::INFINITY),
            V::Float(f64::NEG_INFINITY)
        ]
    );
    assert!(floats[5].as_f64().unwrap().is_nan());
    assert_eq!(
        cls.get("flags").unwrap().as_array().unwrap(),
        [true, false, true, false, true, false].map(V::Bool)
    );
    assert_eq!(
        cls.get("strings").unwrap().as_array().unwrap(),
        [
            "true",
            "123",
            "null",
            "001",
            "1.0.0",
            "0x01004b9000490000",
            "01.00"
        ]
        .map(V::from)
    );
    assert_eq!(doc.to_yaml_string(), input);
    let doc = fixture("MultipleTypesDoc.asset");
    for i in 0..8 {
        assert!(matches!(
            doc.get(1).unwrap().class.get(&format!("scalar_str_{i:03}")),
            Some(V::String(_))
        ));
    }
}

#[test]
fn flow_json_and_untagged_class() {
    let source = r#"{"version":1,"data":{"k":"text","items":[1,2]}}"#;
    let mut doc = YamlDocument::parse(source).unwrap();
    assert_eq!(doc.to_yaml_string(), source);
    let entry = &doc.entries()[0];
    assert!(matches!(
        entry.root.as_ref().unwrap().kind,
        NodeKind::Mapping {
            style: StructureStyle::Flow,
            ..
        }
    ));
    assert_eq!(&source[entry.field_span("data.items[1]").unwrap()], "2");
    doc.set_path(0, "data.items[1]", 33).unwrap();
    assert_eq!(doc.to_yaml_string(), source.replace(",2]", ",33]"));
    let source = "---\nGameObject:\n  m_Name: Demo\n";
    let doc = YamlDocument::parse(source).unwrap();
    assert_eq!(doc.entries()[0].class.class_id, ClassId(1));
    assert_eq!(doc.to_yaml_string(), source);
}

#[test]
fn empty_inputs_and_errors() {
    for source in ["", " \r\n", "\u{feff}# comment only"] {
        let doc = YamlDocument::parse(source).unwrap();
        assert!(doc.entries().is_empty());
        assert_eq!(doc.to_yaml_string(), source);
    }
    for s in [
        "--- !u!1 &9223372036854775808\nGameObject: {}",
        "--- !u!2 &x\n",
        "broken: [1, 2",
        "--- !u!1 &1\n",
    ] {
        assert!(YamlDocument::parse(s).is_err(), "{s}");
        assert!(YamlScanner::scan(s).is_err(), "{s}");
    }
    assert!(YamlDocument::from_bytes(&[255]).is_err());
    assert!(YamlScanner::scan_bytes(&[255]).is_err());
}
