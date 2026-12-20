using System;
using System.Collections.Generic;
using System.Threading;
using UnityEditor;
using UnityEngine;

namespace UnityAssetSearch.Editor
{
    internal sealed class ReferencesWindow : EditorWindow
    {
        private string _targetAssetPath = string.Empty;
        private string _targetLabel = string.Empty;
        private string _targetGuid = string.Empty;
        private long? _targetFileId;
        private int _directionTab; // 0 = incoming, 1 = outgoing

        private readonly List<ReferenceHit> _hits = new List<ReferenceHit>();
        private int _totalHits;
        private long _tookMs;
        private string _nextCursor;
        private bool _loading;
        private string _errorMessage;
        private Vector2 _scroll;
        private CancellationTokenSource _cts;

        public static void OpenForAsset(string assetPath, string guid, long? fileId, string displayLabel = null)
        {
            var window = GetWindow<ReferencesWindow>("Asset References");
            window.minSize = new Vector2(540f, 320f);
            window._targetAssetPath = assetPath ?? string.Empty;
            window._targetLabel = !string.IsNullOrEmpty(displayLabel)
                ? displayLabel
                : (string.IsNullOrEmpty(assetPath) ? guid : assetPath);
            window._targetGuid = (guid ?? string.Empty).Trim().ToLowerInvariant();
            window._targetFileId = (fileId.HasValue && fileId.Value != 0) ? fileId : null;
            window._directionTab = 0;
            window.Show();
            window.Focus();
            window.Reload();
        }

        private void OnDisable()
        {
            CancelRequest();
        }

        private void CancelRequest()
        {
            if (_cts != null)
            {
                _cts.Cancel();
                _cts.Dispose();
                _cts = null;
            }
        }

        private void Reload()
        {
            _hits.Clear();
            _nextCursor = null;
            _totalHits = 0;
            FetchPage(null);
        }

        private void FetchPage(string cursor)
        {
            if (string.IsNullOrEmpty(_targetGuid))
            {
                _errorMessage = "Select a Unity asset with a valid GUID to inspect references.";
                Repaint();
                return;
            }

            CancelRequest();
            _cts = new CancellationTokenSource();
            CancellationToken token = _cts.Token;
            _loading = true;
            _errorMessage = null;
            Repaint();

            string direction = _directionTab == 0 ? "incoming" : "outgoing";
            DaemonClient.ReferencesAsync(_targetGuid, _targetFileId, direction, 50, cursor, token).ContinueWith(task =>
            {
                EditorApplication.delayCall += () =>
                {
                    if (token.IsCancellationRequested || this == null)
                    {
                        return;
                    }
                    _loading = false;
                    if (task.IsFaulted)
                    {
                        _errorMessage = task.Exception?.GetBaseException().Message ?? "Reference lookup failed.";
                    }
                    else if (!task.IsCanceled && task.Result != null)
                    {
                        ReferencesResponse resp = task.Result;
                        _totalHits = resp.total_hits;
                        _tookMs = resp.took_ms;
                        _nextCursor = resp.next_cursor;
                        if (resp.hits != null)
                        {
                            _hits.AddRange(resp.hits);
                        }
                    }
                    Repaint();
                };
            });
        }

        private void OnGUI()
        {
            DrawHeader();
            DrawHits();
        }

        private void DrawHeader()
        {
            using (new EditorGUILayout.HorizontalScope(EditorStyles.toolbar))
            {
                string sub = _targetFileId.HasValue ? $" #{_targetFileId.Value}" : string.Empty;
                GUILayout.Label($"Target: {_targetLabel}{sub}", EditorStyles.boldLabel);
                GUILayout.FlexibleSpace();
                if (GUILayout.Button("Refresh", EditorStyles.toolbarButton, GUILayout.Width(58f)))
                {
                    Reload();
                }
            }

            using (new EditorGUILayout.HorizontalScope(EditorStyles.toolbar))
            {
                int nextTab = GUILayout.Toolbar(_directionTab, new[] { "Used By (Incoming)", "Dependencies (Outgoing)" }, EditorStyles.toolbarButton);
                if (nextTab != _directionTab)
                {
                    _directionTab = nextTab;
                    Reload();
                }
                GUILayout.FlexibleSpace();
                if (_loading)
                {
                    GUILayout.Label("Loading...", EditorStyles.miniLabel);
                }
                else
                {
                    GUILayout.Label($"{_hits.Count}/{_totalHits} · {_tookMs}ms", EditorStyles.miniLabel);
                }
            }
        }

        private void DrawHits()
        {
            if (!string.IsNullOrEmpty(_errorMessage))
            {
                EditorGUILayout.HelpBox(_errorMessage, MessageType.Warning);
            }

            using (var scrollScope = new EditorGUILayout.ScrollViewScope(_scroll, GUILayout.ExpandHeight(true)))
            {
                _scroll = scrollScope.scrollPosition;
                if (_hits.Count == 0 && !_loading && string.IsNullOrEmpty(_errorMessage))
                {
                    GUILayout.Space(16f);
                    EditorGUILayout.LabelField("No references found.", EditorStyles.centeredGreyMiniLabel);
                    return;
                }

                for (int i = 0; i < _hits.Count; i++)
                {
                    DrawReferenceHit(i, _hits[i]);
                }

                if (!string.IsNullOrEmpty(_nextCursor) && !_loading)
                {
                    GUILayout.Space(6f);
                    if (GUILayout.Button("Load More...", GUILayout.Height(24f)))
                    {
                        FetchPage(_nextCursor);
                    }
                }
            }
        }

        private void DrawReferenceHit(int index, ReferenceHit hit)
        {
            string assetPath = hit.location != null && !string.IsNullOrEmpty(hit.location.path)
                ? hit.location.path
                : hit.source_path;
            Texture icon = AssetDatabase.GetCachedIcon(assetPath);

            using (new EditorGUILayout.VerticalScope(EditorStyles.helpBox))
            {
                using (new EditorGUILayout.HorizontalScope())
                {
                    GUILayout.Label(icon != null ? new GUIContent(icon) : GUIContent.none, GUILayout.Width(18f), GUILayout.Height(18f));
                    GUILayout.Label($"[{hit.source_kind}] {assetPath}", EditorStyles.boldLabel);
                    GUILayout.FlexibleSpace();
                    if (GUILayout.Button("Ping", EditorStyles.miniButton, GUILayout.Width(42f)))
                    {
                        AssetNavigator.PingAsset(assetPath);
                    }
                    if (GUILayout.Button("Open", EditorStyles.miniButton, GUILayout.Width(44f)))
                    {
                        ReferenceContext first = (hit.contexts != null && hit.contexts.Length > 0) ? hit.contexts[0] : null;
                        string navPath = _directionTab == 0 ? assetPath : _targetAssetPath;
                        AssetNavigator.OpenAsset(navPath, first?.hierarchy_path, first?.source_line ?? 0);
                    }
                    if (hit.location != null && !string.IsNullOrEmpty(hit.location.guid)
                        && !string.Equals(hit.location.guid, _targetGuid, StringComparison.OrdinalIgnoreCase))
                    {
                        if (GUILayout.Button("Refs", EditorStyles.miniButton, GUILayout.Width(40f)))
                        {
                            OpenForAsset(assetPath, hit.location.guid, null);
                        }
                    }
                }

                if (hit.contexts != null && hit.contexts.Length > 0)
                {
                    int shown = Math.Min(hit.contexts.Length, 6);
                    for (int c = 0; c < shown; c++)
                    {
                        ReferenceContext ctx = hit.contexts[c];
                        string where = !string.IsNullOrEmpty(ctx.hierarchy_path)
                            ? ctx.hierarchy_path
                            : (!string.IsNullOrEmpty(ctx.object_name) ? ctx.object_name : "(root)");
                        string field = !string.IsNullOrEmpty(ctx.field_hint) ? $" ({ctx.field_hint})" : string.Empty;
                        string line = ctx.source_line > 0 ? $" @L{ctx.source_line}" : string.Empty;

                        using (new EditorGUILayout.HorizontalScope())
                        {
                            GUILayout.Space(22f);
                            if (GUILayout.Button($"-> {where}{field}{line}", EditorStyles.miniLabel))
                            {
                                string navPath = _directionTab == 0 ? assetPath : _targetAssetPath;
                                AssetNavigator.OpenAsset(navPath, ctx.hierarchy_path, ctx.source_line);
                            }
                            GUILayout.FlexibleSpace();
                        }
                    }
                }
            }
        }
    }
}
