#!/usr/bin/env bash
# SSH / SFTP: a small throwaway tree in the SFTP user's home (/config in the
# container, the ssh-config volume) for checking the SSH activity's file
# guards - rename, delete, save-back and new folder:
#   hs-sftp/notes.txt, rename-me.txt, delete-me.txt, overwrite-me.txt
#   hs-sftp/folder/inside.txt
# A file is written only when it is missing or its text differs, so a re-run
# changes nothing on an untouched tree and puts back what a check renamed,
# deleted or overwrote. Nothing else in the home is touched or removed.
SEED_NAME=ssh
source "$(dirname "$0")/lib.sh"
running ssh || { log "not running - skipped"; exit 0; }
wait_healthy ssh

dc exec -T ssh sh -c '
  set -e
  d=/config/hs-sftp
  put() { [ "$(cat "$d/$1" 2>/dev/null)" = "$2" ] || printf "%s\n" "$2" > "$d/$1"; }
  mkdir -p "$d/folder"
  put notes.txt "Notes for the SFTP checks. Open me, read me, leave me as I am."
  put rename-me.txt "Rename this file; the seed puts it back under this name."
  put delete-me.txt "Delete this file; the seed puts it back."
  put overwrite-me.txt "Edit this file and save it back; the seed restores this line."
  put folder/inside.txt "A file one folder down."
  chown -R "${PUID:-1000}:${PGID:-1000}" "$d"
'
log "home holds: $(dc exec -T ssh sh -c 'cd /config && find hs-sftp | sort | tr "\n" " "')"
