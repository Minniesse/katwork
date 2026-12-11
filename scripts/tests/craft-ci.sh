#!/bin/sh
# Tests scripts/check-craft-ci.py on fixture workflow trees and on the real one.
set -u
root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM
failed=0
n=0

PUBLISH_IF="github.event_name == 'push' && github.ref == 'refs/heads/main'"

# tree <name> <craft-image.yml body>: a fixture workflows directory with a hosted fixture signer and that file.
tree() {
  mkdir -p "$tmp/$1"
  cat > "$tmp/$1/craft-fixture.yml" <<'YML'
name: fixture
on: workflow_dispatch
permissions:
  contents: read
  id-token: write
jobs:
  sign:
    runs-on: ubuntu-latest
    steps:
      - run: echo sign
YML
  cat > "$tmp/$1/craft-image.yml"
}

good() {
  cat <<YML
name: craft-image
on:
  push:
    branches: [main]
  pull_request:
concurrency:
  group: katwork-craft-build
  cancel-in-progress: false
  queue: max
jobs:
  build:
    runs-on: [self-hosted, Linux, X64, agentos]
    permissions:
      contents: read
    steps:
      - run: echo build
  publish:
    if: $PUBLISH_IF
    runs-on: [self-hosted, agentos-publish]
    permissions:
      contents: read
      id-token: write
      packages: write
    steps:
      - run: echo publish
YML
}

# with_if <expr>: good with the publish job's if replaced.
with_if() { good | awk -v e="$1" '/^    if: / { print "    if: " e; next } { print }'; }

# case_ <want 0|1> <name> <tree>
case_() {
  n=$((n + 1))
  python3 -IB "$root/scripts/check-craft-ci.py" "$tmp/$3" > "$tmp/out" 2>&1; got=$?
  if [ "$got" != "$1" ]; then
    echo "craft-ci FAIL: $2 (want $1, got $got)"; sed 's/^/  /' "$tmp/out"; failed=1
  fi
}

good | tree good
case_ 0 "the allowed layout" good

with_if "$PUBLISH_IF || github.event_name == 'workflow_dispatch'" | tree dispatch
case_ 1 "publish also allowed on workflow_dispatch" dispatch
with_if "github.ref == 'refs/heads/main'" | tree anyevent
case_ 1 "publish gated on the ref alone (a schedule or dispatch from main passes)" anyevent
good | sed "/^    if: /d" | tree noif
case_ 1 "publish without an if" noif
good | sed "s/runs-on: \[self-hosted, agentos-publish\]/runs-on: [self-hosted, agentos]/" | tree wrongrunner
case_ 1 "publish on the shared runner label" wrongrunner
good | sed "s/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: [self-hosted, agentos-publish]/" | tree prjob
case_ 1 "a PR build job naming agentos-publish" prjob
good | sed "s/runs-on: \[self-hosted, agentos-publish\]/runs-on: [self-hosted, agentos-publish, agentos]/" | tree extralabel
case_ 1 "publish with an extra agentos label" extralabel
good | sed "s/cancel-in-progress: false/cancel-in-progress: true/" | tree cancel
case_ 1 "cancel-in-progress true" cancel
good | sed "/queue: max/d" | tree noqueue
case_ 1 "the craft concurrency group without queue: max" noqueue
good | sed "s/queue: max/queue: single/" | tree single
case_ 1 "the craft concurrency group with queue: single" single
good | sed "/^concurrency:/,/queue: max/d" | tree noconc
case_ 1 "craft-image.yml without its concurrency block" noconc
good | tree good2
sed -i '/^  build:/,/^  publish:/ s/      contents: read/      contents: read\n      id-token: write/' "$tmp/good2/craft-image.yml"
case_ 1 "id-token: write on a job running on agentos" good2
sed -i 's/id-token: write/packages: write/' "$tmp/good2/craft-image.yml"
case_ 1 "packages: write on a job running on agentos" good2
good | sed 's/^name: craft-image/name: craft-image\npermissions:\n  id-token: write/' | awk '/^  build:/ { b = 1 } /^  publish:/ { b = 0 } !(b && /^    permissions:|^      contents: read/) { print }' | tree inherited
case_ 1 "id-token: write inherited from the workflow by an agentos job" inherited
good | tree other
cat > "$tmp/other/other.yml" <<'YML'
name: other
on: push
jobs:
  x:
    runs-on: [self-hosted, agentos-publish]
    steps:
      - run: echo
YML
case_ 1 "another workflow naming agentos-publish" other
tree empty <<'YML'
name: empty
on: push
jobs: {}
YML
case_ 0 "no publish job yet" empty
mkdir "$tmp/broken"; printf 'jobs: [\n' > "$tmp/broken/craft-image.yml"
case_ 1 "a workflow that does not parse" broken
case_ 1 "a missing directory" absent

python3 -IB "$root/scripts/check-craft-ci.py" "$root/.github/workflows" > "$tmp/out" 2>&1; got=$?
n=$((n + 1))
if [ "$got" != 0 ]; then echo "craft-ci FAIL: the repository's workflows (want 0, got $got)"; sed 's/^/  /' "$tmp/out"; failed=1; fi

if [ "$failed" = 0 ]; then echo "craft-ci: ok ($n cases)"; fi
exit "$failed"
