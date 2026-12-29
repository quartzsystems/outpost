#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Fails if a crate depends, directly or through others, on one its layer must
# not reach (see "Crates" in docs/ARCHITECTURE.md):
#
#   - rmm and remote never depend on each other
#   - http, which both use, depends on neither of them
#   - nothing in core/ or security/ depends on db, http, api or axum
#   - the agent side (agent/, platform/) and the viewer (viewer/) never depend on
#     the server side: db, http, api, rmm, remote, axum or sqlx
#   - remote/session and remote/files, which the agent and the viewer share, depend
#     on nothing of the server side either, nor on the platform or agents
#   - wire and signing depend on nothing in the workspace but release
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

const members = new Set(meta.workspace_members);

// A crate of this workspace, or one from outside it: crates.io has an `http`
// of its own, which is not the one in src/server.
const ours = (...names) => (id) => members.has(id) && names.includes(packages.get(id).name);
const theirs = (...names) => (id) => !members.has(id) && names.includes(packages.get(id).name);

// Shortest path from a crate to one that a rule in `banned` matches, as names,
// or null.
function path(from, banned) {
  const queue = [[from]];
  const seen = new Set([from]);
  for (let way = queue.shift(); way !== undefined; way = queue.shift()) {
    for (const next of deps.get(way.at(-1)) ?? []) {
      if (seen.has(next)) continue;
      seen.add(next);
      const longer = [...way, next];
      if (banned.some((rule) => rule(next))) {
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
  if (dir.startsWith("src/rmm/")) banned.push(ours("remote", "api"));
  if (dir.startsWith("src/remote/")) banned.push(ours("rmm", "api"));
  if (dir.startsWith("src/server/http/")) banned.push(ours("rmm", "remote", "api"));
  if (/^src\/remote\/(session|files)\//.test(dir)) {
    banned.push(ours("db", "http", "remote", "link", "agent"), theirs("axum", "sqlx", "tokio"));
  }
  if (/^src\/(core|security)\//.test(dir)) banned.push(ours("db", "http", "api"), theirs("axum"));
  if (/^src\/(agent|platform|viewer)\//.test(dir)) {
    banned.push(ours("db", "http", "api", "rmm", "remote"), theirs("axum", "sqlx"));
  }
  if (/^src\/(protocol\/wire|security\/signing)\//.test(dir)) {
    banned.push((other) => members.has(other) && packages.get(other).name !== "release");
  }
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
