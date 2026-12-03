-- HyperStack bench: the Cassandra schema (seed-cassandra.sh runs this file with
-- cqlsh as the superuser, before data.cql). Every statement is IF NOT EXISTS,
-- so a re-run changes nothing.

CREATE KEYSPACE IF NOT EXISTS shop
  WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1};

-- A second keyspace, so the tree has more than one; it names the datacenter
-- (CASSANDRA_DC in docker-compose.yml).
CREATE KEYSPACE IF NOT EXISTS audit
  WITH replication = {'class': 'NetworkTopologyStrategy', 'dc1': 1};

-- The keyspace the live tests write to (as MongoDB's hstest).
CREATE KEYSPACE IF NOT EXISTS hstest
  WITH replication = {'class': 'SimpleStrategy', 'replication_factor': 1};

CREATE TYPE IF NOT EXISTS shop.dimensions (
  length_cm double,
  width_cm double,
  height_cm double,
  weight_kg double
);

CREATE TABLE IF NOT EXISTS shop.products (
  id uuid PRIMARY KEY,
  sku text,
  name text,
  category text,
  description text,
  stock int,
  units_sold bigint,
  price decimal,
  rating double,
  active boolean,
  created_at timestamp,
  released_on date,
  supplier_ip inet,
  thumbnail blob,
  images list<text>,
  tags set<text>,
  stock_by_warehouse map<text, int>,
  dimensions frozen<dimensions>,
  discontinued_on date
) WITH comment = 'Bench products: one column per common CQL type';

-- A legacy secondary index on a text column, one on a collection's values and
-- a storage-attached index (SAI, new in 5.0): three kinds for the Indexes view.
CREATE INDEX IF NOT EXISTS products_category_idx ON shop.products (category);
CREATE INDEX IF NOT EXISTS products_tags_idx ON shop.products (tags);
CREATE INDEX IF NOT EXISTS products_stock_sai ON shop.products (stock) USING 'sai';

CREATE TABLE IF NOT EXISTS shop.orders_by_customer (
  customer_id int,
  placed_at timestamp,
  order_id uuid,
  customer_name text STATIC,
  customer_tier text STATIC,
  status text,
  total decimal,
  item_count int,
  ship_to text,
  PRIMARY KEY ((customer_id), placed_at, order_id)
) WITH CLUSTERING ORDER BY (placed_at DESC, order_id ASC)
  AND comment = 'Orders, newest first within a customer; customer 42 is the large partition';

CREATE TABLE IF NOT EXISTS shop.events (
  stream text,
  id timeuuid,
  kind text,
  actor text,
  payload text,
  PRIMARY KEY ((stream), id)
) WITH CLUSTERING ORDER BY (id DESC);

CREATE TABLE IF NOT EXISTS shop.page_views (
  site text,
  page text,
  views counter,
  unique_visitors counter,
  PRIMARY KEY ((site), page)
);

CREATE TABLE IF NOT EXISTS shop.all_types (
  id int PRIMARY KEY,
  label text,
  c_ascii ascii,
  c_bigint bigint,
  c_blob blob,
  c_boolean boolean,
  c_date date,
  c_decimal decimal,
  c_double double,
  c_duration duration,
  c_float float,
  c_inet inet,
  c_int int,
  c_smallint smallint,
  c_text text,
  c_time time,
  c_timestamp timestamp,
  c_timeuuid timeuuid,
  c_tinyint tinyint,
  c_uuid uuid,
  c_varchar varchar,
  c_varint varint,
  c_list list<int>,
  c_set set<text>,
  c_map map<text, double>,
  c_tuple tuple<int, text, boolean>,
  c_udt frozen<dimensions>,
  c_frozen_list frozen<list<text>>,
  c_nested map<text, frozen<list<int>>>
);

CREATE TABLE IF NOT EXISTS audit.changes (
  day date,
  at timestamp,
  id uuid,
  actor text,
  action text,
  target text,
  detail map<text, text>,
  PRIMARY KEY ((day), at, id)
) WITH CLUSTERING ORDER BY (at DESC, id ASC);

-- Empty on purpose: a composite key for the live tests' own rows.
CREATE TABLE IF NOT EXISTS hstest.orders (
  customer_id int,
  order_id uuid,
  status text,
  total decimal,
  note text,
  PRIMARY KEY ((customer_id), order_id)
);
