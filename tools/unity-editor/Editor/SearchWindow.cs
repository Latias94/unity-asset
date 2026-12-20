using System;
using System.Collections.Generic;
using System.Threading;
using UnityEditor;
using UnityEngine;

namespace UnityAssetSearch.Editor
{
    internal sealed class SearchWindow : EditorWindow
    {
        private static readonly string[] TypeChips =
        {
            "All",
            "Prefab",
            "Scene",
            "Script",
            "Material",
            "Texture",
            "Audio",
            "BundleContainer",
        };

        private string _query = string.Empty;
        private string _inPath = string.Empty;
        private int _selectedTypeIndex;
        private int _limit = 50;

        private SearchResponse _response;
        private StatusResponse _status;
        private string _errorMessage;
        private string _infoMessage;
        private bool _searching;
        private bool _focusSearchOnNextGui;

        private Vector2 _scroll;
        private int _selectedHitIndex = -1;
        private double _lastClickTime;
        private int _lastClickedIndex = -1;

        private double _pendingSearchAt;
        private bool _hasPendingSearch;
        private double _nextStatusPollAt;
        private CancellationTokenSource _searchCts;

        [MenuItem("Window/Unity Asset Search %#k")]
        public static void Open()
        {
            var window = GetWindow<SearchWindow>("Asset Search");
            window.minSize = new Vector2(560f, 360f);
            window._focusSearchOnNextGui = true;
            window.Show();
            window.Focus();
        }

        private void OnEnable()
        {
            _focusSearchOnNextGui = true;
            _nextStatusPollAt = 0d;
            EditorApplication.update += OnEditorUpdate;
            PollStatus();
        }

        private void OnDisable()
        {
            EditorApplication.update -= OnEditorUpdate;
            CancelSearch();
        }

        private void OnEditorUpdate()
        {
            double now = EditorApplication.timeSinceStartup;
            if (_hasPendingSearch && now >= _pendingSearchAt)
            {
                _hasPendingSearch = false;
                ExecuteSearch();
            }

            double pollInterval = (_status != null && _status.indexing) ? 0.5d : 3.0d;
            if (now >= _nextStatusPollAt)
            {
                _nextStatusPollAt = now + pollInterval;
                PollStatus();
            }
        }

        private void ScheduleSearch()
        {
            _hasPendingSearch = true;
            _pendingSearchAt = EditorApplication.timeSinceStartup + 0.1d;
        }

        private void CancelSearch()
        {
            if (_searchCts != null)
            {
                _searchCts.Cancel();
                _searchCts.Dispose();
                _searchCts = null;
            }
        }

        private string BuildQueryString()
        {
            var parts = new List<string>();
            if (_selectedTypeIndex > 0 && _selectedTypeIndex < TypeChips.Length)
            {
                parts.Add("type:" + TypeChips[_selectedTypeIndex]);
            }
            string pathFilter = (_inPath ?? string.Empty).Trim();
            if (!string.IsNullOrEmpty(pathFilter))
            {
                string escaped = pathFilter.Replace("\"", "\\\"");
                parts.Add($"in:\"{escaped}\"");
            }
            string raw = (_query ?? string.Empty).Trim();
            if (!string.IsNullOrEmpty(raw))
            {
                parts.Add(raw);
            }
            return string.Join(" ", parts);
        }

        private void ExecuteSearch()
        {
            string fullQuery = BuildQueryString();
            if (string.IsNullOrWhiteSpace(fullQuery))
            {
                _response = null;
                _errorMessage = null;
                _searching = false;
                Repaint();
                return;
            }

            CancelSearch();
            _searchCts = new CancellationTokenSource();
            CancellationToken token = _searchCts.Token;
            _searching = true;
            Repaint();

            DaemonClient.SearchAsync(fullQuery, _limit, token).ContinueWith(task =>
            {
                EditorApplication.delayCall += () =>
                {
                    if (token.IsCancellationRequested)
                    {
                        return;
                    }
                    _searching = false;
                    if (task.IsFaulted)
                    {
                        _errorMessage = task.Exception?.GetBaseException().Message ?? "Search failed.";
                        _response = null;
                    }
                    else if (!task.IsCanceled)
                    {
                        _errorMessage = null;
                        _response = task.Result;
                        _selectedHitIndex = (_response?.hits != null && _response.hits.Length > 0) ? 0 : -1;
                    }
                    Repaint();
                };
            });
        }

        private void PollStatus()
        {
            DaemonClient.GetStatusAsync().ContinueWith(task =>
            {
                EditorApplication.delayCall += () =>
                {
                    if (this == null)
                    {
                        return;
                    }
                    if (!task.IsFaulted && !task.IsCanceled)
                    {
                        _status = task.Result;
                    }
                    else
                    {
                        _status = null;
                    }
                    Repaint();
                };
            });
        }

        private void OnGUI()
        {
            HandleKeyboardShortcuts();
            DrawSearchHeader();
            DrawTypeChips();
            DrawResults();
            DrawFooterStatusBar();
        }

        private void HandleKeyboardShortcuts()
        {
            Event e = Event.current;
            if (e.type != EventType.KeyDown || _response?.hits == null || _response.hits.Length == 0)
            {
                return;
            }
            if (e.keyCode == KeyCode.DownArrow)
            {
                _selectedHitIndex = Math.Min(_selectedHitIndex + 1, _response.hits.Length - 1);
                PingSelected();
                e.Use();
            }
            else if (e.keyCode == KeyCode.UpArrow)
            {
                _selectedHitIndex = Math.Max(_selectedHitIndex - 1, 0);
                PingSelected();
                e.Use();
            }
            else if (e.keyCode == KeyCode.Return || e.keyCode == KeyCode.KeypadEnter)
            {
                OpenSelected();
                e.Use();
            }
        }

        private void DrawSearchHeader()
        {
            using (new EditorGUILayout.HorizontalScope(EditorStyles.toolbar))
            {
                GUI.SetNextControlName("UnityAssetSearchField");
                EditorGUI.BeginChangeCheck();
                _query = EditorGUILayout.TextField(_query, EditorStyles.toolbarSearchField, GUILayout.ExpandWidth(true));
                if (EditorGUI.EndChangeCheck())
                {
                    ScheduleSearch();
                }

                if (_focusSearchOnNextGui)
                {
                    EditorGUI.FocusTextInControl("UnityAssetSearchField");
                    _focusSearchOnNextGui = false;
                }

                GUILayout.Label("In:", EditorStyles.miniLabel, GUILayout.Width(20f));
                EditorGUI.BeginChangeCheck();
                _inPath = EditorGUILayout.TextField(_inPath, EditorStyles.toolbarTextField, GUILayout.Width(140f));
                if (EditorGUI.EndChangeCheck())
                {
                    ScheduleSearch();
                }

                if (GUILayout.Button("Search", EditorStyles.toolbarButton, GUILayout.Width(54f)))
                {
                    ExecuteSearch();
                }
            }
        }

        private void DrawTypeChips()
        {
            using (new EditorGUILayout.HorizontalScope(EditorStyles.toolbar))
            {
                for (int i = 0; i < TypeChips.Length; i++)
                {
                    bool active = _selectedTypeIndex == i;
                    string label = TypeChips[i] == "BundleContainer" ? "Bundle" : TypeChips[i];
                    bool toggled = GUILayout.Toggle(active, label, EditorStyles.toolbarButton);
                    if (toggled && !active)
                    {
                        _selectedTypeIndex = i;
                        ScheduleSearch();
                    }
                }
                GUILayout.FlexibleSpace();
                if (_response != null)
                {
                    string fb = _response.fallback_used ? " · fuzzy" : string.Empty;
                    GUILayout.Label($"{_response.total_hits} hits · {_response.took_ms}ms{fb}", EditorStyles.miniLabel);
                }
                else if (_searching)
                {
                    GUILayout.Label("Searching...", EditorStyles.miniLabel);
                }
            }
        }

        private void DrawResults()
        {
            if (!string.IsNullOrEmpty(_infoMessage))
            {
                EditorGUILayout.HelpBox(_infoMessage, MessageType.Info);
            }
            if (!string.IsNullOrEmpty(_errorMessage))
            {
                EditorGUILayout.HelpBox(_errorMessage, MessageType.Warning);
            }

            using (var scrollScope = new EditorGUILayout.ScrollViewScope(_scroll, GUILayout.ExpandHeight(true)))
            {
                _scroll = scrollScope.scrollPosition;
                if (_response?.hits == null || _response.hits.Length == 0)
                {
                    if (string.IsNullOrEmpty(_errorMessage))
                    {
                        GUILayout.Space(16f);
                        EditorGUILayout.LabelField(
                            string.IsNullOrWhiteSpace(BuildQueryString())
                                ? "Type to search assets, hierarchy paths, C# symbols, or select a type filter."
                                : "No matching assets.",
                            EditorStyles.centeredGreyMiniLabel);
                    }
                    return;
                }

                for (int i = 0; i < _response.hits.Length; i++)
                {
                    DrawHitRow(i, _response.hits[i]);
                }
            }
        }

        private void DrawHitRow(int index, SearchHit hit)
        {
            bool selected = index == _selectedHitIndex;
            Rect rowRect = EditorGUILayout.BeginHorizontal(GUILayout.Height(36f));
            if (selected)
            {
                EditorGUI.DrawRect(rowRect, new Color(0.24f, 0.48f, 0.90f, 0.28f));
            }
            else if (index % 2 == 1)
            {
                EditorGUI.DrawRect(rowRect, new Color(0f, 0f, 0f, 0.06f));
            }

            string assetPath = hit.location != null && !string.IsNullOrEmpty(hit.location.path)
                ? hit.location.path
                : hit.path;
            Texture icon = AssetDatabase.GetCachedIcon(assetPath);
            GUILayout.Label(icon != null ? new GUIContent(icon) : GUIContent.none, GUILayout.Width(20f), GUILayout.Height(20f));

            using (new EditorGUILayout.VerticalScope(GUILayout.ExpandWidth(true)))
            {
                using (new EditorGUILayout.HorizontalScope())
                {
                    GUILayout.Label(hit.name ?? string.Empty, EditorStyles.boldLabel);
                    GUILayout.Label($"[{hit.kind}]", EditorStyles.miniLabel, GUILayout.ExpandWidth(false));
                    if (!string.IsNullOrEmpty(hit.match_kind))
                    {
                        GUILayout.Label(hit.match_kind, EditorStyles.centeredGreyMiniLabel, GUILayout.ExpandWidth(false));
                    }
                    GUILayout.FlexibleSpace();
                }

                string detail = hit.path ?? string.Empty;
                if (hit.matched_hierarchy_paths != null && hit.matched_hierarchy_paths.Length > 0)
                {
                    detail += "  ·  " + hit.matched_hierarchy_paths[0];
                }
                else if (hit.matched_script_symbols != null && hit.matched_script_symbols.Length > 0)
                {
                    detail += "  ·  " + string.Join(", ", hit.matched_script_symbols);
                }
                GUILayout.Label(detail, EditorStyles.miniLabel);
            }

            if (!string.IsNullOrEmpty(hit.guid))
            {
                if (GUILayout.Button("Refs", EditorStyles.miniButton, GUILayout.Width(42f), GUILayout.Height(22f)))
                {
                    ReferencesWindow.OpenForAsset(assetPath, hit.guid, null);
                }
            }

            EditorGUILayout.EndHorizontal();

            Event e = Event.current;
            if (e.type == EventType.MouseDown && rowRect.Contains(e.mousePosition))
            {
                double now = EditorApplication.timeSinceStartup;
                bool isDoubleClick = _lastClickedIndex == index && (now - _lastClickTime) < 0.35d;
                _selectedHitIndex = index;
                _lastClickedIndex = index;
                _lastClickTime = now;

                if (isDoubleClick)
                {
                    OpenHit(hit);
                }
                else
                {
                    AssetNavigator.PingAsset(assetPath);
                }
                Repaint();
                e.Use();
            }
        }

        private void PingSelected()
        {
            if (_response?.hits == null || _selectedHitIndex < 0 || _selectedHitIndex >= _response.hits.Length)
            {
                return;
            }
            SearchHit hit = _response.hits[_selectedHitIndex];
            string assetPath = hit.location != null && !string.IsNullOrEmpty(hit.location.path) ? hit.location.path : hit.path;
            AssetNavigator.PingAsset(assetPath);
            Repaint();
        }

        private void OpenSelected()
        {
            if (_response?.hits == null || _selectedHitIndex < 0 || _selectedHitIndex >= _response.hits.Length)
            {
                return;
            }
            OpenHit(_response.hits[_selectedHitIndex]);
        }

        private static void OpenHit(SearchHit hit)
        {
            string assetPath = hit.location != null && !string.IsNullOrEmpty(hit.location.path) ? hit.location.path : hit.path;
            string hierarchy = (hit.matched_hierarchy_paths != null && hit.matched_hierarchy_paths.Length > 0)
                ? hit.matched_hierarchy_paths[0]
                : null;
            AssetNavigator.OpenAsset(assetPath, hierarchy);
        }

        private void DrawFooterStatusBar()
        {
            using (new EditorGUILayout.HorizontalScope(EditorStyles.toolbar))
            {
                if (_status != null)
                {
                    string stateLabel;
                    if (_status.indexing && _status.progress != null)
                    {
                        string prog = _status.progress.has_total && _status.progress.total > 0
                            ? $"{_status.progress.processed}/{_status.progress.total}"
                            : _status.progress.phase;
                        stateLabel = $"Indexing ({prog})";
                    }
                    else
                    {
                        string watch = _status.watcher_healthy ? "Watching" : "Watch Error";
                        stateLabel = $"Connected · {_status.indexed_files} files · {_status.indexed_scripts} scripts · {watch}";
                    }
                    GUILayout.Label(stateLabel, EditorStyles.miniLabel);
                    GUILayout.FlexibleSpace();

                    if (GUILayout.Button("Reindex", EditorStyles.toolbarButton, GUILayout.Width(58f)))
                    {
                        _infoMessage = "Triggered incremental reindex...";
                        DaemonClient.TriggerReindexAsync(false).ContinueWith(_ =>
                            EditorApplication.delayCall += () => { _infoMessage = null; PollStatus(); });
                    }
                    if (GUILayout.Button("Stop", EditorStyles.toolbarButton, GUILayout.Width(42f)))
                    {
                        DaemonClient.ShutdownAsync().ContinueWith(_ =>
                            EditorApplication.delayCall += () => { _status = null; Repaint(); });
                    }
                }
                else
                {
                    GUILayout.Label("Daemon offline", EditorStyles.miniLabel);
                    GUILayout.FlexibleSpace();
                    if (GUILayout.Button("Start Daemon", EditorStyles.toolbarButton, GUILayout.Width(90f)))
                    {
                        DaemonClient.StartDaemon(out _infoMessage);
                        _nextStatusPollAt = EditorApplication.timeSinceStartup + 0.5d;
                    }
                }

                if (GUILayout.Button("Settings", EditorStyles.toolbarButton, GUILayout.Width(60f)))
                {
                    SettingsService.OpenProjectSettings("Project/Unity Asset Search");
                }
            }
        }
    }
}
