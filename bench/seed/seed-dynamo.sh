#!/usr/bin/env bash
# DynamoDB Local: orders (sort key, a local and a global index), products
# (every attribute type) and events (12 MB, so a scan of it is asked about
# first). Each table is made anew on a re-run.
SEED_NAME=dynamo
source "$(dirname "$0")/lib.sh"
running dynamo || { log "not running - skipped"; exit 0; }
wait_healthy dynamo

# One signed call: the operation, then its body on stdin.
ddb() {
  curl -s --fail-with-body --aws-sigv4 "aws:amz:$DYNAMO_REGION:dynamodb" \
    -u "$DYNAMO_ACCESS_KEY:$DYNAMO_SECRET_KEY" \
    -H "X-Amz-Target: DynamoDB_20120810.$1" -H 'Content-Type: application/x-amz-json-1.0' \
    --data-binary @- "http://$H:${DYNAMO_PORT:-8009}/"
}

for f in "$DATA_DIR"/dynamo/*.table.json; do
  name=$(basename "$f" .table.json)
  echo "{\"TableName\":\"$name\"}" | ddb DeleteTable >/dev/null || true   # the first run has none
  ddb CreateTable < "$f" >/dev/null
  items="$DATA_DIR/dynamo/$name.items.json"
  [ ! -f "$items" ] || ddb BatchWriteItem < "$items" >/dev/null
done

text=$(head -c 390000 /dev/zero | tr '\0' x)
for i in $(seq -w 1 32); do
  printf '{"TableName":"events","Item":{"id":{"S":"e-%s"},"kind":{"S":"load"},"text":{"S":"%s"}}}' "$i" "$text" \
    | ddb PutItem >/dev/null
done

count() { echo "{\"TableName\":\"$1\"}" | ddb DescribeTable | sed -n 's/.*"ItemCount":\([0-9]*\).*/\1/p'; }
log "orders=$(count orders) products=$(count products) events=$(count events); region $DYNAMO_REGION"
