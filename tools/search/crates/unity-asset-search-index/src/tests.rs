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

    let extracted = extract::yaml::scan(text, None, ExtractionLimits::default()).unwrap();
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

    let paths = extract::yaml::scan(text, None, ExtractionLimits::default())
        .unwrap()
        .hierarchy;
    assert!(paths.iter().any(|p| p == "Root/Child"));
}

#[test]
fn group_reference_contexts_merges_hints_for_same_object() {
    let a = ReferenceContext {
        target_file_id: None,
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
        target_file_id: None,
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
        target_file_id: None,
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
        target_file_id: None,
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
    drop(index);
    let index = SearchIndex::open_or_create_with_options(
        &paths,
        SearchIndexOptions {
            extraction_limits: ExtractionLimits {
                max_field_bytes: source.len(),
                ..Default::default()
            },
            ..Default::default()
        },
    )
    .unwrap();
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

#[test]
fn csharp_symbols_and_acronym_digit_terms_are_indexed_on_script_files() {
    let (_temp, paths, index) = project();
    fs::write(
        paths.project_root.join("Assets/Generic.cs"),
        "namespace Gameplay.UI; public class XMLHttpRequest42D {} public struct JSON2XML99Bottles {} public record Button2D;",
    ).unwrap();
    index.reindex(&paths).unwrap();
    for symbol in ["XMLHttpRequest42D", "JSON2XML99Bottles", "Button2D"] {
        let response = index
            .search_enriched(&paths.project_root, &format!("t:Script {symbol}"), 10)
            .unwrap();
        assert!(!response.fallback_used, "{symbol}");
        assert_eq!(response.total_hits, 1, "{symbol}");
        assert_eq!(response.hits[0].path, "Assets/Generic.cs");
        assert_eq!(
            response.hits[0].match_kind,
            unity_asset_search_core::MatchKind::Exact
        );
        assert!(
            response.hits[0]
                .matched_script_symbols
                .iter()
                .any(|value| value == symbol)
        );
    }
}

#[test]
fn search_is_strict_first_and_fuzzy_fallback_preserves_filters_and_counts() {
    let (_temp, paths, index) = project();
    fs::create_dir_all(paths.project_root.join("Assets/UI")).unwrap();
    fs::create_dir_all(paths.project_root.join("Assets/Other")).unwrap();
    for path in [
        "Assets/UI/Button.prefab",
        "Assets/UI/Button2D.prefab",
        "Assets/Other/Button.prefab",
        "Assets/UI/Unrelated.prefab",
        "Assets/UI/Button.cs",
    ] {
        fs::write(paths.project_root.join(path), "").unwrap();
    }
    index.reindex(&paths).unwrap();
    let response = index.search("t:Prefab in:Assets/UI Button", 10).unwrap();
    assert!(!response.fallback_used);
    assert_eq!(response.total_hits, 2);
    assert_eq!(response.hits[0].path, "Assets/UI/Button.prefab");
    let fallback = index.search("t:Prefab in:Assets/UI bton", 10).unwrap();
    assert!(fallback.fallback_used);
    assert!(!fallback.diagnostics.fuzzy_budget_truncated);
    assert_eq!(fallback.total_hits, 2);
    assert_eq!(fallback.hits.len(), 2);
    assert!(
        fallback
            .hits
            .iter()
            .all(|hit| hit.kind == "Prefab" && hit.path.starts_with("Assets/UI/Button"))
    );
    let missing = index.search("t:Unknown bton", 10).unwrap();
    assert!(missing.hits.is_empty());
    assert_eq!(missing.total_hits, 0);
    assert!(!missing.diagnostics.filter_notes.is_empty());
}

#[test]
fn fuzzy_and_strict_candidate_budgets_report_truncation() {
    let (_temp, paths, index) = project();
    let policy = unity_asset_search_core::SearchPolicy::default();
    for number in 0..=policy.candidate_budget {
        fs::write(
            paths
                .project_root
                .join(format!("Assets/Button{number}.prefab")),
            "",
        )
        .unwrap();
    }
    index.reindex(&paths).unwrap();
    let strict = index.search("Button", policy.candidate_budget + 1).unwrap();
    assert!(!strict.fallback_used);
    assert_eq!(strict.total_hits, policy.candidate_budget + 1);
    assert_eq!(strict.hits.len(), policy.candidate_budget);
    assert!(strict.diagnostics.candidate_budget_truncated);
    let fuzzy = index.search("bton", policy.candidate_budget + 1).unwrap();
    assert!(fuzzy.fallback_used);
    assert!(fuzzy.diagnostics.fuzzy_budget_truncated);
    assert_eq!(fuzzy.hits.len(), policy.fuzzy_candidate_budget);
    assert_eq!(fuzzy.total_hits, fuzzy.hits.len());
}

#[test]
fn tied_results_use_normalized_path_before_stable_id_across_rebuilds() {
    let (_temp, paths, index) = project();
    for (name, guid) in [
        ("Z", "00000000000000000000000000000000"),
        ("A", "ffffffffffffffffffffffffffffffff"),
    ] {
        fs::write(
            paths.project_root.join(format!("Assets/{name}.prefab")),
            "--- !u!1 &1\nGameObject:\n  m_Name: Shared\n",
        )
        .unwrap();
        fs::write(
            paths
                .project_root
                .join(format!("Assets/{name}.prefab.meta")),
            format!("guid: {guid}\n"),
        )
        .unwrap();
    }
    for _ in 0..3 {
        index.reindex_full(&paths).unwrap();
        let response = index.search("Shared", 10).unwrap();
        assert!(!response.fallback_used);
        assert_eq!(
            response
                .hits
                .iter()
                .map(|hit| hit.path.as_str())
                .collect::<Vec<_>>(),
            ["Assets/A.prefab", "Assets/Z.prefab"]
        );
    }
}

#[test]
fn references_require_exact_hex_guid_and_paginate_without_duplicates() {
    let (_temp, paths, index) = project();
    for number in 0..5 {
        let path = format!("Assets/Source{number}.prefab");
        fs::write(
            paths.project_root.join(&path),
            format!("--- !u!114 &-7\nMonoBehaviour:\n  target: {{fileID: -17, guid: {GUID}}}\n"),
        )
        .unwrap();
        if number % 2 == 0 {
            fs::write(
                paths.project_root.join(format!("{path}.meta")),
                format!("guid: {number:032x}\n"),
            )
            .unwrap();
        }
    }
    index.reindex(&paths).unwrap();
    for invalid in [
        "".to_owned(),
        "x".repeat(32),
        "f".repeat(31),
        "f".repeat(33),
        format!(" {GUID}"),
        format!("{GUID} "),
        "01234567-89ab-cdef-0123-456789abcdef".into(),
    ] {
        assert!(
            index
                .references(&invalid, None, 10)
                .unwrap_err()
                .to_string()
                .contains("32 hexadecimal"),
            "{invalid}"
        );
    }
    let mut cursor = None;
    let mut seen = Vec::new();
    let mut generation = None;
    loop {
        let response = index
            .references_enriched_paginated(
                &paths.project_root,
                &GUID.to_uppercase(),
                Some(-17),
                2,
                cursor.as_deref(),
                ReferenceDirection::Incoming,
            )
            .unwrap();
        assert_eq!(response.guid, GUID);
        assert_eq!(response.total_hits, 5);
        assert_eq!(
            *generation.get_or_insert(response.generation),
            response.generation
        );
        assert_eq!(response.truncated, response.next_cursor.is_some());
        seen.extend(response.hits.iter().map(|hit| hit.stable_id.clone()));
        cursor = response.next_cursor;
        if cursor.is_none() {
            break;
        }
        assert!(seen.len() < 5);
    }
    assert_eq!(seen.len(), 5);
    let mut expected = seen.clone();
    expected.sort();
    expected.dedup();
    assert_eq!(seen, expected);
}

#[test]
fn extraction_limits_bound_objects_references_symbols_and_utf8_fields() {
    let source = format!(
        "--- !u!1 &1\nGameObject:\n  m_Name: 世界Name\n  first: {{fileID: -1, guid: {GUID}}}\n  second: {{fileID: -2, guid: {GUID}}}\n--- !u!1 &2\nGameObject:\n  m_Name: Later\n"
    );
    let limits = ExtractionLimits {
        max_objects: 1,
        max_refs: 1,
        max_field_bytes: 4,
        ..Default::default()
    };
    let extracted = extract::yaml::scan(&source, None, limits).unwrap();
    assert_eq!(extracted.primary_name.as_deref(), Some("世"));
    assert_eq!(extracted.refs.len(), 1);
    assert_eq!(extracted.refs[0].id, -1);
    assert_eq!(
        extracted
            .hierarchy
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["世"]
    );
    assert!(
        extracted
            .content
            .iter()
            .all(|value| value.len() <= limits.max_field_bytes)
    );
    assert!(extracted.refs[0].context.field_hint.as_ref().unwrap().len() <= limits.max_field_bytes);
    let empty = extract::yaml::scan(
        &source,
        None,
        ExtractionLimits {
            max_objects: 0,
            ..limits
        },
    )
    .unwrap();
    assert!(empty.content.is_empty() && empty.refs.is_empty() && empty.hierarchy.is_empty());
    let no_refs = extract::yaml::scan(
        &source,
        None,
        ExtractionLimits {
            max_refs: 0,
            ..limits
        },
    )
    .unwrap();
    assert!(no_refs.refs.is_empty());
    for max_bytes in 0..12 {
        let value = extract::bounded_string("世界Name", max_bytes);
        assert!(value.len() <= max_bytes);
        assert!("世界Name".starts_with(&value));
    }
    let csharp = "class First {} class Second {} class Third {}";
    assert_eq!(extract::csharp::symbols(csharp, 1, 100), ["First"]);
    assert_eq!(extract::csharp::symbols(csharp, 10, 5), ["First"]);
    assert!(extract::csharp::symbols(csharp, 0, 100).is_empty());
    assert!(extract::csharp::symbols(csharp, 10, 0).is_empty());
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("text");
    fs::write(&file, "abcdefgh").unwrap();
    assert_eq!(extract::read_bounded(&file, 3).unwrap(), b"abc");
    assert!(extract::read_bounded(&file, 0).unwrap().is_empty());
}

#[test]
fn binary_extraction_limits_bound_bundle_nodes_objects_and_references() {
    let (_temp, paths, _index) = project();
    let sample = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../tests/samples/char_118_yuki.ab");
    fs::copy(sample, paths.project_root.join("Assets/sample.ab")).unwrap();
    let file = scan::file_at(&paths, "Assets/sample.ab").unwrap();
    let options = SearchIndexOptions {
        index_bundle_container_entries: true,
        ..Default::default()
    };
    let baseline = extract::extract(&file, Some(GUID), options).unwrap();
    assert!(!baseline.containers.is_empty());
    assert!(!baseline.refs.is_empty());
    for extraction_limits in [
        ExtractionLimits {
            max_container_entries: 0,
            ..Default::default()
        },
        ExtractionLimits {
            max_objects: 0,
            ..Default::default()
        },
    ] {
        let limited = extract::extract(
            &file,
            Some(GUID),
            SearchIndexOptions {
                extraction_limits,
                ..options
            },
        )
        .unwrap();
        assert!(limited.containers.is_empty());
        assert!(limited.refs.is_empty());
    }
    let limited = extract::extract(
        &file,
        Some(GUID),
        SearchIndexOptions {
            extraction_limits: ExtractionLimits {
                max_refs: 1,
                ..Default::default()
            },
            ..options
        },
    )
    .unwrap();
    assert_eq!(limited.refs.len(), 1);
}

#[test]
fn extraction_depth_bounds_hierarchy_and_reference_contexts() {
    let source = format!(
        "--- !u!1 &1\nGameObject:\n  m_Name: Root\n--- !u!4 &2\nTransform:\n  m_GameObject: {{fileID: 1}}\n  m_Father: {{fileID: 0}}\n--- !u!1 &3\nGameObject:\n  m_Name: Middle\n--- !u!4 &4\nTransform:\n  m_GameObject: {{fileID: 3}}\n  m_Father: {{fileID: 2}}\n--- !u!1 &5\nGameObject:\n  m_Name: Leaf\n--- !u!4 &6\nTransform:\n  m_GameObject: {{fileID: 5}}\n  m_Father: {{fileID: 4}}\n  target: {{fileID: -17, guid: {GUID}}}\n"
    );
    for (max_depth, expected) in [(0, "Leaf"), (1, "Middle/Leaf"), (2, "Root/Middle/Leaf")] {
        let data = extract::yaml::scan(
            &source,
            None,
            ExtractionLimits {
                max_depth,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(data.hierarchy.contains(expected));
        assert_eq!(
            data.refs
                .iter()
                .find(|item| item.id == -17)
                .unwrap()
                .context
                .hierarchy_path
                .as_deref(),
            Some(expected)
        );
        assert!(
            data.hierarchy
                .iter()
                .all(|path| path.split('/').count() <= max_depth + 1)
        );
    }
}

#[test]
fn meta_guid_reader_falls_back_past_512_byte_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let asset_far = temp.path().join("Far.prefab");
    let far_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    fs::write(&asset_far, "").unwrap();
    fs::write(
        temp.path().join("Far.prefab.meta"),
        format!(
            "fileFormatVersion: 2\n# {}\nguid: {far_guid}\n",
            "x".repeat(640)
        ),
    )
    .unwrap();
    assert_eq!(scan::guid(&asset_far).as_deref(), Some(far_guid));

    let asset_boundary = temp.path().join("Boundary.prefab");
    let boundary_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let pad = "y".repeat(496);
    fs::write(&asset_boundary, "").unwrap();
    fs::write(
        temp.path().join("Boundary.prefab.meta"),
        format!("# {pad}\nguid: {boundary_guid}\n"),
    )
    .unwrap();
    assert_eq!(scan::guid(&asset_boundary).as_deref(), Some(boundary_guid));
}

#[test]
fn parallel_batch_reindex_produces_deterministic_docs_scripts_and_refs() {
    let (_temp, paths, index) = project();
    let assets = paths.project_root.join("Assets");
    fs::create_dir_all(assets.join("Scripts")).unwrap();
    fs::create_dir_all(assets.join("Prefabs")).unwrap();
    fs::create_dir_all(assets.join("Textures")).unwrap();

    for i in 0..24usize {
        let script_guid = format!("aa{:030}", 1000 + i);
        let prefab_guid = format!("bb{:030}", 2000 + i);
        let tex_guid = format!("cc{:030}", 3000 + i);
        fs::write(
            assets.join(format!("Scripts/Widget{i:02}.cs")),
            format!("namespace Demo.Widgets; public class WidgetBehavior{i:02} {{}}"),
        )
        .unwrap();
        fs::write(
            assets.join(format!("Scripts/Widget{i:02}.cs.meta")),
            format!("fileFormatVersion: 2\nguid: {script_guid}\n"),
        )
        .unwrap();
        fs::write(
            assets.join(format!("Prefabs/Panel{i:02}.prefab")),
            format!(
                "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: SharedPanel\n--- !u!114 &2\nMonoBehaviour:\n  m_GameObject: {{fileID: 1}}\n  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}\n  icon: {{fileID: 21300000, guid: {tex_guid}, type: 3}}\n"
            ),
        )
        .unwrap();
        fs::write(
            assets.join(format!("Prefabs/Panel{i:02}.prefab.meta")),
            format!("fileFormatVersion: 2\nguid: {prefab_guid}\n"),
        )
        .unwrap();
        fs::write(
            assets.join(format!("Textures/Icon{i:02}.png")),
            [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
        )
        .unwrap();
        fs::write(
            assets.join(format!("Textures/Icon{i:02}.png.meta")),
            format!("fileFormatVersion: 2\nguid: {tex_guid}\n"),
        )
        .unwrap();
    }

    index.reindex_full(&paths).unwrap();
    let status = index.status().unwrap();
    assert_eq!(status.indexed_files, 72);
    assert_eq!(status.indexed_docs, 72);
    assert_eq!(status.indexed_scripts, 24);
    assert_eq!(status.indexed_ref_sources, 24);

    let panels = index.search("t:Prefab SharedPanel", 50).unwrap();
    assert_eq!(panels.total_hits, 24);
    let panel_paths: Vec<_> = panels.hits.iter().map(|h| h.path.as_str()).collect();
    let mut sorted = panel_paths.clone();
    sorted.sort();
    assert_eq!(panel_paths, sorted);

    let by_script = index.search("t:Prefab WidgetBehavior17", 10).unwrap();
    assert_eq!(by_script.total_hits, 1);
    assert_eq!(by_script.hits[0].path, "Assets/Prefabs/Panel17.prefab");

    let tex_guid = format!("cc{:030}", 3000 + 17);
    let tex_hit = index.search("t:Texture Icon17", 10).unwrap();
    assert_eq!(tex_hit.total_hits, 1);
    assert_eq!(tex_hit.hits[0].guid.as_deref(), Some(tex_guid.as_str()));

    let refs = index.references(&tex_guid, None, 10).unwrap();
    assert_eq!(refs.total_hits, 1);
    assert_eq!(refs.hits[0].source_path, "Assets/Prefabs/Panel17.prefab");

    // Repeated full parallel rebuild must yield the exact same ordered results.
    index.reindex_full(&paths).unwrap();
    let panels_again = index.search("t:Prefab SharedPanel", 50).unwrap();
    let panel_paths_again: Vec<_> = panels_again.hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(panel_paths_again, panel_paths);

    // No-op incremental reconcile must keep everything stable with zero rewrites.
    index.reindex(&paths).unwrap();
    let inc = index.status().unwrap();
    assert_eq!(inc.indexed_files, 72);
    assert_eq!(inc.updated_docs, Some(0));
    assert_eq!(inc.removed_docs, Some(0));
}

#[test]
fn outgoing_groups_targets_and_paginates_source_contexts() {
    let (_temp, paths, index) = project();
    let assets = paths.project_root.join("Assets");
    let local = "11111111111111111111111111111111";
    let external = "ffffffffffffffffffffffffffffffff";
    fs::write(assets.join("Source.prefab.meta"), format!("guid: {GUID}\n")).unwrap();
    fs::write(assets.join("Icon.png"), b"").unwrap();
    fs::write(assets.join("Icon.png.meta"), format!("guid: {local}\n")).unwrap();
    let mut yaml =
        format!("--- !u!114 &-3\nMonoBehaviour:\n  other: {{fileID: 42, guid: {external}}}\n");
    for i in 1..=12 {
        yaml.push_str(&format!(
            "--- !u!114 &{i}\nMonoBehaviour:\n  icon: {{fileID: -{i}, guid: {local}}}\n"
        ));
    }
    fs::write(assets.join("Source.prefab"), yaml).unwrap();
    index.reindex(&paths).unwrap();
    let query = |id, cursor| {
        index
            .references_enriched_paginated(
                &paths.project_root,
                GUID,
                id,
                1,
                cursor,
                ReferenceDirection::Outgoing,
            )
            .unwrap()
    };
    let first = query(None, None);
    assert_eq!(first.direction, Some(ReferenceDirection::Outgoing));
    assert_eq!(first.total_hits, 2);
    assert!(first.truncated);
    let hit = &first.hits[0];
    assert_eq!(hit.stable_id, format!("guid:{local}"));
    assert_eq!(hit.source_path, "Assets/Icon.png");
    assert_eq!(hit.source_kind, "Texture");
    assert_eq!(hit.location.guid.as_deref(), Some(local));
    assert_eq!(hit.location.path, hit.source_path);
    assert_eq!(hit.location.file_id, None);
    assert_eq!(hit.contexts.len(), 10);
    assert_eq!(hit.objects.len(), 10);
    assert_eq!(hit.objects[0].location.path, "Assets/Source.prefab");
    assert_eq!(hit.objects[0].location.guid.as_deref(), Some(GUID));
    let next = query(None, first.next_cursor.as_deref());
    assert_eq!(next.hits[0].source_path, format!("guid:{external}"));
    assert_eq!(next.hits[0].source_kind, "External");
    assert_eq!(next.hits[0].contexts[0].target_file_id, Some(42));
    assert!(!next.truncated);
    assert!(next.next_cursor.is_none());
    let filtered = query(Some(-11), None);
    assert_eq!(filtered.total_hits, 1);
    assert_eq!(filtered.hits[0].contexts[0].target_file_id, Some(-11));
    assert_eq!(filtered.hits[0].contexts[0].doc_file_id, Some(11));
    assert_eq!(query(Some(99), None).total_hits, 0);
}

#[test]
fn references_exclude_self_by_default_and_allow_opt_in() {
    let (_temp, paths, index) = project();
    let assets = paths.project_root.join("Assets");
    let prefab_guid = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let tex_guid = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let scene_guid = "cccccccccccccccccccccccccccccccc";

    fs::write(assets.join("Icon.png"), b"").unwrap();
    fs::write(assets.join("Icon.png.meta"), format!("guid: {tex_guid}\n")).unwrap();
    fs::write(
        assets.join("Panel.prefab"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!1 &1\nGameObject:\n  m_Name: Panel\n--- !u!114 &2\nMonoBehaviour:\n  m_GameObject: {{fileID: 1}}\n  icon: {{fileID: 21300000, guid: {tex_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    fs::write(
        assets.join("Panel.prefab.meta"),
        format!("guid: {prefab_guid}\n"),
    )
    .unwrap();
    fs::write(
        assets.join("Main.unity"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &10\nMonoBehaviour:\n  panel: {{fileID: 1, guid: {prefab_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    fs::write(
        assets.join("Main.unity.meta"),
        format!("guid: {scene_guid}\n"),
    )
    .unwrap();

    index.reindex_full(&paths).unwrap();

    // File-level incoming excludes self by default.
    let inc_default = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            None,
            20,
            None,
            ReferenceDirection::Incoming,
            None,
        )
        .unwrap();
    assert_eq!(inc_default.total_hits, 1);
    assert_eq!(inc_default.hits.len(), 1);
    assert_eq!(inc_default.hits[0].source_path, "Assets/Main.unity");

    // Opting into include_self=true surfaces the intra-file {fileID} self-reference too.
    let inc_self = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            None,
            20,
            None,
            ReferenceDirection::Incoming,
            Some(true),
        )
        .unwrap();
    assert_eq!(inc_self.total_hits, 2);
    assert!(
        inc_self
            .hits
            .iter()
            .any(|h| h.source_path == "Assets/Panel.prefab")
    );

    // Sub-object incoming (`path#file_id`) keeps intra-file callers by default, unless include_self=false.
    let inc_sub_default = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            Some(1),
            20,
            None,
            ReferenceDirection::Incoming,
            None,
        )
        .unwrap();
    assert_eq!(inc_sub_default.total_hits, 2);
    let inc_sub_external = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            Some(1),
            20,
            None,
            ReferenceDirection::Incoming,
            Some(false),
        )
        .unwrap();
    assert_eq!(inc_sub_external.total_hits, 1);
    assert_eq!(inc_sub_external.hits[0].source_path, "Assets/Main.unity");

    // Outgoing excludes self by default and includes it when include_self=true.
    let out_default = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            None,
            20,
            None,
            ReferenceDirection::Outgoing,
            None,
        )
        .unwrap();
    assert_eq!(out_default.total_hits, 1);
    assert_eq!(out_default.hits[0].source_path, "Assets/Icon.png");

    let out_self = index
        .references_enriched_paginated_with_self(
            &paths.project_root,
            prefab_guid,
            None,
            20,
            None,
            ReferenceDirection::Outgoing,
            Some(true),
        )
        .unwrap();
    assert_eq!(out_self.total_hits, 2);
    assert!(
        out_self
            .hits
            .iter()
            .any(|h| h.source_path == "Assets/Panel.prefab")
    );
}

#[test]
fn search_guid_filter_and_bare_guid_ranking() {
    let (_temp, paths, index) = project();
    let assets = paths.project_root.join("Assets");
    let tex_guid = "11112222333344445555666677778888";
    let audio_guid = "aaaa1111bbbb2222cccc3333dddd4444";
    let scene_guid = "99990000eeeeffff1234567890abcdef";

    fs::write(assets.join("TexA.png"), b"").unwrap();
    fs::write(assets.join("TexA.png.meta"), format!("guid: {tex_guid}\n")).unwrap();
    fs::write(assets.join("Bgm.mp3"), b"").unwrap();
    fs::write(assets.join("Bgm.mp3.meta"), format!("guid: {audio_guid}\n")).unwrap();
    fs::write(
        assets.join("Title.unity"),
        format!(
            "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &1\nMonoBehaviour:\n  tex: {{fileID: 21300000, guid: {tex_guid}, type: 3}}\n  bgm: {{fileID: 8300000, guid: {audio_guid}, type: 3}}\n"
        ),
    )
    .unwrap();
    fs::write(
        assets.join("Title.unity.meta"),
        format!("guid: {scene_guid}\n"),
    )
    .unwrap();

    index.reindex_full(&paths).unwrap();

    // Exact single guid: filter matches ONLY the owning asset, never referencing scenes.
    let single = index.search(&format!("guid:{tex_guid}"), 10).unwrap();
    assert_eq!(single.total_hits, 1);
    assert_eq!(single.hits.len(), 1);
    assert_eq!(single.hits[0].path, "Assets/TexA.png");
    assert!(!single.fallback_used);

    // Multi-GUID OR batch lookup (repeated or comma-separated, case-insensitive).
    let batch = index
        .search(
            &format!("guid:{} guid:{}", tex_guid.to_ascii_uppercase(), audio_guid),
            10,
        )
        .unwrap();
    assert_eq!(batch.total_hits, 2);
    let paths_found: Vec<_> = batch.hits.iter().map(|h| h.path.as_str()).collect();
    assert_eq!(paths_found, ["Assets/Bgm.mp3", "Assets/TexA.png"]);

    let comma_batch = index
        .search(&format!("guid:{tex_guid},{audio_guid}"), 10)
        .unwrap();
    assert_eq!(comma_batch.total_hits, 2);

    // Invalid guid: filter matches zero docs and emits a diagnostic note (never falls back to AllQuery).
    let invalid = index.search("guid:not-a-guid", 10).unwrap();
    assert_eq!(invalid.total_hits, 0);
    assert!(
        invalid
            .diagnostics
            .filter_notes
            .iter()
            .any(|note| note.contains("invalid guid filter"))
    );

    // Bare 32-hex GUID search ranks the owning asset #1 above referencing scenes.
    let bare = index.search(tex_guid, 10).unwrap();
    assert!(bare.total_hits >= 1);
    assert_eq!(bare.hits[0].path, "Assets/TexA.png");
    assert_eq!(bare.hits[0].guid.as_deref(), Some(tex_guid));
    assert!(!bare.fallback_used);
}
