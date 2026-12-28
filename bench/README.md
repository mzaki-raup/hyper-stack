# HyperStack bench kit

Every server HyperStack's activities are tested against, as one Docker
Compose file, with the mock and demo data the tests and README screenshots
used, and the fixture files (SQLite source/target, CSV, logs, images, git
repositories). It mirrors the Windows/WSL bench on the owner's dev machine
(the `hs-*` containers): same images, same host ports, same user names, so a
HyperStack profile works against either by changing only the host.

> **No password is committed.** Every password, secret and token lives only in
> your `.env`, which is gitignored; `.env.example` has `change-me` in their
> place, and the scripts and config read them from the environment. These are
> still test servers: run the kit on a private network and never forward its
> ports to the internet.

## What is here

| Path | What |
|---|---|
| `docker-compose.yml` | 53 services in twelve profiles, named volumes, healthchecks, memory limits |
| `.env.example` | Every variable, host ports included; passwords are `change-me`. Copy to `.env` (gitignored) and fill them in |
| `config/` | Files mounted into containers: the Kafka SASL JAAS template, Jenkins' init script and job definitions, the PuppetDB fake's nginx config and recorded answers, Grafana's provisioning and dashboard (`config/grafana/`), Superset's bench-only settings (`config/superset/`) |
| `mock/` | The stand-ins for licensed products, one `server.py` each: `tableau/`, `sasviya/`, `powerbirs/`; and `api/`, the sample shop of the [API Client](#api-client) collection, which is started by hand |
| `seed/seed-all.sh` | Loads all demo data into whatever is running; idempotent |
| `seed/seed-<service>.sh` | One script per service (`seed-k8s.sh` for k3s, `seed-heavy.sh` for the whole heavy profile, `seed-mail.sh` for the five catchers, `seed-hop.sh` for Hop and Hop Server) |
| `seed/data/` | The data the seeds load: SQL dumps, Mongo/Couch/Qdrant/DynamoDB JSON, Cassandra CQL, Redis commands, S3 and WebDAV files, RabbitMQ definitions, Kafka messages, the Redmine seed, the Kubernetes manifests, the Keycloak realms, the LDAP tree (`ldap/seed.ldif`), Forgejo's workflow file, Nexus' sample file |
| `fixtures/` | Files the app was tested with (below) |
| `fixtures/make-git-fixtures.sh` | Recreates the git fixture repositories from scratch |
| `.state/` | Written by the seeds: generated tokens, the k3s kubeconfigs, Hop's sample project (`hop-samples/`) and the logs of the Hop runs (`hop-run.log`, `hop-server-run.log`) (gitignored) |

## Requirements

- Linux with Docker Engine and the Compose plugin **v2.24 or later**.
- `bash`, `curl` 7.75 or later (the S3 seed signs with `--aws-sigv4`), and
  `git` for the git fixtures.
- `python3` (the standard library only) for the seeds that speak JSON or
  SMTP: `seed-metabase.sh`, `seed-grafana.sh`, `seed-superset.sh`,
  `seed-elasticsearch.sh`, `seed-mail.sh`, and the three that only sign in
  to a mock and print what it holds (`seed-tableau.sh`, `seed-sasviya.sh`,
  `seed-powerbirs.sh`). Every other tool runs inside the containers.
- 16 GB of RAM for `core` + `queue` + `ci` (or `core` + `queue` + `k8s`) together; see below for `heavy`.

## Quick start

```bash
cd bench
cp .env.example .env            # then set every change-me, and BENCH_HOST to this machine's LAN IP
chmod +x seed/*.sh fixtures/*.sh
docker compose --profile core --profile queue up -d
./seed/seed-all.sh
```

Add `--profile ci`, `--profile k8s`, `--profile idm`, `--profile bi`, `--profile elk`, `--profile cassandra`, `--profile etl`, `--profile mail` or `--profile logs` (and later `--profile heavy`, a service or two at a time)
when you need them, then run `./seed/seed-all.sh` again: it skips what is not
running and re-loads the rest without duplicating anything. Run one service's
seed alone with `./seed/seed-all.sh redis` or `./seed/seed-kafka.sh`.

**`BENCH_HOST` matters when HyperStack runs on another machine.** Kafka hands
clients the address in `KAFKA_ADVERTISED_LISTENERS`; with the default
`127.0.0.1` a client on your Windows box connects, receives `127.0.0.1:9092`
and then fails. Set `BENCH_HOST` to the Linux box's IP (or DNS name) before
the first `up`, or `docker compose up -d kafka kafka-sasl forgejo` again after
changing it. It also sets Forgejo's links and the k3s certificate's SAN.

### Host ports

Every port the kit publishes is a variable in `.env` (`PG_PORT`, `MYSQL_PORT`,
`S3_PORT`, `KAFKA_PORT`, ... - the "host ports" block of `.env.example`), read
by both the compose file and the seeds. The defaults are the Windows/WSL
bench's ports, so keep them unless one is already taken on your box; then
change it in `.env` alone and point the HyperStack profile at the new port.

- Kafka (`KAFKA_PORT`, `KAFKA_SASL_PORT`) and MinIO (`S3_PORT`) listen on the
  host port **inside** their containers too, so the address they hand to
  clients (Kafka's advertised listener, MinIO's `MINIO_SERVER_URL`) is right
  from the host, from another machine and from the seed inside the
  container. Don't set a Kafka port to 9093 or 9095: the controllers use those.
- A second copy of the kit can run beside the first (or beside the
  Windows/WSL bench): give it its own `COMPOSE_PROJECT_NAME` and a free port
  range in its `.env`. That is how the kit itself was tested on the owner's
  machine (project `hsbenchtest`, every port shifted by 20000).

## Profiles and memory

The limits are ceilings (`mem_limit`); idle use is much lower.

| Profile | Services | Limit total | Typical use |
|---|---|---|---|
| `core` | postgres, mysql, mongo, redis, valkey, couch, dynamo (DynamoDB Local), s3 (MinIO), qdrant, ssh, webdav, httpbin | 6.1 GB | 1.5-2 GB |
| `queue` | rabbitmq, kafka, kafka-sasl, nats, mqtt | 2.9 GB | 1-1.5 GB |
| `ci` | forgejo, forgejo-runner, jenkins, teamcity, teamcity-agent, redmine, puppetdb-fake | 5.8 GB | 3-4 GB |
| `k8s` | k3s (single-node Kubernetes) with the demo workloads | 2 GB | about 0.8-1 GB |
| `heavy` | mssql (2 GB), oracle (2.5 GB), db2 (4 GB), clickhouse (1.5 GB), nexus (2.5 GB) | 12.5 GB | each at its limit once warm |
| `idm` | keycloak (dev mode, embedded H2), openldap, samba-ad (an Active Directory domain controller) | 2 GB | about 0.9 GB |
| `bi` | metabase (v0.52.4, embedded H2), grafana, grafana-renderer, loki, superset (the real products), tableau-mock, sasviya-mock and powerbirs-mock (stand-ins, see below) | 4.4 GB | about 2.6 GB |
| `elk` | elasticsearch 8.15 (512 MB heap), kibana | 2.6 GB | about 1.6 GB |
| `cassandra` | cassandra (Apache Cassandra 5.0, one node, 512 MB heap) | 1.5 GB | about 0.8 GB |
| `etl` | hop (Apache Hop 2.20, kept alive for `docker exec` / `docker cp`), hop-server (the same image as a Hop Server) | 1.8 GB | about 0.5 GB (hop 0.05 GB idle, hop-server 0.45 GB) |
| `mail` | mailpit, mailcatcher, mailhog, smtp4dev, inbucket (the Email activity's SMTP catchers) | 1 GB | about 0.2 GB |
| `logs` | logs-http (Python's `http.server`), logs-nginx (the Logs activity's HTTP Server source) | 128 MB | a few MB |
| `tools` | nats-box (only run by the NATS seed) | - | - |

`core` + `queue` fit easily in 16 GB with the OS (about 3-4 GB in practice);
`core` + `queue` + `k8s` fit with room to spare (about 4-5 GB in practice), and
`core` + `queue` + `ci` fit too. Start `heavy` services **one or two at a
time** (`docker compose --profile heavy up -d mssql`) and stop them when done
(`docker compose stop mssql`). SQL Server, Oracle and Db2 accept connections
minutes before they are ready (Oracle 3-5 min on first start, Db2 up to 10);
their healthchecks probe the database itself, and the seed waits on them.
The later profiles (`bi`, `elk`, `cassandra`, `etl`, `mail`) have the
table's figures only (about 2.6, 1.6, 0.8, 0.5 and 0.2 GB in use); what
fits beside `core` + `queue` + `ci` in 16 GB with several of them up has
not been measured, so add them one at a time.

Measured on 2026-11-08 (`docker stats`, a few minutes after seeding):
`core` 1.1 GB, `queue` 0.9 GB, `ci` without TeamCity 0.7 GB, TeamCity server
and agent 1.9 GB, k3s with the demo workloads 0.5 GB, SQL Server 0.9 GB,
ClickHouse 0.35 GB. Cassandra, measured on 2026-12-03 after seeding: 0.8 GB.
Hop Server, measured on 2026-12-05 after one run: 0.45 GB. DynamoDB Local,
measured on 2026-12-27 after seeding: 0.16 GB (its Java heap is capped at
512 MB).

## API Client

`fixtures/api/shop-checks.json` is the collection the API Client is tried
out with: REST with scripts, assertions and saved examples, cookies and a
redirect, GraphQL, an event stream, a WebSocket, a client certificate, and
gRPC. It is HyperStack's own format, which **Import** does not read: with
the app closed, copy it into `workspaces/<workspace>/api/collections/` of
the data folder (`HyperStackData/` beside the exe, or the `--data-dir`).

Its requests ask these; start the ones you want. The addresses are the
collection's variables.

| Variable | Server | Start it, from the repository's root |
|---|---|---|
| `base`, `ws` | the sample shop, `127.0.0.1:8766` | `python3 bench/mock/api/server.py` |
| `partner` | the same over TLS, `127.0.0.1:8767` | add `--mtls crates/tools/tool-api/tests/fixtures/mtls` |
| `grpc` | `shop.v1.Orders` with reflection, no TLS, `127.0.0.1:50051` | `cargo run -p tool-api --example grpc_server --features testserver -- 50051` |
| `qdrant` | this kit's Qdrant, gRPC on `:6334` | the `core` profile |

- The shop needs only Python 3 and listens on this computer alone; `--host`
  changes that. Its token and session are samples.
- **Login** first: it keeps the token **Me** sends.
- **Get Order**'s last assertion fails on purpose.
- **Partner Orders** needs an entry in Settings → API Client → Client
  Certificates: host `127.0.0.1:8767`, and `client.pem`, `client.key` and
  `ca.pem` of the folder above.
- **Slow Report** and **Watch Order** give time to cancel, and **Missing
  Order** answers `NOT_FOUND`.
- The mock server (the sidebar's **Mock Server**) serves the collection's
  own examples, without any of these.

## Credentials

The values are in your `.env` (see `.env.example`); the table names the
variable that holds each one. User names, ports and databases are the same on
this kit and on the Windows/WSL bench unless the last column says otherwise.
`<host>` is `BENCH_HOST` (or `127.0.0.1` on the box). The ports are the
defaults; each is a variable in `.env` ([Host ports](#host-ports)).

| Service | Address | User | Password / token | Database / scope | Windows/WSL bench |
|---|---|---|---|---|---|
| PostgreSQL | `<host>:5432` | `$POSTGRES_USER` (`dev`); also `$PG_APP_USER` (`app`) and `postgres` | `$POSTGRES_PASSWORD`; `$PG_APP_PASSWORD`; `$PG_SUPERUSER_PASSWORD` | `shop` (also `postgres`) | same three roles |
| MySQL | `<host>:3307` | `$MYSQL_USER` (`dev`), also `root` | `$MYSQL_PASSWORD`; root `$MYSQL_ROOT_PASSWORD` | `shop` | same |
| MongoDB | `<host>:27017` | none needed (auth off), or `$MONGO_USER` (`dev`) | `$MONGO_PASSWORD` | `shop`, `catalogue`, `hstest`; authSource `admin` | same |
| Redis | `<host>:6381` | - | none | db 0 | same |
| Valkey | `<host>:6380` | - | none | db 0 | same |
| CouchDB | `http://<host>:5984` | `$COUCHDB_USER` (`admin`), also `dev` | `$COUCHDB_PASSWORD`; `dev`: `$COUCH_DEV_PASSWORD` | `notes`, `orders`, `orders_copy` | same address and admins |
| DynamoDB Local | `http://<host>:8009` (`DYNAMO_PORT`), the connection's **Endpoint**; region `$DYNAMO_REGION` (`us-east-1`) | access key `$DYNAMO_ACCESS_KEY` (`dev`) | secret key `$DYNAMO_SECRET_KEY`; no session token. It checks neither | tables `orders`, `products`, `events` | not on the Windows/WSL bench |
| Cassandra (profile `cassandra`) | `<host>:9042` (`CASSANDRA_PORT`), CQL native protocol, no TLS | `$CASSANDRA_USER` (`dev`); also `reader` (read-only) and the superuser `cassandra` | `$CASSANDRA_PASSWORD`; `$CASSANDRA_READER_PASSWORD`; `$CASSANDRA_ADMIN_PASSWORD` | keyspaces `shop`, `audit`, `hstest`; datacenter `dc1` - see [Cassandra](#cassandra-profile-cassandra) | not on the Windows/WSL bench |
| S3 | `http://<host>:9000` (no web console: the Bitnami legacy MinIO build has none) | access key `$S3_ACCESS_KEY` (`dev`) | `$S3_SECRET_KEY`, region `us-east-1`, path-style | buckets `hyperstack`, `backups` | **adobe/s3mock: it checks no credentials at all; any key and secret work** |
| Qdrant | `http://<host>:6333` (gRPC `:6334`) | - | no API key | `articles`, `faces` | same |
| SSH / SFTP | `<host>:2222` | `$SSH_USER` (`dev`) | `$SSH_PASSWORD` (sudo allowed) | home `/config`, with the throwaway tree `hs-sftp/` | same |
| WebDAV | `http://<host>:8086/` | `$WEBDAV_USER` (`dev`) | `$WEBDAV_PASSWORD` | served at `/` (not `/dav`) | same; a profile pointing at `/dav` gets 404 |
| httpbin | `http://<host>:8088` | - | none | - | same (container stopped) |
| RabbitMQ | AMQP `<host>:5672`, management `http://<host>:15672` | `$RABBITMQ_USER` (`dev`) | `$RABBITMQ_PASSWORD` | vhost `/` | same |
| Kafka | `<host>:9092` PLAINTEXT | - | none | `orders.created`, `payments`, `billing` | same |
| Kafka SASL | `<host>:9094` SASL_PLAINTEXT | `$KAFKA_SASL_USER` (`dev`: PLAIN, SCRAM-SHA-256, SCRAM-SHA-512); `$KAFKA_SASL_ADMIN_USER` (`admin`: PLAIN) | `$KAFKA_SASL_PASSWORD`; `$KAFKA_SASL_ADMIN_PASSWORD` | `orders` | same |
| NATS | `nats://<host>:4222`, monitor `http://<host>:8222` | - | none | JetStream stream `ORDERS` | same |
| MQTT | `<host>:1883` | anonymous | none | `home/#`, `factory/#`, `fleet/#` | same |
| Forgejo | `http://<host>:3000` | `$FORGEJO_ADMIN_USER` (`dev`, admin) | `$FORGEJO_ADMIN_PASSWORD`; token in `.state/forgejo-token` | repo `dev/demo` | same user; its own token |
| Jenkins | `http://<host>:8091` | `$JENKINS_USER` (`dev`) | `$JENKINS_PASSWORD`; API token in `.state/jenkins-token` | jobs `unit-tests`, `deploy-staging` | same user; its own token |
| TeamCity | `http://<host>:8111` | `$TEAMCITY_ADMIN_USER` (`admin`) | `$TEAMCITY_ADMIN_PASSWORD` | project `Bench`, `Bench_Hello` | same |
| Redmine | `http://<host>:3010` | `admin` | `$REDMINE_ADMIN_PASSWORD`; API key in `.state/redmine-api-key` | project `demo` | same user; its own key |
| PuppetDB fake | `http://<host>:8082` | - | none | 3 nodes, 4 reports | same |
| SQL Server | `<host>:1433` | `sa` | `$MSSQL_SA_PASSWORD` | `shop` | same (stopped) |
| Oracle Free | `<host>:1521`, service `FREEPDB1` | `$ORACLE_APP_USER` (`app`), also `system` | `$ORACLE_APP_PASSWORD`; system `$ORACLE_PASSWORD` | schema `APP` | same (stopped) |
| Db2 | `<host>:50000` | `db2inst1` | `$DB2INST1_PASSWORD` | `$DB2_DBNAME` (`TESTDB`) | same (stopped) |
| ClickHouse | `http://<host>:8123` | `$CLICKHOUSE_USER` (`default`) | `$CLICKHOUSE_PASSWORD` | `shop` | same (stopped) |
| Nexus | `http://<host>:8081` | `admin` | `$NEXUS_ADMIN_PASSWORD` | repository `hs-raw` | same (stopped) |
| Keycloak (profile `idm`) | `http://<host>:8180` (`KEYCLOAK_PORT`) | admin `$KEYCLOAK_ADMIN_USER` (`admin`, realm `master`); service account client `hs-admin`; demo users | `$KEYCLOAK_ADMIN_PASSWORD`; `$KEYCLOAK_HS_ADMIN_SECRET`; `$KEYCLOAK_DEMO_PASSWORD` | realms `hs-demo`, `hs-other` - see [Keycloak](#keycloak-profile-idm) | `hs-keycloak`, same image, port and values |
| OpenLDAP (profile `idm`) | `ldap://<host>:1389` (`LDAP_PORT`), LDAPS `1636` (`LDAPS_PORT`, the image's self-signed certificate) | `cn=admin,dc=hyperstack,dc=test`; demo users `uid=<name>,ou=<team>,ou=people,…` | `$LDAP_ADMIN_PASSWORD`; `$LDAP_DEMO_PASSWORD` | `dc=hyperstack,dc=test` - see [OpenLDAP](#openldap-profile-idm) | `hs-openldap`, same image, ports and values |
| Samba Active Directory (profile `idm`) | `ldap://<host>:2389` (`AD_LDAP_PORT`), LDAPS `2636` (`AD_LDAPS_PORT`, Samba's self-signed certificate) | `Administrator@ad.hyperstack.test` (or `AD\Administrator`); demo users `<name>@ad.hyperstack.test` | `$AD_ADMIN_PASSWORD`; `$AD_DEMO_PASSWORD` | `dc=ad,dc=hyperstack,dc=test` - see [Samba Active Directory](#samba-active-directory-profile-idm) | `hs-bench-samba-ad-1` (the compose service itself) |
| Metabase (profile `bi`) | `http://<host>:3030` (`METABASE_PORT`) | admin `$METABASE_ADMIN_EMAIL` | `$METABASE_ADMIN_PASSWORD`; an API key in `.state/metabase-api-key` | Sample Database; collection `HyperStack Demo` - see [Metabase](#metabase-profile-bi) | not on the Windows/WSL bench |
| Tableau mock (profile `bi`) | `http://<host>:8280` (`TABLEAU_MOCK_PORT`), REST API `3.23` | `$TABLEAU_MOCK_USER` (`dev`), or the token named `$TABLEAU_MOCK_PAT_NAME` | `$TABLEAU_MOCK_PASSWORD`; `$TABLEAU_MOCK_PAT_SECRET` | sites: the default and `$TABLEAU_MOCK_SITE` (`hs-demo`) - see [Tableau mock](#tableau-mock-profile-bi) | not on the Windows/WSL bench |
| SAS Viya mock (profile `bi`) | `http://<host>:8380` (`SASVIYA_MOCK_PORT`) | `$SASVIYA_MOCK_USER` (`sasdemo`) via OAuth client `$SASVIYA_MOCK_CLIENT` (`sas.cli`, empty secret), or the access token `$SASVIYA_MOCK_TOKEN` | `$SASVIYA_MOCK_PASSWORD` | folders under SAS Content, 3 reports, CAS server `cas-shared-default` - see [SAS Viya mock](#sas-viya-mock-profile-bi) | not on the Windows/WSL bench |
| Grafana (profile `bi`) | `http://<host>:3130` (`GRAFANA_PORT`) | admin `$GRAFANA_ADMIN_USER` (`admin`); service account `hyperstack` (Viewer), token in `.state/grafana-token` | `$GRAFANA_ADMIN_PASSWORD` | data sources TestData and Loki; dashboard `HyperStack Overview` (uid `hs-overview`) - see [Grafana and Loki](#grafana-and-loki-profile-bi) | not on the Windows/WSL bench |
| Grafana Image Renderer (profile `bi`) | `http://<host>:3132` (`GRAFANA_RENDERER_PORT`) | - | no auth | renders a panel's PNG for Grafana, which reaches it at `http://grafana-renderer:8081`; nothing to sign in to | not on the Windows/WSL bench |
| Loki (profile `bi`) | `http://<host>:3131` (`LOKI_PORT`) | - | no auth | 360 log lines, apps `orders`, `payments`, `shipping` | not on the Windows/WSL bench |
| Apache Superset (profile `bi`) | `http://<host>:8188` (`SUPERSET_PORT`) | admin `$SUPERSET_ADMIN_USER` (`admin`) | `$SUPERSET_ADMIN_PASSWORD` | database `Bench Sales`, dashboard `HyperStack Overview` - see [Apache Superset](#apache-superset-profile-bi) | not on the Windows/WSL bench |
| Power BI Report Server mock (profile `bi`) | `http://<host>:8480` (`POWERBIRS_MOCK_PORT`), REST API `/reports/api/v2.0` | `$POWERBIRS_MOCK_USER` (`dev`), HTTP Basic or NTLM | `$POWERBIRS_MOCK_PASSWORD` | folders Sales and Operations - see [Power BI Report Server mock](#power-bi-report-server-mock-profile-bi) | not on the Windows/WSL bench |
| Elasticsearch (profile `elk`) | `http://<host>:9200` (`ELASTIC_PORT`), no TLS | `elastic`, or the API key in `.state/elastic-api-key` | `$ELASTIC_PASSWORD` | indices `hs-logs` 360, `hs-logs-live` 60 (dated in the hour before the seed ran), `hs-orders` 60, `hs-products` 24 - see [Elasticsearch and Kibana](#elasticsearch-and-kibana-profile-elk) | not on the Windows/WSL bench |
| Kibana (profile `elk`) | `http://<host>:5601` (`KIBANA_PORT`) | `elastic` | `$ELASTIC_PASSWORD` | data view `HyperStack logs` | not on the Windows/WSL bench |
| Apache Hop (profile `etl`) | no port: `docker exec` | - | - | Hop's sample projects, in `.state/hop-samples` - see [Apache Hop](#apache-hop-profile-etl) | not on the Windows/WSL bench |
| Hop Server (profile `etl`) | `http://<host>:8182` (`HOP_SERVER_PORT`), web services under `/hop/` | `$HOP_SERVER_USER` (`hop`), HTTP Basic | `$HOP_SERVER_PASSWORD` | project `samples`; one finished pipeline, `add-constants` - see [Hop Server](#hop-server-profile-etl) | not on the Windows/WSL bench |
| k3s (profile `k8s`) | `https://<host>:6443` | context `hs-bench` (client certificate) | `.state/k3s/kubeconfig.yaml`; cluster token `$K3S_TOKEN` | namespaces `shop`, `ops` | did not start (needs `--privileged`); the kit runs it privileged |

The generated tokens differ per installation; the seed that makes each
writes it to `.state/` and prints where: `forgejo-token`, `jenkins-token`,
`redmine-api-key`, `metabase-api-key`, `grafana-token` and
`elastic-api-key` (and, not tokens but credentials all the same, the two
kubeconfigs in `.state/k3s/`).

A `.env` made before 2026-12-27 has no DynamoDB Local keys: copy
`DYNAMO_PORT`, `DYNAMO_REGION`, `DYNAMO_ACCESS_KEY` and
`DYNAMO_SECRET_KEY` from `.env.example` into it (the seed stops without the
last three), then `docker compose up -d dynamo` and
`./seed/seed-all.sh dynamo`.

`.env.example` names every key the bench uses. Some of them are read by
nothing and are there to be looked up: `LDAP_BASE_DN` and `AD_BASE_DN`
(the base a connection in the app takes; each follows from the domain in
the compose file) and, at the end, three empty keys - `ELASTIC_API_KEY`,
`GRAFANA_TOKEN`, `METABASE_API_KEY` - for keeping a copy of the tokens the
seeds generate beside the passwords. `.state/` stays the place the `HS_*`
variables below read them from, because a re-run of a seed may make a new
one.

## What the seeds load

| Service | Data |
|---|---|
| PostgreSQL | `shop`: `customers` 5, `products` 5, `orders` 5, `order_lines` 7, view `order_totals` |
| MySQL | `shop`: `agents` 4, `tickets` 6 (enum priority, a foreign key) |
| MongoDB | `shop.orders` 3, `shop.customers` 1, `shop.invoices` 1,200 (made up; optional and null fields, and one total as text), `shop.all_types` 3 (the first has every type Export, Import and Copy To carry), `catalogue.products` 5 (unique `sku`), `catalogue.reviews` 4, `hstest.orders` (empty) |
| Redis / Valkey | 23 / 11 keys: `app:*`, `cart:*`, `user:*` hashes, `session:*`, `queue:*` lists, `tags:*` sets, `leaderboard` zset, `events` / `events:signup` streams, `alpha`, `zeta` |
| CouchDB | `notes` 3 docs; `orders` 12 docs and the design document `sales`, with the views `by_day` (no reduce), `total_by_status` (`_sum`) and `count_by_month` (`_count`, its key an array to group by level); `orders_copy`, empty, to replicate into - a re-run makes it anew |
| DynamoDB Local | `orders` 24 (key `customer` + `day`, the local index `by_total`, the global `by_status`), `products` 3 (`ALL-TYPES` has every attribute type), `events` 32 of 390 KB each, so that a Scan of it asks first. A re-run makes the three tables anew |
| Cassandra | `shop`: `products` 36, `orders_by_customer` 412 (260 of them customer 42's), `events` 42, `page_views` 6 (counters), `all_types` 4; `audit.changes` 24; `hstest.orders` (empty); logins `dev` and `reader` - see [Cassandra](#cassandra-profile-cassandra) |
| S3 | `hyperstack`: `data.csv`, `docs/{api/b.txt,guides/a.txt,notes.md,readme.txt}`, `images/logo.png`, `src/{lib/c.txt,main.rs}`; `backups` empty |
| SSH / SFTP | in the user's home (`/config`): `hs-sftp/` with `notes.txt`, `rename-me.txt`, `delete-me.txt`, `overwrite-me.txt` and `folder/inside.txt`, for the rename, delete, save-back and new-folder checks. A file is written only when it is missing or changed, so a re-run puts back what a check renamed, deleted or overwrote and touches nothing else |
| Qdrant | `articles` (120 points, dim 4, cosine: three pages of 50), `faces` (1 point, dim 3, euclid) |
| WebDAV | `/documents/plan.md`, `/documents/2026/standup.txt`, `/photos/holiday.jpg`, `/hs-check/`, `/hello.txt` |
| RabbitMQ | exchange `shop` (topic) bound to `orders.created` on `order.*`; queues `demo` (3 ready messages), `orders.created`, `emails.outbound` |
| Kafka | `orders.created` (3 partitions, 12 keyed orders), `payments`, `billing`; group `billing` read 4 and lags 8 |
| Kafka SASL | SCRAM users; `orders` (3 partitions, 6 orders: 4 paid, 2 pending); group `billing` read 2 and lags 4 |
| NATS | stream `ORDERS` (`orders.>`, 9 messages), durable pull consumer `shipper` with nothing delivered |
| MQTT | retained `home/kitchen/temperature`, `home/kitchen/humidity`, `home/garage/door`, `factory/line1/status`, `factory/line2/status` (fault E42), `fleet/truck-7/gps` |
| Forgejo | admin `dev`, repo `dev/demo` with `.forgejo/workflows/build.yml` (`workflow_dispatch` with a choice and a boolean input), branch `dev`, an issue; labels `bug` and `enhancement`; the issue *Cart total is wrong after a coupon* wearing `bug`; branches `coupon-codes` and `search-filters` with one commit each; the open pull request *Add coupon codes* and the draft *WIP: Search filters*, both into `main` and labelled `enhancement`; two commit statuses on the head of `main`, `ci/build` (success) and `ci/lint` (failure), each with a target URL on this Forgejo (`BENCH_HOST`); the runner registered as `hs-runner` (`docker:host`) |
| Jenkins | `unit-tests` built green, `deploy-staging` (parameters ENV, FAIL, STEPS) built red |
| TeamCity | project `Bench`, build configuration `Hello Build` (`GREETING` parameter, a step that prints for five minutes), agent `hs-agent` authorised |
| Redmine | default trackers, statuses and priorities; REST API on, CommonMark; project `demo` with 3 issues |
| PuppetDB fake | `db1.example.com` clean, `staging1.example.com` noop with changes, `web1.example.com` failed (nginx won't start) |
| SQL Server / Oracle / Db2 | the Postgres `shop` tables and rows, in `shop` / schema `APP` / `TESTDB` |
| ClickHouse | `shop.products` (one negative, one zero stock), `shop.events` (48 hourly rows) |
| Nexus | raw hosted `hs-raw` with `docs/readme.txt`; the admin password changed from `admin123` |
| k3s | `shop` and `ops` - see [Kubernetes](#kubernetes-profile-k8s) |
| Keycloak | realms `hs-demo` (25 users, roles, groups, 3 clients, events) and `hs-other` (3 users) - see [Keycloak](#keycloak-profile-idm) |
| OpenLDAP | `dc=hyperstack,dc=test`: 11 people, a service account, 6 groups - see [OpenLDAP](#openldap-profile-idm) |
| Samba Active Directory | `dc=ad,dc=hyperstack,dc=test`: 11 people, a service account, 6 groups of every scope, nested; disabled, locked-out, must-change and expiring accounts - see [Samba Active Directory](#samba-active-directory-profile-idm) |
| Metabase | the first-run setup, an API key, collection `HyperStack Demo` with nine questions and the dashboard `HyperStack Overview` over the Sample Database - see [Metabase](#metabase-profile-bi) |
| Grafana / Loki | the service account `hyperstack` (Viewer) and its token; 360 log lines in Loki over the hour before the run. The data sources and the dashboard are provisioned, not seeded - see [Grafana and Loki](#grafana-and-loki-profile-bi) |
| Superset | database `Bench Sales` (table `sales`, 400 rows), a dataset, five charts, the dashboard `HyperStack Overview` - see [Apache Superset](#apache-superset-profile-bi) |
| Tableau, SAS Viya and Power BI Report Server mocks | nothing: the data is in each `server.py`; the seed signs in and prints what the mock holds |
| Elasticsearch / Kibana | `kibana_system`'s password, a read-only API key, `hs-logs` 360 (dated 2026-11-01 onward), `hs-logs-live` 60 (the hour before the run), `hs-orders` 60, `hs-products` 24, Kibana's data view `HyperStack logs` - see [Elasticsearch and Kibana](#elasticsearch-and-kibana-profile-elk) |
| Hop / Hop Server | Hop's sample project copied to `.state/hop-samples` (354 pipelines, 78 workflows) and one pipeline run locally; on Hop Server the pipeline `add-constants` run once, so the status page lists it as Finished - see [Apache Hop](#apache-hop-profile-etl) |
| Mail catchers | seven sample messages in each of the five - see [Mail catchers](#mail-catchers-profile-mail) |

### TeamCity's first start (by hand, once)

TeamCity's first-start wizard has no REST API, and it includes accepting
JetBrains' licence agreement, so the kit leaves it to you. After `up`, open
`http://<host>:8111`, choose **Proceed**, keep the **internal (HSQLDB)**
database, accept the licence agreement, and create the administrator
`$TEAMCITY_ADMIN_USER` / `$TEAMCITY_ADMIN_PASSWORD` (your `.env` values). Then run
`./seed/seed-teamcity.sh`. Until then the `teamcity` container reports
unhealthy and the seed says what is missing.

The kit's own test did the same steps over HTTP instead: the server started
with `TEAMCITY_SERVER_OPTS=-Dteamcity.startup.maintenance=false` (no
database screen; HSQLDB is created), the licence form posted to
`/showAgreement.html` as the super user (empty user name, the "Super user
authentication token" from `teamcity-server.log` as the password), and the
admin created with `POST /app/rest/users` and the `SYSTEM_ADMIN` role.
Until the licence is accepted, every REST call answers with a redirect to
`/showAgreement.html`.

## Cassandra (profile `cassandra`)

Apache Cassandra `5.0` (5.0.9 when pulled) for the NoSQL activity's
Cassandra / ScyllaDB driver (FEAT-0172 to FEAT-0174): one node, cluster
`hs-bench`, datacenter `dc1`, rack `rack1`, a 512 MB heap (about 0.8 GB in
use, limit 1.5 GB). It has a profile of its own, as `elk` has, so `core`
stays light. It is slow to start: two minutes before CQL answers on the
first start, and the healthcheck (a `cqlsh` query, signed in) allows three.

```bash
docker compose --profile cassandra up -d cassandra
./seed/seed-all.sh cassandra     # or just ./seed/seed-all.sh
```

- **Password authentication is on** (`PasswordAuthenticator` and
  `CassandraAuthorizer`). The image has no environment switch for it, so the
  service's `command` rewrites those two lines of `cassandra.yaml` before the
  image's own entrypoint runs. No TLS; `cqlsh` negotiates native protocol 5.
- **How HyperStack connects:** contact point `<host>`, port 9042, datacenter
  `dc1`, keyspace `shop`, username `$CASSANDRA_USER`, password
  `$CASSANDRA_PASSWORD`.
- **The address the node gives drivers** is `127.0.0.1`
  (`CASSANDRA_BROADCAST_RPC_ADDRESS`, a default in the compose file;
  `.env.example` lists it commented out). A driver reads the node's address from the node itself
  after the first connect; left to the image it is the container's own
  address, which Windows cannot reach, so the connect failed. To use the
  bench from another machine, start the service with
  `CASSANDRA_BROADCAST_RPC_ADDRESS=<this host's address>` in the
  environment. Changing it recreates the container; the data and roles stay
  on the `cassandra-data` volume.
- **Live test variable:**
  `HS_CASSANDRA=<host>:9042:$CASSANDRA_USER:$CASSANDRA_PASSWORD:shop`
  (host:port:user:password:keyspace, like `HS_PG`). The live tests write to
  the keyspace `hstest` only.
- **The superuser** is created by the first start as `cassandra` with the
  image's default password; the seed changes it to
  `$CASSANDRA_ADMIN_PASSWORD` on its first run. Changing that key in `.env`
  afterwards locks the seed out (change it back, or `ALTER ROLE cassandra`
  by hand); a changed `CASSANDRA_PASSWORD` or `CASSANDRA_READER_PASSWORD` is
  applied by the next run.
- **Not enabled** (Cassandra 5.0's defaults, left alone): materialized views
  (`CREATE MATERIALIZED VIEW` answers "Materialized views are disabled"),
  SASI indexes and user-defined functions. So the tree shows no view here.

| Login | Password | May |
|---|---|---|
| `$CASSANDRA_USER` (`dev`) | `$CASSANDRA_PASSWORD` | everything on `shop` and `hstest`; `SELECT` on `audit`, where a write is refused |
| `reader` | `$CASSANDRA_READER_PASSWORD` | `SELECT` on `shop` and `audit`; every write is refused (`Unauthorized`: "User reader has no MODIFY permission on …") |
| `cassandra` | `$CASSANDRA_ADMIN_PASSWORD` | the superuser; the seed and the healthcheck sign in as it |

Every login reads `system_schema`, `system.local` and `system.peers` without a
grant, so the tree lists all eight keyspaces (the five `system*` ones
included); `system_auth` is refused to the two ordinary logins, and
`LIST ROLES` shows each only itself.

What the seed loads (`seed/data/cassandra/schema.cql` and `data.cql`, run with
`cqlsh -f` inside the container, where the folder is mounted at `/hs-seed`):

| Table | Rows | Shape |
|---|---|---|
| `shop.products` | 36 | `id uuid` key; text, int, bigint (one above 2^32), decimal, double, boolean, timestamp, date, inet (IPv4 and IPv6), blob (one of 2048 bytes), `list<text>`, `set<text>`, `map<text, int>` and the frozen user-defined type `dimensions`; `description`, `thumbnail`, `images`, `dimensions` and `discontinued_on` are null in some rows. Indexes: `products_category_idx` (legacy), `products_tags_idx` (a collection's values), `products_stock_sai` (storage-attached, `USING 'sai'`) |
| `shop.orders_by_customer` | 412 in 6 partitions | key `((customer_id), placed_at DESC, order_id)`, static `customer_name` and `customer_tier`. **Customer 42 holds 260 rows** (two full 100-row pages and a third); 7 has 60, 13 has 45, 21 has 30, 99 has 15, 5 has 2. `WHERE status = 'paid'` is the filter the server refuses without `ALLOW FILTERING` |
| `shop.events` | 42 in 3 partitions (`checkout` 20, `signup` 12, `inventory` 10) | clustered by a `timeuuid`, newest first; the newest `checkout` row is written with a five-year TTL (`ttl(payload)` is a number there, null elsewhere) |
| `shop.page_views` | 6 | counters `views` and `unique_visitors`; `docs` `/api` has 5 000 000 000 views |
| `shop.all_types` | 4 | one column per CQL type: ascii, bigint, blob, boolean, date, decimal, double, duration, float, inet, int, smallint, text, time, timestamp, timeuuid, tinyint, uuid, varchar, varint, list, set, map, tuple, the UDT, a frozen list and a map of lists. Row 1 typical values, row 2 the extremes (an empty string and blob, 30-digit varint and decimal, nanosecond time, a null inside the tuple and the UDT), row 3 nothing but its key, row 4 `NaN` and `-Infinity`, which JSON cannot hold |
| `audit.changes` | 24 in 3 daily partitions | keyspace on `NetworkTopologyStrategy` (`dc1: 1`); key `((day), at DESC, id)`, a `map<text, text>` |
| `hstest.orders` | 0 | key `((customer_id), order_id)`: for the live tests' own rows |

A re-run is safe: the schema is `IF NOT EXISTS`, every row has a fixed key
(so the rows are written again, never added to; a seeded row edited in the app
goes back to its seeded values, the TTL starts over), and the counters, which
can only be added to, are loaded only while `page_views` is empty. Cassandra 5
refuses a role's second password change within five seconds ("can only be
changed every 5000ms"), which is why the seed creates a missing login and
alters an existing one only when it no longer signs in, never both. To start
over: `docker compose rm -sf cassandra && docker volume rm
hs-bench_cassandra-data`.

## Kubernetes (profile `k8s`)

A single-node k3s (`rancher/k3s:v1.37.2-k3s1`, the k3s `stable` channel's
release on 2026-11-08) for the Containers activity's Kubernetes views. It
runs privileged (k3s runs containerd and the kubelet inside the container)
and needs about 0.8-1 GB once the demo workloads are up.

```bash
docker compose --profile k8s up -d
./seed/seed-all.sh k8s          # or just ./seed/seed-all.sh
```

The seed waits for the node to be Ready, applies `seed/data/k8s/*.yaml` with
`kubectl apply`, and writes two kubeconfigs with the cluster, user and
context all named `hs-bench`:

| File | Server | Use it from |
|---|---|---|
| `.state/k3s/kubeconfig.yaml` | `https://$BENCH_HOST:$K3S_PORT` (default 6443) | other machines (your Windows box) |
| `.state/k3s/kubeconfig-local.yaml` | `https://127.0.0.1:$K3S_PORT` | the Linux box itself |

A re-run creates nothing new and restarts nothing. kubectl still prints
`statefulset.apps/cache configured` each time, a known client-side apply
quirk with `volumeClaimTemplates`: `kubectl diff` is empty and the pod is
not replaced.

The API server's certificate carries `BENCH_HOST` as a SAN (`--tls-san`),
so TLS verifies for that name. If you change `BENCH_HOST`, recreate k3s
(`docker compose --profile k8s up -d --force-recreate k3s`) and run the seed
again. The kubeconfig holds a client certificate and key: treat it as a
credential (it stays in `.state/`, which is gitignored).

**In HyperStack:** copy `kubeconfig.yaml` to the Windows machine (for
example into the data folder, so the profile stores a relative path). Then,
in the Containers activity (or Settings → Containers → Container List), use
**Add** → **Kubernetes**: set **kubeconfig File** to that path, **Context**
to `hs-bench`, and **Default Namespace** to `shop`. The file is read where
it is, not copied into the vault (docs/tools/containers.md §10.2); **Paste
kubeconfig** is the alternative when you want the document in the vault.

What the cluster holds:

| Namespace | Object | State |
|---|---|---|
| `shop` | Deployment `shop-web` (nginx:alpine, 2 replicas, readiness probe) + Service | 2/2 Running |
| `shop` | StatefulSet `cache` (redis:7-alpine, 1 replica) + headless Service, PVC `data-cache-0` (64Mi, `local-path`) | Running, PVC Bound |
| `shop` | Pod `ticker` (busybox) logging a line every 3 s at INFO/DEBUG/WARN | Running - for log follow and exec |
| `shop` | Job `db-migrate` | Completed |
| `shop` | CronJob `nightly-report` (`0 2 * * *`) | scheduled, no runs yet |
| `shop` | ConfigMap `shop-config`, Secret `shop-secrets` (the dummy value `demo-not-secret`) | - |
| `ops` | Deployment `crash` (exits 1 after logging an ERROR line) | CrashLoopBackOff, for the Problems inbox (`kubectl get pods` prints the last exit, `Error`, between restarts) |
| `ops` | Deployment `pull` (image `busybox:0.0.0-does-not-exist`) | ImagePullBackOff / ErrImagePull |

Every container requests at most 5m CPU and 16Mi memory. To start over:
`docker compose rm -sf k3s && docker volume rm hs-bench_k3s-data`.

## Keycloak (profile `idm`)

Keycloak `26.8.2` (`quay.io/keycloak/keycloak`) for the IDM activity, in
`start-dev` mode: plain HTTP and an embedded H2 database in the
`keycloak-data` volume. That is fine for a bench and wrong for anything
else. It needs about 0.6 GB (limit 1 GB). Only the HTTP port is published;
the management port 9000 (health, used by the healthcheck) stays inside,
because 9000 on the host is S3's.

```bash
docker compose --profile idm up -d
./seed/seed-all.sh keycloak     # or just ./seed/seed-all.sh
```

- **Admin console:** `http://<host>:8180/admin/` as `$KEYCLOAK_ADMIN_USER`
  (`admin`) / `$KEYCLOAK_ADMIN_PASSWORD` in realm `master`. That bootstrap
  admin is created on the first start only: changing the password in `.env`
  later does not change it (change it in the console, or `down -v`).
- **How HyperStack connects** (the service account, no user password):
  base URL `http://<host>:8180`, auth realm `hs-demo`, grant
  `client_credentials`, client id `hs-admin`, client secret
  `$KEYCLOAK_HS_ADMIN_SECRET`. The token comes from
  `/realms/hs-demo/protocol/openid-connect/token`; the Admin REST API is
  `/admin/realms/hs-demo/...`. The client has these `realm-management`
  roles: `view-realm`, `view-users`, `query-users`, `manage-users`,
  `query-groups`, `view-clients`, `query-clients`, `manage-clients`,
  `view-events`, `manage-events`. It manages `hs-demo` only; for
  `hs-other` (or every realm) log in as the master admin with `admin-cli`.
- **Keycloak 26.8 checks the admin API token's audience:** a service
  account also needs the realm's `kc-admin-api` client scope, or every
  admin call answers 401 even with the right roles. The seed adds it to
  `hs-admin` as a default scope.
- **Live test variable:** `HS_KEYCLOAK=http://<host>:8180` (with the
  values above for the realm, client and secret).

What the seed loads (all through `kcadm.sh` inside the container; the data
is `seed/data/keycloak/*.json`, with the password and secret filled in from
`.env`):

| Realm | Object | Contents |
|---|---|---|
| `hs-demo` | Realm roles | `viewer`, `editor`, `admin`; composite `power-user` (viewer, editor, `orders-api` `orders:read` and `orders:write`) |
| `hs-demo` | Groups | `engineering` (viewer, `orders:read`) > `backend` (`orders:write`), `frontend`; `support` (`orders:read`); `contractors`; each with a `costCentre` attribute |
| `hs-demo` | Users | 25, `<first>.<last>@hs-demo.test`, attributes `department` and `employeeId` (`E1001`...), password `$KEYCLOAK_DEMO_PASSWORD`; disabled: `erin.lopez`, `mallory.brown`, `peggy.moore`; required actions: `heidi.patel`, `yara.hughes` (UPDATE_PASSWORD), `olivia.taylor` (VERIFY_EMAIL), `quentin.clark` (both); in groups and with realm roles, `trent.walker` with `orders-api` client roles directly |
| `hs-demo` | Clients | `web-app` (public, standard flow and direct access grants, redirect URIs `http://localhost:3000/*`, `http://127.0.0.1:5173/*`); `orders-api` (confidential, client roles `orders:read`, `orders:write`); `hs-admin` (confidential, service account) |
| `hs-demo` | Events | login and admin events on (admin events with representation), kept 30 days; SSO sessions idle a week |
| `hs-demo` | Sessions and events | on the first run, password grants through `web-app` for 7 users (7 sessions, 7 `LOGIN`) and three failures: a wrong password (`dave.kim`), a disabled user (`mallory.brown`), a required action (`heidi.patel`) |
| `hs-other` | Users | `oscar.diaz`, `paula.ross`, `sam.ortiz` (role `member`, group `staff`), same password |

Unmanaged user attributes are allowed in both realms (the declarative user
profile would drop `department` and `employeeId` otherwise). A re-run
imports with `ifResourceExists=SKIP`, so nothing is duplicated and nothing
already there is changed, except that the realm settings, `hs-admin`'s
roles, scope and secret are applied again. The logins run only while
`web-app` has no sessions, so a re-run adds neither sessions nor events.


## OpenLDAP (profile `idm`)

OpenLDAP (`osixia/openldap:1.5.0`) for the IDM activity's LDAP provider
(FEAT-0117). `LDAP_DOMAIN=hyperstack.test` makes the base
`dc=hyperstack,dc=test` and the admin `cn=admin,dc=hyperstack,dc=test`;
636 serves LDAPS with the image's own self-signed certificate. About
50 MB (limit 256 MB).

```bash
docker compose --profile idm up -d
./seed/seed-all.sh ldap     # or just ./seed/seed-all.sh
```

- **How HyperStack connects:** URL `ldap://<host>:1389`, bind DN
  `cn=admin,dc=hyperstack,dc=test`, password `$LDAP_ADMIN_PASSWORD`, users
  base `ou=people,dc=hyperstack,dc=test`, groups base
  `ou=groups,dc=hyperstack,dc=test`. For LDAPS, `ldaps://<host>:1636` with
  Verify TLS off (or the image's CA as the CA file).
- **Live test variables:** `HS_LDAP=ldap://<host>:1389` and
  `HS_LDAP_PASSWORD=$LDAP_ADMIN_PASSWORD`.
- **No `memberOf`:** this image does not maintain the overlay by default,
  so the provider finds a user's groups by searching the groups for the
  user's DN (and a posix group for the uid). That works on every server.

What the seed loads (`seed/data/ldap/seed.ldif`; the demo password is hashed
inside the container, `{SSHA}`, before it is loaded):

| Where | Contents |
|---|---|
| `ou=people` | `ou=engineering` (ada, alan, grace, linus, margaret, ken, dennis), `ou=support` (barbara, edsger, frances), and tim directly under `ou=people`; `inetOrgPerson` with mail, given name, surname and some titles |
| `ou=service` | `ci-bot`, outside the users base on purpose |
| `ou=groups` | `backend` and `frontend` (`groupOfNames`); `engineering` nesting both plus grace; `support`; `admins` (`groupOfUniqueNames`: grace, barbara); `developers` (`posixGroup`, `memberUid` ada and linus) |

## Samba Active Directory (profile `idm`)

Samba 4.15 as an Active Directory domain controller
(`nowsci/samba-domain:20261201025201`) for the IDM activity's Active
Directory mode (FEAT-0118). The domain is `AD.HYPERSTACK.TEST` (NetBIOS
`AD`), the base `dc=ad,dc=hyperstack,dc=test`, the admin `Administrator`.
636 serves LDAPS with Samba's own self-signed certificate; plain 389 takes
a simple bind too (`INSECURELDAP`), so the app's refusal to reset a
password without TLS can be seen. Only the two LDAP ports are published:
no Kerberos, DNS or SMB on the host. The container runs with `SYS_ADMIN`
(the sysvol's extended attributes), not privileged. About 230 MB once
warm (limit 768 MB); the first start provisions the domain in about a
minute.

```bash
docker compose --profile idm up -d
./seed/seed-all.sh ad       # or just ./seed/seed-all.sh
```

- **How HyperStack connects:** URL `ldaps://<host>:2636` with Verify TLS
  off (or `ldap://<host>:2389`), bind `Administrator@ad.hyperstack.test`,
  password `$AD_ADMIN_PASSWORD`, base `dc=ad,dc=hyperstack,dc=test`.
- **Live test variables:** `HS_AD=ldaps://<host>:2636` and
  `HS_AD_PASSWORD=$AD_ADMIN_PASSWORD` (`tool-idm`'s `tests/ad_live.rs`,
  which does not verify the self-signed certificate). The test locks its
  own throwaway user with six wrong passwords and unlocks it.
- **The admin password** is set when the domain is first provisioned.
  Changing `AD_ADMIN_PASSWORD` afterwards does nothing; remove the two
  `samba-ad-*` volumes to provision again. It needs upper and lower case
  and a digit, and no spaces or shell characters.
- **Lockout:** five wrong passwords lock an account for 30 minutes (the
  seed sets this). A test that tries a wrong password five times locks
  its user.
- **`memberOf` is maintained**, and the in-chain filter
  (`memberOf:1.2.840.113556.1.4.1941:=<group DN>`) answers nested
  membership: `All Staff` gives 11 users and 4 groups.

What the seed loads (`seed/seed-ad.sh`, through `samba-tool` on the
server's own database; the demo password goes to its prompt over stdin):

| Where | Contents |
|---|---|
| `OU=People` | `OU=Engineering` (ada, alan, grace, linus, margaret, ken, dennis), `OU=Support` (barbara, edsger, frances), and tim directly under `OU=People`; each with `sAMAccountName`, `userPrincipalName`, mail, given name, surname and some titles |
| `OU=Service` | `ci-bot`, password never expires |
| Account states | dennis disabled; edsger locked out (locked again by a re-run once the 30 minutes pass); tim must change the password at next logon; frances' account expires 90 days after seeding |
| `OU=Groups` | `Backend` and `Frontend` (global security); `Engineering` (universal security) nesting both plus grace; `Support` (global security); `HS Admins` (domain local security: grace, barbara); `All Staff` (universal distribution) nesting `Engineering`, `Support` and tim |

## Metabase (profile `bi`)

Metabase `v0.52.4` (`metabase/metabase`) for the Analytics activity, with its
application database in the embedded H2 file in the `metabase-data` volume:
fine for a bench, wrong for anything else. It needs about 0.8 GB (limit
1.5 GB) and 60-90 seconds to start.

```bash
docker compose --profile bi up -d metabase
./seed/seed-all.sh metabase     # or just ./seed/seed-all.sh
```

The seed (`seed/seed-metabase.sh`, needs `python3` beside `curl`) finishes
the first-run setup, creates an **API key** for the Administrators group and
loads mock data over Metabase's built-in **Sample Database**. A re-run skips
what exists; to start over, remove just Metabase's own container and volume
(`docker compose rm -sf metabase`, then `docker volume rm
<project>_metabase-data`), never `down -v`, which would drop every volume of
the project.

- **Sign in:** `http://<host>:3030` as `$METABASE_ADMIN_EMAIL`
  (`admin@hyperstack.test`) / `$METABASE_ADMIN_PASSWORD`. In HyperStack:
  Settings → Analytics → Add BI Server, **Password** with those, or
  **API Key** with the contents of `.state/metabase-api-key` (Metabase shows
  a key only once; the seed saves it there).
- **Mock data**, collection **HyperStack Demo**: *Orders table*, *Orders per
  month* (line), *Orders per month (area)*, *Orders by category* (bar),
  *Orders by category (row)*, *Share of orders by category* (pie), *Orders in
  total* (scalar), *Revenue per month* (combo), *Big orders (native)* (a SQL
  question with a `min_total` template tag), and the dashboard **HyperStack
  Overview** with two tabs (Overview, Detail) and a Category filter.
- **Version:** v0.52.4 is the newest the Analytics activity is tested
  against (v0.48 is the oldest); to try another, change the image tag in
  `docker-compose.yml` and start with a fresh volume (as above).

## Tableau mock (profile `bi`)

Tableau Server is licensed and has no public container, so the kit ships a
**mock of its REST API** (`mock/tableau/server.py`, plain Python on
`python:3.12-alpine`, 64 MB): enough for a read-only client to be built and
tested against, not the product. It answers `serverinfo` (version
`2024.2.0`, REST API `3.23`), `auth/signin` and `signout`, and under
`/api/3.23/sites/<site>/`: projects, workbooks (with their views), views (a
PNG picture and CSV data per view), data sources, extract refresh tasks and
jobs, with `pageSize` / `pageNumber`.

```bash
docker compose --profile bi up -d tableau-mock
```

Nothing to load: the data is in the script, and `./seed/seed-all.sh tableau` signs in by password and by token and prints what it holds (projects Sales and Operations,
workbooks Regional Sales and Order Fulfilment, three views, two data
sources, two extract tasks, one failing extract job). HyperStack's Tableau
provider (FEAT-0131) is built against it: `tool-analytics`'s `tableau_live`
test walks projects, workbooks, views, a picture, the data, the tasks and the
jobs by password and by token.

- **Sign in** with the user `$TABLEAU_MOCK_USER` and
  `$TABLEAU_MOCK_PASSWORD`, or with a **personal access token**: name
  `$TABLEAU_MOCK_PAT_NAME`, secret `$TABLEAU_MOCK_PAT_SECRET`. The site is
  `$TABLEAU_MOCK_SITE` (`hs-demo`) or empty for the default site; any other
  site, and any wrong credential, answers 401 in Tableau's error shape.
- Ask for JSON (`Accept: application/json`); the mock does not speak XML.
- It checks only the credentials and the `X-Tableau-Auth` token; `Get View` (`views/<id>`) is answered too. A real
  Server's permissions and `Refresh Now` are not modelled; a `vf_<field>=<value>`
  filter narrows a view's CSV data to the rows whose column equals the value
  (the picture is the same canned PNG either way).

## SAS Viya mock (profile `bi`)

SAS Viya is licensed and has no public container, so the kit ships a **mock
of its REST API** (`mock/sasviya/server.py`, plain Python on
`python:3.12-alpine`, 64 MB), for the Analytics activity's SAS Viya provider
to be built and tested against; it is not the product. It answers SAS Logon's
`POST /SASLogon/oauth/token` (the `password` and `refresh_token` grants, for
the OAuth client in `.env`), `/identities/users/@currentUser`, folders and
their members (`/folders/folders/@rootFolder/members`), reports and a name
search (`/reports/reports?filter=contains(name,'…')`), the Report Images
service (`POST /reportImages/jobs` answers `running` on the first read and
`completed` on the next, then `…/images/0` is a PNG), CAS libraries, tables,
columns and a row preview (`/casManagement/…`, `/casRowSets/…`), and
`/jobExecution/jobs` with one failed job.

```bash
docker compose --profile bi up -d sasviya-mock
```

Nothing to load: the data is in the script, and `./seed/seed-all.sh sasviya` signs in through the client and prints what it holds (folders `Public` > `Sales` and
`My Folder`, the reports Revenue by Region, Customer Churn and Scratch
Report, caslibs `Public` and `Samples` with the tables ORDERS, CUSTOMERS
and CARS).

- **Sign in** as `$SASVIYA_MOCK_USER` with `$SASVIYA_MOCK_PASSWORD` through
  the client `$SASVIYA_MOCK_CLIENT` (secret empty), or paste
  `$SASVIYA_MOCK_TOKEN` as an access token.
- It checks only the client, the credentials and the bearer token; the real
  product's permissions, report sections and CAS sessions are not modelled.
- The endpoint shapes follow SAS's REST API reference and are unconfirmed
  against a real Viya; a difference found on the first real server is
  fixed in the provider and here.

## Grafana and Loki (profile `bi`)

The real **Grafana** `11.3.0`, **Loki** `3.2.0` and Grafana's **Image
Renderer** `3.11.0` for the Analytics activity's Grafana provider and the
Logs activity's Grafana source (FEAT-0135, FEAT-0136, FEAT-0145). Grafana
needs about 0.2 GB (limit 384 MB), Loki about 0.15 GB, the renderer about
0.5 GB. The renderer is what a panel's **Open Picture** fetches
(`/render/d-solo/...`, on `GRAFANA_RENDERER_PORT`, default 3132); Grafana
reaches it at `http://grafana-renderer:8081`.

```bash
docker compose --profile bi up -d loki grafana grafana-renderer
./seed/seed-all.sh grafana      # or just ./seed/seed-all.sh
```

Grafana is **provisioned** from `config/grafana/`: the data sources
**TestData** (Grafana's built-in series generator, no metrics server needed)
and **Loki**, and the dashboard **HyperStack Overview** in the folder
*HyperStack Demo*, with a panel of each kind the Analytics activity draws:
time series, stat, gauge, bar gauge, bar chart, table, pie chart, logs, and a
heatmap (a kind the activity opens in the browser instead), plus two template
variables (`series`, `app`). The seed (`seed/seed-grafana.sh`, needs `python3`)
creates the service account **hyperstack** (role Viewer) with a token saved in
`.state/grafana-token` (Grafana shows a token only once) and pushes 360 log
lines to Loki over the last hour: apps `orders`, `payments` and `shipping`,
levels `info`, `warn` and `error`, label `env=bench`. A re-run skips what
exists.

- **Sign in** at `http://<host>:3130` as `$GRAFANA_ADMIN_USER` /
  `$GRAFANA_ADMIN_PASSWORD`. In HyperStack: a `grafana` connection with the
  token in `.state/grafana-token` (Service Account Token), or the admin
  username and password.
- **Logs**: the Loki data source's uid is `loki`; `{app="orders"} |= "ERROR"`
  is a query that returns lines. Through Grafana's query API the lines come
  back as a data frame with the fields `labels`, `Time`, `Line`, `tsNs` and
  `labelTypes`.
- Loki is also reachable directly on `$LOKI_PORT` for checking what Grafana
  returns; HyperStack reads it through Grafana.

## Apache Superset (profile `bi`)

The real **Apache Superset** `4.1.1` (`apache/superset`) for the Analytics
activity's Superset provider (FEAT-0134), with its metadata in the embedded
SQLite file in the `superset-data` volume: fine for a bench, wrong for
anything else. It needs about 1 GB (limit 1.5 GB) and 1-2 minutes to start the
first time (the container runs `db upgrade`, creates the admin and runs
`superset init`). `config/superset/superset_config.py` is **bench-only**: CSRF
is off, so the seed can use the API with a bearer token alone, and the secret
key is `$SUPERSET_SECRET_KEY`.

```bash
docker compose --profile bi up -d superset
./seed/seed-all.sh superset     # or just ./seed/seed-all.sh
```

The seed (`seed/seed-superset.sh`, needs `python3`) makes a SQLite file inside
the container with a `sales` table (400 rows: day, region, category, amount,
qty), adds it as the database **Bench Sales** with a dataset, five charts and
the dashboard **HyperStack Overview**:

| Chart | Kind (`viz_type`) |
|---|---|
| Sales table | `table` |
| Revenue by month | `echarts_timeseries_line` |
| Revenue by category | `echarts_timeseries_bar` |
| Orders by region | `pie` |
| Orders in total | `big_number_total` |

Charts are saved the way the UI saves them, **with a query context**: a chart
created over the API without one answers `GET /api/v1/chart/{id}/data/` with
"Chart has no query context saved". A re-run skips what exists; to start over
remove the Superset container and its volume (`docker compose rm -sf
superset`, then `docker volume rm <project>_superset-data`), never `down -v`.

- **Sign in** at `http://<host>:8188` as `$SUPERSET_ADMIN_USER` /
  `$SUPERSET_ADMIN_PASSWORD`; in HyperStack a `superset` connection with those
  (provider `db`).

## Power BI Report Server mock (profile `bi`)

Power BI Report Server is a licensed Windows Server product with no container,
so the kit ships a **mock of its REST API v2.0** (`mock/powerbirs/server.py`,
Python on `python:3.12-alpine`, 64 MB) for the Analytics activity's provider
(FEAT-0137) to be built against; it is not the product. It answers, under
`/reports/api/v2.0`, `System` (`Microsoft Power BI Report Server`
`15.0.1115.172`), `Folders`, `CatalogItems`, `Folders({id})/CatalogItems`,
`PowerBIReports`, `Reports`, `Kpis`, `DataSources` (a connection string with a
password in it, for the client to mask) and `CacheRefreshPlans` in OData's
`{"value": [...]}` shape with `$top`, `$skip`, `$filter=contains(Name,'x')` and
`$count`, and `Reports({id})/Export/IMAGE` (a PNG) and `.../CSV` for the two
paginated reports; a `.pbix` has no export and answers 400, as the spec says.

```bash
docker compose --profile bi up -d powerbirs-mock
```

Nothing to load: the data is in the script, and `./seed/seed-all.sh powerbirs` signs in and prints what it holds. **Sign in** with HTTP Basic as `$POWERBIRS_MOCK_USER` /
`$POWERBIRS_MOCK_PASSWORD`, or by **NTLM** with any domain user and that
password: the mock answers the client's Type 1 with the documented MS-NLMP
§4.2.4.3 challenge and accepts any Type 3, so the handshake (ADR-036) is
exercised without a domain (`POWERBIRS_MOCK_NTLM=0` turns the challenge off
and leaves Basic only). Either way it checks only the credentials; the shapes
follow the REST API reference and are unconfirmed against a real server.

## Elasticsearch and Kibana (profile `elk`)

For the ELK phase (`docs/10-depth-programme.md`, phase M): **Elasticsearch
8.15.3** as a single node with basic auth on plain HTTP, and **Kibana** beside
it. Elasticsearch has a 512 MB heap (limit 1.2 GB), Kibana a limit of 1.4 GB.

```bash
docker compose --profile elk up -d elasticsearch kibana
./seed/seed-all.sh elasticsearch     # or just ./seed/seed-all.sh
```

The seed (`seed/seed-elasticsearch.sh`, needs `python3`) gives Kibana's
`kibana_system` account `$KIBANA_SYSTEM_PASSWORD` (so Kibana, which restarts
until it can sign in, comes up), writes a **read-only API key** over `hs-*` to
`.state/elastic-api-key` (Elasticsearch shows a key only once: the saved key
is kept while it still signs in, and only when it does not does the seed make
a new one and invalidate the old), and loads four indices with fixed ids, so
a re-run overwrites, never duplicates:

| Index | Documents | Shape |
|---|---|---|
| `hs-logs` | 360 lines over 2026-11-01 onward | `@timestamp` date, `app` (orders / payments / shipping), `level` (DEBUG to ERROR), `message` text, `host`, `trace_id` |
| `hs-logs-live` | 60 lines over the hour before the seed ran | the same mapping as `hs-logs` |
| `hs-orders` | 60 | `order_id`, `customer`, nested `items` (`sku`, `qty`), `total`, `status`, `created` |
| `hs-products` | 24 | `sku`, `name` text, `category`, `price`, `stock`, `tags` |

**The 60 lines of `hs-logs-live` move with each run.** They have the ids
`log-live-00` to `log-live-59` and are dated one a minute over the hour
before the seed ran, so a source on the pattern `hs-logs*` is not empty on a
default time range (the last hour, the last 24 hours) right after seeding; a
re-run writes the same 60 ids with new times, and a day later they are old
again until the next run. They are in an index of their own because the live
tests pin `hs-logs` itself: 360 documents, the newest `log-0359`
(`hs-core`'s and `tool-logs`' `elastic_live`). `hs-logs` alone still opens
empty on the last 24 hours and is read with Load Older.

With Kibana up it also creates the data view `HyperStack logs`. In
HyperStack, an `elasticsearch` connection: `http://<host>:9200`, user `elastic`
and `$ELASTIC_PASSWORD`, or the API key. For the live test:
`HS_ELASTIC=http://<host>:9200|elastic|$ELASTIC_PASSWORD`, and
`HS_ELASTIC_API_KEY` with the key from `.state/elastic-api-key` for the reads
made with it (`cargo test -p hs-core --test elastic_live`), and `HS_KIBANA` with
Kibana's address (`http://<host>:5601`) for its saved objects, read with the
`HS_ELASTIC` password; the seed's API key holds no Kibana privilege, so Kibana
answers it with no saved object. To start over,
remove just these two services and the volume: `docker compose rm -sf
elasticsearch kibana && docker volume rm <project>_elastic-data`.

## Apache Hop (profile `etl`)

For the ETL activity (`docs/tools/etl.md`). Phase 1 needs no server: it reads
`.hpl` and `.hwf` files. This service gives the **real Hop 2.20.0** to take
them from and to run them: its image's entrypoint runs one pipeline and exits,
so the compose service keeps it alive (`sleep infinity`).

```bash
docker compose --profile etl up -d hop
./seed/seed-all.sh hop               # or just ./seed/seed-all.sh
```

The seed (`seed/seed-hop.sh`) copies Hop's own **sample project** out of the
image to `.state/hop-samples` (pipelines, workflows and metadata: the files
the activity's phase 1 is exercised against; they carry the Apache licence
headers, which must stay if they are committed as fixtures, with their
provenance beside them) and runs one sample pipeline with `hop-run.sh` to show
the runtime works.

## Hop Server (profile `etl`)

For the ETL activity's phase 2 (FEAT-0142): a **Hop Server** on the same
`apache/hop:2.20.0` image, started the image's own way - with no
`HOP_FILE_PATH` its entrypoint writes a server config from `HOP_SERVER_*` and
runs `hop-server.sh` - with HTTP Basic authentication and the image's own
`samples` project enabled. About 0.45 GB (limit 0.9 GB), ten seconds to
start.

```bash
docker compose --profile etl up -d hop-server
./seed/seed-all.sh hop               # or just ./seed/seed-all.sh
```

- **Address:** `http://<host>:8182` (`HOP_SERVER_PORT`; the server listens
  on 8080 inside the container, which is taken on the host). User
  `$HOP_SERVER_USER` (`hop`), password `$HOP_SERVER_PASSWORD`. Without
  them every call answers 401.
- **Status:** `GET /hop/status/?xml=Y` (or `?json=Y`) lists the server's
  pipelines and workflows with their state; `GET
  /hop/pipelineStatus/?name=add-constants&json=Y` is one pipeline with its
  log. These are the released `/hop/...` web services; this version
  answers 404 on `/hop/api/v1/`.
- **What the seed does:** it writes a server metadata object `hs-bench` and
  a **remote pipeline run configuration** `hs-remote` into the container's
  copy of the samples project, and runs `transforms/add-constants.hpl` with
  `hop-run.sh --runconfig=hs-remote`, which registers, prepares and starts
  the pipeline on the server through its own servlets
  (`/hop/registerPipeline` and the prepare and start calls after it), and
  polls it to the end. The status page
  then lists `add-constants` as **Finished**. The user and the password
  reach `hop-run` as system properties from the container's environment;
  neither is written to a file. The run's output is in
  `.state/hop-server-run.log`.
- **Runs live in memory:** a restart empties the status page and the next
  seed run fills it again; while `add-constants` is listed as Finished the
  seed leaves the server alone, so a re-run adds nothing.
- **Live test variable:**
  `HS_HOP=http://$HOP_SERVER_USER:$HOP_SERVER_PASSWORD@<host>:8182`
  (`http://<user>:<password>@127.0.0.1:<port>`), read by
  `cargo test -p tool-etl --test hop_server_live` (FEAT-0142): Test
  Connection, a run of `add-constants` with its log, a stop of
  `delay-row-basic`, a wrong password and a missing file.

## Log servers (profile `logs`)

Two web servers over the same folder, `fixtures/logs`, for the Logs
activity's HTTP Server source (`docs/tools/logs.md` §22). No sign-in, and
the folder is mounted read-only; nothing is seeded.

| Service | Image | Address | Byte ranges |
|---|---|---|---|
| logs-http | `python:3.12-alpine`, running `python -m http.server` | `http://<host>:9000/` (`$LOGS_HTTP_PORT`) | no: every read downloads the whole file |
| logs-nginx | `nginx:alpine` with `autoindex` (`config/logs-nginx/default.conf`) | `http://<host>:9001/` (`$LOGS_NGINX_PORT`) | yes: only the lines asked for are downloaded |

```bash
docker compose --profile logs up -d
```

- In HyperStack: Logs, Add Source, **HTTP Server**, the address above (or a
  file under it, such as `http://<host>:9001/app.log`), Test Connection,
  Open.
- To watch Follow, append a line to a file in `fixtures/logs` on the host;
  both servers read the folder as it is.
- **9000 is also S3's default port** (`S3_PORT`, profile `core`). When both
  profiles are up, change one of the two in `.env`.

## Mail catchers (profile `mail`)

The Email activity's five SMTP catchers (`docs/tools/email.md` §8.4), all
running together, each on its own web (API) port and SMTP port:

| Service | Image | Web / API | SMTP | Live test variable |
|---|---|---|---|---|
| Mailpit | `axllent/mailpit:v1.34` | `$MAILPIT_PORT` (8025) | `$MAILPIT_SMTP_PORT` (1025) | `HS_MAILPIT=http://<host>:8025` |
| MailCatcher | `sj26/mailcatcher:v0.11.0` | `$MAILCATCHER_PORT` (1080) | `$MAILCATCHER_SMTP_PORT` (1026) | `HS_MAILCATCHER=http://<host>:1080` |
| MailHog | `mailhog/mailhog:v1.0.1` | `$MAILHOG_PORT` (8026) | `$MAILHOG_SMTP_PORT` (1027) | `HS_MAILHOG=http://<host>:8026` |
| smtp4dev | `rnwood/smtp4dev:v3` | `$SMTP4DEV_PORT` (5080) | `$SMTP4DEV_SMTP_PORT` (2525) | `HS_SMTP4DEV=http://<host>:5080` |
| Inbucket | `inbucket/inbucket:latest` | `$INBUCKET_PORT` (9002) | `$INBUCKET_SMTP_PORT` (2500) | `HS_INBUCKET=http://<host>:9002` |

Each test sends its own mail over SMTP to the port in the variable's `_SMTP`
form (`HS_MAILPIT_SMTP`, `HS_MAILCATCHER_SMTP`, `HS_MAILHOG_SMTP`,
`HS_SMTP4DEV_SMTP`, `HS_INBUCKET_SMTP`: a port number on the same host),
which defaults to the port in the table, so it is set only when a port was
changed in `.env`.

```bash
docker compose --profile mail up -d
./seed/seed-all.sh mail
```

- **No authentication** on any of them as the bench runs them; the
  activity's credential kinds are tested against recorded answers.
- **Mail lives in memory**: no volume, so a restart empties a catcher and
  the next `seed-mail.sh` fills it again. The seed sends a catcher only the
  samples it does not hold yet, told by subject, so a re-run never doubles
  the set, mail sent to a catcher by hand stays, and a sample added to the
  script later reaches a catcher that already holds the others.
- **The sample set** (`seed/seed-mail.sh`, sent over SMTP from Python's
  `smtplib` on the machine that runs the kit, to `ada@bench.test`): a plain
  message; an HTML one with an inline PNG and a link; one with a CSV
  attachment; a subject outside ASCII (RFC 2047); one with Cc to
  `barbara@` and `dennis@` and a Bcc to `linus@`; a password reset with a
  link (`token=demo-reset-token-0001`, a placeholder); a Korean subject
  (`한국어 제목 테스트`) with a short Korean body. Seven messages per
  catcher; Inbucket files them by recipient, so `ada`'s mailbox holds all
  seven and `barbara`, `dennis` and `linus` hold the meeting.
- smtp4dev has two mailboxes: Default, and Sales for mail to
  `*@sales.bench.test` (set in docker-compose.yml). The seed sends to
  Default only; send one to Sales by hand to see it in the picker.
- Measured on 2026-12-04 after seeding: about 190 MB for all five
  (smtp4dev 113 MB of it).

## Fixtures (`fixtures/`)

| File | Used for |
|---|---|
| `sqlite/hs-bench.sqlite` | The "Bench SQLite" profile: `bank` (27 rows), `notes` (5) |
| `sqlite/compare-source.db`, `sqlite/compare-target.db` | Schema/data compare source and target (`customers`, `orders`, `order_lines`; target adds `legacy_audit`) |
| `sqlite/depth-h-source.db` | The depth programme's compare script source |
| `duckdb/shop.duckdb` | DuckDB driver checks |
| `csv/new-tickets.csv` | CSV import into MySQL `shop.tickets` |
| `logs/*.log` | Logs activity sources: plain-text levels (`hs-bench*.log`), JSON lines (`app.log`, `billing-worker.log`, `checkout-api.log`), a build log, file:line links (`hs-logprobe.log`) |
| `api/shop-checks.json` | The [API Client](#api-client) collection |
| `images/shop-banner.png` | Graphics / image viewer sample |
| `diagram/architecture-mermaid.txt` | Diagram generator input (flowchart + sequence diagram) |
| `s3-sync-local/` | The local side of the S3 folder sync |
| `editor/debug-demo/app.py`, `editor/lsp-demo/` | Debugger and LSP demos in the Editor |
| `git/shop-service-architecture.md` | Used by `make-git-fixtures.sh` |

`./fixtures/make-git-fixtures.sh [dir]` (default `./git-fixtures`) builds:

- `hs-git-fixture/` - branches `main`, `feature`, `topic`, `fix`; a merge of
  `fix` paused on a `README.md` conflict; an unstaged change to `main.rs`; a
  stash with an untracked file; tag `v0.1.0`.
- `shop-service/` - `main`, `develop`, `feature/payments`, `topic`, `fix`;
  tags `v0.1.0` (annotated) and `v0.2.0`; a stash; an unstaged change; an
  untracked `Cargo.lock`; a merge of `fix` paused on `README.md`; remote
  `origin` = `../hs-bare.git`.
- `hs-bare.git` - the bare "Localhost" remote of `shop-service`.

Re-running rebuilds those three folders only.

## Pointing HyperStack at the kit

In the app, use the addresses and credentials above in each activity's
profile. For the live driver tests (`.claude/rules/testing.md`), on the
machine that runs `cargo test`, with the values from your `.env` in the
shell (`set -a; . bench/.env; set +a` works when no value contains spaces):

```bash
H=192.168.1.50   # BENCH_HOST
export HS_PG=$H:$PG_PORT:$POSTGRES_USER:$POSTGRES_PASSWORD:postgres
export HS_MYSQL=$H:$MYSQL_PORT:$MYSQL_USER:$MYSQL_PASSWORD:shop
export HS_REDIS=$H:$REDIS_PORT
export HS_MONGO=$H:$MONGO_PORT
export HS_COUCH=http://$COUCHDB_USER:$COUCHDB_PASSWORD@$H:$COUCH_PORT
export HS_DYNAMO=http://$DYNAMO_ACCESS_KEY:$DYNAMO_SECRET_KEY@$H:$DYNAMO_PORT   # makes and deletes its own hstest-* tables
export HS_CASSANDRA=$H:$CASSANDRA_PORT:$CASSANDRA_USER:$CASSANDRA_PASSWORD:shop
export HS_S3_ENDPOINT=http://$H:$S3_PORT HS_S3_ACCESS_KEY=$S3_ACCESS_KEY HS_S3_SECRET_KEY=$S3_SECRET_KEY
export HS_S3_REGION=$S3_REGION HS_S3_BUCKET=hyperstack   # both optional: us-east-1 and hyperstack are the tests' defaults
# Only when the Postgres server has SSL on (a self-signed certificate); the bench's has not.
# export HS_PG_TLS=1
# The heavy profile's engines (tool-db --test engines), host:port:user:password:database.
# Oracle takes the service name and needs Oracle's client; Db2 needs IBM's ODBC driver.
export HS_MSSQL=$H:$MSSQL_PORT:sa:$MSSQL_SA_PASSWORD:master
export HS_ORACLE=$H:$ORACLE_PORT:$ORACLE_APP_USER:$ORACLE_APP_PASSWORD:FREEPDB1
export HS_DB2=$H:$DB2_PORT:db2inst1:$DB2INST1_PASSWORD:$DB2_DBNAME
export HS_CLICKHOUSE=$H:$CLICKHOUSE_PORT:$CLICKHOUSE_USER:$CLICKHOUSE_PASSWORD:default
export HS_RABBITMQ=$H:$RABBITMQ_MGMT_PORT:$RABBITMQ_USER:$RABBITMQ_PASSWORD
export HS_KAFKA=$H:$KAFKA_PORT
export HS_KAFKA_SASL=$H:$KAFKA_SASL_PORT:$KAFKA_SASL_USER:$KAFKA_SASL_PASSWORD
export HS_NATS=$H:$NATS_PORT
export HS_MQTT=$H:$MQTT_PORT
export HS_REDIS_STREAMS=$H:$REDIS_PORT
export HS_JENKINS=$H:$JENKINS_PORT:$JENKINS_USER:$(cat .state/jenkins-token)
export HS_FORGEJO=$H:$FORGEJO_PORT:$FORGEJO_ADMIN_USER/demo:$(cat .state/forgejo-token)
export HS_FORGEJO_ISSUES=$H:$FORGEJO_PORT:$FORGEJO_ADMIN_USER/demo:$(cat .state/forgejo-token)
export HS_REDMINE=$H:$REDMINE_PORT:$(cat .state/redmine-api-key)
# An administrator's password: the driver reads the version from the admin page (CR-0101).
export HS_REDMINE_ADMIN=$H:$REDMINE_PORT:admin:$REDMINE_ADMIN_PASSWORD
export HS_KEYCLOAK=http://$H:$KEYCLOAK_PORT   # realm hs-demo, client hs-admin
export HS_KEYCLOAK_SECRET=$KEYCLOAK_HS_ADMIN_SECRET   # needed with HS_KEYCLOAK, or the test skips
# Optional: the master admin, for the part that signs in with a password.
export HS_KEYCLOAK_ADMIN=$KEYCLOAK_ADMIN_USER HS_KEYCLOAK_ADMIN_PASSWORD=$KEYCLOAK_ADMIN_PASSWORD
export HS_LDAP=ldap://$H:$LDAP_PORT HS_LDAP_PASSWORD=$LDAP_ADMIN_PASSWORD   # bind cn=admin,dc=hyperstack,dc=test
export HS_AD=ldaps://$H:$AD_LDAPS_PORT HS_AD_PASSWORD=$AD_ADMIN_PASSWORD   # bind Administrator@ad.hyperstack.test
# The Analytics activity (profile bi). Metabase by API key and by session; Tableau by
# password and by personal access token (the default site has an empty site name).
export HS_METABASE=http://$H:${METABASE_PORT:-3030}\|$(cat .state/metabase-api-key)
export HS_METABASE_USER=$METABASE_ADMIN_EMAIL\|$METABASE_ADMIN_PASSWORD
export HS_TABLEAU=http://$H:$TABLEAU_MOCK_PORT\|$TABLEAU_MOCK_SITE\|$TABLEAU_MOCK_USER\|$TABLEAU_MOCK_PASSWORD
export HS_ELASTIC=http://$H:$ELASTIC_PORT\|elastic\|$ELASTIC_PASSWORD   # the ELK phase's live tests
export HS_ELASTIC_API_KEY=$(cat .state/elastic-api-key)                # the same reads with the seed's read-only key
export HS_KIBANA=http://$H:$KIBANA_PORT                                 # Kibana's saved objects (FEAT-0170)
export HS_SASVIYA=http://$H:$SASVIYA_MOCK_PORT\|$SASVIYA_MOCK_CLIENT\|$SASVIYA_MOCK_CLIENT_SECRET\|$SASVIYA_MOCK_USER\|$SASVIYA_MOCK_PASSWORD
export HS_SASVIYA_TOKEN=http://$H:$SASVIYA_MOCK_PORT\|$SASVIYA_MOCK_TOKEN
export HS_SUPERSET=http://$H:$SUPERSET_PORT\|db\|$SUPERSET_ADMIN_USER\|$SUPERSET_ADMIN_PASSWORD
# A Superset access token lasts about 15 minutes: fetch one just before the run.
export HS_SUPERSET_TOKEN=http://$H:$SUPERSET_PORT\|$(curl -s -X POST http://$H:$SUPERSET_PORT/api/v1/security/login -H 'Content-Type: application/json' -d "{\"username\":\"$SUPERSET_ADMIN_USER\",\"password\":\"$SUPERSET_ADMIN_PASSWORD\",\"provider\":\"db\"}" | python3 -c 'import sys,json; print(json.load(sys.stdin)["access_token"])')
export HS_POWERBIRS=http://$H:$POWERBIRS_MOCK_PORT\|$POWERBIRS_MOCK_USER\|$POWERBIRS_MOCK_PASSWORD
# The same server by the NTLM handshake (the mock accepts any user with its password).
export HS_POWERBIRS_NTLM=http://$H:$POWERBIRS_MOCK_PORT\|$POWERBIRS_MOCK_USER\|$POWERBIRS_MOCK_PASSWORD
export HS_TABLEAU_PAT=http://$H:$TABLEAU_MOCK_PORT\|\|$TABLEAU_MOCK_PAT_NAME\|$TABLEAU_MOCK_PAT_SECRET
export HS_GRAFANA=http://$H:${GRAFANA_PORT:-3130}\|$GRAFANA_ADMIN_USER\|$GRAFANA_ADMIN_PASSWORD
# The service-account token the seed wrote (Grafana shows it once).
export HS_GRAFANA_TOKEN=http://$H:${GRAFANA_PORT:-3130}\|$(cat .state/grafana-token)
# The Email activity (profile mail): each catcher's HTTP address; its SMTP port goes
# in the _SMTP form (a port number on the same host; these are the tests' defaults).
export HS_MAILPIT=http://$H:$MAILPIT_PORT HS_MAILPIT_SMTP=$MAILPIT_SMTP_PORT
export HS_MAILCATCHER=http://$H:$MAILCATCHER_PORT HS_MAILCATCHER_SMTP=$MAILCATCHER_SMTP_PORT
export HS_MAILHOG=http://$H:$MAILHOG_PORT HS_MAILHOG_SMTP=$MAILHOG_SMTP_PORT
export HS_SMTP4DEV=http://$H:$SMTP4DEV_PORT HS_SMTP4DEV_SMTP=$SMTP4DEV_SMTP_PORT
export HS_INBUCKET=http://$H:$INBUCKET_PORT HS_INBUCKET_SMTP=$INBUCKET_SMTP_PORT
# The ETL activity: a Hop project folder on the machine that runs the test (the
# seed's copy of Hop's samples) and, optionally, one file of it, relative to the folder.
export HS_HOP_PROJECT=$PWD/.state/hop-samples HS_HOP_FILE=transforms/add-constants.hpl
# Hop Server: tool-etl's hop_server_live test (FEAT-0142).
export HS_HOP=http://$HOP_SERVER_USER:$HOP_SERVER_PASSWORD@$H:$HOP_SERVER_PORT
```

The block names the values by their `.env` keys, so no password is written
here; typed by hand, each is its key's value (`<password>`). The Analytics values hold `|`, so they are quoted or escaped as above. Run
them with `cargo test -p tool-analytics --test metabase_live` and
`--test tableau_live`, `--test sasviya_live`, `--test superset_live`,
`--test powerbi_live` and `--test grafana_live` (the last needs Grafana and
Loki, profile `bi`, with the dashboard and the logged lines
`seed-grafana.sh` writes).

(The `.state/` files live on the Linux box; copy the values across.) Note
the bench's MySQL is on `3307` (`MYSQL_PORT`), not the usual `3306`.

## Resetting

On **your Linux box** only:

```bash
docker compose --profile core --profile queue --profile tools --profile ci --profile k8s --profile idm --profile heavy --profile bi --profile elk --profile cassandra --profile etl --profile mail --profile logs down -v
rm -rf .state
```

`down -v` deletes this kit's containers and named volumes (`hs-bench_*`), so
the next `up` + `seed-all.sh` starts clean. It acts only on the compose
project in this folder: it never touches the `hs-*` containers of the
Windows/WSL bench, which are not part of any compose project. To reset one
service, `docker compose rm -sf <svc> && docker volume rm hs-bench_<svc>-data`.
