# Set by devcontainer.json, so recipes can tell whether they are already running inside the dev
# container. Outside it, everything is wrapped in `devcontainer exec`. Inside, there is nothing to
# wrap - the tools are right there, and wrapping would try to start a nested container. Like the
# git mount below, a container created before this setting existed won't get it from
# `devcontainer up`, which reuses an existing container and only applies `containerEnv` when it
# creates one. Run `just rebuild` once to pick it up.
_in_container := env("UBI_DEVCONTAINER", "")
# The devcontainer CLI is pinned in mise.toml, so go through mise rather than assuming the caller
# has mise activated in their shell. Git hooks in particular run with a bare PATH.
_dce := if _in_container != "" { "" } else { "mise exec -- devcontainer exec --workspace-folder ." }
# `devcontainer exec` takes env vars as flags. A plain shell needs `env` instead.
_env := if _in_container != "" { "env" } else { "--remote-env" }
# When we're in a git worktree, the workspace's .git is a file pointing at a
# gitdir outside the workspace, so git doesn't work in the container unless we
# also mount the main repo's git dir at the same path. Note that `devcontainer
# up` reuses an existing container without comparing mounts, so a container
# created before this mount existed needs a `just rebuild` once.
_git_common_dir := `test -f .git && realpath "$(git rev-parse --git-common-dir)" || true`
_git_mount := if _git_common_dir != "" { "--mount 'type=bind,source=" + _git_common_dir + ",target=" + _git_common_dir + "'" } else { "" }
# Puts the forge tokens in the environment of the command it runs. Only the recipes that need them
# use it. It runs on both sides of `devcontainer exec`. On the host it exports the tokens for the
# devcontainer CLI to forward via devcontainer.json's remoteEnv, and in the container it puts the
# forwarded tokens under their real names. Inside the container there is no host side, so that
# half is empty.
_with_tokens := ".devcontainer/with-tokens.sh"
_forward_tokens := if _in_container != "" { "" } else { _with_tokens }

_host_only recipe:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "{{ _in_container }}" ]; then
        echo "just {{ recipe }} has to run on the host, not inside the dev container" >&2
        exit 1
    fi

_up:
    #!/usr/bin/env bash
    set -euo pipefail
    if [ -n "{{ _in_container }}" ]; then
        exit 0
    fi
    .devcontainer/up.sh --workspace-folder . {{ _git_mount }}

rebuild: (_host_only "rebuild")
    .devcontainer/up.sh --workspace-folder . {{ _git_mount }} --remove-existing-container

shell: _up
    {{ _forward_tokens }} {{ _dce }} {{ _with_tokens }} bash -i

test rust-log="" *args: _up
    {{ _forward_tokens }} {{ _dce }} \
      {{ if rust-log != "" { _env + " RUST_LOG=" + rust-log } else { "" } }} \
      {{ _with_tokens }} cargo test {{ args }}

# `devcontainer exec` doesn't pass the host's environment through, so the lint recipe passes
# GIT_INDEX_FILE on by hand. The pre-commit hook needs this for `git commit -a` and
# `git commit <path>`, where git keeps the staged files in a temporary index. The hook first makes
# the path relative to the repo, since the container mounts the repo at a different path.
_index_file := env("GIT_INDEX_FILE", "")

# This needs the GitHub token because zizmor, one of the linters, uses it for its online audits.
lint *args: _up
    {{ _forward_tokens }} {{ _dce }} \
      {{ if _index_file != "" { _env + " GIT_INDEX_FILE=" + quote(_index_file) } else { "" } }} \
      {{ _with_tokens }} mise exec -- precious lint {{ args }}

tidy *args: _up
    {{ _dce }} mise exec -- precious tidy {{ args }}

# Cut a release. The level is anything cargo-release accepts, so "patch", "minor", "major", or an
# explicit version like "0.11.0". This bumps the version everywhere, stamps the "NEXT" section in
# Changes.md with the version and date, commits, tags, and pushes. Pushing the tag is what makes
# CI build the binaries, publish the crates to crates.io, and draft the GitHub release.
#
# Unlike the other recipes, cargo-release runs on the host rather than in the dev container,
# because the commit and tag are signed and the signing key lives outside the container.
release level: (_host_only "release") (test "" "--workspace --locked") (lint "-a")
    mise exec -- cargo-release release {{ level }} --workspace --execute

# Upgrade the Rust dependencies and the tools in mise.toml, skipping any release that is less than
# three days old. Brand new releases are where a compromised package is most likely to show up, and
# a short wait gives the ecosystem time to notice and yank it.
#
# For mise, the cutoff comes from `minimum_release_age` in mise.toml. Keep it and `age_days` below
# in sync.
#
# Cargo's version of this is still unstable. RUSTC_BOOTSTRAP is what lets a stable cargo accept
# the -Z flag, so this does not need a nightly toolchain, but it does need cargo 1.99 or newer.
#
# `cargo upgrade` knows nothing about release ages and always picks the newest version, and
# `cargo update --breaking` ignores the age limit too. So we pick each version ourselves, from the
# publish times in the crates.io index, and give `cargo upgrade` that exact version. cargo-edit
# writes an explicit version as given, even across a semver-breaking boundary. This only looks at
# requirements written as a full version, like "1.2.3". Ones that are deliberately loose, like
# "0.4", are left alone. Nothing here checks `rust-version`, so a bump that needs a newer Rust
# shows up when building.
#
# Like `release`, this runs on the host, because it needs cargo-edit, curl and jq, which are not in
# the dev container.
upgrade-deps: (_host_only "upgrade-deps")
    #!/usr/bin/env bash
    set -euo pipefail
    export RUSTC_BOOTSTRAP=1
    age_days=3
    age_args=(-Z min-publish-age --config "registry.global-min-publish-age=\"$age_days days\"")
    # `cargo upgrade` below changes Cargo.toml and Cargo.lock with no age limit. Only the
    # `cargo update` at the end applies the limit, and that step needs cargo 1.99 or newer, so we
    # check that it works before we change anything. Otherwise an old cargo would leave the files
    # changed with no age limit applied.
    if ! mise exec -- cargo update --dry-run --quiet "${age_args[@]}"; then
        echo "The cargo update -Z min-publish-age check failed (see the error above), so nothing" \
            "was changed." >&2
        echo "This recipe needs cargo 1.99 or newer, and the check also fails if the update can't" \
            "run." >&2
        exit 1
    fi
    crates_io="registry+https://github.com/rust-lang/crates.io-index"
    # See https://doc.rust-lang.org/cargo/reference/registry-index.html for the path layout.
    index_path() {
        local name
        name=$(printf '%s' "$1" | tr '[:upper:]' '[:lower:]')
        case ${#name} in
        1) echo "1/$name" ;;
        2) echo "2/$name" ;;
        3) echo "3/${name:0:1}/$name" ;;
        *) echo "${name:0:2}/${name:2:2}/$name" ;;
        esac
    }
    # This is captured before the loop, rather than fed to it with `< <(...)`, because a failure in
    # a process substitution doesn't stop the script.
    deps=$(mise exec -- cargo metadata --no-deps --format-version 1 |
        mise exec -- jq -r --arg crates_io "$crates_io" '
            # cargo-edit applies an explicit version to every table that has the crate, so this
            # compares against the highest requirement, so that none of them is lowered.
            [.packages[].dependencies[]
                | select(.source == $crates_io)
                | select(.req | test("^\\^?[0-9]+\\.[0-9]+\\.[0-9]+$"))
                | {name, req: (.req | ltrimstr("^"))}]
            | group_by(.name)
            | map(max_by(.req | split(".") | map(tonumber)))
            | .[]
            | "\(.name) \(.req)"
        ')
    packages=()
    while read -r name req; do
        [ -n "$name" ] || continue
        # Prereleases and yanked versions are never picked. A version that isn't newer than what
        # Cargo.toml already asks for is skipped too, so a requirement someone raised by hand to a
        # version that is still too new isn't lowered. Build metadata is dropped from the result,
        # since cargo warns about it in a requirement.
        index=$(curl -fsS --retry 3 "https://index.crates.io/$(index_path "$name")") || {
            echo "Could not fetch the crates.io index entry for $name" >&2
            exit 1
        }
        version=$(printf '%s\n' "$index" |
            mise exec -- jq -rs --arg cur "$req" --argjson age "$age_days" '
                def v: sub("\\+.*$"; "") | split(".") | map(tonumber);
                [.[]
                    | select(.yanked | not)
                    | select(.vers | test("^[0-9]+\\.[0-9]+\\.[0-9]+(\\+.*)?$"))
                    | select((.pubtime // "1970-01-01T00:00:00Z" | fromdateiso8601)
                        <= now - $age * 86400)]
                | max_by(.vers | v) // empty
                | select((.vers | v) > ($cur | v))
                | .vers
                | sub("\\+.*$"; "")
            ')
        if [ -n "$version" ]; then
            packages+=("--package=$name@$version")
        fi
    done <<<"$deps"
    # With no `--package` arguments, `cargo upgrade` upgrades every dependency to its latest
    # version, which ignores the age limit. So skip it when there is nothing to upgrade.
    if [ "${#packages[@]}" -gt 0 ]; then
        mise exec -- cargo upgrade --incompatible --recursive false "${packages[@]}"
    else
        echo "No Rust dependencies to upgrade in Cargo.toml" >&2
    fi
    # `cargo upgrade` re-resolves the lockfile without the age limit, even with `--recursive
    # false`, so this comes last. It also brings the transitive and loosely required dependencies
    # up to date, and moves anything too new back down.
    mise exec -- cargo update "${age_args[@]}"
    mise upgrade --bump
