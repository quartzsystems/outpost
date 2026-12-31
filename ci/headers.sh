#!/usr/bin/env bash
# Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
# licensed under the terms of the MIT license which can be found in the
# root directory of this project.

# Fails if any tracked (or new, non-ignored) source file lacks the license
# header. Usage: ci/headers.sh [FILE...]  (default: every file in the repository)

set -euo pipefail

cd "$(dirname "$0")/.."

L1="Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is"
L2="licensed under the terms of the MIT license which can be found in the"
L3="root directory of this project."

# Sets `style` to the comment style of a path, or to nothing if it is exempt.
style_for() {
  style=""
  case "$1" in
    .sqlx/* | */tests/recorded/* | *.json | *.lock | *.html | *.md | LICENSE) ;;
    *.rs | *.ts | *.tsx | *.js | *.mjs | *.cjs | *.proto) style=slash ;;
    *.css) style=block ;;
    *.sql) style=dash ;;
    *.plist) style=xml ;;
    *.sh | *.ps1 | justfile | *.toml | *.yml | *.yaml | *.service | *.desktop | *.conf) style="hash" ;;
    src/packaging/scripts/*) style="hash" ;;
  esac
}

# Reads "style<TAB>file" lines and checks every file in one process: starting
# several per file takes a minute on Windows.
# shellcheck disable=SC2016
CHECK='
BEGIN {
  FS = "\t"
  l[1] = L1; l[2] = L2; l[3] = L3
  mark["slash"] = "// "; mark["dash"] = "-- "; mark["hash"] = "# "
  for (s in mark) {
    size[s] = 3
    for (i = 1; i <= 3; i++) want[s, i] = mark[s] l[i]
  }
  size["block"] = 5; want["block", 1] = "/*"; want["block", 5] = " */"
  size["xml"] = 5; want["xml", 1] = "<!--"; want["xml", 5] = "-->"
  for (i = 1; i <= 3; i++) {
    want["block", i + 1] = " * " l[i]
    want["xml", i + 1] = "  " l[i]
  }
}
{
  style = $1; file = $2; bad = 0
  more = (getline line < file) > 0
  # A shebang or the XML declaration comes before the header.
  if (more && (line ~ /^#!/ || (style == "xml" && line ~ /^<\?xml/)))
    more = (getline line < file) > 0
  for (i = 1; i <= size[style]; i++) {
    if (!more || line != want[style, i]) { bad = 1; break }
    line = ""
    more = (getline line < file) > 0
  }
  if (bad) print "missing or malformed license header: " file
  else if (more && line != "") print "license header must be followed by a blank line: " file
  close(file)
}
'

list() {
  local file style
  while IFS= read -r file; do
    style_for "$file"
    if [ -n "$style" ] && [ -f "$file" ]; then printf '%s\t%s\n' "$style" "$file"; fi
  done
}

main() {
  local problems
  problems="$(
    if [ "$#" -gt 0 ]; then
      printf '%s\n' "$@"
    else
      git ls-files --cached --others --exclude-standard
    fi | list | awk -v L1="$L1" -v L2="$L2" -v L3="$L3" "$CHECK"
  )"
  if [ -n "$problems" ]; then
    printf '%s\n' "$problems" >&2
    echo "license header check failed" >&2
    exit 1
  fi
  echo "license headers ok"
}

main "$@"
