using System;

namespace UnityAssetSearch.Editor
{
    [Serializable]
    internal sealed class EndpointDescriptor
    {
        public int version;
        public string project_root;
        public string instance_id;
        public string listen_addr;
        public string token;
    }

    [Serializable]
    internal sealed class EndpointRegistry
    {
        public int version;
        public EndpointRegistryEntry[] entries;
    }

    [Serializable]
    internal sealed class EndpointRegistryEntry
    {
        public string project_root;
        public string index_dir;
        public string endpoint_path;
        public string listen_addr;
        public long updated_unix_ms;
    }

    [Serializable]
    internal sealed class HealthResponse
    {
        public bool ok;
        public int api_version;
        public string version;
    }

    [Serializable]
    internal sealed class IndexProgress
    {
        public string operation;
        public string phase;
        public int phase_index;
        public int phase_count;
        public long processed;
        public long total;
        public bool has_total;
    }

    [Serializable]
    internal sealed class StatusResponse
    {
        public string project_root;
        public string index_root_dir;
        public long indexed_files;
        public long indexed_docs;
        public long indexed_scripts;
        public long indexed_ref_sources;
        public long last_index_duration_ms;
        public long last_scan_ms;
        public bool indexing;
        public bool watcher_healthy;
        public string last_watcher_error;
        public bool recovery_required;
        public bool index_bundle_container_entries;
        public IndexProgress progress;
    }

    [Serializable]
    internal sealed class AssetLocation
    {
        public int bundle_file_index;
        public string path;
        public string guid;
        public long file_id;
        public int class_id;
    }

    [Serializable]
    internal sealed class SearchHit
    {
        public string guid;
        public string path;
        public string name;
        public string kind;
        public string stable_id;
        public AssetLocation location;
        public float score;
        public string match_kind;
        public string[] matched_hierarchy_paths;
        public string[] matched_script_symbols;
    }

    [Serializable]
    internal sealed class SearchDiagnostic
    {
        public bool candidate_budget_truncated;
        public bool fuzzy_budget_truncated;
        public string[] filter_notes;
    }

    [Serializable]
    internal sealed class SearchResponse
    {
        public string query;
        public long took_ms;
        public int total_hits;
        public bool fallback_used;
        public SearchDiagnostic diagnostics;
        public SearchHit[] hits;
    }

    [Serializable]
    internal sealed class ReferenceContext
    {
        public int bundle_file_index;
        public long doc_file_id;
        public int doc_class_id;
        public string object_name;
        public string hierarchy_path;
        public string field_hint;
        public int source_line;
        public int source_column;
        public long target_file_id;
    }

    [Serializable]
    internal sealed class ReferenceObject
    {
        public int bundle_file_index;
        public long doc_file_id;
        public int doc_class_id;
        public string stable_id;
        public AssetLocation location;
        public string object_name;
        public string hierarchy_path;
        public string[] field_hints;
    }

    [Serializable]
    internal sealed class ReferenceHit
    {
        public string source_path;
        public string source_kind;
        public string stable_id;
        public AssetLocation location;
        public ReferenceContext[] contexts;
        public ReferenceObject[] objects;
    }

    [Serializable]
    internal sealed class ReferencesResponse
    {
        public string guid;
        public long file_id;
        public long took_ms;
        public int total_hits;
        public long generation;
        public bool truncated;
        public string next_cursor;
        public string direction;
        public ReferenceHit[] hits;
    }

    [Serializable]
    internal sealed class ErrorResponse
    {
        public string error;
    }
}
