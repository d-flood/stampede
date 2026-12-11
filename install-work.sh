#!/bin/sh
main() {
    fail() { printf '%s\n' "$*" >&2; exit 1; }
    [ "$(uname -s)" = Darwin ] || fail 'Stampede Work requires macOS or Windows.'
    version=$(sw_vers -productVersion) || fail 'Cannot determine the macOS version.'
    [ "${version%%.*}" -ge 13 ] || fail 'Stampede Work requires macOS 13 or newer.'
    [ "$(id -u)" -ne 0 ] || fail 'Run the installer as your own user, not with sudo.'
    case $(uname -m) in
        arm64) arch=aarch64 ;;
        x86_64) arch=x86_64 ;;
        *) fail 'Unsupported Mac architecture.' ;;
    esac
    root=${STAMPEDE_RELEASES_URL:-https://github.com/d-flood/stampede/releases}
    case $root in
        https://*) proto='=https' ;;
        http://127.0.0.1:*) proto='=http,https' ;;
        *) fail 'Release downloads require HTTPS except on loopback.' ;;
    esac
    download() { curl -fsSL --proto "$proto" --proto-redir '=https' -o "$2" "$1"; }
    scratch=$(mktemp -d) || fail 'Cannot create a temporary directory.'
    mount=$scratch/volume
    mounted=false
    stage=
    cleanup() {
        if [ "$mounted" = true ] && ! hdiutil detach -quiet "$mount"; then
            printf 'Could not unmount %s\n' "$mount" >&2
        else
            rm -rf "$scratch"
        fi
        if [ -n "$stage" ] && [ ! -e "$stage/previous.app" ]; then rm -rf "$stage"; fi
    }
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM

    name=stampede-work-$arch-macos.dmg
    release=${root%/}/download/v@VERSION@
    url=$release/$name
    download "$url" "$scratch/$name" && download "$url.minisig" "$scratch/$name.minisig" || fail 'Cannot download the Stampede Work Release.'

    case $arch in
        aarch64) digest='@VERIFY_AARCH64@' ;;
        x86_64) digest='@VERIFY_X86_64@' ;;
    esac
    verifier=$scratch/verify-release
    download "$release/stampede-verify-$arch-macos" "$verifier" || fail 'Cannot download the Release verifier.'
    printf '%s  %s\n' "$digest" "$verifier" | shasum -a 256 -c - >/dev/null || fail 'Release verifier checksum does not match.'
    chmod 700 "$verifier" && "$verifier" "$scratch/$name" "$scratch/$name.minisig" '@SIGNING@' '@RECOVERY@' || fail 'Stampede Work is not signed by a trusted Release key.'

    applications=$HOME/Applications
    destination=$applications/Stampede\ Work.app
    if [ -e "$destination" ] || [ -L "$destination" ]; then
        [ ! -L "$destination" ] && [ "$(/usr/libexec/PlistBuddy -c 'Print CFBundleIdentifier' "$destination/Contents/Info.plist" 2>/dev/null)" = com.stampede.work ] || fail "Refusing to replace $destination."
        executable=$(/usr/libexec/PlistBuddy -c 'Print CFBundleExecutable' "$destination/Contents/Info.plist") || fail 'Cannot identify the installed app.'
        if pgrep -u "$(id -u)" -x "$executable" >/dev/null; then fail 'Quit Stampede Work before installing an update.'; fi
    fi
    mkdir "$mount" && hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mount" "$scratch/$name" || fail 'Cannot mount the Stampede Work disk image.'
    mounted=true
    mkdir -p "$applications" || fail 'Cannot create your Applications folder.'
    stage=$(mktemp -d "$applications/.stampede-work.XXXXXX") || fail 'Cannot stage Stampede Work.'
    ditto "$mount/Stampede Work.app" "$stage/Stampede Work.app" || fail 'Cannot copy Stampede Work.'
    codesign --verify --deep --strict "$stage/Stampede Work.app" || fail 'The app bundle has an invalid code signature.'

    if [ -e "$destination" ]; then mv "$destination" "$stage/previous.app" || fail 'Cannot move the previous app.'; fi
    if ! mv "$stage/Stampede Work.app" "$destination"; then
        if [ -e "$stage/previous.app" ]; then mv "$stage/previous.app" "$destination" || fail "Previous app is saved in $stage/previous.app."; fi
        fail 'Cannot install Stampede Work.'
    fi
    rm -rf "$stage/previous.app"
    printf 'Installed %s. Open Stampede Work from Applications.\n' "$destination"
}
main "$@"
