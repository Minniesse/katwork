#!/bin/bash
# Print the inventory of a runtime tree: `<sha256>  <path>` per regular file, sorted bytewise.
# Usage: docker/craft-hashes.sh <tree> > BUILD-HASHES.txt
# The skip set is the verifier's (crates/katwork-craft/src/verify.rs): what Docker mounts or creates
# at run time, /work, and the inventory with its bundle.
set -euo pipefail
export LC_ALL=C

tree=${1:?usage: craft-hashes.sh <tree>}
count=0
while IFS= read -r -d '' rel; do
    path=/$rel
    case $path in
    *$'\n'*) echo "craft-hashes: newline in a file name: ${path//$'\n'/\\n}" >&2; exit 1 ;;
    /proc/* | /sys/* | /dev/* | /work/*) continue ;;
    /etc/hostname | /etc/hosts | /etc/resolv.conf | /sbin/docker-init) continue ;;
    /usr/share/katwork-craft/BUILD-HASHES.txt | /usr/share/katwork-craft/BUILD-HASHES.sigstore.json) continue ;;
    /.dockerenv)
        if [ -s "$tree/$rel" ]; then
            echo "craft-hashes: /.dockerenv is not empty" >&2
            exit 1
        fi
        continue
        ;;
    esac
    digest=$(sha256sum <"$tree/$rel")
    printf '%s  %s\n' "${digest%% *}" "$path"
    count=$((count + 1))
done < <(find "$tree" -xdev -type f -printf '%P\0' | sort -z)
if [ "$count" -eq 0 ]; then
    echo "craft-hashes: no files under $tree" >&2
    exit 1
fi
