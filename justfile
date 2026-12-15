set dotenv-filename := x'.env.${ENV:-}'

# start two dash chat instances connected to a local mailbox server
mod dev 'scripts/dev.just'

# android development
mod android 'scripts/android.just'

# running tests
mod test 'scripts/test.just'

# running e2e tests
mod e2e 'e2e-tests'

# mailbox server
mod mailbox 'scripts/mailbox.just'

# push notifications
mod push 'scripts/push.just'

# ios development
mod ios 'scripts/ios.just'

# build server docker images and create the droplets that run them
mod infra 'scripts/infra.just'

# compile the messages, take the screenshots translators see and sync them to weblate
mod i18n 'scripts/i18n.just'

# Show available recipes.
_default:
    @just --list --list-submodules

# build dash chat as a binary
build:
    pnpm tauri build --no-bundle --debug

# run the binary produced by `just build`
run:
    nix develop --command ./target/debug/dash-chat

# delete the data dirs of the binary run by `just run`, after confirmation
wipe:
    #!/usr/bin/env bash
    set -euo pipefail
    id=studio.darksoil.dashchat
    if [ -n "${DATA_DIR:-}" ]; then
        candidates=("$DATA_DIR")
    elif [ "$(uname)" = Darwin ]; then
        candidates=("$HOME/Library/Application Support/$id" "$HOME/Library/Caches/$id" "$HOME/Library/WebKit/$id")
    else
        candidates=("${XDG_DATA_HOME:-$HOME/.local/share}/$id" "${XDG_CACHE_HOME:-$HOME/.cache}/$id" "${XDG_CONFIG_HOME:-$HOME/.config}/$id")
    fi
    dirs=()
    for dir in "${candidates[@]}"; do
        [ -e "$dir" ] && dirs+=("$dir")
    done
    if [ ${#dirs[@]} -eq 0 ]; then
        echo "No Dash Chat data dirs found."
        exit 0
    fi
    echo "Found Dash Chat data dirs:"
    printf '  %s\n' "${dirs[@]}"
    read -rp "Delete them? [y/N] " answer
    if [[ "$answer" =~ ^[Yy]([Ee][Ss])?$ ]]; then
        rm -rf "${dirs[@]}"
        echo "Deleted."
    else
        echo "Aborted."
    fi

# Overrides so a local bundle needs none of the release-only setup CI provides:
bundle-config := '{"bundle":{"createUpdaterArtifacts":false}}'

# build dash chat as an installer (deb and rpm on linux)
bundle:
    pnpm tauri build -b appimage --config '{{ bundle-config }}'

# cut a new release (e.g. just release 0.11.0)
release version:
    ./scripts/release.sh {{ version }}

# update the version in all version files without committing (e.g. just update-version 0.11.0)
update-version version:
    ./scripts/update-version.sh {{ version }}

# format both UI and rust files
format:
    cargo fmt
    pnpm -r --if-present format
    pnpm exec prettier --write 'scripts/i18n-screenshots/*.ts'

# typecheck every TS package and the rust workspace
check: clippy
    cargo check --workspace
    pnpm -r --if-present check
    pnpm exec tsc --noEmit -p scripts/i18n-screenshots
    pnpm exec prettier --check 'scripts/i18n-screenshots/*.ts'

clippy:
    cargo clippy --workspace

# regenerate paraglide message exports from source translation files
paraglide:
    pnpm --filter ui paraglide
