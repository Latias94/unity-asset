using System;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace UnityAssetSearch.Editor
{
    internal static class AssetNavigator
    {
        public static void PingAsset(string assetPath)
        {
            if (string.IsNullOrEmpty(assetPath))
            {
                return;
            }
            UnityEngine.Object asset = AssetDatabase.LoadMainAssetAtPath(assetPath);
            if (asset != null)
            {
                EditorGUIUtility.PingObject(asset);
                Selection.activeObject = asset;
            }
        }

        public static void OpenAsset(string assetPath, string hierarchyPath = null, int sourceLine = 0)
        {
            if (string.IsNullOrEmpty(assetPath))
            {
                return;
            }

            if (assetPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
            {
                OpenPrefabAtHierarchy(assetPath, hierarchyPath);
                return;
            }

            if (assetPath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase))
            {
                OpenSceneAtHierarchy(assetPath, hierarchyPath);
                return;
            }

            UnityEngine.Object asset = AssetDatabase.LoadMainAssetAtPath(assetPath);
            if (asset == null)
            {
                return;
            }

            if (sourceLine > 0)
            {
                AssetDatabase.OpenAsset(asset, sourceLine);
            }
            else
            {
                AssetDatabase.OpenAsset(asset);
            }
        }

        private static void OpenPrefabAtHierarchy(string assetPath, string hierarchyPath)
        {
            PrefabStage stage = PrefabStageUtility.OpenPrefab(assetPath);
            if (stage == null || string.IsNullOrEmpty(hierarchyPath))
            {
                return;
            }

            GameObject root = stage.prefabContentsRoot;
            Transform target = FindTransformInHierarchy(new[] { root }, hierarchyPath);
            if (target != null)
            {
                Selection.activeGameObject = target.gameObject;
                EditorGUIUtility.PingObject(target.gameObject);
            }
        }

        private static void OpenSceneAtHierarchy(string assetPath, string hierarchyPath)
        {
            Scene active = SceneManager.GetActiveScene();
            if (!string.Equals(active.path, assetPath, StringComparison.OrdinalIgnoreCase))
            {
                if (!EditorSceneManager.SaveCurrentModifiedScenesIfUserWantsTo())
                {
                    return;
                }
                active = EditorSceneManager.OpenScene(assetPath, OpenSceneMode.Single);
            }

            if (!active.IsValid() || string.IsNullOrEmpty(hierarchyPath))
            {
                return;
            }

            Transform target = FindTransformInHierarchy(active.GetRootGameObjects(), hierarchyPath);
            if (target != null)
            {
                Selection.activeGameObject = target.gameObject;
                EditorGUIUtility.PingObject(target.gameObject);
            }
        }

        private static Transform FindTransformInHierarchy(GameObject[] roots, string hierarchyPath)
        {
            if (roots == null || roots.Length == 0 || string.IsNullOrEmpty(hierarchyPath))
            {
                return null;
            }

            string[] segments = hierarchyPath.Split('/');
            foreach (GameObject root in roots)
            {
                if (root == null)
                {
                    continue;
                }
                if (!string.Equals(root.name, segments[0], StringComparison.Ordinal))
                {
                    continue;
                }

                Transform current = root.transform;
                for (int i = 1; i < segments.Length && current != null; i++)
                {
                    current = FindDirectChild(current, segments[i]);
                }
                if (current != null)
                {
                    return current;
                }
            }

            // Fallback: match relative path under single root (for prefab stages whose root name differs).
            if (roots.Length == 1 && roots[0] != null)
            {
                Transform direct = roots[0].transform.Find(hierarchyPath);
                if (direct != null)
                {
                    return direct;
                }
            }

            return null;
        }

        private static Transform FindDirectChild(Transform parent, string name)
        {
            for (int i = 0; i < parent.childCount; i++)
            {
                Transform child = parent.GetChild(i);
                if (string.Equals(child.name, name, StringComparison.Ordinal))
                {
                    return child;
                }
            }
            return null;
        }
    }
}
