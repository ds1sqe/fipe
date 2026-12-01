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
branch) with a built target/. With bwrap and reflinks, a child copies
a namespaced root (modification times kept, target/tmp skipped). Otherwise
it starts cold and builds in place. new prints the child path on stdout.
drop lists ignored files outside target/ and commits that would be lost
from the child's reflogs. Removing them requires --force. Use --force to
remove a registered child left by an interrupted new.
run also takes "root" as <name>. Build through dev.sh run and use dev.sh run
to execute binaries built in the namespace.

run sets RUSTUP_TOOLCHAIN from Cargo.toml's rust-version, the job and
test-thread counts, CARGO_TARGET_DIR to the worktree's target/, and
TMPDIR under target/tmp; pass --locked and
--offline yourself. A namespaced build uses bwrap to show the
worktree at \$FIPE_DEV_HOME/mnt, the same path for every worktree, so
the first edit of a crate keeps rustc's incremental state. Diagnostics
and panics name files relative to the worktree; absolute paths under
mnt/ (Compiling lines, CARGO_MANIFEST_DIR) mean that worktree. mnt/
stays empty outside run: never edit there.

Environment:
  FIPE_DEV_HOME          directory outside all checkouts, other than / or
                         \$HOME (default: fipe-dev beside the main checkout)
  FIPE_DEV_BRANCH        integration branch (default: host)
  FIPE_DEV_JOBS          CARGO_BUILD_JOBS (default: a quarter of nproc)
  FIPE_DEV_TEST_THREADS  RUST_TEST_THREADS (default: FIPE_DEV_JOBS)
  FIPE_DEV_NO_NAMESPACE  set to 1 to disable bwrap (new children start cold)
EOF
  exit 2
}

die() { echo "dev.sh: $*" >&2; exit 1; }

# Resolve the repository from the script, including when drop runs from /.
repo_dir=$(dirname "$(realpath "${BASH_SOURCE[0]}")")/..
common=$(git -C "$repo_dir" rev-parse --path-format=absolute --git-common-dir)
main=$(dirname "$common")
home=$(realpath -m "${FIPE_DEV_HOME:-$(dirname "$main")/fipe-dev}")
branch=${FIPE_DEV_BRANCH:-host}
root=$home/root
mnt=$home/mnt
jobs=${FIPE_DEV_JOBS:-$(($(nproc) / 4 > 0 ? $(nproc) / 4 : 1))}
[[ $home != / && $home != "$(realpath -m "$HOME")" ]] || die "unsafe dev home: $home"
ancestor=$home
while [[ ! -d $ancestor ]]; do ancestor=$(dirname "$ancestor"); done
if git -C "$ancestor" rev-parse --git-dir >/dev/null 2>&1; then
  die "dev home must be outside a checkout: $home"
fi
mkdir -p "$home"
cd "$home"   # drop can even remove the caller's current directory
repo() { git --git-dir="$common" "$@"; }

lock_root() {
  [[ ! -L $home/root.lock ]] || die "symlink at lock: $home/root.lock"
  exec 9>>"$home/root.lock"
  flock 9
}

dir() {
  [[ $1 =~ ^[A-Za-z0-9._/-]+$ && $1 != *..* ]] &&
    git check-ref-format --branch "$1" >/dev/null 2>&1 || die "bad name: $1"
  [ "$1" = root ] && echo "$root" || echo "$home/wt/${1//\//-}"
}

# Resolve the marker only for this repository's registered worktree at
# exactly this path. A symlink or a copied .git file does not prove ownership.
mark() {
  local wt=$1 admin
  [[ $(realpath -m "$wt") == "$wt" && -f "$wt/.git" ]] || die "not a worktree: $wt"
  admin=$(git -C "$wt" rev-parse --absolute-git-dir) || return 1
  [[ ${admin%/*} == "$common/worktrees" && $(realpath "$admin") == "$admin" ]] &&
    (cd "$admin" && [[ $(realpath "$(cat gitdir)") == "$wt/.git" ]]) ||
    die "not a registered worktree here: $wt"
  [[ ! -L $admin/fipe-dev ]] || die "symlink at worktree marker: $admin/fipe-dev"
  echo "$admin/fipe-dev"
}

# Publish a complete marker without opening an existing destination for writing.
write_marker() {
  local temp
  temp=$(mktemp -- "$marker.XXXXXX")
  printf '%s\n' "$1" >"$temp"
  mv -fT -- "$temp" "$marker"
}

namespace_available() {
  [[ ${FIPE_DEV_NO_NAMESPACE:-} != 1 ]] && command -v bwrap >/dev/null &&
    bwrap --dev-bind / / true 2>/dev/null
}

prepare_mount() {
  [[ ! -L $mnt ]] || die "symlink at mount point: $mnt"
  mkdir -p "$mnt"
  [[ -r $mnt && -x $mnt ]] || die "mount point must be readable and searchable: $mnt"
  local entry
  entry=$(find "$mnt" -mindepth 1 -maxdepth 1 -print -quit)
  [[ -z $entry ]] || die "mount point must be empty: $mnt"
  chmod a-w "$mnt"
}

run() {
  local wt=$1 at=$2 toolchain
  shift 2
  [[ $(realpath -m "$wt/target/tmp/os") == "$wt/target/tmp/os" ]] ||
    die "symlink in build target: $wt/target/tmp/os"
  toolchain=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' "$wt/Cargo.toml")
  mkdir -p "$wt/target/tmp/os"
  if [[ $at == "$mnt" ]]; then
    prepare_mount
    set -- bwrap --dev-bind / / --bind "$wt" "$at" --chdir "$at" "$@"
  elif [[ $at != "$wt" ]]; then
    die "unknown build path for $wt"
  fi
  (cd "$wt" && CARGO_TARGET_DIR=$at/target RUSTUP_TOOLCHAIN=$toolchain CARGO_BUILD_JOBS=$jobs \
    RUST_TEST_THREADS=${FIPE_DEV_TEST_THREADS:-$jobs} TMPDIR=$at/target/tmp/os "$@")
}

clear_tmp() {
  local scratch=$1/target/tmp
  [[ $(realpath -m "$scratch") == "$scratch" ]] || die "symlink in build target: $scratch"
  if [[ -d $scratch ]]; then
    find -P "$scratch" -type d ! -perm -u=rwx -exec chmod u+rwx -- {} \;
  fi
  rm -rf -- "$scratch"
}

# new installs this marker before the first checkout or copy, while holding
# the lock. Only a branch actually attached by switch -c belongs to this new.
rollback_new() {
  [[ -f $marker && $(mark "$wt") == "$marker" ]] || return 0
  local attached
  attached=$(git -C "$wt" symbolic-ref -q HEAD || :)
  repo worktree remove --force "$wt" || return 1
  if [[ $attached == "refs/heads/$name" && $(repo rev-parse "$attached") == "$base" ]]; then
    repo branch -q -D -- "$name"
  fi
}

cmd=${1:-}; [ $# -gt 0 ] && shift
case $cmd in
root)
  lock_root
  ref=$(repo rev-parse --verify --end-of-options "${1:-refs/heads/$branch}^{commit}")
  prepare_mount
  build_path=$root
  if namespace_available; then build_path=$mnt; fi
  if [[ ! -e $root && ! -L $root ]]; then
    repo worktree add -q --detach "$root" "$ref"
    marker=$(mark "$root")
    write_marker "root $ref pending"
  else
    marker=$(mark "$root")
    [[ -f $marker ]] || die "unmarked root: move $root aside with git worktree move before refreshing"
    read -r owner _ <"$marker"
    [[ $owner == root ]] || die "root belongs to $owner"
  fi
  git -C "$root" symbolic-ref -q HEAD >/dev/null && die "root must be detached"
  status=$(git -C "$root" status --porcelain)
  [[ -z $status ]] || die "root is dirty: $root"
  at=$(git -C "$root" rev-parse HEAD)
  tracked=$(repo ls-tree "$ref" -- target)
  [[ -z $tracked ]] || die "target is tracked at $ref"
  tracked=$(git -C "$root" ls-files -- target)
  [[ -z $tracked ]] || die "target is tracked in $root"
  previous=$(cat "$marker")
  changed=$(git -C "$root" diff --name-only "$at" "$ref" -- \
    ':(glob)**/Cargo.toml' ':(glob)**/Cargo.lock' rust-toolchain rust-toolchain.toml)
  # A refresh interrupted while cleaning or rebuilding must start clean.
  clear_tmp "$root"
  write_marker "root $ref pending"
  if [[ -d $root/target && ( $previous != "root $at $build_path" || -n $changed ) ]]; then
    [[ $(realpath -m "$root/target") == "$root/target" ]] || die "symlink in root target"
    rm -rf -- "$root/target"
  fi
  git -C "$root" switch -q --detach "$ref"
  run "$root" "$build_path" cargo build --workspace --all-targets --locked
  run "$root" "$build_path" cargo test --workspace --no-run --locked
  clear_tmp "$root"
  write_marker "root $ref $build_path"
  echo "root at $(git -C "$root" log -1 --format='%h %s')"
  ;;
new)
  [ $# -ge 1 ] || usage
  name=$1
  wt=$(dir "$name")
  base=$(repo rev-parse --verify --end-of-options "${2:-refs/heads/$branch}^{commit}")
  lock_root
  [[ $name != root && ! -e $wt && ! -L $wt && ! -L $home/wt ]] || die "path in use: $wt"
  if repo show-ref --verify --quiet "refs/heads/$name"; then die "branch exists: $name"; fi
  mkdir -p "$home/wt"
  prepare_mount
  at=$base
  reason=
  if ! namespace_available; then reason="namespace unavailable"
  elif [[ ! -d $root/target ]]; then reason="no built root"
  else
    root_marker=$(mark "$root")
    [[ $(realpath -m "$root/target") == "$root/target" ]] || die "symlink in root target"
    at=$(git -C "$root" rev-parse HEAD)
    if [[ ! -f $root_marker || $(cat "$root_marker") != "root $at $mnt" ]]; then
      reason="root target was not built at $mnt"
    fi
  fi
  # Let Git finish its atomic registration, then honour any pending signal
  # as soon as the rollback marker is in place.
  interrupted=0
  trap 'interrupted=1' HUP INT TERM
  repo worktree add -q --no-checkout --detach "$wt" "$at"
  marker=$(mark "$wt")
  build_path=$wt
  write_marker "$name $base $build_path"
  trap rollback_new EXIT
  trap 'exit 130' HUP INT TERM
  [[ $interrupted == 0 ]] || exit 130
  if [[ -z $reason ]] && ! cp -a --reflink=always "$root/Cargo.toml" "$wt/Cargo.toml" 2>/dev/null; then
    reason="no reflink support"
  fi
  if [[ -n $reason ]]; then
    echo "dev.sh: $reason: not copying target/; first build is cold" >&2
    git -C "$wt" switch -q --discard-changes --detach "$base"
  else
    shopt -s dotglob nullglob
    for e in "$root"/*; do
      case ${e##*/} in .git | Cargo.toml | target | tmp) continue ;; esac
      cp -a --reflink=always "$e" "$wt/"
    done
    mkdir "$wt/target"
    for e in "$root"/target/*; do
      [[ ${e##*/} == tmp ]] || cp -a --reflink=always "$e" "$wt/target/"
    done
    git -C "$wt" read-tree HEAD    # fill the index; the files already match
    if [[ $at != "$base" ]]; then
      echo "dev.sh: root is at ${at:0:8}, base is ${base:0:8}; these differ and rebuild with their dependents:" >&2
      repo diff --stat=72 "$at" "$base" | tail -n 20 >&2
    fi
    build_path=$mnt
    write_marker "$name $base $build_path"
  fi
  git -C "$wt" switch -q -c "$name" "$base"
  trap - EXIT HUP INT TERM
  echo "$wt"
  ;;
run)
  [ $# -ge 3 ] && [ "$2" = -- ] || usage
  name=$1
  wt=$(dir "$name")
  if [[ $name == root ]]; then lock_root; fi
  marker=$(mark "$wt")
  [[ -f $marker ]] || die "no build path recorded for $wt; refresh root or create a new child"
  read -r owner base build_path <"$marker"
  [[ $owner == "$name" ]] || die "worktree belongs to $owner"
  if [[ $build_path == "$mnt" ]] && ! namespace_available; then
    die "target built at $mnt requires bwrap; refusing to run in place at $wt"
  fi
  [[ $build_path == "$wt" || $build_path == "$mnt" ]] ||
    die "unknown target provenance at $wt; refresh root or create a new child"
  shift 2
  run "$wt" "$build_path" "$@"
  ;;
drop)
  force=; [ "${1:-}" = --force ] && { force=1; shift; }
  [ $# -eq 1 ] || usage
  name=$1
  wt=$(dir "$name")
  [[ $name != root && $name != "$branch" ]] || die "protected name: $name"
  lock_root
  marker=$(mark "$wt")
  refs=(HEAD)
  tip=
  if [[ -f $marker ]]; then
    read -r owner _ <"$marker"
    [[ $owner == "$name" ]] || die "worktree belongs to $owner"
    if tip=$(repo rev-parse --verify --quiet "refs/heads/$name"); then
      refs+=("refs/heads/$name")
      checkout=$(repo for-each-ref --format='%(worktreepath)' "refs/heads/$name")
      [[ -z $checkout || $checkout == "$wt" ]] || die "$name checked out elsewhere: $checkout"
    else
      [[ -n $force ]] || die "missing child branch $name (use --force to drop)"
    fi
  else
    # mark verified the exact registration. Without a marker no branch is ours.
    [[ ! -e $marker && -n $force ]] || die "unmarked worktree: $wt (use --force to drop)"
  fi
  head=$(git -C "$wt" rev-parse --verify HEAD)
  merged=$(repo rev-parse --verify "refs/heads/$branch")
  abandoned=$(git -C "$wt" rev-list "${refs[@]}" --not "$merged")
  if [[ -n $abandoned ]]; then
    printf 'dev.sh: commits outside %s (HEAD %s, branch %s):\n%s\n' "$branch" "$head" "${tip:-none}" "$abandoned" >&2
  fi
  # The live tips were checked above. Other branches survive the removal.
  reflog=$(git -C "$wt" log -g --format=%H "${refs[@]}" |
    repo rev-list --stdin --not "$head" --branches)
  if [[ -n $reflog ]]; then
    printf 'dev.sh: commits held only by child reflogs:\n%s\n' "$reflog" >&2
  fi
  ignored=$(git -C "$wt" ls-files --others --ignored --exclude-standard -- . ':(top,exclude,glob)target/**' 2>&1)
  if [[ -n $ignored ]]; then
    printf 'dev.sh: ignored files outside target/:\n%s\n' "$ignored" >&2
  fi
  [[ -n $force || -z $abandoned$reflog$ignored ]] || die "refusing to drop without --force"
  if [[ -z $force ]]; then
    status=$(git -C "$wt" -c status.showUntrackedFiles=normal status --porcelain --untracked-files=normal)
    [[ -z $status ]] || die "$wt is dirty (--force drops it)"
  fi
  clear_tmp "$wt"
  repo worktree remove --force "$wt"
  if [[ -n $tip ]]; then repo branch -q -D -- "$name"; fi
  ;;
list)
  for wt in "$root" "$home"/wt/*; do
    [ -d "$wt" ] || continue
    if [ "$wt" = "$root" ]; then n=root b=$(git -C "$wt" rev-parse HEAD)
    else
      marker=$(mark "$wt" 2>/dev/null) || continue
      [[ -f $marker ]] || continue
      read -r n b _ <"$marker"
    fi
    printf '%-40s %s %s\n' "$n" "${b:0:8}" "$(du -sh "$wt" | cut -f1)"
  done
  ;;
*) usage ;;
esac
