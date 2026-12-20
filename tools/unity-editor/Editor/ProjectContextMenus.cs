using System.Collections.Generic;
using UnityEditor;
using UnityEngine;

namespace UnityAssetSearch.Editor
{
    internal static class ProjectContextMenus
    {
        [MenuItem("Assets/Find References (Fast)", false, 26)]
        private static void FindSelectedAssetReferences()
        {
            UnityEngine.Object selected = Selection.activeObject;
            if (selected == null)
            {
                return;
            }

            string path = AssetDatabase.GetAssetPath(selected);
            if (string.IsNullOrEmpty(path))
            {
                return;
            }

            if (!AssetDatabase.TryGetGUIDAndLocalFileIdentifier(selected, out string guid, out long localId))
            {
                guid = AssetDatabase.AssetPathToGUID(path);
                localId = 0;
            }

            bool isSubAsset = AssetDatabase.IsSubAsset(selected);
            long? fileId = (isSubAsset && localId != 0) ? (long?)localId : null;
            string label = isSubAsset ? $"{path} ({selected.name})" : path;
            ReferencesWindow.OpenForAsset(path, guid, fileId, label);
        }

        [MenuItem("Assets/Find References (Fast)", true)]
        private static bool ValidateFindSelectedAssetReferences()
        {
            UnityEngine.Object selected = Selection.activeObject;
            if (selected == null)
            {
                return false;
            }
            string path = AssetDatabase.GetAssetPath(selected);
            return !string.IsNullOrEmpty(path) && !AssetDatabase.IsValidFolder(path);
        }

        [MenuItem("CONTEXT/MonoBehaviour/Find Script References (Fast)")]
        private static void FindMonoBehaviourScriptReferences(MenuCommand command)
        {
            var behaviour = command.context as MonoBehaviour;
            if (behaviour == null)
            {
                return;
            }
            MonoScript script = MonoScript.FromMonoBehaviour(behaviour);
            if (script == null)
            {
                return;
            }
            string path = AssetDatabase.GetAssetPath(script);
            string guid = AssetDatabase.AssetPathToGUID(path);
            if (!string.IsNullOrEmpty(guid))
            {
                ReferencesWindow.OpenForAsset(path, guid, null);
            }
        }

        [SettingsProvider]
        public static SettingsProvider CreateProjectSettingsProvider()
        {
            return new SettingsProvider("Project/Unity Asset Search", SettingsScope.Project)
            {
                label = "Unity Asset Search",
                keywords = new HashSet<string>(new[] { "search", "references", "daemon", "index", "unity-asset" }),
                guiHandler = _ =>
                {
                    EditorGUILayout.Space(4f);
                    EditorGUILayout.LabelField("Daemon Configuration", EditorStyles.boldLabel);

                    using (new EditorGUILayout.HorizontalScope())
                    {
                        string currentBin = SearchSettings.DaemonBinaryPath;
                        string nextBin = EditorGUILayout.TextField(
                            new GUIContent("Daemon Binary", "Path to unity-asset-search-daemon (leave empty to resolve from PATH)."),
                            currentBin);
                        if (nextBin != currentBin)
                        {
                            SearchSettings.DaemonBinaryPath = nextBin;
                        }
                        if (GUILayout.Button("Browse", GUILayout.Width(64f)))
                        {
                            string picked = EditorUtility.OpenFilePanel("Select unity-asset-search-daemon", string.Empty, string.Empty);
                            if (!string.IsNullOrEmpty(picked))
                            {
                                SearchSettings.DaemonBinaryPath = picked;
                            }
                        }
                    }

                    using (new EditorGUILayout.HorizontalScope())
                    {
                        string currentDir = SearchSettings.CustomIndexDir;
                        string nextDir = EditorGUILayout.TextField(
                            new GUIContent("Custom Index Dir", "Optional external directory for the Tantivy index (for example on an NVMe drive)."),
                            currentDir);
                        if (nextDir != currentDir)
                        {
                            SearchSettings.CustomIndexDir = nextDir;
                        }
                        if (GUILayout.Button("Browse", GUILayout.Width(64f)))
                        {
                            string picked = EditorUtility.OpenFolderPanel("Select Custom Index Directory", string.Empty, string.Empty);
                            if (!string.IsNullOrEmpty(picked))
                            {
                                SearchSettings.CustomIndexDir = picked;
                            }
                        }
                    }

                    bool currentEverything = SearchSettings.SearchEverything;
                    bool nextEverything = EditorGUILayout.Toggle(
                        new GUIContent("Search Everything Preset", "Pass --search-everything when starting the daemon (indexes AssetBundle containers and ignores .gitignore)."),
                        currentEverything);
                    if (nextEverything != currentEverything)
                    {
                        SearchSettings.SearchEverything = nextEverything;
                    }

                    EditorGUILayout.Space(8f);
                    EditorGUILayout.LabelField("Active Endpoint Discovery", EditorStyles.boldLabel);
                    if (DaemonClient.TryDiscoverEndpoint(out var endpoint, out string endpointPath, out string error))
                    {
                        EditorGUILayout.HelpBox(
                            $"Endpoint: http://{endpoint.listen_addr}\nDescriptor: {endpointPath}",
                            MessageType.Info);
                    }
                    else
                    {
                        EditorGUILayout.HelpBox(error, MessageType.None);
                    }

                    string registryPath = DaemonClient.GetRegistryFilePath();
                    if (!string.IsNullOrEmpty(registryPath))
                    {
                        EditorGUILayout.LabelField("User Registry:", registryPath, EditorStyles.miniLabel);
                    }

                    EditorGUILayout.Space(6f);
                    using (new EditorGUILayout.HorizontalScope())
                    {
                        if (GUILayout.Button("Start Daemon", GUILayout.Width(110f)))
                        {
                            DaemonClient.StartDaemon(out string msg);
                            UnityEngine.Debug.Log("[UnityAssetSearch] " + msg);
                        }
                        if (GUILayout.Button("Stop Daemon", GUILayout.Width(110f)))
                        {
                            DaemonClient.ShutdownAsync();
                        }
                        if (GUILayout.Button("Open Search Window", GUILayout.Width(140f)))
                        {
                            SearchWindow.Open();
                        }
                    }
                },
            };
        }
    }
}
