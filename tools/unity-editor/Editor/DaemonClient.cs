using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using UnityEditor;
using UnityEngine;

namespace UnityAssetSearch.Editor
{
    internal static class SearchSettings
    {
        private const string PrefPrefix = "UnityAssetSearch.";
        private const string DaemonPathKey = PrefPrefix + "DaemonPath";
        private const string CustomIndexDirKey = PrefPrefix + "CustomIndexDir";
        private const string SearchEverythingKey = PrefPrefix + "SearchEverything";

        private static string ProjectKey(string suffix)
        {
            string projectHash = ComputeStableHash(DaemonClient.ProjectRoot);
            return PrefPrefix + projectHash + "." + suffix;
        }

        public static string DaemonBinaryPath
        {
            get => EditorPrefs.GetString(DaemonPathKey, string.Empty);
            set
            {
                string trimmed = (value ?? string.Empty).Trim();
                EditorPrefs.SetString(DaemonPathKey, trimmed);
                DaemonClient.RefreshCachedSettings();
            }
        }

        public static string CustomIndexDir
        {
            get => EditorPrefs.GetString(ProjectKey(CustomIndexDirKey), string.Empty);
            set
            {
                string trimmed = (value ?? string.Empty).Trim();
                EditorPrefs.SetString(ProjectKey(CustomIndexDirKey), trimmed);
                DaemonClient.RefreshCachedSettings();
            }
        }

        public static bool SearchEverything
        {
            get => EditorPrefs.GetBool(ProjectKey(SearchEverythingKey), false);
            set
            {
                EditorPrefs.SetBool(ProjectKey(SearchEverythingKey), value);
                DaemonClient.RefreshCachedSettings();
            }
        }

        private static string ComputeStableHash(string value)
        {
            unchecked
            {
                ulong hash = 14695981039346656037UL;
                string normalized = DaemonClient.NormalizePathForCompare(value);
                for (int i = 0; i < normalized.Length; i++)
                {
                    hash ^= normalized[i];
                    hash *= 1099511628211UL;
                }
                return hash.ToString("x16");
            }
        }
    }

    [InitializeOnLoad]
    internal sealed class DaemonClient
    {
        private static readonly HttpClient SharedHttp = CreateHttpClient();
        private static readonly bool IsWindows;
        private static readonly bool IsMacOS;
        private static readonly string CachedProjectRoot;
        private static volatile string CachedCustomIndexDir = string.Empty;

        static DaemonClient()
        {
            IsWindows = Application.platform == RuntimePlatform.WindowsEditor;
            IsMacOS = Application.platform == RuntimePlatform.OSXEditor;
            CachedProjectRoot = Path.GetFullPath(Path.Combine(Application.dataPath, ".."));
            RefreshCachedSettings();
        }

        public static void RefreshCachedSettings()
        {
            CachedCustomIndexDir = SearchSettings.CustomIndexDir;
        }

        private static HttpClient CreateHttpClient()
        {
            var handler = new HttpClientHandler
            {
                UseProxy = false,
                AllowAutoRedirect = false,
            };
            var client = new HttpClient(handler)
            {
                Timeout = TimeSpan.FromSeconds(15),
            };
            return client;
        }

        public static string ProjectRoot => CachedProjectRoot;

        public static string NormalizePathForCompare(string path)
        {
            if (string.IsNullOrWhiteSpace(path))
            {
                return string.Empty;
            }
            string cleaned = path.Trim();
            if (cleaned.StartsWith(@"\\?\", StringComparison.Ordinal))
            {
                cleaned = cleaned.Substring(4);
            }
            try
            {
                cleaned = Path.GetFullPath(cleaned);
            }
            catch (Exception)
            {
                // Keep best-effort string when path cannot be normalized.
            }
            cleaned = cleaned.Replace('\\', '/').TrimEnd('/');
            if (IsWindows)
            {
                cleaned = cleaned.ToLowerInvariant();
            }
            return cleaned;
        }

        public static bool TryDiscoverEndpoint(out EndpointDescriptor descriptor, out string endpointPath, out string error)
        {
            descriptor = null;
            endpointPath = null;
            error = null;

            string projectRoot = CachedProjectRoot;
            var candidates = new List<string>();

            string customDir = CachedCustomIndexDir;
            if (!string.IsNullOrEmpty(customDir))
            {
                candidates.Add(Path.Combine(customDir, "endpoint.v1.json"));
            }

            candidates.Add(Path.Combine(projectRoot, "Library", "unity-asset-search", "endpoint.v1.json"));
            candidates.Add(Path.Combine(projectRoot, ".unity-asset-search", "endpoint.v1.json"));

            string registryCandidate = LookupRegistryEndpoint(projectRoot);
            if (!string.IsNullOrEmpty(registryCandidate))
            {
                candidates.Add(registryCandidate);
            }

            foreach (string candidate in candidates)
            {
                if (string.IsNullOrEmpty(candidate) || !File.Exists(candidate))
                {
                    continue;
                }
                try
                {
                    string json = File.ReadAllText(candidate, Encoding.UTF8);
                    var parsed = JsonUtility.FromJson<EndpointDescriptor>(json);
                    if (parsed == null || parsed.version != 1 || string.IsNullOrEmpty(parsed.listen_addr) || string.IsNullOrEmpty(parsed.token))
                    {
                        error = $"Invalid endpoint descriptor at {candidate}";
                        continue;
                    }
                    descriptor = parsed;
                    endpointPath = candidate;
                    return true;
                }
                catch (Exception ex)
                {
                    error = $"Failed to read {candidate}: {ex.Message}";
                }
            }

            if (string.IsNullOrEmpty(error))
            {
                error = "No running unity-asset-search-daemon found for this project.";
            }
            return false;
        }

        private static string LookupRegistryEndpoint(string projectRoot)
        {
            string registryPath = GetRegistryFilePath();
            if (string.IsNullOrEmpty(registryPath) || !File.Exists(registryPath))
            {
                return null;
            }
            try
            {
                string json = File.ReadAllText(registryPath, Encoding.UTF8);
                var registry = JsonUtility.FromJson<EndpointRegistry>(json);
                if (registry == null || registry.version != 1 || registry.entries == null)
                {
                    return null;
                }
                string want = NormalizePathForCompare(projectRoot);
                EndpointRegistryEntry best = null;
                for (int i = 0; i < registry.entries.Length; i++)
                {
                    var entry = registry.entries[i];
                    if (entry == null || string.IsNullOrEmpty(entry.endpoint_path))
                    {
                        continue;
                    }
                    if (!string.Equals(NormalizePathForCompare(entry.project_root), want, StringComparison.Ordinal))
                    {
                        continue;
                    }
                    if (!File.Exists(entry.endpoint_path))
                    {
                        continue;
                    }
                    if (best == null || entry.updated_unix_ms >= best.updated_unix_ms)
                    {
                        best = entry;
                    }
                }
                return best?.endpoint_path;
            }
            catch (Exception)
            {
                return null;
            }
        }

        public static string GetRegistryFilePath()
        {
            string overrideDir = Environment.GetEnvironmentVariable("UNITY_SEARCH_REGISTRY_DIR");
            if (!string.IsNullOrWhiteSpace(overrideDir))
            {
                return Path.Combine(overrideDir.Trim(), "endpoints.v1.json");
            }

            if (IsWindows)
            {
                string localAppData = Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData);
                if (!string.IsNullOrEmpty(localAppData))
                {
                    return Path.Combine(localAppData, "unity-asset-search", "endpoints.v1.json");
                }
            }
            else if (IsMacOS)
            {
                string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                if (!string.IsNullOrEmpty(home))
                {
                    return Path.Combine(home, "Library", "Caches", "unity-asset-search", "endpoints.v1.json");
                }
            }
            else
            {
                string xdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
                if (!string.IsNullOrWhiteSpace(xdg))
                {
                    return Path.Combine(xdg.Trim(), "unity-asset-search", "endpoints.v1.json");
                }
                string home = Environment.GetFolderPath(Environment.SpecialFolder.UserProfile);
                if (!string.IsNullOrEmpty(home))
                {
                    return Path.Combine(home, ".cache", "unity-asset-search", "endpoints.v1.json");
                }
            }

            return null;
        }

        public static string ResolveDaemonExecutable()
        {
            string configured = SearchSettings.DaemonBinaryPath;
            if (!string.IsNullOrEmpty(configured) && File.Exists(configured))
            {
                return configured;
            }

            string exeName = IsWindows
                ? "unity-asset-search-daemon.exe"
                : "unity-asset-search-daemon";

            string envBin = Environment.GetEnvironmentVariable("UNITY_SEARCH_DAEMON_BIN");
            if (!string.IsNullOrWhiteSpace(envBin) && File.Exists(envBin.Trim()))
            {
                return envBin.Trim();
            }

            string pathEnv = Environment.GetEnvironmentVariable("PATH") ?? string.Empty;
            foreach (string dir in pathEnv.Split(Path.PathSeparator))
            {
                if (string.IsNullOrWhiteSpace(dir))
                {
                    continue;
                }
                string candidate = Path.Combine(dir.Trim(), exeName);
                if (File.Exists(candidate))
                {
                    return candidate;
                }
            }

            return exeName;
        }

        public static void StartDaemon(out string message)
        {
            string exe = ResolveDaemonExecutable();
            string projectRoot = ProjectRoot;
            var args = new StringBuilder();
            args.Append("--project-root ").Append(QuoteArg(projectRoot));
            args.Append(" --listen 127.0.0.1:0 --watch");

            string customIndexDir = SearchSettings.CustomIndexDir;
            if (!string.IsNullOrEmpty(customIndexDir))
            {
                args.Append(" --index-dir ").Append(QuoteArg(customIndexDir));
            }
            if (SearchSettings.SearchEverything)
            {
                args.Append(" --search-everything");
            }

            var psi = new ProcessStartInfo
            {
                FileName = exe,
                Arguments = args.ToString(),
                WorkingDirectory = projectRoot,
                UseShellExecute = false,
                CreateNoWindow = true,
                RedirectStandardInput = false,
                RedirectStandardOutput = false,
                RedirectStandardError = false,
            };

            try
            {
                Process.Start(psi);
                message = "Started unity-asset-search-daemon (watching project)...";
            }
            catch (Exception ex)
            {
                message = $"Failed to start '{exe}': {ex.Message}. Configure its path in Project Settings > Unity Asset Search.";
            }
        }

        private static string QuoteArg(string arg)
        {
            if (string.IsNullOrEmpty(arg))
            {
                return "\"\"";
            }
            return "\"" + arg.Replace("\"", "\\\"") + "\"";
        }

        public static Task<StatusResponse> GetStatusAsync(CancellationToken ct = default)
        {
            return SendJsonAsync<StatusResponse>(HttpMethod.Get, "/v1/status", ct);
        }

        public static Task<SearchResponse> SearchAsync(string query, int limit, CancellationToken ct = default)
        {
            string route = $"/v1/search?q={Uri.EscapeDataString(query ?? string.Empty)}&limit={Math.Max(1, Math.Min(limit, 200))}";
            return SendJsonAsync<SearchResponse>(HttpMethod.Get, route, ct);
        }

        public static Task<ReferencesResponse> ReferencesAsync(
            string guid,
            long? fileId,
            string direction,
            int limit,
            string cursor = null,
            CancellationToken ct = default)
        {
            var sb = new StringBuilder();
            sb.Append("/v1/references?guid=").Append(Uri.EscapeDataString(guid ?? string.Empty));
            sb.Append("&limit=").Append(Math.Max(1, Math.Min(limit, 500)));
            sb.Append("&direction=").Append(Uri.EscapeDataString(string.IsNullOrEmpty(direction) ? "incoming" : direction));
            if (fileId.HasValue && fileId.Value != 0)
            {
                sb.Append("&file_id=").Append(fileId.Value);
            }
            if (!string.IsNullOrEmpty(cursor))
            {
                sb.Append("&cursor=").Append(Uri.EscapeDataString(cursor));
            }
            return SendJsonAsync<ReferencesResponse>(HttpMethod.Get, sb.ToString(), ct);
        }

        public static Task TriggerReindexAsync(bool full, CancellationToken ct = default)
        {
            string route = full ? "/v1/reindex?full=true&wait=false" : "/v1/reindex?wait=false";
            return SendRawAsync(HttpMethod.Post, route, ct);
        }

        public static Task ShutdownAsync(CancellationToken ct = default)
        {
            return SendRawAsync(HttpMethod.Post, "/v1/shutdown", ct);
        }

        private static async Task<T> SendJsonAsync<T>(HttpMethod method, string route, CancellationToken ct)
        {
            string body = await SendRawAsync(method, route, ct).ConfigureAwait(false);
            var parsed = JsonUtility.FromJson<T>(body);
            if (parsed == null)
            {
                throw new InvalidOperationException($"Daemon returned empty payload for {route}.");
            }
            return parsed;
        }

        private static async Task<string> SendRawAsync(HttpMethod method, string route, CancellationToken ct)
        {
            if (!TryDiscoverEndpoint(out var endpoint, out _, out string discoveryError))
            {
                throw new InvalidOperationException(discoveryError);
            }

            if (!IsLoopbackListenAddr(endpoint.listen_addr))
            {
                throw new InvalidOperationException($"Refusing non-loopback endpoint: {endpoint.listen_addr}");
            }

            string url = $"http://{endpoint.listen_addr}{route}";
            using (var request = new HttpRequestMessage(method, url))
            {
                request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", endpoint.token);
                using (var response = await SharedHttp.SendAsync(request, HttpCompletionOption.ResponseContentRead, ct).ConfigureAwait(false))
                {
                    string body = await response.Content.ReadAsStringAsync().ConfigureAwait(false);
                    if (!response.IsSuccessStatusCode)
                    {
                        string serverMsg = null;
                        try
                        {
                            serverMsg = JsonUtility.FromJson<ErrorResponse>(body)?.error;
                        }
                        catch (Exception)
                        {
                            // Fall through to raw body.
                        }
                        throw new HttpRequestException($"HTTP {(int)response.StatusCode}: {(string.IsNullOrEmpty(serverMsg) ? body : serverMsg)}");
                    }
                    return body;
                }
            }
        }

        private static bool IsLoopbackListenAddr(string listenAddr)
        {
            if (string.IsNullOrWhiteSpace(listenAddr))
            {
                return false;
            }
            if (Uri.TryCreate("http://" + listenAddr, UriKind.Absolute, out Uri uri)
                && IPAddress.TryParse(uri.Host.Trim('[', ']'), out IPAddress ip))
            {
                return IPAddress.IsLoopback(ip);
            }
            return false;
        }
    }
}
