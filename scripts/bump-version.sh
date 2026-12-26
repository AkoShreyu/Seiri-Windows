#!/usr/bin/env bash
set -euo pipefail

if [[ $# -ne 1 ]]; then
  echo "Usage: $0 <new-semver>  (e.g. 0.1.0-alpha.1 or 1.0.0)" >&2
  exit 1
fi

NEW_VER="$1"
if [[ ! "$NEW_VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  echo "Error: '$NEW_VER' is not a valid SemVer string." >&2
  exit 1
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CARGO_TOML="$REPO_ROOT/Cargo.toml"

python3 - "$CARGO_TOML" "$NEW_VER" <<'PY'
import re, sys
path, new_ver = sys.argv[1], sys.argv[2]
text = open(path, "r", encoding="utf-8").read()
pattern = r'(\[workspace\.package\][\s\S]*?^version\s*=\s*")([^"]+)(")'
m = re.search(pattern, text, flags=re.MULTILINE)
if not m:
    sys.exit("Error: could not find [workspace.package] version in Cargo.toml")
old_ver = m.group(2)
updated = text[:m.start(2)] + new_ver + text[m.end(2):]
open(path, "w", encoding="utf-8").write(updated)
print(f"Updated workspace version: {old_ver} -> {new_ver}")
PY

echo "Next steps:"
echo "  1. Update CHANGELOG.md and STATUS.md with $NEW_VER"
echo "  2. Run: cargo check --workspace && cargo test --workspace"
echo "  3. Commit: git commit -am 'chore(release): bump version to $NEW_VER'"
echo "  4. Tag (when releasing): git tag -a v$NEW_VER -m 'Release v$NEW_VER'"
