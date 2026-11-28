#!/bin/sh

main() {
    fail() { printf '%s\n' "$*" >&2; exit 1; }

    [ "$(uname -s)" = Linux ] || fail 'Stampede requires Linux.'
    case $(uname -m) in
        x86_64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
        *) fail "Stampede does not support architecture $(uname -m)." ;;
    esac
    libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || fail 'Stampede requires glibc 2.28 or newer.'
    case $libc in
        'glibc '*) version=${libc#glibc } ;;
        *) fail 'Stampede requires glibc 2.28 or newer.' ;;
    esac
    major=${version%%.*}
    minor=${version#*.}
    minor=${minor%%.*}
    if ! { [ "$major" -gt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -ge 28 ]; }; } 2>/dev/null; then
        fail 'Stampede requires glibc 2.28 or newer.'
    fi
    for tool in curl tar sha256sum; do
        command -v "$tool" >/dev/null 2>&1 || fail "Stampede requires $tool."
    done
    if ! systemctl --user show-environment >/dev/null 2>&1; then
        case $(uname -r) in
            *[Mm]icrosoft*|*WSL*) fail 'Enable systemd in WSL by adding [boot] and systemd=true to /etc/wsl.conf, then run wsl --shutdown from Windows and reopen WSL.' ;;
            *) fail 'Stampede needs a systemd user session; log in normally rather than using sudo or su.' ;;
        esac
    fi

    directory=$HOME/.local/lib/stampede
    program=$directory/stampede
    link=$HOME/.local/bin/stampede
    unit_name=stampede
    next_unit=
    for arg in "$@"; do
        if [ -n "$next_unit" ]; then
            unit_name=$arg
            next_unit=
        else
            case $arg in
                --unit-name) next_unit=1 ;;
                --unit-name=*) unit_name=${arg#*=} ;;
            esac
        fi
    done
    unit=$HOME/.config/systemd/user/$unit_name.service
    for name in stampede "$unit_name"; do
        if [ -e "$HOME/.config/systemd/user/$name.service" ] || [ -L "$HOME/.config/systemd/user/$name.service" ] ||
            [ "$(systemctl --user show -p LoadState --value "$name.service" 2>/dev/null)" = loaded ]; then
            fail 'Stampede is already installed; use stampede update or stampede uninstall first.'
        fi
    done
    for existing in "$HOME/.config/systemd/user/"*.service; do
        if [ -f "$existing" ] && grep -Fxq '[X-Stampede]' "$existing"; then
            fail 'Stampede is already installed; use stampede update or stampede uninstall first.'
        fi
    done
    if [ -e "$link" ] && [ ! -L "$link" ]; then
        fail "$link exists and is not a symlink."
    fi

    root=${STAMPEDE_RELEASES_URL:-https://github.com/d-flood/stampede/releases}
    proto='=https'
    case $root in
        http://127.0.0.1|http://127.0.0.1/*) proto='=http,https' ;;
        http://127.0.0.1:*)
            port=${root#http://127.0.0.1:}
            port=${port%%/*}
            case $port in ''|*[!0-9]*) fail 'Release downloads require HTTPS except on loopback.' ;; esac
            proto='=http,https' ;;
        https://*) ;;
        *) fail 'Release downloads require HTTPS except on loopback.' ;;
    esac
    scratch=$(mktemp -d) || fail 'Cannot create a temporary directory.'
    candidate=
    placed_program=
    placed_link=
    registering=
    cleanup() {
        if [ -n "$registering" ] && [ -f "$unit" ]; then
            systemctl --user disable --now "$unit_name.service" >/dev/null 2>&1 || :
            rm -f "$unit"
            systemctl --user daemon-reload >/dev/null 2>&1 || :
        fi
        if [ -n "$placed_link" ]; then
            rm -f "$link"
            if [ -L "$scratch/old-link" ]; then mv -T "$scratch/old-link" "$link"; fi
        fi
        if [ -n "$placed_program" ]; then
            rm -f "$program"
            if [ -e "$scratch/old-program" ] || [ -L "$scratch/old-program" ]; then mv -T "$scratch/old-program" "$program"; fi
        fi
        if [ -n "$candidate" ]; then rm -f "$candidate"; fi
        rm -rf "$scratch"
    }
    trap cleanup 0
    trap 'exit 1' HUP INT TERM
    archive=stampede-$arch-linux.tar.gz
    url=${root%/}/latest/download/$archive
    curl -fsSL --proto "$proto" --proto-redir '=https' -o "$scratch/$archive" "$url" 2>/dev/null &&
        curl -fsSL --proto "$proto" --proto-redir '=https' -o "$scratch/$archive.sha256" "$url.sha256" 2>/dev/null ||
        fail 'Cannot download the Stampede Release.'
    read -r expected rest < "$scratch/$archive.sha256" || fail 'The Stampede Release checksum does not match.'
    actual=$(sha256sum "$scratch/$archive") || fail 'Cannot calculate the Stampede Release checksum.'
    [ "$expected" = "${actual%% *}" ] || fail 'The Stampede Release checksum does not match.'
    tar -xOzf "$scratch/$archive" stampede > "$scratch/stampede" || fail 'Cannot extract Stampede.'

    mkdir -p "$directory" "$HOME/.local/bin" || fail 'Cannot create Stampede install directories.'
    if [ -e "$program" ] || [ -L "$program" ]; then
        cp -pP "$program" "$scratch/old-program" || fail 'Cannot save the previous program.'
    fi
    if [ -L "$link" ]; then
        cp -P "$link" "$scratch/old-link" || fail 'Cannot save the previous link.'
    fi
    candidate=$(mktemp "$directory/.stampede.XXXXXX") || fail 'Cannot prepare the Stampede program.'
    cp "$scratch/stampede" "$candidate" && chmod 755 "$candidate" && mv -fT "$candidate" "$program" || fail 'Cannot install the Stampede program.'
    placed_program=1
    ln -sfnT "$program" "$link" || fail 'Cannot link the Stampede program.'
    placed_link=1

    service_path=$PATH
    case :$PATH: in
        *":$HOME/.local/bin:"*) ;;
        *) service_path=$HOME/.local/bin:$PATH ;;
    esac
    registering=1
    PATH=$service_path "$program" install "$@" || fail 'Stampede installation failed.'
    registering=
    placed_program=
    placed_link=
    case :$PATH: in
        *":$HOME/.local/bin:"*) ;;
        *) printf '%s\n' 'Add ~/.local/bin to your PATH to use the stampede command.' ;;
    esac
}

main "$@"
