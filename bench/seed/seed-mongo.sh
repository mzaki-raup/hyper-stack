#!/usr/bin/env bash
# MongoDB: shop (orders, customers, 1,200 made-up invoices), catalogue (products, reviews + indexes),
# hstest (empty orders), and a root user in `admin` (auth itself stays off).
SEED_NAME=mongo
source "$(dirname "$0")/lib.sh"
running mongo || { log "not running - skipped"; exit 0; }
wait_healthy mongo

for f in "$DATA_DIR"/mongo/*.json; do
  name=$(basename "$f" .json)   # <db>.<collection>
  db=${name%%.*}
  coll=${name#*.}
  if [ "$(tr -d '[:space:]' < "$f")" = "[]" ]; then
    dc exec -T mongo mongosh --quiet "$db" --eval "db.getCollection('$coll').drop(); db.createCollection('$coll')" >/dev/null
  else
    dc exec -T mongo mongoimport --quiet --db "$db" --collection "$coll" --drop --jsonArray < "$f"
  fi
done

dc exec -T -e HS_U="$MONGO_USER" -e HS_P="$MONGO_PASSWORD" mongo mongosh --quiet --eval '
  // For the schema tab, paging and Copy To: a note on one in five, a second
  // line on one in nine, an email that may be null, and one total as text.
  const invoices = db.getSiblingDB("shop").invoices;
  invoices.drop();
  invoices.insertMany(Array.from({ length: 1200 }, (_, i) => {
    const x = {
      _id: i + 1,
      number: "INV-" + (10000 + i),
      issued: new Date(Date.UTC(2026, i % 12, 1 + i % 28)),
      total: i === 500 ? "12.50" : NumberDecimal((i * 3.17 % 900).toFixed(2)),
      paid: i % 7 !== 0,
      customer: { name: ["Ada", "Grace", "Linus"][i % 3], email: i % 11 ? `c${i % 50}@example.com` : null },
      lines: [{ sku: "KEY-001", qty: 1 + i % 4 }],
    };
    if (i % 5 === 0) x.note = "Call first";
    if (i % 9 === 0) x.lines.push({ sku: "CAB-003", qty: 2, discount: 0.1 });
    return x;
  }));
  const cat = db.getSiblingDB("catalogue");
  cat.products.createIndex({ sku: 1 }, { unique: true });
  cat.reviews.createIndex({ sku: 1 });
  const admin = db.getSiblingDB("admin");
  if (admin.getUser(process.env.HS_U)) admin.changeUserPassword(process.env.HS_U, process.env.HS_P);
  else admin.createUser({ user: process.env.HS_U, pwd: process.env.HS_P, roles: ["root"] });
' >/dev/null
log "$(dc exec -T mongo mongosh --quiet --eval '
  ["shop", "catalogue", "hstest"].map(d => d + "(" + db.getSiblingDB(d).getCollectionNames().sort()
    .map(c => c + "=" + db.getSiblingDB(d)[c].countDocuments()).join(" ") + ")").join(" ")')"
