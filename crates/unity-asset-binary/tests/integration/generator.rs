use super::*;
use clrmeta::{
    AssemblyRow, CodedIndex, CustomAttributeRow, FieldRow, MemberRefRow, Metadata, NestedClassRow,
    TableId, TypeDefRow, TypeRefRow,
};
use unity_asset_core::{ScriptId, TypedArray};

const VERSION: &str = "2022.3.48f1";
fn put(b: &mut [u8], offset: usize, value: u32) {
    b[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}
fn pe(section: &[u8], cli: bool) -> Vec<u8> {
    let mut b = vec![0; 512];
    b[..2].copy_from_slice(b"MZ");
    put(&mut b, 60, 128);
    b[128..130].copy_from_slice(b"PE");
    put(&mut b, 132, 0x1014c);
    put(&mut b, 148, 0x210200e0);
    let opt = 152;
    put(&mut b, opt, 0x10b);
    put(&mut b, opt + 28, 0x400000);
    put(&mut b, opt + 32, 4096);
    put(&mut b, opt + 36, 512);
    put(&mut b, opt + 56, 8192);
    put(&mut b, opt + 60, 512);
    put(&mut b, opt + 92, 16);
    if cli {
        put(&mut b, opt + 208, 4096);
        put(&mut b, opt + 212, 72);
    }
    let s = opt + 224;
    b[s..s + 5].copy_from_slice(b".data");
    put(&mut b, s + 8, section.len() as u32);
    put(&mut b, s + 12, 4096);
    put(&mut b, s + 16, section.len().next_multiple_of(512) as u32);
    put(&mut b, s + 20, 512);
    put(&mut b, s + 36, 0xc0000040);
    b.extend(section);
    b.resize(b.len().next_multiple_of(512), 0);
    b
}
fn token(table: TableId, row: u32) -> CodedIndex {
    CodedIndex {
        table: Some(table),
        row,
    }
}
fn dll() -> Vec<u8> {
    // Empty BSJB root with three streams, populated by the clrmeta writer.
    let mut root = vec![0; 96];
    root[..4].copy_from_slice(b"BSJB");
    put(&mut root, 4, 0x10001);
    put(&mut root, 12, 4);
    root[16..18].copy_from_slice(b"v4");
    put(&mut root, 20, 3 << 16);
    put(&mut root, 24, 72);
    put(&mut root, 28, 24);
    root[32..34].copy_from_slice(b"#~");
    put(&mut root, 36, 96);
    root[44..52].copy_from_slice(b"#Strings");
    put(&mut root, 56, 96);
    root[64..69].copy_from_slice(b"#Blob");
    root[76] = 2;
    root[79] = 1;
    let mut md = Metadata::parse(&root).unwrap();
    md.strings = clrmeta::StringsHeap::new();
    md.blobs = clrmeta::BlobHeap::new();
    md.assemblies.push(AssemblyRow {
        name: md.strings.add("Game"),
        ..Default::default()
    });
    for (ns, name) in [
        ("UnityEngine", "MonoBehaviour"),
        ("UnityEngine", "SerializeField"),
        ("System.Collections.Generic", "List`1"),
        ("UnityEngine", "Vector3"),
        ("System", "ValueType"),
        ("System", "Enum"),
        ("UnityEngine", "GameObject"),
        ("System", "Object"),
        ("System", "NonSerializedAttribute"),
        ("UnityEngine", "ScriptableObject"),
        ("UnityEngine", "Matrix4x4"),
    ] {
        md.type_refs.push(TypeRefRow {
            type_name: md.strings.add(name),
            type_namespace: md.strings.add(ns),
            ..Default::default()
        });
    }
    let reference = |row| token(TableId::TypeRef, row);
    for (name, base, field_list, flags) in [
        ("Actor", reference(1), 1, 1),
        ("Player", token(TableId::TypeDef, 1), 2, 1),
        ("Stats", reference(5), 15, 0x2002),
        ("Mode", reference(6), 16, 1),
        ("Link", reference(8), 17, 0x2001),
        ("Box`1", reference(8), 19, 0x2001),
        ("GenericBase`1", reference(10), 20, 1),
        ("Settings", token(TableId::TypeSpec, 1), 21, 1),
        ("TransformData", reference(10), 23, 1),
    ] {
        md.type_defs.push(TypeDefRow {
            flags,
            type_name: md.strings.add(name),
            type_namespace: if name == "Stats" {
                0
            } else {
                md.strings.add("Demo")
            },
            extends: base,
            field_list,
            method_list: 1,
        });
    }
    for owner in [6, 7] {
        md.generic_params.push(clrmeta::GenericParamRow {
            number: 0,
            flags: 0,
            owner: token(TableId::TypeDef, owner),
            name: md.strings.add("T"),
        });
    }
    md.type_specs.push(clrmeta::TypeSpecRow {
        signature: md.blobs.add(&[0x15, 0x12, 7 << 2, 1, 8]),
    });
    md.nested_classes.push(NestedClassRow {
        nested_class: 3,
        enclosing_class: 2,
    });
    let fields: &[(&str, u16, &[u8])] = &[
        ("baseId", 6, &[8]),
        ("score", 6, &[8]),
        ("label", 1, &[14]),
        ("ignored", 6, &[8]),
        ("weights", 6, &[0x15, 0x12, 13, 1, 12]),
        ("position", 6, &[0x11, 17]),
        ("stats", 6, &[0x11, 12]),
        ("mode", 6, &[0x11, 16]),
        ("target", 6, &[0x12, 29]),
        ("bytes", 6, &[0x1d, 5]),
        ("first", 6, &[0x12, 20]),
        ("constant", 0x56, &[8]),
        ("readonly", 0x26, &[8]),
        ("staticField", 0x16, &[8]),
        ("hp", 6, &[8]),
        ("value__", 6, &[8]),
        ("id", 6, &[8]),
        ("next", 6, &[0x12, 20]),
        ("item", 6, &[0x13, 0]),
        ("inherited", 6, &[0x13, 0]),
        ("boxed", 6, &[0x15, 0x12, 6 << 2, 1, 8]),
        ("after", 6, &[8]),
        ("matrix", 6, &[0x11, 45]),
    ];
    for &(name, flags, sig) in fields {
        md.fields.push(FieldRow {
            name: md.strings.add(name),
            flags,
            signature: md.blobs.add(&[&[6], sig].concat()),
        });
    }
    for (i, attr) in [2, 9].into_iter().enumerate() {
        md.member_refs.push(MemberRefRow {
            class: reference(attr),
            name: md.strings.add(".ctor"),
            signature: md.blobs.add(&[0x20, 0, 1]),
        });
        md.custom_attributes.push(CustomAttributeRow {
            parent: token(TableId::Field, i as u32 + 3),
            attr_type: token(TableId::MemberRef, i as u32 + 1),
            value: md.blobs.add(&[1, 0, 0, 0]),
        });
    }
    for (table, len) in [
        (TableId::TypeRef, md.type_refs.len()),
        (TableId::TypeDef, md.type_defs.len()),
        (TableId::Field, md.fields.len()),
        (TableId::MemberRef, md.member_refs.len()),
        (TableId::CustomAttribute, md.custom_attributes.len()),
        (TableId::Assembly, md.assemblies.len()),
        (TableId::NestedClass, md.nested_classes.len()),
        (TableId::GenericParam, md.generic_params.len()),
        (TableId::TypeSpec, md.type_specs.len()),
    ] {
        md.tables_header.set_row_count(table, len as u32);
    }
    let metadata = md.write();
    let mut section = vec![0; 72];
    put(&mut section, 0, 72);
    put(&mut section, 4, 0x50002);
    put(&mut section, 8, 4096 + 72);
    put(&mut section, 12, metadata.len() as u32);
    put(&mut section, 16, 1);
    section.extend(metadata);
    pe(&section, true)
}
fn key() -> SchemaKey {
    SchemaKey {
        unity_version: VERSION.into(),
        class_id: 114.into(),
        script_id: Some(ScriptId([3; 16])),
        mode: SchemaMode::Release,
    }
}

#[test]
fn managed_layout_and_decode() -> Result<()> {
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    let bytes = dll();
    generator.load_dll(&bytes)?;
    assert!(generator.load_dll(&bytes[..550]).is_err());
    let tree = generator.generate("Game.dll", "Demo.Player")?;
    let mut expected = vec![
        (0, "MonoBehaviour", "Base", -1, false),
        (1, "PPtr<GameObject>", "m_GameObject", 12, false),
        (2, "int", "m_FileID", 4, false),
        (2, "SInt64", "m_PathID", 8, false),
        (1, "UInt8", "m_Enabled", 1, true),
        (1, "PPtr<MonoScript>", "m_Script", 12, false),
        (2, "int", "m_FileID", 4, false),
        (2, "SInt64", "m_PathID", 8, false),
        (1, "string", "m_Name", -1, false),
        (2, "Array", "Array", -1, true),
        (3, "int", "size", 4, false),
        (3, "char", "data", 1, false),
        (1, "int", "baseId", 4, false),
        (1, "int", "score", 4, false),
        (1, "string", "label", -1, false),
        (2, "Array", "Array", -1, true),
        (3, "int", "size", 4, false),
        (3, "char", "data", 1, false),
        (1, "vector", "weights", -1, false),
        (2, "Array", "Array", -1, true),
        (3, "int", "size", 4, false),
        (3, "float", "data", 4, false),
        (1, "Vector3f", "position", 12, false),
        (2, "float", "x", 4, false),
        (2, "float", "y", 4, false),
        (2, "float", "z", 4, false),
        (1, "Stats", "stats", 4, false),
        (2, "int", "hp", 4, false),
        (1, "int", "mode", 4, false),
        (1, "PPtr<GameObject>", "target", 12, false),
        (2, "int", "m_FileID", 4, false),
        (2, "SInt64", "m_PathID", 8, false),
        (1, "vector", "bytes", -1, false),
        (2, "Array", "Array", -1, true),
        (3, "int", "size", 4, false),
        (3, "UInt8", "data", 1, false),
    ];
    for i in 1..=10 {
        expected.push((
            i,
            "Link",
            if i == 1 { "first" } else { "next" },
            4 * (11 - i as i32),
            false,
        ));
        expected.push((i + 1, "int", "id", 4, false));
    }
    let actual: Vec<_> = tree
        .nodes()
        .iter()
        .map(|n| {
            (
                n.level,
                n.type_name.as_str(),
                n.name.as_str(),
                n.byte_size,
                n.aligned(),
            )
        })
        .collect();
    assert_eq!(actual, expected);
    let mut raw = vec![0; 28];
    raw[12] = 1;
    raw.extend(3i32.to_le_bytes());
    raw.extend(b"one\0");
    for v in [11i32, 42, 2] {
        raw.extend(v.to_le_bytes());
    }
    raw.extend(b"hi\0\0");
    raw.extend(2i32.to_le_bytes());
    for v in [0.25f32, 0.5, 1., 2., 3.] {
        raw.extend(v.to_le_bytes());
    }
    for v in [100i32, 2, 1] {
        raw.extend(v.to_le_bytes());
    }
    raw.extend((-42i64).to_le_bytes());
    raw.extend([3, 0, 0, 0, 7, 8, 9, 0]);
    for i in 1i32..=10 {
        raw.extend(i.to_le_bytes());
    }
    let mut reader = BinaryReader::new(&raw, Endian::Little);
    let value = tree.decode(&mut reader, Default::default())?;
    assert_eq!(reader.remaining(), 0);
    assert_eq!(value.get("score").unwrap().as_i64(), Some(42));
    assert_eq!(value.get("label").unwrap().as_str(), Some("hi"));
    assert_eq!(
        value.get("weights").unwrap().as_typed_array(),
        Some(&TypedArray::F32(vec![0.25, 0.5]))
    );
    assert_eq!(
        value.get("stats").unwrap().get("hp").unwrap().as_i64(),
        Some(100)
    );
    assert_eq!(
        value
            .get("target")
            .unwrap()
            .get("m_PathID")
            .unwrap()
            .as_i64(),
        Some(-42)
    );
    let mut link = value.get("first").unwrap();
    for _ in 1..10 {
        link = link.get("next").unwrap();
    }
    assert_eq!(link.get("id").unwrap().as_i64(), Some(10));
    assert_eq!(generator.generate_all().len(), 4);
    generator.bind_script(ScriptId([3; 16]), "Game", "Demo", "Player");
    let registry = generator.to_json_registry();
    for resolver in [&generator as &dyn SchemaResolver, &registry] {
        assert_eq!(
            resolver.resolve(&key())?.unwrap().tree.nodes().len(),
            actual.len()
        );
        assert_eq!(
            resolver
                .resolve_script(&key(), "Game.dll", "Demo", "Player")?
                .unwrap()
                .coverage,
            SchemaCoverage::Complete
        );
        assert!(
            resolver
                .resolve_script(
                    &SchemaKey {
                        script_id: None,
                        ..key()
                    },
                    "Other",
                    "Demo",
                    "Player"
                )?
                .is_none()
        );
    }
    Ok(())
}
#[test]
fn scriptable_object_closed_generic_layout() -> Result<()> {
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION).with_builtin_tpk(false);
    generator.load_dll(&dll())?;
    for class in ["Link", "Missing", "GenericBase`1", "Box`1"] {
        assert!(
            generator
                .resolve_script(&key(), "Game", "Demo", class)?
                .is_none()
        );
    }
    let schema = generator
        .resolve_script(&key(), "Game", "Demo", "Settings")?
        .unwrap();
    assert_eq!(schema.coverage, SchemaCoverage::Complete);
    let mut raw = vec![0; 32];
    for number in [-13i32, 12345, 9876] {
        raw.extend(number.to_le_bytes());
    }
    let mut reader = BinaryReader::new(&raw, Endian::Little);
    let value = schema.tree.decode(&mut reader, Default::default())?;
    assert_eq!(value.get("inherited").unwrap().as_i64(), Some(-13));
    assert_eq!(
        value.get("boxed").unwrap().get("item").unwrap().as_i64(),
        Some(12345)
    );
    assert_eq!(value.get("after").unwrap().as_i64(), Some(9876));
    assert_eq!(reader.remaining(), 0);
    Ok(())
}

#[cfg(feature = "builtin-tpk")]
#[test]
fn builtin_header_policy_and_matrix_layout() -> Result<()> {
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    generator.load_dll(&dll())?;
    let editor = SchemaKey {
        mode: SchemaMode::Editor,
        ..key()
    };
    assert!(
        generator
            .resolve_script(&editor, "Game", "Demo", "Settings")?
            .is_some()
    );
    generator.set_use_builtin_tpk(false);
    assert!(
        generator
            .resolve_script(&editor, "Game", "Demo", "Settings")
            .is_err()
    );
    generator.set_use_builtin_tpk(true);
    let tree = generator.generate("Game", "Demo.TransformData")?;
    let registry = CompositeTypeTreeRegistry(vec![std::sync::Arc::new(generator)]);
    assert!(
        registry
            .resolve_with_options(&editor, Some(("Game", "Demo", "Settings")), false)
            .is_err()
    );
    let mesh = TpkTypeTreeRegistry::builtin()?
        .resolve(&SchemaKey {
            class_id: 43.into(),
            script_id: None,
            ..key()
        })?
        .unwrap();
    fn matrix_names(tree: &TypeTree) -> Vec<&str> {
        let matrix = tree
            .nodes()
            .iter()
            .position(|node| node.type_name == "Matrix4x4f")
            .unwrap();
        tree.children(matrix)
            .map(|index| tree.nodes()[index].name.as_str())
            .collect()
    }
    assert_eq!(matrix_names(&tree).len(), 16);
    assert_eq!(matrix_names(&tree), matrix_names(&mesh.tree));
    Ok(())
}

#[test]
fn script_registry_roundtrip() -> Result<()> {
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    generator.load_dll(&dll())?;
    generator.bind_script(ScriptId([3; 16]), "Game", "Demo", "Actor");
    let mut bytes = Vec::new();
    generator.to_json_registry().to_writer(&mut bytes)?;
    let registry = JsonTypeTreeRegistry::from_reader(bytes.as_slice())?;
    let unbound = SchemaKey {
        script_id: None,
        ..key()
    };
    assert!(registry.resolve(&unbound)?.is_none());
    for (class, last) in [("Actor", "baseId"), ("Settings", "after")] {
        let script = registry
            .resolve_script(&unbound, "Game.DLL", "Demo", class)?
            .unwrap();
        assert_eq!(script.coverage, SchemaCoverage::Complete);
        assert_eq!(field_names(&script.tree).last(), Some(&last));
    }
    let by_id = registry
        .resolve_script(&key(), "Game", "Demo", "Settings")?
        .unwrap();
    assert_eq!(field_names(&by_id.tree).last(), Some(&"baseId"));
    let other = SchemaKey {
        unity_version: "2021.3.0f1".into(),
        ..key()
    };
    assert!(
        registry
            .resolve_script(&other, "Game", "Demo", "Actor")?
            .is_none()
    );
    Ok(())
}

fn metadata(version: u32) -> Vec<u8> {
    let mut heap = vec![0];
    let mut text = |s: &str| {
        let p = heap.len() as u32;
        heap.extend(s.as_bytes());
        heap.push(0);
        p
    };
    let mut images = vec![0; 80];
    put(&mut images, 0, text("Engine.dll"));
    put(&mut images, 12, 4);
    put(&mut images, 40, text("Game.dll"));
    put(&mut images, 48, 4);
    put(&mut images, 52, 2);
    put(&mut images, 76, 1);
    let (stride, parent, generic, flags, start, field_count) = if version == 24 {
        (92, 20, 28, 32, 36, 72)
    } else {
        (88, 16, 24, 28, 32, 68)
    };
    let mut definitions = vec![];
    for (i, (ns, name, base, first, n)) in [
        ("UnityEngine", "MonoBehaviour", u32::MAX, 0, 0),
        ("System", "Int32", u32::MAX, 0, 0),
        ("System", "String", u32::MAX, 0, 0),
        ("System", "NonSerializedAttribute", u32::MAX, 0, 0),
        ("Demo", "Actor", 0, 0, 1),
        ("Demo", "Player", 4, 1, 3),
    ]
    .into_iter()
    .enumerate()
    {
        let mut row = vec![0; stride];
        put(&mut row, 0, text(name));
        put(&mut row, 4, text(ns));
        put(&mut row, 8, i as u32);
        put(&mut row, parent, base);
        put(&mut row, generic, u32::MAX);
        put(&mut row, flags, 1);
        put(&mut row, start, first);
        row[field_count] = n;
        put(&mut row, stride - 4, 0x02000001 + i as u32);
        definitions.extend(row);
    }
    let mut fields = Vec::new();
    for (i, (name, ty)) in [
        ("baseId", 1u32),
        ("label", 2),
        ("value", 16),
        ("ignored", 1),
    ]
    .into_iter()
    .enumerate()
    {
        fields.extend(text(name).to_le_bytes());
        fields.extend(ty.to_le_bytes());
        fields.extend((0x04000001 + i as u32).to_le_bytes());
    }
    let header = if version == 24 { 264 } else { 256 };
    let mut out = vec![0; header];
    put(&mut out, 0, 0xfab11baf);
    put(&mut out, 4, version);
    put(&mut out, 8, header as u32);
    let mut table = |i: usize, data: &[u8]| {
        let offset = out.len() as u32;
        put(&mut out, 8 + 8 * i, offset);
        put(&mut out, 12 + 8 * i, data.len() as u32);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    table(2, &heap);
    table(11, &fields);
    table(19, &definitions);
    table(20, &images);
    let mut defaults = [0; 12];
    put(&mut defaults, 0, 2);
    put(&mut defaults, 4, 1);
    table(7, &defaults);
    if version == 24 {
        let mut range = [0; 12];
        put(&mut range, 0, 0x04000004);
        put(&mut range, 8, 1);
        table(26, &range);
        table(27, &3u32.to_le_bytes());
    } else {
        let mut method = [0; 32];
        put(&mut method, 4, 3);
        table(5, &method);
        let mut range = [0; 8];
        put(&mut range, 0, 0x04000004);
        table(24, &[1, 0, 0, 0, 0, 0, 0, 0]);
        table(25, &range);
    }
    out
}
fn field_names(tree: &TypeTree) -> Vec<&str> {
    tree.children(0)
        .map(|i| tree.nodes()[i].name.as_str())
        .collect()
}
#[test]
fn metadata_layouts() -> Result<()> {
    for version in [24, 29] {
        let data = metadata(version);
        let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
        generator.load_il2cpp_metadata(&data)?;
        assert!(
            generator
                .load_il2cpp_metadata(&data[..data.len() - 5])
                .is_err()
        );
        let tree = generator.generate("Game", "Demo.Player")?;
        assert_eq!(
            field_names(&tree),
            [
                "m_GameObject",
                "m_Enabled",
                "m_Script",
                "m_Name",
                "baseId",
                "label",
                "value"
            ]
        );
        assert_eq!(tree.nodes().last().unwrap().type_name, "int");
        assert_eq!(
            generator
                .resolve_script(&key(), "Game", "Demo", "Player")?
                .unwrap()
                .coverage,
            SchemaCoverage::Partial
        );
        assert_eq!(generator.generate_all().len(), 2);
        assert!(generator.generate("Engine", "Demo.Player").is_err());
    }
    Ok(())
}
#[test]
fn small_unresolved_type_index_truncates_the_layout() -> Result<()> {
    let mut data = metadata(29);
    let fields = u32::from_le_bytes(data[96..100].try_into().unwrap()) as usize;
    put(&mut data, fields + 16, 8);
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    generator.load_il2cpp_metadata(&data)?;
    let schema = generator
        .resolve_script(&key(), "Game", "Demo", "Player")?
        .unwrap();
    assert_eq!(schema.coverage, SchemaCoverage::Partial);
    assert_eq!(field_names(&schema.tree).last(), Some(&"baseId"));
    Ok(())
}
#[test]
fn native_type_signatures_and_visibility() -> Result<()> {
    let mut native = vec![0; 512];
    // PE32 image base + first section RVA. Each pointer targets an Il2CppType.
    put(&mut native, 24, 17);
    put(&mut native, 28, 0x401040);
    put(&mut native, 40, 6);
    put(&mut native, 48, 6);
    for (i, (tag, flags)) in [
        (0x12, 6),
        (8, 6),
        (14, 1),
        (0x12, 6),
        (0x12, 6),
        (0x12, 6),
        (12, 6),
    ]
    .into_iter()
    .enumerate()
    {
        let i = if i == 6 { 16 } else { i };
        put(&mut native, 64 + i * 4, 0x401100 + 8 * i as u32);
        put(&mut native, 256 + i * 8, i as u32);
        put(&mut native, 260 + i * 8, (tag << 16) | flags);
    }
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    generator.load_il2cpp(&pe(&native, false), &metadata(29))?;
    let schema = generator
        .resolve_script(&key(), "Game", "Demo", "Player")?
        .unwrap();
    assert_eq!(schema.coverage, SchemaCoverage::Complete);
    assert_eq!(
        field_names(&schema.tree),
        [
            "m_GameObject",
            "m_Enabled",
            "m_Script",
            "m_Name",
            "baseId",
            "value"
        ]
    );
    assert_eq!(schema.tree.nodes().last().unwrap().type_name, "float");
    Ok(())
}
#[test]
fn load_game_layouts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let data = root.path().join("Game_Data");
    let managed = data.join("Managed");
    std::fs::create_dir_all(&managed)?;
    std::fs::write(managed.join("Game.dll"), dll())?;
    let mut generator = AssemblyTypeTreeGenerator::new(VERSION);
    generator.load_game_dir(root.path())?;
    assert_eq!(generator.generate_all().len(), 4);
    let dir = data.join("il2cpp_data/Metadata");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("global-metadata.dat"), metadata(29))?;
    generator.load_game_dir(root.path())?;
    assert_eq!(
        generator
            .generate("Game", "Demo.Player")?
            .nodes()
            .last()
            .unwrap()
            .name,
        "value"
    );
    Ok(())
}
