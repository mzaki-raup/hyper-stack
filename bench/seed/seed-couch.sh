#!/usr/bin/env bash
# CouchDB: the system databases, a second admin (dev), `notes` (3 docs),
# `orders` (12 docs and the design document `sales`) and `orders_copy`, empty,
# to replicate into. Each doc is updated in place on a re-run; `orders_copy`
# is made anew.
SEED_NAME=couch
source "$(dirname "$0")/lib.sh"
running couch || { log "not running - skipped"; exit 0; }
wait_healthy couch

C="http://$H:${COUCH_PORT:-5984}"
A=(-s -u "$COUCHDB_USER:$COUCHDB_PASSWORD")

curl "${A[@]}" -o /dev/null -X DELETE "$C/orders_copy"   # 404 the first time: fine
for db in _users _replicator notes orders orders_copy; do
  curl "${A[@]}" -o /dev/null -X PUT "$C/$db"   # 412 when it exists: fine
done
curl "${A[@]}" -o /dev/null -X PUT "$C/_node/_local/_config/admins/dev" -d "\"$COUCH_DEV_PASSWORD\""

for dir in "$DATA_DIR"/couch/*/; do
  db=$(basename "$dir")
  for f in "$dir"*.json "$dir"_design/*.json; do
    [ -f "$f" ] || continue
    id=${f#"$dir"}
    id=${id%.json}
    rev=$(curl "${A[@]}" -I "$C/$db/$id" | tr -d '\r' | sed -n 's/^[Ee][Tt]ag: *"\(.*\)"/\1/p')
    url="$C/$db/$id"
    [ -n "$rev" ] && url="$url?rev=$rev"
    curl "${A[@]}" -o /dev/null -f -X PUT -H 'Content-Type: application/json' "$url" --data-binary @"$f"
  done
done
docs() { curl "${A[@]}" "$C/$1" | sed -n 's/.*"doc_count":\([0-9]*\).*/\1/p'; }
log "notes=$(docs notes) orders=$(docs orders) orders_copy=$(docs orders_copy) (design documents counted); admins: $COUCHDB_USER, dev"
