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
on: pull_request
permissions:
  contents: read
  id-token: write
jobs:
  sign:
    if: github.event.pull_request.head.repo.full_name == github.repository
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

# put <tree> <file>: add a workflow file from stdin to a fixture tree.
put() { cat > "$tmp/$1/$2"; }

# case_ <want 0|1> <name> <tree> [pattern]: the exit code, and for a rejection that the output has the pattern
# (a fixed string), so a case fails for its own rule and not for a parse error or another rule.
case_() {
  n=$((n + 1))
  python3 -IB "$root/scripts/check-craft-ci.py" "$tmp/$3" > "$tmp/out" 2>&1; got=$?
  if [ "$got" != "$1" ]; then
    echo "craft-ci FAIL: $2 (want $1, got $got)"; sed 's/^/  /' "$tmp/out"; failed=1
  elif [ -n "${4:-}" ] && ! grep -qF -- "$4" "$tmp/out"; then
    echo "craft-ci FAIL: $2 (output lacks: $4)"; sed 's/^/  /' "$tmp/out"; failed=1
  fi
}

good | tree good
case_ 0 "the allowed layout" good

with_if "$PUBLISH_IF || github.event_name == 'workflow_dispatch'" | tree dispatch
case_ 1 "publish also allowed on workflow_dispatch" dispatch "if must be exactly"
with_if "github.ref == 'refs/heads/main'" | tree anyevent
case_ 1 "publish gated on the ref alone (a schedule or dispatch from main passes)" anyevent "if must be exactly"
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
# build_perm <tree> <permission line>: good, with the build job's permissions gaining one line (only that job changes).
build_perm() {
  good | sed '/^  build:/,/^  publish:/ s/^      contents: read$/      contents: read\n      '"$2"'/' | tree "$1"
}
build_perm idtoken "id-token: write"
case_ 1 "id-token: write on a job running on agentos" idtoken "must not run on agentos"
build_perm pkgs "packages: write"
case_ 1 "packages: write on a job running on agentos" pkgs "must not run on agentos"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    permissions: write-all/;/^  build:/,/^  publish:/ { /^      contents: read$/d }' | tree writeall
case_ 1 "permissions: write-all on a job running on agentos" writeall "must not run on agentos"
good | sed 's/^name: craft-image/name: craft-image\npermissions:\n  id-token: write/' | awk '/^  build:/ { b = 1 } /^  publish:/ { b = 0 } !(b && /^    permissions:|^      contents: read/) { print }' | tree inherited
case_ 1 "id-token: write inherited from the workflow by an agentos job" inherited "must not run on agentos"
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

# Publish triggers: each prohibited event or ref is its own fixture, so a guard that loosens to any push is caught.
with_if "github.event_name == 'push'" | tree anypush
case_ 1 "publish on any push, tags and other branches included" anypush "if must be exactly"
with_if "github.event_name == 'push' && startsWith(github.ref, 'refs/tags/')" | tree tagpush
case_ 1 "publish on a tag push" tagpush "if must be exactly"
with_if "github.event_name == 'push' && github.ref == 'refs/heads/dev'" | tree devpush
case_ 1 "publish on a push to a branch other than main" devpush "if must be exactly"
with_if "github.event_name == 'pull_request'" | tree prevent
case_ 1 "publish on pull_request" prevent "if must be exactly"
with_if "$PUBLISH_IF || github.event_name == 'schedule'" | tree sched
case_ 1 "publish also allowed on a schedule" sched "if must be exactly"

# Runner labels are matched case-insensitively.
good | sed "s/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: [self-hosted, AgentOS-Publish]/" | tree mixedpub
case_ 1 "a PR build job naming AgentOS-Publish in mixed case" mixedpub "agentos-publish"
good | sed "s/^    runs-on: \[self-hosted, agentos-publish\]/    runs-on: [self-hosted, AgentOS-Publish]/" | tree mixedpubjob
case_ 1 "publish naming AgentOS-Publish in mixed case" mixedpubjob "runs-on must be exactly"
build_perm mixedshared "id-token: write"
sed -i 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: [self-hosted, AgentOS]/' "$tmp/mixedshared/craft-image.yml"
case_ 1 "id-token: write on a mixed-case AgentOS runner" mixedshared "must not run on agentos"

# A privileged job needs a statically known runner of an approved pool.
good | tree dyn
put dyn dyn.yml <<YML
name: dyn
on: pull_request
jobs:
  x:
    if: $PUBLISH_IF
    runs-on: \${{ inputs.runner }}
    permissions:
      packages: write
    steps:
      - run: echo
YML
case_ 1 "packages: write on a runner the workflow input chooses" dyn "runs-on must be a static label list"
sed -i '/^    permissions:/,/packages: write/d' "$tmp/dyn/dyn.yml"
case_ 1 "a runner the workflow input chooses, without permissions" dyn "runs-on must be a static label list"
good | tree route
put route route.yml <<'YML'
name: route
on: pull_request
permissions:
  contents: read
jobs:
  x:
    runs-on: ${{ (github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository) && fromJSON('["self-hosted","agentos"]') || 'ubuntu-latest' }}
    steps:
      - run: echo
YML
case_ 0 "the fixed fork-routing runs-on on an unprivileged job" route
sed -i 's|^    steps:|    permissions:\n      id-token: write\n    steps:|' "$tmp/route/route.yml"
case_ 1 "id-token: write on the fork-routing runs-on (it can land on agentos)" route "statically known runner"
good | tree bareself
put bareself bare.yml <<'YML'
name: bare
on: pull_request
permissions:
  contents: read
jobs:
  x:
    runs-on: [self-hosted]
    permissions:
      id-token: write
    steps:
      - run: echo
YML
case_ 1 "id-token: write on bare [self-hosted], which also matches the publish runner" bareself "agentos-publish runner pool"
sed -i '/^    permissions:/,/id-token: write/d' "$tmp/bareself/bare.yml"
case_ 1 "an unprivileged job on bare [self-hosted]" bareself "agentos-publish runner pool"
good | tree linuxself
put linuxself l.yml <<'YML'
name: l
on: pull_request
jobs:
  x:
    runs-on: [self-hosted, linux, x64]
    steps:
      - run: echo
YML
case_ 1 "a [self-hosted, linux, x64] job, which also matches the publish runner" linuxself "agentos-publish runner pool"
good | tree otherpool
put otherpool o.yml <<'YML'
name: o
on: pull_request
jobs:
  x:
    runs-on: [self-hosted, gpu]
    permissions:
      id-token: write
    steps:
      - run: echo
YML
case_ 1 "id-token: write on an unknown self-hosted pool" otherpool "must not run on agentos"

# A privileged caller of a reusable workflow: the callee runs with the caller's authority.
good | tree call
put call caller.yml <<'YML'
name: caller
on: pull_request
jobs:
  c:
    permissions:
      id-token: write
    uses: ./.github/workflows/callee.yml
YML
put call callee.yml <<'YML'
name: callee
on: workflow_call
jobs:
  x:
    runs-on: [self-hosted, agentos]
    steps:
      - run: echo
YML
case_ 1 "a privileged caller of a reusable workflow that runs on agentos" call "must not run on agentos"
sed -i 's/\[self-hosted, agentos\]/ubuntu-latest/;s/^on: workflow_call/on: workflow_call\npermissions:\n  contents: read/' "$tmp/call/callee.yml"
sed -i 's/id-token: write/contents: read/' "$tmp/call/caller.yml"
case_ 0 "a read-only caller of a reusable workflow on a hosted runner" call
sed -i 's/contents: read/id-token: write/' "$tmp/call/caller.yml"
sed -i 's|uses: ./.github/workflows/callee.yml|uses: example/other/.github/workflows/callee.yml@main|' "$tmp/call/caller.yml"
case_ 1 "a privileged call of a workflow the checker cannot resolve" call "reusable workflow call must name a local workflow"
sed -i 's|uses: .*|uses: ./.github/workflows/absent.yml|' "$tmp/call/caller.yml"
case_ 1 "a privileged call of a missing local workflow" call "reusable workflow call must name a local workflow"

# The production workflow has the protected publisher, and no other job there holds signing or package authority.
good | sed '/^  publish:/,$d' | tree nopublish
case_ 1 "craft-image.yml with jobs and no publish job" nopublish "needs the protected publish job"
good | sed 's/^  publish:/  release:/' | tree renamed
case_ 1 "craft-image.yml whose privileged job is not named publish" renamed "needs the protected publish job"
good | tree extrapriv
cat >> "$tmp/extrapriv/craft-image.yml" <<'YML'
  release:
    runs-on: ubuntu-latest
    permissions:
      id-token: write
    steps:
      - run: echo
YML
case_ 1 "a second privileged job in craft-image.yml" extrapriv "only the publish job of craft-image.yml may write"

# Registry writes only from the main-push publisher.
good | tree hostedpkg
put hostedpkg h.yml <<'YML'
name: h
on: pull_request
jobs:
  x:
    runs-on: ubuntu-latest
    permissions:
      packages: write
    steps:
      - run: echo
YML
case_ 1 "packages: write on a hosted job that runs on a pull request" hostedpkg "can write packages needs the if"
sed -i 's|^on: pull_request|on:\n  push:\n    branches: [main]|' "$tmp/hostedpkg/h.yml"
sed -i "s|^    runs-on: ubuntu-latest|    if: $(printf '%s' "$PUBLISH_IF" | sed 's/&/\\\&/g')\n    runs-on: ubuntu-latest|" "$tmp/hostedpkg/h.yml"
case_ 0 "packages: write on a hosted job gated to a push to main" hostedpkg
good | tree hostedwa
put hostedwa w.yml <<'YML'
name: w
on: pull_request
permissions: write-all
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "write-all on a hosted job that runs on a pull request" hostedwa "can write packages needs the if"

# Every concurrency block queues and never cancels, in every file and at both levels.
good | tree otherconc
put otherconc c.yml <<'YML'
name: c
on: push
permissions:
  contents: read
concurrency:
  group: some-group
  cancel-in-progress: false
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a non-Craft concurrency group without queue: max" otherconc "needs queue: max"
sed -i 's/cancel-in-progress: false/cancel-in-progress: false\n  queue: max/' "$tmp/otherconc/c.yml"
case_ 0 "a non-Craft concurrency group with queue: max" otherconc
sed -i 's/cancel-in-progress: false/cancel-in-progress: true/' "$tmp/otherconc/c.yml"
case_ 1 "a non-Craft concurrency group that cancels" otherconc "cancel-in-progress must be false"
good | tree otherstr
put otherstr s.yml <<'YML'
name: s
on: push
permissions:
  contents: read
concurrency: some-group
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a concurrency group given as a bare name" otherstr "needs queue: max"
good | tree jobconc
put jobconc j.yml <<'YML'
name: j
on: push
permissions:
  contents: read
jobs:
  x:
    runs-on: ubuntu-latest
    concurrency:
      group: some-group
      cancel-in-progress: false
    steps:
      - run: echo
YML
case_ 1 "a job-level concurrency block without queue: max" jobconc "j.yml:x: a concurrency block needs queue: max"
sed -i 's/cancel-in-progress: false/cancel-in-progress: true\n      queue: max/' "$tmp/jobconc/j.yml"
case_ 1 "a job-level concurrency block that cancels" jobconc "j.yml:x: cancel-in-progress must be false"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    concurrency:\n      group: katwork-craft-build\n      cancel-in-progress: true\n      queue: max\n    permissions:/' | tree imgjobcancel
case_ 1 "a Craft build job-level block that cancels" imgjobcancel "craft-image.yml:build: cancel-in-progress must be false"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    concurrency:\n      group: katwork-craft-build\n      cancel-in-progress: false\n    permissions:/' | tree imgjobnoq
case_ 1 "a Craft build job-level block without queue: max" imgjobnoq "craft-image.yml:build: a concurrency block needs queue: max"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    concurrency:\n      group: katwork-craft-build\n      cancel-in-progress: false\n      queue: max\n    permissions:/' | tree imgjobok
case_ 1 "a Craft build job-level block in the shared group (the workflow already holds it)" imgjobok "already holds"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    concurrency:\n      group: build-only\n      cancel-in-progress: false\n      queue: max\n    permissions:/' | tree imgjobother
case_ 0 "a Craft build job-level block in a group of its own besides the workflow's shared one" imgjobother

# The Craft build and the publisher share one group, at the levels the plan names.
good | sed 's/group: katwork-craft-build/group: katwork-craft-publish/' | tree otherroup
case_ 1 "craft-image.yml in a Craft group of another name" otherroup "must be exactly katwork-craft-build"
good | sed 's/group: katwork-craft-build/group: craft-image-${{ github.ref }}/' | tree nonkw
case_ 1 "craft-image.yml in a group that is not the shared Craft group" nonkw "needs a concurrency block with group"
good | sed '/^  publish:/,$ s/^    permissions:$/    concurrency:\n      group: katwork-craft-publish\n      cancel-in-progress: false\n      queue: max\n    permissions:/' | tree pubsep
case_ 1 "the publisher in its own job-level group, apart from the build" pubsep "must be exactly katwork-craft-build"
good | tree ci
put ci ci.yml <<'YML'
name: ci
on: pull_request
permissions:
  contents: read
jobs:
  craft-sandbox:
    runs-on: ubuntu-latest
    concurrency:
      group: katwork-craft-build
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
case_ 0 "a CI craft job in the shared group at job level" ci
sed -i 's/group: katwork-craft-build/group: katwork-craft-ci/' "$tmp/ci/ci.yml"
case_ 1 "a CI craft job in another Craft group" ci "must be exactly katwork-craft-build"
sed -i '/^    concurrency:/,/queue: max/d' "$tmp/ci/ci.yml"
case_ 1 "a CI craft job with no concurrency block" ci "needs a job concurrency block"

# A bare label is a self-hosted selector too: a runner is picked by any of its labels.
build_perm barelabel "id-token: write"
sed -i 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: agentos/' "$tmp/barelabel/craft-image.yml"
case_ 1 "id-token: write on the bare label agentos" barelabel "must not run on agentos"
good | sed 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: [agentos-publish]/' | tree barepub
case_ 1 "a PR build job selecting the publish pool by its bare label" barepub "agentos-publish runner pool"
build_perm baregpu "id-token: write"
sed -i 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: gpu/' "$tmp/baregpu/craft-image.yml"
case_ 1 "id-token: write on an unknown bare runner label" baregpu "must not run on agentos"

# A job with no permissions anywhere gets the repository default token, which can be write-all.
good | tree noperms
put noperms n.yml <<'YML'
name: n
on: pull_request
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a workflow and job that set no permissions" noperms "sets no permissions"

# A concurrency group built from an expression cannot be proven to be the shared group.
good | sed "s/group: katwork-craft-build/group: \"\${{ 'katwork-craft-build' }}x\"/" | tree exprgroup
case_ 1 "a concurrency group built from an expression" exprgroup "group must be a literal"

# The publisher is a plain job: a reusable call would skip its runner and trigger checks.
good | sed '/^  publish:/,$d' | tree pubcall
cat >> "$tmp/pubcall/craft-image.yml" <<'YML'
  publish:
    permissions:
      id-token: write
    uses: ./.github/workflows/sign.yml
YML
put pubcall sign.yml <<'YML'
name: sign
on: workflow_call
permissions:
  contents: read
jobs:
  s:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a publish job that is a reusable call" pubcall "publish job must be a plain job"

# GitHub runs .yaml workflow files too.
good | sed '/^  publish:/,$d' | tree yamlext
mv "$tmp/yamlext/craft-image.yml" "$tmp/yamlext/craft-image.yaml"
case_ 1 "craft-image.yaml with jobs and no publish job" yamlext "craft-image.yaml is reserved"

# A label is hosted only when the whole label is a hosted image name.
build_perm halfhosted "id-token: write"
sed -i 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: ubuntu-agentos/' "$tmp/halfhosted/craft-image.yml"
case_ 1 "id-token: write on a label that only starts like a hosted image" halfhosted "must not run on agentos"

# Signing and registry writes do not combine outside the publisher.
good | tree hostedboth
put hostedboth b.yml <<YML
name: b
on: push
permissions:
  contents: read
jobs:
  x:
    if: $PUBLISH_IF
    runs-on: ubuntu-latest
    permissions:
      packages: write
      id-token: write
    steps:
      - run: echo
YML
case_ 1 "a hosted job holding both packages: write and id-token: write" hostedboth "both packages and id-token"

# Values the checker cannot classify are violations, not silent passes.
good | sed 's/runs-on: \[self-hosted, Linux, X64, agentos\]/runs-on: [self-hosted, agentos-publ\xc4\xb1sh]/' | tree lookalike
case_ 1 "a runner label with a non-ASCII lookalike letter" lookalike "static label list"
tree emptyjobs <<'YML'
name: craft-image
on: push
jobs: []
YML
case_ 1 "craft-image.yml whose jobs is a list" emptyjobs "jobs is not a mapping"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    permissions: [read]\n    x-old:/' | sed '/^    x-old:/,/^      contents: read/d' | tree permlist
case_ 1 "a job whose permissions is a list" permlist "permissions must be"

# A privileged call cycle ends in a violation, not a crash.
good | tree cycle
put cycle loop.yml <<'YML'
name: loop
on: workflow_call
permissions:
  id-token: write
jobs:
  again:
    uses: ./.github/workflows/loop.yml
YML
case_ 1 "a privileged reusable workflow that calls itself" cycle "call chain loops back"

# Permission names and values are compared without case.
build_perm mixedperm "ID-Token: WRITE"
case_ 1 "ID-Token: WRITE on a job running on agentos" mixedperm "must not run on agentos"
good | sed '/^  build:/,/^  publish:/ s/^    permissions:$/    permissions: Write-All/;/^  build:/,/^  publish:/ { /^      contents: read$/d }' | tree mixedwa
case_ 1 "permissions: Write-All on a job running on agentos" mixedwa "must not run on agentos"

# Registry writes need an exact main-only push trigger: the ref comparison in the if is case-insensitive.
# pkgtree <name> <on: block>: a hosted job with packages: write behind the exact if, under the given trigger.
pkgtree() {
  good | tree "$1"
  { printf 'name: p\non:\n%s\npermissions:\n  contents: read\njobs:\n  x:\n    if: %s\n' "$2" "$PUBLISH_IF"
    printf '    runs-on: ubuntu-latest\n    permissions:\n      packages: write\n    steps:\n      - run: echo\n'; } > "$tmp/$1/p.yml"
}
pkgtree pkgany "  push:"
case_ 1 "packages: write behind the if, on a push to any branch" pkgany "on.push.branches"
pkgtree pkgglob "  push:
    branches: ['*']"
case_ 1 "packages: write on a push filtered by a glob" pkgglob "on.push.branches"
pkgtree pkgtwo "  push:
    branches: [main, dev]"
case_ 1 "packages: write on a push to main and another branch" pkgtwo "on.push.branches"
pkgtree pkgcase "  push:
    branches: [Main]"
case_ 1 "packages: write on a push to a branch named Main" pkgcase "on.push.branches"
pkgtree pkgtags "  push:
    branches: [main]
    tags: ['*']"
case_ 1 "packages: write on a push filter that also takes tags" pkgtags "on.push.branches"
pkgtree pkgok "  push:
    branches: [main]
  pull_request:"
case_ 0 "packages: write on an exact main push filter" pkgok
good | sed 's/^    branches: \[main\]$/    branches: [main, dev]/' | tree pubtwo
case_ 1 "the publisher on a push to main and another branch" pubtwo "on.push.branches"
good | sed '/^    branches: \[main\]$/d' | tree pubany
case_ 1 "the publisher on a push to any branch" pubany "on.push.branches"
good | tree pkgcall
put pkgcall caller.yml <<YML
name: caller
on:
  push:
    branches: [main]
permissions:
  contents: read
jobs:
  c:
    if: $PUBLISH_IF
    permissions:
      packages: write
    uses: ./.github/workflows/callee.yml
YML
put pkgcall callee.yml <<'YML'
name: callee
on: workflow_call
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "packages: write through a reusable call whose callee has no trigger of its own" pkgcall "on.push.branches"

# OIDC is for the publisher and the hosted fixture signer on its allowed events.
oidctree() {
  good | tree "$1"
  printf 'name: o\non:\n%s\njobs:\n  x:\n    runs-on: ubuntu-latest\n    permissions:\n      id-token: write\n    steps:\n      - run: echo\n' "$2" > "$tmp/$1/$3"
}
oidctree oidcpush "  push:" o.yml
case_ 1 "id-token: write on an unrelated hosted job that runs on any push" oidcpush "id-token authority"
oidctree oidcprt "  pull_request_target:" o.yml
case_ 1 "id-token: write on a hosted job under pull_request_target" oidcprt "id-token authority"
oidctree oidcwr "  workflow_run:
    workflows: [ci]" o.yml
case_ 1 "id-token: write on a hosted job under workflow_run" oidcwr "id-token authority"
good | tree oidcwf
put oidcwf o.yml <<'YML'
name: o
on: pull_request
permissions:
  id-token: write
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "id-token: write granted at workflow level to an unrelated hosted job" oidcwf "id-token authority"
# fixtree <name> <on block> [job] [runs-on] [if]: craft-fixture.yml as given, over the good tree (if "-" omits the if).
fixtree() {
  good | tree "$1"
  printf 'name: f\non:\n%s\npermissions:\n  contents: read\n  id-token: write\njobs:\n  %s:\n' "$2" "${3:-sign}" > "$tmp/$1/craft-fixture.yml"
  [ "${5-x}" = - ] || printf '    if: %s\n' "${5:-github.event.pull_request.head.repo.full_name == github.repository}" >> "$tmp/$1/craft-fixture.yml"
  printf '    runs-on: %s\n    steps:\n      - run: echo\n' "${4:-ubuntu-latest}" >> "$tmp/$1/craft-fixture.yml"
}
fixtree fixok "  pull_request:"
case_ 0 "the fixture signer: job sign on ubuntu-latest, pull_request, same-repository if" fixok
fixtree fixdisp "  workflow_dispatch:"
case_ 1 "the fixture signer on a manual dispatch (any ref)" fixdisp "signer may run only on pull_request"
fixtree fixprdisp "  pull_request:
  workflow_dispatch:"
case_ 1 "the fixture signer on pull_request and workflow_dispatch" fixprdisp "signer may run only on pull_request"
fixtree fixmain "  push:
    branches: [main]"
case_ 1 "the fixture signer on a push to main" fixmain "signer may run only on pull_request"
fixtree fixprt "  pull_request_target:"
case_ 1 "the fixture signer under pull_request_target" fixprt "signer may run only on pull_request"
fixtree fixwr "  workflow_run:
    workflows: [ci]"
case_ 1 "the fixture signer under workflow_run" fixwr "signer may run only on pull_request"
fixtree fixpush "  push:"
case_ 1 "the fixture signer on a push to any branch" fixpush "signer may run only on pull_request"
fixtree fixjob "  pull_request:" release
case_ 1 "id-token: write on a job of craft-fixture.yml that is not named sign" fixjob "signer must be the job sign"
fixtree fixrunner "  pull_request:" sign ubuntu-22.04
case_ 1 "the fixture signer on ubuntu-22.04" fixrunner "signer must be the job sign"
fixtree fixnoif "  pull_request:" sign ubuntu-latest -
case_ 1 "the fixture signer without the same-repository if" fixnoif "signer must be the job sign"
fixtree fixbadif "  pull_request:" sign ubuntu-latest "github.event_name == 'pull_request'"
case_ 1 "the fixture signer with another if" fixbadif "signer must be the job sign"
fixtree fixtwo "  pull_request:"
cat >> "$tmp/fixtwo/craft-fixture.yml" <<'YML'
  other:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a second job in craft-fixture.yml inheriting id-token: write" fixtwo "signer must be the job sign"

# Every reusable-workflow call, privileged or not, names a local workflow the checker can read.
good | tree rocall
put rocall r.yml <<'YML'
name: r
on: pull_request
permissions:
  contents: read
jobs:
  c:
    uses: example/other/.github/workflows/x.yml@main
YML
case_ 1 "a read-only call of a remote reusable workflow" rocall "reusable workflow call must name a local workflow"
sed -i 's|uses: .*|uses: ./.github/workflows/absent.yml|' "$tmp/rocall/r.yml"
case_ 1 "a read-only call of a missing local workflow" rocall "reusable workflow call must name a local workflow"
put rocall callee.yml <<'YML'
name: callee
on: workflow_call
permissions:
  contents: read
jobs:
  x:
    runs-on: [self-hosted, linux, x64]
    steps:
      - run: echo
YML
sed -i 's|uses: .*|uses: ./.github/workflows/callee.yml|' "$tmp/rocall/r.yml"
case_ 1 "a read-only call whose callee selects the publish pool" rocall "agentos-publish runner pool"

# The publisher's path is craft-image.yml alone.
good | tree yamlalone
mv "$tmp/yamlalone/craft-image.yml" "$tmp/yamlalone/craft-image.yaml"
case_ 1 "craft-image.yaml alone" yamlalone "craft-image.yaml is reserved"
good | tree yamlboth
cp "$tmp/yamlboth/craft-image.yml" "$tmp/yamlboth/craft-image.yaml"
case_ 1 "craft-image.yaml beside craft-image.yml" yamlboth "craft-image.yaml is reserved"

# A job must not request the group its workflow already holds.
good | tree cipar
put cipar ci.yml <<'YML'
name: ci
on: pull_request
permissions:
  contents: read
concurrency:
  group: katwork-craft-build
  cancel-in-progress: false
  queue: max
jobs:
  craft-sandbox:
    runs-on: ubuntu-latest
    concurrency:
      group: katwork-craft-build
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
case_ 1 "a CI craft job requesting the group its workflow holds" cipar "already holds"

# A bare on and a quoted "on" are one key to GitHub.
good | tree dupon
sed -i 's/^on:$/"on":/' "$tmp/dupon/craft-image.yml"
printf 'on: push\n' >> "$tmp/dupon/craft-image.yml"
case_ 1 "a workflow with both on: and \"on\":" dupon "duplicate key"

# Concurrency group names are case-insensitive, also across a reusable call.
good | tree heldcase
put heldcase h.yml <<'YML'
name: h
on: push
permissions:
  contents: read
concurrency:
  group: foo
  cancel-in-progress: false
  queue: max
jobs:
  x:
    runs-on: ubuntu-latest
    concurrency:
      group: FOO
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
case_ 1 "a job requesting its workflow's group in another letter case" heldcase "already holds"
good | tree heldcall
put heldcall caller.yml <<'YML'
name: caller
on: push
permissions:
  contents: read
jobs:
  c:
    concurrency:
      group: foo
      cancel-in-progress: false
      queue: max
    uses: ./.github/workflows/callee.yml
YML
put heldcall callee.yml <<'YML'
name: callee
on: workflow_call
permissions:
  contents: read
concurrency:
  group: foo
  cancel-in-progress: false
  queue: max
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a caller job holding the group its callee's workflow requests" heldcall "already holds"
good | sed 's/^on:$/on:\n  workflow_call:/' | tree callable
case_ 1 "craft-image.yml that other workflows can call" callable "must not be callable"

good | tree heldA
put heldA r.yml <<'YML'
name: r
on: workflow_call
permissions:
  contents: read
jobs:
  y:
    runs-on: ubuntu-latest
    concurrency:
      group: katwork-craft-build
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
cat >> "$tmp/heldA/craft-image.yml" <<'YML'
  calls:
    permissions:
      contents: read
    uses: ./.github/workflows/r.yml
YML
case_ 1 "a craft-image.yml job calling a workflow whose job requests the group craft-image.yml holds" heldA "already holds"
good | tree heldB
put heldB caller.yml <<'YML'
name: caller
on: push
permissions:
  contents: read
jobs:
  c:
    concurrency:
      group: shared-x
      cancel-in-progress: false
      queue: max
    uses: ./.github/workflows/r.yml
YML
put heldB r.yml <<'YML'
name: r
on: workflow_call
permissions:
  contents: read
jobs:
  y:
    runs-on: ubuntu-latest
    concurrency:
      group: shared-x
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
case_ 1 "a caller job holding a group that a job in its callee requests" heldB "already holds"

# YAML 1.1 booleans (no, off, yes, true) are plain job ids to GitHub: none may hide another job.
good | tree boolids
put boolids b.yml <<'YML'
name: b
on: pull_request
permissions:
  contents: read
jobs:
  no:
    runs-on: [self-hosted, agentos-publish]
    permissions:
      id-token: write
      packages: write
    steps:
      - run: echo
  off:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a job id no that a later job id off would hide" boolids "b.yml:no:"
sed -i 's/^  no:/  yes:/;s/^  off:/  true:/' "$tmp/boolids/b.yml"
case_ 1 "a job id yes that a later job id true would hide" boolids "b.yml:yes:"

good | tree duptrue
put duptrue d.yml <<'YML'
name: d
on: push
permissions:
  contents: read
jobs:
  true:
    runs-on: ubuntu-latest
    steps:
      - run: echo
  "true":
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a bare true job id and a quoted \"true\" job id" duptrue "duplicate key"

# Shapes the checker cannot read are violations.
good | tree shapeconc
put shapeconc s.yml <<'YML'
name: s
on: push
permissions:
  contents: read
concurrency: [a, b]
jobs:
  x:
    runs-on: ubuntu-latest
    steps:
      - run: echo
YML
case_ 1 "a concurrency value that is a list" shapeconc "concurrency is not a mapping"
good | tree shapedoc
printf -- '- a\n- b\n' > "$tmp/shapedoc/d.yml"
case_ 1 "a workflow file that is a list" shapedoc "not a workflow mapping"
good | tree shapejob
put shapejob j.yml <<'YML'
name: j
on: push
permissions:
  contents: read
jobs:
  x: just-a-string
YML
case_ 1 "a job that is not a mapping" shapejob "not a mapping"

# Group names are strings to GitHub whatever their quoting: off, 'off' and "off" are one group.
# scalargroup <name> <workflow group> <job group>
scalargroup() {
  good | tree "$1"
  cat > "$tmp/$1/q.yml" <<YML
name: q
on: push
permissions:
  contents: read
concurrency:
  group: $2
  cancel-in-progress: false
  queue: max
jobs:
  x:
    runs-on: ubuntu-latest
    concurrency:
      group: $3
      cancel-in-progress: false
      queue: max
    steps:
      - run: echo
YML
}
scalargroup scalaroff "off" "'off'"
case_ 1 "workflow group off and job group 'off'" scalaroff "already holds"
scalargroup scalarq "'no'" "no"
case_ 1 "workflow group 'no' and job group no" scalarq "already holds"
scalargroup scalartrue "true" '"true"'
case_ 1 "workflow group true and job group \"true\"" scalartrue "already holds"
scalargroup scalarsex "1:30" "'1:30'"
case_ 1 "workflow group 1:30 and job group '1:30' (YAML 1.1 base 60)" scalarsex "already holds"
scalargroup scalarund "1_000" "'1_000'"
case_ 1 "workflow group 1_000 and job group '1_000'" scalarund "already holds"
scalargroup scalarinf ".inf" "'.inf'"
case_ 1 "workflow group .inf and job group '.inf'" scalarinf "already holds"
scalargroup scalarhex "0x10" "'0x10'"
case_ 1 "workflow group 0x10 and job group '0x10'" scalarhex "already holds"
scalargroup scalardate "2001-01-01" "'2001-01-01'"
case_ 1 "workflow group 2001-01-01 and job group '2001-01-01'" scalardate "already holds"
scalargroup scalardiff "off" "'on'"
case_ 0 "workflow group off and job group 'on' (different groups)" scalardiff

# Reusable-workflow depth is GitHub's: ten levels including the top-level caller.
# chain <name> <levels>: w1 calls w2 calls ... w<levels>, all read-only; only the last has a runner.
chain() {
  good | tree "$1"
  i=1
  while [ "$i" -le "$2" ]; do
    {
      printf 'name: w%s\non: workflow_call\npermissions:\n  contents: read\njobs:\n' "$i"
      if [ "$i" -lt "$2" ]; then printf '  c:\n    uses: ./.github/workflows/w%s.yml\n' "$((i + 1))"
      else printf '  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n'; fi
    } > "$tmp/$1/w$i.yml"
    i=$((i + 1))
  done
}
chain chain7 7
case_ 0 "a read-only chain of 7 reusable workflows" chain7
chain chain10 10
case_ 0 "a read-only chain of 10 workflows (GitHub's limit)" chain10
chain chain11 11
case_ 1 "a read-only chain of 11 workflows" chain11 "more than ten levels"

# A duplicate key is a parse error, so no fixture can pass or fail on a silently dropped key.
good | tree dupkey
sed -i 's/^      id-token: write$/      id-token: write\n      id-token: write/' "$tmp/dupkey/craft-image.yml"
case_ 1 "a workflow with a duplicate key" dupkey "duplicate key"

python3 -IB "$root/scripts/check-craft-ci.py" "$root/.github/workflows" > "$tmp/out" 2>&1; got=$?
n=$((n + 1))
if [ "$got" != 0 ]; then echo "craft-ci FAIL: the repository's workflows (want 0, got $got)"; sed 's/^/  /' "$tmp/out"; failed=1; fi

if [ "$failed" = 0 ]; then echo "craft-ci: ok ($n cases)"; fi
exit "$failed"
