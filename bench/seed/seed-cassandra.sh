#!/usr/bin/env bash
# Cassandra (FEAT-0172): the roles - the login CASSANDRA_USER, the read-only
# `reader`, and the superuser `cassandra` moved off the image's default
# password - and the keyspaces of seed/data/cassandra: shop (products,
# orders_by_customer, events, page_views, all_types), audit (changes) and
# hstest (an empty orders). Passwords travel through files inside the
# container that are removed, never a command line. A re-run writes the same
# rows again (every key is fixed) and leaves the counters alone.
SEED_NAME=cassandra
source "$(dirname "$0")/lib.sh"
running cassandra || { log "not running - skipped"; exit 0; }
wait_healthy cassandra

U=${CASSANDRA_USER:-dev}
ADMIN_CRED=/tmp/hs-seed-admin.cred
DEFAULT_CRED=/tmp/hs-seed-default.cred
ROLE_CRED=/tmp/hs-seed-role.cred
ROLES_CQL=/tmp/hs-seed-roles.cql
ex() { dc exec -T cassandra "$@"; }
put() { ex sh -c "umask 077; cat > $1"; }                       # stdin -> a 0600 file in the container
cred() { printf '[PlainTextAuthProvider]\nusername = %s\npassword = %s\n' "$2" "$3" | put "$1"; }
cql() { ex cqlsh --credentials "$ADMIN_CRED" --request-timeout 60 "$@"; }   # as the superuser
lit() { printf '%s' "${1//\'/\'\'}"; }                          # the inside of a CQL '...' literal
trap 'ex rm -f "$ADMIN_CRED" "$DEFAULT_CRED" "$ROLE_CRED" "$ROLES_CQL" >/dev/null 2>&1 || true' EXIT

# The superuser: on the first run it still has the image's default password.
cred "$ADMIN_CRED" cassandra "$CASSANDRA_ADMIN_PASSWORD"
if ! cql -e 'SELECT cluster_name FROM system.local' >/dev/null 2>&1; then
  cred "$DEFAULT_CRED" cassandra cassandra
  printf "ALTER ROLE cassandra WITH PASSWORD = '%s';\n" "$(lit "$CASSANDRA_ADMIN_PASSWORD")" | put "$ROLES_CQL"
  if ! ex cqlsh --credentials "$DEFAULT_CRED" -f "$ROLES_CQL" >/dev/null 2>&1; then
    warn "cannot sign in as cassandra with CASSANDRA_ADMIN_PASSWORD or with the image's default password"
    exit 1
  fi
  ex rm -f "$DEFAULT_CRED"
  for _ in 1 2 3 4 5; do   # the old password may stay cached for a moment
    cql -e 'SELECT cluster_name FROM system.local' >/dev/null 2>&1 && break
    sleep 2
  done
  log "the superuser's password is now CASSANDRA_ADMIN_PASSWORD"
fi

cql -f /hs-seed/schema.cql

# The logins and what they may do. A missing role is created; one that is
# there but does not sign in with .env's password is given it. Never both in
# one run: Cassandra 5 refuses a role's second password change within five
# seconds ("can only be changed every 5000ms").
roles=$(cql -e 'SELECT role FROM system_auth.roles')
signs_in() {   # signs_in <role> <password>
  cred "$ROLE_CRED" "$1" "$2"
  ex cqlsh --credentials "$ROLE_CRED" -e 'SELECT cluster_name FROM system.local' </dev/null >/dev/null 2>&1
}
{
  for pair in "$U:$CASSANDRA_PASSWORD" "reader:$CASSANDRA_READER_PASSWORD"; do
    role=${pair%%:*}
    pass=${pair#*:}
    if ! awk -v r="$role" '$1 == r { found = 1 } END { exit !found }' <<< "$roles"; then
      printf "CREATE ROLE \"%s\" WITH LOGIN = true AND SUPERUSER = false AND PASSWORD = '%s';\n" "$role" "$(lit "$pass")"
    elif ! signs_in "$role" "$pass"; then
      printf "ALTER ROLE \"%s\" WITH LOGIN = true AND SUPERUSER = false AND PASSWORD = '%s';\n" "$role" "$(lit "$pass")"
    fi
  done
  printf 'GRANT ALL PERMISSIONS ON KEYSPACE shop TO "%s";\n' "$U"
  printf 'GRANT ALL PERMISSIONS ON KEYSPACE hstest TO "%s";\n' "$U"
  printf 'GRANT SELECT ON KEYSPACE audit TO "%s";\n' "$U"
  printf 'GRANT SELECT ON KEYSPACE shop TO reader;\n'
  printf 'GRANT SELECT ON KEYSPACE audit TO reader;\n'
} | put "$ROLES_CQL"
if ! out=$(cql -f "$ROLES_CQL" 2>&1); then
  for secret in "$CASSANDRA_PASSWORD" "$CASSANDRA_READER_PASSWORD" "$CASSANDRA_ADMIN_PASSWORD"; do
    out=${out//"$secret"/***}
  done
  warn "creating the roles failed: $out"
  exit 1
fi
ex rm -f "$ROLES_CQL" "$ROLE_CRED"

cql -f /hs-seed/data.cql
count() { cql -e "$1" 2>/dev/null | awk '/^ *[0-9]+ *$/ { printf "%s ", $1 }'; }
if [ "$(count 'SELECT count(*) FROM shop.page_views' | tr -d ' ')" = 0 ]; then
  cql -f /hs-seed/counters.cql
fi

read -r products orders big events views types changes hstest <<< "$(count "
  SELECT count(*) FROM shop.products; SELECT count(*) FROM shop.orders_by_customer;
  SELECT count(*) FROM shop.orders_by_customer WHERE customer_id = 42;
  SELECT count(*) FROM shop.events; SELECT count(*) FROM shop.page_views; SELECT count(*) FROM shop.all_types;
  SELECT count(*) FROM audit.changes; SELECT count(*) FROM hstest.orders")"
log "shop: products=$products orders_by_customer=$orders (customer 42: $big) events=$events page_views=$views all_types=$types; audit: changes=$changes; hstest: orders=$hstest; logins $U and reader"
