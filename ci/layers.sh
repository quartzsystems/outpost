#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Fails if a crate depends, directly or through others, on one its layer must
# not reach (see "Crates" in docs/ARCHITECTURE.md):
#
#   - rmm and remote never depend on each other
#   - nothing in core/ or security/ depends on db, api or axum
#
# Reads `cargo metadata`; every kind of dependency counts (normal, build, dev).

set -euo pipefail

cd "$(dirname "$0")/.."

# shellcheck disable=SC2016
CHECK='
const meta = JSON.parse(await Bun.stdin.text());
const root = meta.workspace_root.replaceAll("\\", "/") + "/";
const packages = new Map(meta.packages.map((p) => [p.id, p]));
const deps = new Map(meta.resolve.nodes.map((n) => [n.id, n.deps.map((d) => d.pkg)]));

// Shortest path from a crate to one named in `banned`, as names, or null.
function path(from, banned) {
  const queue = [[from]];
  const seen = new Set([from]);
  for (let way = queue.shift(); way !== undefined; way = queue.shift()) {
    for (const next of deps.get(way.at(-1)) ?? []) {
      if (seen.has(next)) continue;
      seen.add(next);
      const longer = [...way, next];
      if (banned.includes(packages.get(next).name)) {
        return longer.map((id) => packages.get(id).name);
      }
      queue.push(longer);
    }
  }
  return null;
}

let failed = 0;
let checked = 0;
for (const id of meta.workspace_members) {
  const { name, manifest_path } = packages.get(id);
  const dir = manifest_path.replaceAll("\\", "/").slice(root.length);
  const banned = [];
  if (dir.startsWith("src/rmm/")) banned.push("remote");
  if (dir.startsWith("src/remote/")) banned.push("rmm");
  if (/^src\/(core|security)\//.test(dir)) banned.push("db", "api", "axum");
  if (banned.length === 0) continue;
  checked += 1;
  const found = path(id, banned);
  if (found !== null) {
    console.error(`layers.sh: ${name} must not depend on ${found.at(-1)}: ${found.join(" -> ")}`);
    failed = 1;
  }
}
if (checked === 0) {
  console.error("layers.sh: found no crates to check");
  failed = 1;
}
if (failed === 0) console.log(`layers ok (${checked} crates)`);
process.exit(failed);
'

cargo metadata --format-version 1 --locked | bun -e "$CHECK"
