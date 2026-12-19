#!/usr/bin/env python3
"""Wait for a just-published workspace crate to appear in the sparse index."""

import json
import os
import subprocess
import sys
import time


def wait_for_version(crate, version):
    url = f"https://index.crates.io/un/it/{crate}"
    deadline = time.monotonic() + 180
    while (remaining := deadline - time.monotonic()) > 0:
        try:
            records = subprocess.check_output(
                ["curl", "--fail", "--silent", "--max-time", "5", url],
                timeout=min(5, remaining),
            )
            if any(record["vers"] == version and not record.get("yanked")
                   for record in map(json.loads, records.splitlines())):
                print(f"{crate} {version} is available in the sparse index")
                return
        except (subprocess.SubprocessError, ValueError):
            pass
        time.sleep(max(0, min(5, deadline - time.monotonic())))
    raise SystemExit(f"Timed out waiting for {crate} {version} in the sparse index")


if __name__ == "__main__":
    wait_for_version(sys.argv[1], os.environ["GITHUB_REF_NAME"].removeprefix("v"))
