#!/bin/bash

set -e

# Hooks run in a non-interactive shell, where mise's shell activation has not happened, and both
# `just` and the tools it drives are mise-managed. Some contexts that run hooks (GUI git clients,
# editors) don't even have mise's own install dir on PATH, so find it and put it there. The
# Justfile shells out to .devcontainer/up.sh, which calls mise too, hence exporting rather than
# just calling it by path.
mise=$(command -v mise || true)
if [ -z "$mise" ] && [ -x "$HOME/.local/bin/mise" ]; then
    mise="$HOME/.local/bin/mise"
    export PATH="$HOME/.local/bin:$PATH"
fi
if [ -z "$mise" ]; then
    echo "Cannot find mise, which is needed to run the linters. See https://mise.jdx.dev/." >&2
    exit 1
fi

# For `git commit -a` and `git commit <path>`, git builds a temporary index and points
# GIT_INDEX_FILE at it, so that's where the staged files are. The Justfile passes it into the dev
# container, but for these git gives an absolute host path, and the container mounts the repo
# somewhere else. Paths in the repo are made relative to its top, which is the container's working
# directory. The only other place git puts it is a worktree's git dir under the main repo, which
# the Justfile mounts at the same path.
#
# git builds the path from the logical $PWD, but `--show-toplevel` and the Justfile's mount use the
# physical path, so the path's symlinks are resolved first. Otherwise a checkout reached through a
# symlink would pass a path that doesn't exist in the container, and git would treat the missing
# index as empty, so nothing would be linted.
if [ -n "${GIT_INDEX_FILE:-}" ]; then
    case "$GIT_INDEX_FILE" in
    /*)
        dir=$(cd "$(dirname "$GIT_INDEX_FILE")" && pwd -P)
        GIT_INDEX_FILE="$dir/$(basename "$GIT_INDEX_FILE")"
        ;;
    esac
    top=$(git rev-parse --show-toplevel)
    case "$GIT_INDEX_FILE" in
    "$top"/*) GIT_INDEX_FILE=${GIT_INDEX_FILE#"$top"/} ;;
    esac
    export GIT_INDEX_FILE
fi

exec "$mise" exec -- just lint -s
