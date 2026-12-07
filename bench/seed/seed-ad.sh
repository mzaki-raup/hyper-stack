#!/usr/bin/env bash
# Samba Active Directory (FEAT-0118): the OUs, 12 users, 6 groups (nested,
# security and distribution, one of each scope) and the account states the
# Active Directory mode shows - a disabled user, a locked-out one, one who
# must change the password at next logon, one whose account expires, and a
# service account whose password never expires - under AD_BASE_DN.
# Everything goes through samba-tool on the server's own database, so no
# admin password is needed; the demo password is typed into samba-tool's
# prompt over stdin, never a command line. A re-run skips what exists and
# locks the locked-out user again if the lockout has run out.
SEED_NAME=ad
source "$(dirname "$0")/lib.sh"
running samba-ad || { log "not running - skipped"; exit 0; }
wait_healthy samba-ad

BASE=${AD_BASE_DN:-dc=ad,dc=hyperstack,dc=test}
REALM=ad.hyperstack.test
ex() { dc exec -T samba-ad "$@"; }
st() { ex samba-tool "$@"; }
has_user() { st user show "$1" >/dev/null 2>&1; }
has_group() { st group show "$1" >/dev/null 2>&1; }

for ou in "OU=People" "OU=Engineering,OU=People" "OU=Support,OU=People" "OU=Groups" "OU=Service"; do
  st ou create "$ou,$BASE" >/dev/null 2>&1 || true
done

# Five wrong passwords lock an account for 30 minutes.
st domain passwordsettings set --account-lockout-threshold=5 \
  --account-lockout-duration=30 --reset-account-lockout-after=30 >/dev/null

added=0
# name | OU under the base | given name | surname | title
# (read on fd 3: `docker compose exec` would eat the list from stdin)
while IFS='|' read -r -u 3 name ou given sur title; do
  [ -n "$name" ] || continue
  has_user "$name" && continue
  args=(user create "$name" --random-password --userou="$ou" --mail-address="$name@$REALM")
  [ -z "$given" ] || args+=(--given-name="$given")
  [ -z "$sur" ] || args+=(--surname="$sur")
  [ -z "$title" ] || args+=(--job-title="$title")
  st "${args[@]}" >/dev/null
  printf '%s\n%s\n' "$AD_DEMO_PASSWORD" "$AD_DEMO_PASSWORD" | st user setpassword "$name" >/dev/null 2>&1
  added=$((added + 1))
  case "$name" in
    dennis) st user disable dennis >/dev/null ;;
    frances) st user setexpiry frances --days=90 >/dev/null ;;
    ci-bot) st user setexpiry ci-bot --noexpiry >/dev/null ;;
    tim) printf '%s\n%s\n' "$AD_DEMO_PASSWORD" "$AD_DEMO_PASSWORD" |
      st user setpassword tim --must-change-at-next-login >/dev/null 2>&1 ;;
  esac
done 3<<'USERS'
ada|OU=Engineering,OU=People|Ada|Lovelace|Staff Engineer
alan|OU=Engineering,OU=People|Alan|Turing|Engineer
grace|OU=Engineering,OU=People|Grace|Hopper|Engineering Manager
linus|OU=Engineering,OU=People|Linus|Torvalds|
margaret|OU=Engineering,OU=People|Margaret|Hamilton|
ken|OU=Engineering,OU=People|Ken|Thompson|
dennis|OU=Engineering,OU=People|Dennis|Ritchie|
barbara|OU=Support,OU=People|Barbara|Liskov|Support Lead
edsger|OU=Support,OU=People|Edsger|Dijkstra|
frances|OU=Support,OU=People|Frances|Allen|
tim|OU=People|Tim|Berners-Lee|Contractor
ci-bot|OU=Service|||
USERS

# name | scope | type | members (users and groups)
while IFS='|' read -r -u 3 name scope type members; do
  [ -n "$name" ] || continue
  has_group "$name" ||
    st group add "$name" --groupou="OU=Groups" --group-scope="$scope" --group-type="$type" >/dev/null
  st group addmembers "$name" "$members" >/dev/null 2>&1 || true
done 3<<'GROUPS'
Backend|Global|Security|ada,alan,ken,dennis
Frontend|Global|Security|linus,margaret
Engineering|Universal|Security|Backend,Frontend,grace
Support|Global|Security|barbara,edsger,frances
HS Admins|Domain|Security|grace,barbara
All Staff|Universal|Distribution|Engineering,Support,tim
GROUPS

# edsger is locked out: wrong passwords until the server says so. lockoutTime
# stays set after the 30 minutes ran out, so the computed flag is asked
# (bit 16: locked out now).
locked() {
  local v
  v=$(ex ldbsearch -H /var/lib/samba/private/sam.ldb "(sAMAccountName=edsger)" \
    msDS-User-Account-Control-Computed 2>/dev/null |
    sed -n 's/^msDS-User-Account-Control-Computed: //p' | tr -d '\r')
  (( ${v:-0} & 16 ))
}
if ! locked; then
  for _ in 1 2 3 4 5 6; do
    ex ldapsearch -x -H ldap://localhost -D "edsger@$REALM" -w wrong-on-purpose -b '' -s base >/dev/null 2>&1 || true
  done
fi
locked && lock="edsger locked out" || lock="edsger NOT locked out"

users=$(st user list | grep -c -E '^(ada|alan|grace|linus|margaret|ken|dennis|barbara|edsger|frances|tim|ci-bot)$' || true)
groups=$(st group list | grep -c -E '^(Backend|Frontend|Engineering|Support|HS Admins|All Staff)$' || true)
log "added $added users; $users of 12 under $BASE; $groups of 6 groups; $lock"
