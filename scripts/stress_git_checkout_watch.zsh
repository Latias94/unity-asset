#!/usr/bin/env zsh
set -euo pipefail

# Stress test for watcher-driven incremental indexing under VCS operations.
#
# This simulates the most common "daily change" in large projects: switching branches/commits,
# which can touch thousands of files and trigger watcher event storms.
#
# Usage:
#   scripts/stress_git_checkout_watch.zsh repo-ref/BoatAttack
#
# Environment overrides:
#   PORT=19784 TOKEN=testtoken DEBOUNCE_MS=200 ITER=10 REF_A=HEAD REF_B=HEAD~1

set +x 2>/dev/null || true
unsetopt xtrace 2>/dev/null || true

project_root="${1:-repo-ref/BoatAttack}"
port="${PORT:-19784}"
base_url="http://127.0.0.1:${port}"
token="${TOKEN:-testtoken}"
debounce_ms="${DEBOUNCE_MS:-200}"
iter="${ITER:-10}"
ref_a="${REF_A:-HEAD}"
ref_b="${REF_B:-HEAD~1}"

index_dir="$(mktemp -d -t unity-asset-search-index.XXXXXX)"
trap "rm -rf ${index_dir} 2>/dev/null || true" EXIT
metrics_dir="${index_dir}/metrics"
mkdir -p "${metrics_dir}"

if [[ ! -d "${project_root}/.git" ]]; then
  echo "expected a git repo at ${project_root} (missing .git)" >&2
  exit 1
fi

echo "Verifying git working tree is clean..."
(
  cd "${project_root}"
  if [[ -n "$(git status --porcelain=v1)" ]]; then
    echo "git working tree is dirty; please commit/stash first" >&2
    git status --porcelain=v1 >&2
    exit 1
  fi
)

echo "Resolving refs..."
(
  cd "${project_root}"
  if ! git rev-parse --verify -q "${ref_a}" >/dev/null; then
    echo "invalid REF_A=${ref_a}" >&2
    exit 1
  fi
  if ! git rev-parse --verify -q "${ref_b}" >/dev/null; then
    echo "invalid REF_B=${ref_b}" >&2
    exit 1
  fi
)

echo "Building release binaries..."
target_dir="$(cargo metadata --manifest-path tools/search/Cargo.toml --no-deps --format-version 1 | python3 -c 'import json, sys; print(json.load(sys.stdin)["target_directory"])')"
cargo build --manifest-path tools/search/Cargo.toml -q -p unity-asset-search-daemon -p unity-asset-search-cli --release

echo "Starting daemon..."
"$target_dir/release/unity-asset-search-daemon" \
  --project-root "${project_root}" \
  --index-dir "${index_dir}" \
  --listen "127.0.0.1:${port}" \
  --token "${token}" \
  --no-auto-reindex \
  --watch \
  --watch-debounce-ms "${debounce_ms}" \
  2>"${index_dir}/daemon.log" &
pid=$!
trap "kill ${pid} 2>/dev/null || true; rm -rf ${index_dir} 2>/dev/null || true" EXIT

echo "Waiting for daemon to become ready..."
for i in {1..200}; do
  if "$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" health >/dev/null 2>&1; then
    break
  fi
  sleep 0.05
done

wait_idle() {
  local label="$1"
  for i in {1..80}; do
    local json
    json="$("$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status)"
    local ok
    ok="$(echo "${json}" | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get(\"indexing\") is False))')"
    if [[ "${ok}" == "1" ]]; then
      echo "${json}" > "${metrics_dir}/${label}.status.json"
      return 0
    fi
    sleep 0.5
  done

  echo "timeout waiting for idle after ${label}" >&2
  "$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status >&2 || true
  if [[ -f "${index_dir}/daemon.log" ]]; then
    echo "daemon log (tail):" >&2
    tail -120 "${index_dir}/daemon.log" >&2 || true
  fi
  return 1
}

extract_ms() {
  local status_json_path="$1"
  local key="$2"
  python3 - "$status_json_path" "$key" <<'PY'
import json,sys
path=sys.argv[1]
key=sys.argv[2]
with open(path,"r",encoding="utf-8") as f:
    st=json.load(f)
v=st.get(key)
print("" if v is None else int(v))
PY
}

baseline_for_ref() {
  local ref="$1"
  echo "Checkout ${ref}..."
  (
    cd "${project_root}"
    git checkout -q "${ref}"
  )

  echo "Full reindex for baseline (${ref})..."
  "$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" --token "${token}" reindex --full >/dev/null
  wait_idle "baseline-${ref//\//_}"

  "$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status \
    | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get("indexed_docs") or 0))'
}

echo "Computing baselines (this may take a while on large projects)..."
baseline_a="$(baseline_for_ref "${ref_a}")"
baseline_b="$(baseline_for_ref "${ref_b}")"
echo "baseline_a(${ref_a})=${baseline_a}"
echo "baseline_b(${ref_b})=${baseline_b}"

fallback_count_before="$("$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get(\"fallback_count\") or 0))')"

echo "Switching between refs for ${iter} iterations (watcher-driven incremental)..."
durations_path="${metrics_dir}/durations_ms.txt"
scan_ms_path="${metrics_dir}/scan_ms.txt"
: > "${durations_path}"
: > "${scan_ms_path}"
for i in $(seq 1 "${iter}"); do
  echo "iter ${i}/${iter}: checkout ${ref_a}"
  (
    cd "${project_root}"
    git checkout -q "${ref_a}"
  )
  wait_idle "checkout-${i}-A"
  echo "$(extract_ms "${metrics_dir}/checkout-${i}-A.status.json" "last_index_duration_ms")" >> "${durations_path}"
  echo "$(extract_ms "${metrics_dir}/checkout-${i}-A.status.json" "last_scan_ms")" >> "${scan_ms_path}"
  cur_a="$("$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get(\"indexed_docs\") or 0))')"
  if [[ "${cur_a}" -ne "${baseline_a}" ]]; then
    echo "indexed_docs mismatch after checkout ${ref_a}: got ${cur_a}, expected ${baseline_a}" >&2
    exit 1
  fi

  echo "iter ${i}/${iter}: checkout ${ref_b}"
  (
    cd "${project_root}"
    git checkout -q "${ref_b}"
  )
  wait_idle "checkout-${i}-B"
  echo "$(extract_ms "${metrics_dir}/checkout-${i}-B.status.json" "last_index_duration_ms")" >> "${durations_path}"
  echo "$(extract_ms "${metrics_dir}/checkout-${i}-B.status.json" "last_scan_ms")" >> "${scan_ms_path}"
  cur_b="$("$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get(\"indexed_docs\") or 0))')"
  if [[ "${cur_b}" -ne "${baseline_b}" ]]; then
    echo "indexed_docs mismatch after checkout ${ref_b}: got ${cur_b}, expected ${baseline_b}" >&2
    exit 1
  fi
done

fallback_count_after="$("$target_dir/release/unity-asset-search-cli" --base-url "${base_url}" status | python3 -c 'import json,sys; st=json.load(sys.stdin); print(int(st.get(\"fallback_count\") or 0))')"
fallback_count_delta="$(( fallback_count_after - fallback_count_before ))"

echo "Summary (checkout indexing latency):"
python3 - <<PY
import json,statistics
from pathlib import Path

def read_ints(path: str) -> list[int]:
    out=[]
    for line in Path(path).read_text().splitlines():
        line=line.strip()
        if not line:
            continue
        try:
            out.append(int(line))
        except ValueError:
            pass
    return out

def percentile(xs: list[int], p: float) -> int:
    if not xs:
        return 0
    xs=sorted(xs)
    k=int(round((len(xs)-1)*p))
    k=max(0,min(len(xs)-1,k))
    return xs[k]

dur=read_ints("${durations_path}")
scan=read_ints("${scan_ms_path}")

summary={
  "ops": len(dur),
  "index_ms": {
    "p50": percentile(dur, 0.50),
    "p95": percentile(dur, 0.95),
    "max": max(dur) if dur else 0,
  },
  "scan_ms": {
    "p50": percentile(scan, 0.50),
    "p95": percentile(scan, 0.95),
    "max": max(scan) if scan else 0,
  },
  "fallback_full_scan_threshold_hits": int("${fallback_count_delta}"),
}
print(json.dumps(summary, ensure_ascii=False, indent=2))
PY

echo "Restoring ${ref_a}..."
(
  cd "${project_root}"
  git checkout -q "${ref_a}"
)

echo "Done."
