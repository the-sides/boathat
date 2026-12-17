#!/usr/bin/env bash
# Find an existing Boathat checkout, fast-forward main, and rebuild.
set -eo pipefail

usage() {
    printf 'Usage: bash %s [--no-launch | --install-launcher] [checkout-directory]\n' "${0##*/}"
}

fail() {
    printf 'Boathat: %s\n' "$1" >&2
    exit 1
}

boathat_remote() {
    local remote url
    while IFS= read -r remote; do
        url=$(git -C "$1" remote get-url "$remote" 2>/dev/null) || continue
        url=${url%/}
        case ${url%.git} in
            https://github.com/the-sides/boathat|git@github.com:the-sides/boathat|ssh://git@github.com/the-sides/boathat)
                printf '%s\n' "$remote"
                return 0
                ;;
        esac
    done < <(git -C "$1" remote 2>/dev/null)
    return 1
}

checkout_at() {
    local root
    root=$(git -C "$1" rev-parse --show-toplevel 2>/dev/null) || return 1
    [[ -f "$root/boathat" && -f "$root/build.sh" ]] || return 1
    boathat_remote "$root" >/dev/null || return 1
    (cd -P -- "$root" && pwd)
}

launcher_checkout() {
    local launcher=$1 target hop
    for hop in {1..16}; do
        if [[ ! -L "$launcher" ]]; then
            checkout_at "$(dirname -- "$launcher")"
            return
        fi
        target=$(readlink "$launcher") || return 1
        case $target in
            /*) launcher=$target ;;
            *) launcher=$(dirname -- "$launcher")/$target ;;
        esac
    done
    return 1
}

add_candidate() {
    local candidate existing
    candidate=$(checkout_at "$1") || return 0
    for existing in "${candidates[@]}"; do
        [[ "$candidate" != "$existing" ]] || return 0
    done
    candidates+=("$candidate")
}

install_launcher() {
    local bin="$HOME/.local/bin" launcher
    launcher="$bin/boathat"
    mkdir -p -- "$bin"
    if [[ -e "$launcher" || -L "$launcher" ]]; then
        printf 'Kept the existing launcher at %s.\n' "$launcher"
    else
        ln -s -- "$checkout/boathat" "$launcher"
        printf 'Installed the launcher at %s.\n' "$launcher"
    fi
    case :$PATH: in
        *":$bin:"*) printf 'Run boathat to open it, or boathat update next time.\n' ;;
        *) printf 'Run %q to open it, or %q update next time.\n' "$launcher" "$launcher" ;;
    esac
}

mode=launch
case ${1-} in
    -h|--help) usage; exit 0 ;;
    --no-launch|--install-launcher) mode=$1; shift ;;
esac
[[ $# -le 1 ]] || { usage >&2; exit 1; }
command -v git >/dev/null || fail 'Install Git, then run the updater again.'

candidates=()
if [[ $# -eq 1 ]]; then
    checkout=$(checkout_at "$1") || fail "No Boathat checkout found at $1. Pass the folder that contains Boathat."
elif checkout=$(checkout_at .); then
    :
elif launcher=$(type -P boathat || type -P toat) && checkout=$(launcher_checkout "$launcher"); then
    :
else
    printf 'Looking for Boathat checkouts in %s…\n' "$HOME"
    while IFS= read -r -d '' marker; do
        root=$(checkout_at "${marker%/.git}") || continue
        add_candidate "$root"
        while IFS= read -r -d '' field; do
            case $field in
                'worktree '*) add_candidate "${field#worktree }" ;;
            esac
        done < <(git -C "$root" worktree list --porcelain -z 2>/dev/null)
    done < <(find "$HOME" \( -name .git -print0 -prune \) -o \
        \( -type d \( -name node_modules -o -name target -o -name .cache -o -name .Trash \) -prune \) \
        2>/dev/null)
    case ${#candidates[@]} in
        0) fail 'Could not find a checkout. Run the updater again with your Boathat folder as its argument.' ;;
        1) checkout=${candidates[0]} ;;
        *)
            printf 'Found multiple Boathat checkouts:\n' >&2
            printf '  %s\n' "${candidates[@]}" >&2
            fail 'Run the updater again with the folder you want to update as its argument.'
            ;;
    esac
fi

branch=$(git -C "$checkout" branch --show-current)
[[ "$branch" == main ]] || fail "$checkout is on ${branch:-a detached HEAD}. Use a Boathat checkout on main."
changes=$(git -C "$checkout" status --porcelain)
[[ -z "$changes" ]] || fail "$checkout has local changes. Commit or set them aside before updating."
remote=$(boathat_remote "$checkout") || fail 'The Boathat GitHub remote is missing.'

printf 'Updating %s\n' "$checkout"
cd -- "$checkout"
git fetch "$remote" refs/heads/main
git merge-base --is-ancestor HEAD FETCH_HEAD || fail 'Local main has commits outside GitHub main. This checkout needs a manual update.'
git merge --ff-only FETCH_HEAD
# The repo's launcher reads target/release even when Cargo has a global target dir.
CARGO_TARGET_DIR="$checkout/target" ./build.sh
case $mode in
    --no-launch) printf '\nBoathat is up to date. Run boathat to open it.\n' ;;
    --install-launcher) install_launcher ;;
    launch)
        printf '\nPress t to turn on Timmy in Stats.\n'
        exec ./boathat
        ;;
esac
