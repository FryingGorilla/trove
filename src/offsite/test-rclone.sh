#!/bin/sh
set -eu
cd "${0%/*}"
if [ "$1" = obscure ]; then
    cat >/dev/null
    echo disguised
    exit 0
fi
conf=$2
while [ "${1#--}" != "$1" ]; do shift 2; done
echo "$@" >>calls
case $1 in
    mkdir)
        if [ -f reject ]; then echo "private diagnostic" >&2; exit 1; fi
        if grep -q '^2fa =' "$conf"; then
            sed -i '/^2fa =/a session = renewed' "$conf"
            if [ -f hold ]; then touch waiting; exec sleep 15; fi
        fi ;;
    lsf)
        if grep -q '^2fa =' "$conf" || [ -f expired ]; then exit 1; fi ;;
    copyto)
        if [ -f list-only ]; then exit 1; fi
        out=remote/${3#*:}
        mkdir -p "${out%/*}"
        cp "$2" "$out" ;;
    cat) cat "remote/${2#*:}" ;;
    deletefile) rm -f "remote/${2#*:}" ;;
    copy)
        if [ -f quota ]; then echo "quota" >&2; exit 1; fi
        src=$2
        out=remote/${3#*:}
        case $out in
            */snapshot) if [ -f vault-quota ]; then echo "quota" >&2; exit 1; fi ;;
        esac
        mkdir -p "$out"
        case $out in
            */database)
                shift 5
                ignore=false
                if [ "$1" = --ignore-existing ]; then ignore=true; shift; fi
                while [ "$#" -gt 0 ]; do
                    if ! $ignore || [ ! -e "$out/$2" ]; then
                        cp "$src/$2" "$out/$2"
                        if [ -f mismatch ]; then printf X | dd of="$out/$2" conv=notrunc status=none; fi
                    fi
                    shift 2
                done ;;
            *)
                if [ -f partial ]; then cp "$src/db.sqlite3" "$out/"; exit 1; fi
                cp -R "$src/." "$out/" ;;
        esac ;;
    check)
        out=remote/${3#*:}
        case $out in
            */snapshot)
                if [ -f hold ]; then
                touch waiting
                while [ -f hold ]; do sleep 0.02; done
                fi
                diff -qr "$2" "$out" ;;
            */database) cmp "$2/$8" "$out/$8" ;;
        esac
        ;;
    about) if [ -f quota ] || [ -f vault-quota ]; then echo '{"used":99,"total":100}'; else exit 1; fi ;;
    size) echo '{"bytes":4}' ;;
    sync|delete) ;;
    *) exit 1 ;;
esac
