use super::*;
use crate::{
    models::{default_scan_roots, normalize_scan_roots},
    references::{group_reference_contexts_and_objects, stable_id_for},
    scan::normalize_watch_paths_for_incremental,
};
use std::path::PathBuf;
use unity_asset_binary::AssetBundle;
use unity_asset_search_core::to_terms;
#[test]
fn bundle_container_entries_are_indexed_when_enabled() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();

    let sample_bundle = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../tests/samples/char_118_yuki.ab");
    assert!(sample_bundle.is_file(), "missing test bundle sample");

    let dest_bundle = temp.path().join("Assets/sample.ab");
    fs::copy(&sample_bundle, &dest_bundle).unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create_with_options(
        &paths,
        SearchIndexOptions {
            index_bundle_container_entries: true,
            max_bundle_container_entries_per_bundle: 10_000,
            ..Default::default()
        },
    )
    .unwrap();
    index.reindex_full(&paths).unwrap();

    let bundle = AssetBundle::from_bytes(fs::read(&dest_bundle).unwrap()).unwrap();
    let extracted: Vec<_> = bundle
        .nodes()
        .iter()
        .enumerate()
        .filter(|(_, n)| n.is_serialized_file())
        .filter_map(|(i, _)| bundle.serialized_file(i).unwrap().container().unwrap())
        .flat_map(|c| c.entries)
        .collect();
    assert!(
        !extracted.is_empty(),
        "sample bundle had no container entries"
    );

    let needle = extracted[0].path.rsplit('/').next().unwrap();
    let query = format!("type:bundlecontainer {needle}");
    let resp = index
        .search_enriched(paths.project_root.as_path(), &query, 50)
        .unwrap();

    assert!(
        resp.hits.iter().any(|h| h.kind == "BundleContainer"),
        "expected BundleContainer hits"
    );
    assert!(
        resp.hits
            .iter()
            .any(|h| h.kind == "BundleContainer" && h.location.path == "Assets/sample.ab"),
        "expected BundleContainer hit with location pointing at bundle"
    );
}

#[test]
fn default_scan_roots_includes_unity_dirs_when_present() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();
    fs::create_dir_all(temp.path().join("Packages")).unwrap();
    fs::create_dir_all(temp.path().join("ProjectSettings")).unwrap();

    let roots = default_scan_roots(temp.path());
    assert_eq!(roots.len(), 3);
}

#[test]
fn normalize_scan_roots_rejects_outside_project_root() {
    let temp = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();

    let err = normalize_scan_roots(temp.path(), vec![other.path().to_path_buf()]).unwrap_err();
    assert!(err.to_string().contains("inside project root"));
}

#[test]
fn unity_yaml_extraction_picks_primary_name_and_guid() {
    let text = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &1
GameObject:
  m_Name: Player
--- !u!114 &2
MonoBehaviour:
  m_Script: {fileID: 11500000, guid: deadbeefdeadbeefdeadbeefdeadbeef, type: 3}
"#;

    let extracted = extract::yaml::scan(text, None).unwrap();
    assert_eq!(extracted.primary_name.as_deref(), Some("Player"));
    let terms = to_terms(&extracted.content.join(" "));
    assert!(terms.contains("player"));
    assert!(terms.contains("deadbeefdeadbeefdeadbeefdeadbeef"));
    assert!(terms.contains("11500000"));
}

#[test]
fn unity_yaml_hierarchy_paths_build_root_child() {
    let text = r#"%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &10
GameObject:
  m_Name: Root
--- !u!4 &20
Transform:
  m_GameObject: {fileID: 10}
  m_Father: {fileID: 0}
--- !u!1 &11
GameObject:
  m_Name: Child
--- !u!4 &21
Transform:
  m_GameObject: {fileID: 11}
  m_Father: {fileID: 20}
"#;

    let paths = extract::yaml::scan(text, None).unwrap().hierarchy;
    assert!(paths.iter().any(|p| p == "Root/Child"));
}

#[test]
fn group_reference_contexts_merges_hints_for_same_object() {
    let a = ReferenceContext {
        bundle_file_index: None,
        doc_file_id: Some(10),
        doc_class_id: Some(1),
        object_name: Some("Player".to_string()),
        hierarchy_path: Some("Root/Player".to_string()),
        field_hint: Some("m_Material".to_string()),
        source_line: None,
        source_column: None,
    };
    let b = ReferenceContext {
        bundle_file_index: None,
        doc_file_id: Some(10),
        doc_class_id: Some(1),
        object_name: Some("Player".to_string()),
        hierarchy_path: Some("Root/Player".to_string()),
        field_hint: Some("m_Materials[0]".to_string()),
        source_line: None,
        source_column: None,
    };

    let (contexts, objects) =
        group_reference_contexts_and_objects(vec![b, a], "Assets/a.prefab", None);
    assert_eq!(contexts.len(), 1);
    assert_eq!(
        contexts[0].field_hint.as_deref(),
        Some("m_Material, m_Materials[0]")
    );
    assert_eq!(objects.len(), 1);
    assert_eq!(objects[0].location.path, "Assets/a.prefab");
    assert_eq!(objects[0].location.file_id, Some(10));
    assert_eq!(objects[0].location.class_id, Some(1));
    assert_eq!(objects[0].field_hints, vec!["m_Material", "m_Materials[0]"]);
}

#[test]
fn group_reference_contexts_keeps_objects_separate() {
    let a = ReferenceContext {
        bundle_file_index: None,
        doc_file_id: Some(10),
        doc_class_id: Some(1),
        object_name: Some("A".to_string()),
        hierarchy_path: Some("Root/A".to_string()),
        field_hint: None,
        source_line: None,
        source_column: None,
    };
    let b = ReferenceContext {
        bundle_file_index: None,
        doc_file_id: Some(11),
        doc_class_id: Some(1),
        object_name: Some("B".to_string()),
        hierarchy_path: Some("Root/B".to_string()),
        field_hint: Some("m_Script".to_string()),
        source_line: None,
        source_column: None,
    };

    let (contexts, objects) =
        group_reference_contexts_and_objects(vec![a, b], "Assets/a.prefab", None);
    assert_eq!(contexts.len(), 2);
    assert!(
        contexts
            .iter()
            .any(|c| c.object_name.as_deref() == Some("A"))
    );
    assert!(
        contexts
            .iter()
            .any(|c| c.object_name.as_deref() == Some("B"))
    );
    assert_eq!(objects.len(), 2);
    assert!(
        objects
            .iter()
            .any(|c| c.object_name.as_deref() == Some("A"))
    );
    assert!(
        objects
            .iter()
            .any(|c| c.object_name.as_deref() == Some("B"))
    );
}

#[test]
fn stable_id_prefers_guid_and_appends_file_id() {
    assert_eq!(
        stable_id_for(
            Some("DEADBEEFDEADBEEFDEADBEEFDEADBEEF"),
            "Assets/a.prefab",
            Some(10)
        ),
        "guid:deadbeefdeadbeefdeadbeefdeadbeef#10"
    );
    assert_eq!(
        stable_id_for(None, "Assets/a.prefab", Some(10)),
        "path:Assets/a.prefab#10"
    );
}

#[test]
fn status_reports_project_ignore_files_present() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();
    fs::write(temp.path().join(".unity-asset-search-ignore"), "Library/\n").unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    let status = index.status().unwrap();

    assert!(
        status
            .ignore_files_supported
            .iter()
            .any(|n| n == ".unity-asset-search-ignore")
    );
    assert!(
        status
            .project_ignore_files_present
            .iter()
            .any(|n| n == ".unity-asset-search-ignore")
    );
}

#[test]
fn reindex_changed_paths_removes_directory_prefix() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets/Dir")).unwrap();
    fs::create_dir_all(temp.path().join("Packages")).unwrap();
    fs::create_dir_all(temp.path().join("ProjectSettings")).unwrap();

    let prefab = temp.path().join("Assets/Dir/foo.prefab");
    fs::write(
        &prefab,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Foo\n",
    )
    .unwrap();
    fs::write(
        temp.path().join("Assets/Dir/foo.prefab.meta"),
        "fileFormatVersion: 2\nguid: deadbeefdeadbeefdeadbeefdeadbeef\n",
    )
    .unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();
    let status = index.status().unwrap();
    assert_eq!(status.indexed_docs, 1);

    fs::remove_dir_all(temp.path().join("Assets/Dir")).unwrap();
    index
        .reindex_changed_paths(&paths, &[temp.path().join("Assets/Dir")])
        .unwrap();
    let status = index.status().unwrap();
    assert_eq!(status.indexed_docs, 0);
    assert_eq!(status.removed_docs, Some(1));
}

#[test]
fn normalize_watch_paths_dedupes_meta_and_asset() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();

    let prefab = temp.path().join("Assets/foo.prefab");
    fs::write(
        &prefab,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Foo\n",
    )
    .unwrap();
    let meta = temp.path().join("Assets/foo.prefab.meta");
    fs::write(
        &meta,
        "fileFormatVersion: 2\nguid: deadbeefdeadbeefdeadbeefdeadbeef\n",
    )
    .unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();

    let normalized = normalize_watch_paths_for_incremental(&paths, &[meta, prefab.clone()]);
    assert_eq!(
        normalized.into_iter().collect::<Vec<_>>(),
        vec![PathBuf::from("Assets/foo.prefab")]
    );
}

#[test]
fn reindex_changed_paths_handles_directory_rename() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets/A")).unwrap();

    let prefab = temp.path().join("Assets/A/foo.prefab");
    fs::write(
        &prefab,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Foo\n",
    )
    .unwrap();
    fs::write(
        temp.path().join("Assets/A/foo.prefab.meta"),
        "fileFormatVersion: 2\nguid: deadbeefdeadbeefdeadbeefdeadbeef\n",
    )
    .unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();

    fs::create_dir_all(temp.path().join("Assets")).unwrap();
    fs::rename(temp.path().join("Assets/A"), temp.path().join("Assets/B")).unwrap();

    index
        .reindex_changed_paths(
            &paths,
            &[temp.path().join("Assets/A"), temp.path().join("Assets/B")],
        )
        .unwrap();

    let status = index.status().unwrap();
    assert_eq!(status.indexed_docs, 1);

    let res_old = index.search("in:Assets/A", 20).unwrap();
    assert_eq!(res_old.hits.len(), 0);

    let res_new = index.search("in:Assets/B", 20).unwrap();
    assert_eq!(res_new.hits.len(), 1);
    assert!(res_new.hits[0].path.starts_with("Assets/B/"));
}

#[test]
fn meta_guid_changes_trigger_doc_guid_update() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("Assets")).unwrap();

    let prefab = temp.path().join("Assets/foo.prefab");
    fs::write(
        &prefab,
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Foo\n",
    )
    .unwrap();
    let meta = temp.path().join("Assets/foo.prefab.meta");
    fs::write(
        &meta,
        "fileFormatVersion: 2\nguid: deadbeefdeadbeefdeadbeefdeadbeef\n",
    )
    .unwrap();

    let paths = IndexPaths::for_project(temp.path().to_path_buf(), None, None).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();

    fs::write(
        &meta,
        "fileFormatVersion: 2\nguid: cafe0000cafe0000cafe0000cafe0000\n",
    )
    .unwrap();

    index
        .reindex_changed_paths(&paths, std::slice::from_ref(&meta))
        .unwrap();

    let results = index.search("type:Prefab", 10).unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(
        results.hits[0].guid.as_deref(),
        Some("cafe0000cafe0000cafe0000cafe0000")
    );
}

const GUID: &str = "0123456789abcdef0123456789abcdef";

fn project() -> (tempfile::TempDir, IndexPaths, SearchIndex) {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("Assets")).unwrap();
    let paths =
        IndexPaths::for_project(temp.path().to_owned(), None, Some(vec![".".into()])).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    (temp, paths, index)
}

#[test]
fn real_bundle_negative_preload_reference() {
    let (_temp, paths, index) = project();
    let samples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/samples");
    let (path, id) = [
        "char_118_yuki.ab",
        "atlas_test",
        "banner_1",
        "xinzexi_2_n_tex",
    ]
    .into_iter()
    .find_map(|name| {
        let path = samples.join(name);
        let bundle = AssetBundle::from_bytes(fs::read(&path).unwrap()).unwrap();
        for (i, node) in bundle.nodes().iter().enumerate() {
            if !node.is_serialized_file() {
                continue;
            }
            let file = bundle.serialized_file(i).unwrap();
            if let Some(container) = file.container().unwrap() {
                for ptr in container.preload_table {
                    if ptr.is_internal() && ptr.path_id.0 < 0 {
                        return Some((path, ptr.path_id.0));
                    }
                }
            }
        }
        None
    })
    .expect("real bundle with a negative local preload pointer");
    fs::copy(path, paths.project_root.join("Assets/sample.ab")).unwrap();
    fs::write(
        paths.project_root.join("Assets/sample.ab.meta"),
        format!("guid: {GUID}\n"),
    )
    .unwrap();
    index.reindex_full(&paths).unwrap();
    let response = index
        .references_enriched(&paths.project_root, GUID, Some(id), 10)
        .unwrap();
    assert_eq!(response.total_hits, 1);
    assert_eq!(response.hits[0].source_kind, "AssetBundle");
    assert!(response.hits[0].objects.iter().any(|o| {
        o.doc_class_id == Some(142)
            && o.field_hints
                .iter()
                .any(|h| h.starts_with("m_PreloadTable["))
    }));
    assert_eq!(index.references(GUID, Some(0), 10).unwrap().total_hits, 0);
}

#[test]
fn large_yaml_exact_ids_and_stripped_hierarchy() {
    let (_temp, paths, index) = project();
    let source = format!(
        "\u{feff}%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &-1\nGameObject:\n  m_Name: Root\n  padding: {}\n",
        "a".repeat(2 * 1024 * 1024)
    ) + &format!(
        r#"--- !u!4 &-2
Transform:
  m_GameObject: {{fileID: -1}}
  m_Father: {{fileID: 0}}
--- !u!1 &-3
GameObject:
  m_Name: Child
--- !u!224 &-4
RectTransform:
  m_GameObject: {{fileID: -3}}
  m_Father: {{fileID: -2}}
--- !u!114 &-5 stripped
MonoBehaviour:
  m_Name:
  m_GameObject: {{fileID: -3}}
  unrelated: {{fileID: 123, guid: {GUID}}}
  nested:
    items:
    - target: {{fileID: 12, guid: {GUID}}}
    - target: {{fileID: -12, guid: {GUID}}}
"#
    );
    fs::write(paths.project_root.join("Assets/large.prefab"), &source).unwrap();
    index.reindex(&paths).unwrap();
    let results = index
        .search_enriched(&paths.project_root, "Child", 2)
        .unwrap();
    assert_eq!(results.hits[0].matched_hierarchy_paths, ["Root/Child"]);
    let all = index
        .references_enriched(&paths.project_root, GUID, None, 10)
        .unwrap();
    assert_eq!(all.hits[0].contexts.len(), 3);
    assert_eq!(all.hits[0].objects.len(), 1);
    assert_eq!(all.hits[0].objects[0].field_hints.len(), 3);
    for (id, i) in [(12, 0), (-12, 1)] {
        let refs = index
            .references_enriched(&paths.project_root, GUID, Some(id), 10)
            .unwrap();
        let ctx = &refs.hits[0].contexts[0];
        assert_eq!(ctx.doc_file_id, Some(-5));
        assert_eq!(
            ctx.source_line,
            Some((source.lines().count() - 1 + i) as u32)
        );
        assert_eq!(ctx.field_hint, Some(format!("nested.items[{i}].target")));
        assert_eq!(ctx.hierarchy_path.as_deref(), Some("Root/Child"));
        assert_eq!(ctx.object_name.as_deref(), Some("Child"));
    }
}

#[test]
fn persisted_script_dependencies_invalidate_on_rename_edit_and_delete() {
    let (_temp, paths, index) = project();
    let assets = paths.project_root.join("Assets");
    let script = assets.join("Old.cs");
    let renamed = assets.join("New.cs");
    fs::write(&script, "namespace Widgets; public class Before {}").unwrap();
    fs::write(assets.join("Old.cs.meta"), format!("guid: {GUID}")).unwrap();
    fs::write(assets.join("View.prefab"),format!("--- !u!114 &-7\nMonoBehaviour:\n  m_Script: {{fileID: 11500000, guid: {GUID}, type: 3}}\n")).unwrap();
    index.reindex_full(&paths).unwrap();
    assert_eq!(index.search("t:Prefab Before", 1).unwrap().total_hits, 1);
    drop(index);
    let index = SearchIndex::open_or_create(&paths).unwrap();
    fs::rename(&script, &renamed).unwrap();
    fs::rename(assets.join("Old.cs.meta"), assets.join("New.cs.meta")).unwrap();
    index
        .reindex_changed_paths(&paths, &[script, renamed.clone()])
        .unwrap();
    assert_eq!(index.search("t:Prefab Old", 1).unwrap().total_hits, 0);
    assert_eq!(index.search("t:Prefab New", 1).unwrap().total_hits, 1);
    fs::write(&renamed, "class After {}").unwrap();
    index
        .reindex_changed_paths(&paths, std::slice::from_ref(&renamed))
        .unwrap();
    assert_eq!(index.search("t:Prefab Before", 1).unwrap().total_hits, 0);
    let hits = index
        .search_enriched(&paths.project_root, "t:Prefab After", 1)
        .unwrap()
        .hits;
    assert_eq!(hits[0].matched_script_symbols, ["After"]);
    fs::remove_file(&renamed).unwrap();
    index.reindex_changed_paths(&paths, &[renamed]).unwrap();
    assert_eq!(index.search("t:Prefab After", 1).unwrap().total_hits, 0);
}

#[test]
fn pinned_searcher_survives_root_reconcile_and_counts_filtered_hits() {
    let (_temp, paths, index) = project();
    let root = &paths.project_root;
    fs::create_dir_all(root.join("Elsewhere/UI[1]")).unwrap();
    for i in 0..80 {
        fs::write(root.join(format!("Assets/Other{i}.prefab")), "").unwrap();
    }
    for i in 0..4 {
        fs::write(root.join(format!("Elsewhere/UI[1]/Player{i}.prefab")), "").unwrap();
    }
    index
        .reindex_changed_paths(&paths, &paths.scan_roots)
        .unwrap();
    let pinned = index.snapshot();
    fs::rename(root.join("Elsewhere"), root.join("Moved")).unwrap();
    index
        .reindex_changed_paths(&paths, &paths.scan_roots)
        .unwrap();
    let query = "t:prefab in:elsewhere/ui[1]/";
    let response = index.search_snapshot(&pinned, query, 1, true).unwrap();
    assert_eq!(response.total_hits, 4);
    assert_eq!(response.hits.len(), 1);
    assert!(response.hits[0].path.starts_with("Elsewhere/"));
    assert_eq!(index.search(query, 1).unwrap().total_hits, 0);
    assert_eq!(index.search("in:Moved", 1).unwrap().total_hits, 4);
}

#[test]
fn stale_manifest_recovers_both_indexes() {
    let (_temp, paths, index) = project();
    let asset = paths.project_root.join("Assets/First.prefab");
    fs::write(&asset, "--- !u!1 &1\nGameObject:\n  m_Name: Original\n").unwrap();
    index.reindex_full(&paths).unwrap();
    let stale = fs::read(&paths.state_path).unwrap();
    fs::write(
        &asset,
        format!(
            "--- !u!1 &1\nGameObject:\n  m_Name: Changed\n  ref: {{fileID: -10, guid: {GUID}}}\n"
        ),
    )
    .unwrap();
    index.reindex_full(&paths).unwrap();
    drop(index);
    fs::write(&paths.state_path, stale).unwrap();
    fs::remove_file(asset).unwrap();
    let reopened = SearchIndex::open_or_create(&paths).unwrap();
    assert_eq!(reopened.search("Changed", 10).unwrap().total_hits, 0);
    assert_eq!(reopened.references(GUID, None, 10).unwrap().total_hits, 0);
    assert_eq!(reopened.status().unwrap().indexed_files, 0);
    assert_eq!(reopened.snapshot().state.generation, 3);
}

#[test]
fn failed_publication_keeps_old_snapshot_and_retry_repairs_disk() {
    let (_temp, paths, index) = project();
    let asset = paths.project_root.join("Assets/Item.prefab");
    fs::write(&asset, "--- !u!1 &1\nGameObject:\n  m_Name: Original\n").unwrap();
    index.reindex_full(&paths).unwrap();
    fs::write(&asset,format!("--- !u!1 &1\nGameObject:\n  m_Name: Replacement\n  ref: {{fileID: -10, guid: {GUID}}}\n")).unwrap();
    // Block the final atomic rename after both Tantivy commits.
    fs::remove_file(&paths.state_path).unwrap();
    fs::create_dir(&paths.state_path).unwrap();
    assert!(index.reindex_full(&paths).is_err());
    assert!(!index.status().unwrap().indexing);
    assert_eq!(index.search("Original", 1).unwrap().total_hits, 1);
    assert_eq!(index.references(GUID, None, 1).unwrap().total_hits, 0);
    fs::remove_dir(&paths.state_path).unwrap();
    index.reindex_changed_paths(&paths, &[]).unwrap();
    assert_eq!(index.search("Replacement", 1).unwrap().total_hits, 1);
    assert_eq!(index.references(GUID, Some(-10), 1).unwrap().total_hits, 1);
}

#[test]
fn concurrent_writers_preserve_both_changes() {
    let (_temp, paths, index) = project();
    let paths_to_update =
        ["Assets/First.prefab", "Assets/Second.prefab"].map(|p| paths.project_root.join(p));
    for p in &paths_to_update {
        fs::write(p, "").unwrap();
    }
    std::thread::scope(|scope| {
        for p in &paths_to_update {
            scope.spawn(|| {
                index
                    .reindex_changed_paths(&paths, std::slice::from_ref(p))
                    .unwrap()
            });
        }
    });
    assert_eq!(index.snapshot().state.generation, 2);
    assert_eq!(index.search("t:Prefab", 10).unwrap().total_hits, 2);
}

#[test]
fn custom_index_and_ignored_subtrees_stay_out_of_scan_all() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir_all(root.join("Assets/Hidden")).unwrap();
    fs::write(root.join(".unity-asset-search-ignore"), "Assets/Hidden/\n").unwrap();
    fs::write(root.join("Assets/Hidden/Skip.prefab"), "").unwrap();
    fs::write(root.join("Assets/Keep.prefab"), "").unwrap();
    let paths = IndexPaths::for_project(
        root.to_owned(),
        Some(root.join("cache")),
        Some(vec![".".into()]),
    )
    .unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    index.reindex_full(&paths).unwrap();
    index
        .reindex_changed_paths(&paths, &[root.join("Assets/Hidden")])
        .unwrap();
    assert_eq!(index.status().unwrap().indexed_files, 1);
    assert_eq!(
        index.search("t:Prefab", 1).unwrap().hits[0].path,
        "Assets/Keep.prefab"
    );
}

#[test]
fn reopened_index_tracks_canonical_project_and_normalized_scan_roots() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let cache = root.join("cache");
    for dir in ["Assets", "Extra", "Other/Assets"] {
        fs::create_dir_all(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("Item.prefab"), "").unwrap();
    }
    let open = |project: &str, roots: &[&str]| {
        let paths = IndexPaths::for_project(
            root.join(project),
            Some(cache.clone()),
            Some(roots.iter().map(PathBuf::from).collect()),
        )
        .unwrap();
        let index = SearchIndex::open_or_create(&paths).unwrap();
        (paths, index)
    };
    let (paths, index) = open(".", &["Extra", "Assets", "./Assets"]);
    index.reindex(&paths).unwrap();
    assert_eq!(index.status().unwrap().indexed_docs, 2);
    drop(index);
    let (_, index) = open(".", &["Assets", "Extra"]);
    assert!(!index.options_changed());
    drop(index);

    for (project, root, expected) in [
        (".", "Extra", 1),
        (".", ".", 3),
        (".", "Assets", 1),
        ("Other", "Assets", 1),
    ] {
        let (paths, index) = open(project, &[root]);
        assert!(index.options_changed());
        // Even a targeted request after a scope change must replace the old scope.
        index
            .reindex_changed_paths(&paths, &["missing".into()])
            .unwrap();
        assert_eq!(index.status().unwrap().indexed_docs, expected);
        assert_eq!(index.snapshot().state.project_root, paths.project_root);
        assert_eq!(index.snapshot().state.scan_roots, paths.scan_roots);
        assert!(!index.options_changed());
        if root != "." {
            assert_eq!(
                index.search("t:Prefab", 10).unwrap().hits[0].path,
                format!("{root}/Item.prefab")
            );
        }
    }
}

#[test]
fn duplicate_serialized_files_keep_distinct_reference_locations() {
    use unity_asset_binary::{BundleEdits, BundleWriter, PackerOptions};
    let (_temp, paths, index) = project();
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../tests/samples/char_118_yuki.ab");
    let bundle = AssetBundle::from_bytes(fs::read(sample).unwrap()).unwrap();
    let first = bundle
        .nodes()
        .iter()
        .position(|n| n.is_serialized_file())
        .unwrap();
    let container = bundle
        .serialized_file(first)
        .unwrap()
        .container()
        .unwrap()
        .unwrap();
    let target = container
        .preload_table
        .iter()
        .find(|p| p.is_internal() && !p.is_null())
        .unwrap();
    let mut edits = BundleEdits::new();
    edits.add_file_bytes("padding.resS", vec![0; 16], 0);
    let second = bundle.nodes().len() + 1;
    edits.add_file_bytes("CAB-duplicate", bundle.node_bytes(first).unwrap(), 4);
    let bytes = BundleWriter::save(&bundle, &edits, PackerOptions::default()).unwrap();
    fs::write(paths.project_root.join("Assets/Pair.ab"), bytes).unwrap();
    fs::write(
        paths.project_root.join("Assets/Pair.ab.meta"),
        format!("guid: {GUID}\n"),
    )
    .unwrap();
    index.reindex(&paths).unwrap();
    drop(index);
    let index = SearchIndex::open_or_create(&paths).unwrap();
    let response = index
        .references_enriched(&paths.project_root, GUID, Some(target.path_id.0), 10)
        .unwrap();
    assert_eq!(response.total_hits, 1);
    let hit = &response.hits[0];
    let objects: Vec<_> = hit
        .objects
        .iter()
        .filter(|o| o.doc_class_id == Some(142))
        .collect();
    assert_eq!(objects.len(), 2);
    assert_eq!(objects[0].doc_file_id, objects[1].doc_file_id);
    assert_eq!(objects[0].object_name, objects[1].object_name);
    assert_ne!(objects[0].stable_id, objects[1].stable_id);
    for (obj, node) in objects.iter().zip([first, second]) {
        let node = Some(node as u32);
        assert_eq!(obj.bundle_file_index, node);
        assert_eq!(obj.location.bundle_file_index, node);
        assert!(
            hit.contexts
                .iter()
                .any(|ctx| ctx.bundle_file_index == node && ctx.doc_file_id == obj.doc_file_id)
        );
    }
}

#[test]
fn legacy_manifest_is_readable_until_first_update_rebuilds_both_stores() {
    let (_temp, paths, index) = project();
    let file = paths.project_root.join("Assets/Old.prefab");
    fs::write(
        &file,
        format!("--- !u!1 &-1\nGameObject:\n  ref: {{fileID: 10, guid: {GUID}}}\n"),
    )
    .unwrap();
    index.reindex(&paths).unwrap();
    drop(index);
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&fs::read(&paths.state_path).unwrap()).unwrap();
    legacy.as_object_mut().unwrap().remove("project_root");
    legacy.as_object_mut().unwrap().remove("scan_roots");
    fs::write(
        paths.index_root_dir.join("state-v3.json"),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    fs::remove_file(&paths.state_path).unwrap();
    fs::remove_file(file).unwrap();
    let index = SearchIndex::open_or_create(&paths).unwrap();
    assert!(index.options_changed());
    assert_eq!(index.status().unwrap().indexed_docs, 1);
    assert_eq!(index.references(GUID, None, 10).unwrap().total_hits, 1);
    index.reindex_changed_paths(&paths, &[]).unwrap();
    assert_eq!(
        index.status().unwrap().last_reindex_kind.as_deref(),
        Some("full_scan_full")
    );
    assert_eq!(index.status().unwrap().indexed_docs, 0);
    assert_eq!(index.references(GUID, None, 10).unwrap().total_hits, 0);
    assert!(paths.state_path.is_file());
}
