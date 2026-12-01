#!/bin/bash
# Worktrees for changes, each starting with a warm build cache.
# See Documentation/development.md, "Worktrees with a warm cache".
set -euo pipefail

usage() {
  cat <<EOF
usage: scripts/dev.sh root [<ref>]           build or refresh the root at <ref>
       scripts/dev.sh new <name> [<base>]    worktree on new branch <name>
       scripts/dev.sh run <name> -- <cmd...> run <cmd> in that worktree
       scripts/dev.sh drop [--force] <name>  remove a merged, clean worktree
       scripts/dev.sh list

The root is a detached worktree of <ref> (default: the integration
branch) with a built target/. A new worktree copies its files and
target/ (reflink, modification times kept, target/tmp skipped), so its
first build compiles nothing; drop removes it with its scratch.
run also takes "root" as <name>.

run sets RUSTUP_TOOLCHAIN from Cargo.toml's rust-version, the job and
test-thread counts, and TMPDIR under target/tmp; pass --locked and
--offline yourself. It runs <cmd> in a bwrap namespace that shows the
worktree at \$FIPE_DEV_HOME/mnt, the same path for every worktree, so
the first edit of a crate keeps rustc's incremental state. Diagnostics
and panics name files relative to the worktree; absolute paths under
mnt/ (Compiling lines, CARGO_MANIFEST_DIR) mean that worktree. mnt/
stays empty outside run: never edit there.

Environment:
  FIPE_DEV_HOME          root and worktrees (default: fipe-dev beside
                         the main checkout)
  FIPE_DEV_BRANCH        integration branch (default: host)
  FIPE_DEV_JOBS          CARGO_BUILD_JOBS (default: a quarter of nproc)
  FIPE_DEV_TEST_THREADS  RUST_TEST_THREADS (default: FIPE_DEV_JOBS)
  FIPE_DEV_NO_NAMESPACE  set to run in place, without bwrap
EOF
  exit 2
}

die() { echo "dev.sh: $*" >&2; exit 1; }

common=$(git rev-parse --path-format=absolute --git-common-dir)
main=$(dirname "$common")
home=${FIPE_DEV_HOME:-$(dirname "$main")/fipe-dev}
branch=${FIPE_DEV_BRANCH:-host}
root=$home/root
jobs=${FIPE_DEV_JOBS:-$(($(nproc) / 4 > 0 ? $(nproc) / 4 : 1))}
mkdir -p "$home"

dir() {
  [[ $1 =~ ^[A-Za-z0-9._/-]+$ && $1 != *..* ]] || die "bad name: $1"
  [ "$1" = root ] && echo "$root" || echo "$home/wt/${1//\//-}"
}

# The file in a worktree's git admin dir that marks it as made here; it
# holds the branch and the base commit.
mark() { echo "$(git -C "$1" rev-parse --path-format=absolute --git-dir)/fipe-dev"; }

run() {
  local wt=$1; shift
  [ -d "$wt" ] || die "no worktree $wt"
  local toolchain
  toolchain=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' "$wt/Cargo.toml")
  mkdir -p "$wt/target/tmp/os"
  local at=$wt
  if [ -z "${FIPE_DEV_NO_NAMESPACE:-}" ] && command -v bwrap >/dev/null; then
    # Every worktree builds at the same path, so rustc's incremental
    # state, which records that path, carries over from the root.
    at=$home/mnt
    mkdir -p "$at"
    set -- bwrap --dev-bind / / --bind "$wt" "$at" --chdir "$at" "$@"
  else
    echo "dev.sh: running in place at $wt; a crate's first edit rebuilds it without incremental state" >&2
  fi
  (cd "$wt" && RUSTUP_TOOLCHAIN=$toolchain CARGO_BUILD_JOBS=$jobs \
    RUST_TEST_THREADS=${FIPE_DEV_TEST_THREADS:-$jobs} \
    TMPDIR=$at/target/tmp/os "$@")
}

cmd=${1:-}; [ $# -gt 0 ] && shift
case $cmd in
root)
  ref=${1:-$branch}
  exec 9>"$home/root.lock"; flock 9   # no copies while the root changes
  if [ -d "$root" ]; then
    [ -z "$(git -C "$root" status --porcelain)" ] || die "root is dirty: $root"
    git -C "$root" switch -q --detach "$ref"   # rewrites only changed files
  else
    git worktree add -q --detach "$root" "$ref"
  fi
  run "$root" cargo build --workspace --all-targets --locked
  run "$root" cargo test --workspace --no-run --locked
  echo "root at $(git -C "$root" log -1 --format='%h %s')"
  ;;
new)
  [ $# -ge 1 ] || usage
  name=$1
  wt=$(dir "$1")
  base=$(git rev-parse --verify "${2:-$branch}^{commit}")
  [ "$name" != root ] && [ ! -e "$wt" ] || die "$wt exists"
  mkdir -p "$home/wt"
  if [ ! -d "$root/target" ]; then
    echo "dev.sh: no built root ($root): plain worktree, first build is cold"
    git worktree add -q -b "$name" "$wt" "$base"
  elif ! cp --reflink=always "$root/Cargo.toml" "$home/wt/.probe" 2>/dev/null; then
    echo "dev.sh: no reflink support in $home: plain worktree, first build is cold"
    git worktree add -q -b "$name" "$wt" "$base"
  else
    rm -f "$home/wt/.probe"
    exec 9>"$home/root.lock"; flock -s 9
    at=$(git -C "$root" rev-parse HEAD)
    git worktree add -q --no-checkout --detach "$wt" "$at"
    for e in "$root"/* "$root"/.[!.]*; do
      case ${e##*/} in .git | target | tmp | '.[!.]*') ;; *) cp -a --reflink=always "$e" "$wt/" ;; esac
    done
    mkdir "$wt/target"
    for e in "$root"/target/* "$root"/target/.[!.]*; do
      [ -e "$e" ] && [ "${e##*/}" != tmp ] && cp -a --reflink=always "$e" "$wt/target/"
    done
    exec 9>&-
    git -C "$wt" reset -q   # fill the index; the files already match
    if [ "$at" != "$base" ]; then
      echo "dev.sh: root is at ${at:0:8}, base is ${base:0:8}; these differ and rebuild with their dependents:"
      git diff --stat=72 "$at" "$base" | tail -n 20
    fi
    git -C "$wt" switch -q -c "$name" "$base"   # rewrites only differing files
  fi
  echo "$name $base" >"$(mark "$wt")"
  echo "$wt"
  ;;
run)
  [ $# -ge 3 ] && [ "$2" = -- ] || usage
  wt=$(dir "$1")
  shift 2
  run "$wt" "$@"
  ;;
drop)
  force=; [ "${1:-}" = --force ] && { force=1; shift; }
  [ $# -eq 1 ] || usage
  wt=$(dir "$1")
  [ -d "$wt" ] && [ -f "$(mark "$wt")" ] || die "not a worktree made by dev.sh: $wt"
  read -r name _ <"$(mark "$wt")"
  if [ -z "$force" ]; then
    [ -z "$(git -C "$wt" status --porcelain)" ] || die "$wt is dirty (--force drops it)"
    git merge-base --is-ancestor "$name" "$branch" ||
      die "$name is not merged into $branch (--force drops it)"
  fi
  git worktree remove --force "$wt"   # with its target/, scratch included
  git branch -q "$([ -n "$force" ] && echo -D || echo -d)" "$name"
  ;;
list)
  for wt in "$root" "$home"/wt/*; do
    [ -d "$wt" ] || continue
    if [ "$wt" = "$root" ]; then n=root b=$(git -C "$wt" rev-parse HEAD)
    else [ -f "$(mark "$wt")" ] || continue; read -r n b <"$(mark "$wt")"; fi
    printf '%-40s %s %s\n' "$n" "${b:0:8}" "$(du -sh "$wt" | cut -f1)"
  done
  ;;
*) usage ;;
esac
