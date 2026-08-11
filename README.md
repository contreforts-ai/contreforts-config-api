# contreforts-config-api

HTTP API over the contreforts **configuration graph**.

`contreforts-kg` keeps companies, connectors, vector stores, knowledge bases,
agents and SPARQL templates in the `cfdata:graph/config` named graph. This crate
puts a REST surface on that graph, plus the read/write plumbing every consumer
would otherwise rebuild: a single-writer actor, a throttled read path and an
event bus.

It is **only** configuration. Nothing here syncs, reconciles, embeds or
retrieves — so it depends on `contreforts-core` and `contreforts-kg` and on no
connector crate at all.

```bash
GRAPH_STORE_PATH=./graph_store cargo run -p contreforts-config-api
# → listening on 127.0.0.1:8581
```

---

## Endpoints

All under `/api/v1`.

| method | path | |
|---|---|---|
| `GET` | `/healthz` | liveness; never touches the store |
| `GET` | `/readyz` | readiness; runs a real config-graph read, 503 if it fails |
| `GET` `POST` | `/companies` | |
| `GET` `PUT` `DELETE` | `/companies/{slug}` | `GET` returns the company **and** its connectors |
| `GET` `POST` | `/companies/{slug}/connectors` | body is the tagged `ConnectorConfig` |
| `GET` `DELETE` | `/companies/{slug}/connectors/{connector}` | `?label=` selects one instance |
| `GET` `PUT` `DELETE` | `/companies/{slug}/connectors/{connector}/{label}/mappings` | forge group → customer; `?group_path=` on `DELETE` |
| `GET` | `…/mappings/resolve?group_path=` | walks up to the nearest mapped ancestor |
| `GET` `POST` | `/companies/{slug}/vector-stores` | |
| `GET` `DELETE` | `/companies/{slug}/vector-stores/{label}` | |
| `GET` `POST` | `/companies/{slug}/vector-stores/{label}/schema` | The **backing table**, not the configuration. See below. |
| `GET` `POST` | `/companies/{slug}/knowledge-bases` | |
| `GET` `DELETE` | `/companies/{slug}/knowledge-bases/{label}` | |
| `GET` `POST` | `/companies/{slug}/agents/{matrix\|smtp}` | channel connectors |
| `GET` `DELETE` | `/companies/{slug}/agents/{matrix\|smtp}/{label}` | |
| `GET` `POST` | `/companies/{slug}/agent-defs` | agent = knowledge base + channels |
| `GET` `DELETE` | `/companies/{slug}/agent-defs/{label}` | |
| `GET` `POST` | `/companies/{slug}/sparql-templates` | |
| `GET` `DELETE` | `/companies/{slug}/sparql-templates/{label}` | |
| `POST` | `/companies/{slug}/sparql-templates/ensure-defaults` | idempotent seed |
| `POST` | `/graph/sparql/query` · `/graph/sparql/update` | raw SPARQL |

Errors are always `{"error": "<message>"}` with a matching status.

### Connector bodies

`POST /companies/{slug}/connectors` takes `ConnectorConfig` verbatim — an enum
tagged by `type`, so one endpoint covers every kind:

```json
{ "type": "forgejo", "label": "main", "url": "https://git.example.com", "token": "…" }
```

`erpnext` and `pennylane` are single-instance and carry no label; everything
else is label-scoped and an empty label is rejected.

`vector_store`, `matrix` and `smtp` are also reachable through their own typed
routes. Those exist because other config objects reference them *by label*, so
the UI needs to list them per kind while composing a knowledge base or an agent.

---

## The graph is a graph

Configuration objects reference each other:

```
company
  ├── connector*  (erpnext, pennylane, forgejo, gitlab, o365, caldav,
  │                matrix, smtp, vector_store, stalwart, visio)
  ├── vector-store ◄──────── knowledge-base ◄──────── agent-def
  │                                                      │
  └── matrix / smtp connector ◄──────── agent channels ──┘
```

The API enforces those edges instead of letting them dangle:

- a knowledge base must name a vector store that exists → otherwise `404`
- an agent must name a knowledge base that exists, and each channel must name a
  connector that is actually wired up → otherwise `404`
- deleting a vector store still referenced by a knowledge base, a knowledge base
  still referenced by an agent, or a channel connector still bound by an agent →
  `409`, with the blocking object named in the message

This is the main behavioural difference from the equivalent routes in
`dslabs/erp-sync`, which accepted dangling references and surfaced them later as
runtime failures during indexing or retrieval.

---

## Concurrency

```
handlers ──read──►  spawn_blocking + semaphore (DEFAULT_READ_CONCURRENCY = 8)
         └─write──►  mpsc ──► write actor ──► ConfigGraph ──► broadcast<ConfigEvent>
```

Writes are serialised through one actor: RocksDB serialises writers anyway, and
funnelling them makes ordering deterministic and gives one place to emit events.
Reads are throttled so a burst of expensive SPARQL can't exhaust the blocking
pool.

`ConfigService::subscribe()` returns a `broadcast::Receiver<ConfigEvent>`. The
bus is lossy by construction — a slow consumer gets `Lagged` and should re-read
the config graph rather than assume it saw everything.

---

## Embedding it

```rust
use std::sync::Arc;
use contreforts_config_api::{AppState, ConfigService, build_router, spawn_writer};
use contreforts_config_api::service::DEFAULT_READ_CONCURRENCY;
use contreforts_kg::GraphStore;

let store = Arc::new(GraphStore::open("./graph_store")?);
let (event_tx, _rx) = tokio::sync::broadcast::channel(256);
let command_tx = spawn_writer(Arc::clone(&store), event_tx.clone(), 128);
let service = Arc::new(ConfigService::new(store, command_tx, event_tx, DEFAULT_READ_CONCURRENCY));

let router = build_router(AppState::new(service));   // merge into your own Router
```

A product that also syncs or serves RAG keeps its own `AppState` and merges this
router alongside its routes; nothing here assumes it owns the process.

---

## Environment

| variable | default | |
|---|---|---|
| `CONFIG_API_BIND` | `127.0.0.1:8581` | listen address |
| `GRAPH_STORE_PATH` | per-user OS data dir | resolved by `contreforts-core::GraphConfig` |
| `WEBUI_ORIGIN` | *(unset → `Any`)* | comma-separated CORS allow-list |
| `CONFIG_API_READ_CONCURRENCY` | `8` | concurrent blocking reads |

---

## A note on `/graph/sparql/update`

It is unrestricted: it can write outside `cfdata:graph/config`. That is
deliberate — it is the escape hatch the config-graph explorer uses — but a
deployment exposing this API beyond an operator audience should gate it at the
reverse proxy.

---

## Tests

```bash
cargo test -p contreforts-config-api
```

Integration tests drive the real router over an in-memory store, so they cover
the same wiring the binary uses. `tests/references.rs` is the one to read first:
it pins the referential rules above.

---

## Provisioning a vector store's backing schema

`contreforts-vecdb` creates no tables (`contreforts-vecdb#6`): the retained ACL model is one
knowledge base = one store = one PostgreSQL role, so a schema is provisioned on purpose rather
than conjured by whichever process connects first. These two routes are the supported way to
do it, and they generate their DDL from the connector's own configuration — table name, column
type, dimension.

**`GET …/schema`** reports the truth and nothing else: whether the table exists, the column
type and dimension **actually** read from the catalog, whether that matches the connector, and
whether provisioning is possible at all. It is a read, and works with no DDL credential
configured — an operator has to be able to ask "is my schema right" without holding one.

**`POST …/schema`** creates the table when it is missing. Three outcomes and no others:

| state | result |
|---|---|
| missing | created with the configured geometry |
| present and matching | nothing is issued at all; idempotent |
| present and **not** matching | `409`, and the table is left exactly as it is |

**Nothing here is destructive.** No drop, no recreate, no alter. Dropping a table destroys a
corpus that cost GPU-days; altering a column silently reinterprets every vector already
stored. A geometry mismatch is an operator decision, taken deliberately in `psql`.

### The DDL credential

DDL runs on the store's `admin_url`, never on its query `url` — that one runs as a restricted
role by design (`contreforts-vecdb#13`), and creating tables with it would make the read-only
model decorative.

`admin_url` is **write-only**: no endpoint serves it back, and the schema report carries
`provisionable: true|false` rather than the value. A store without one is reported as not
provisionable rather than failing obscurely.

The accepted price, stated because it must be visible: **config-graph write access becomes a
path to arbitrary DDL.** That was taken deliberately over the alternatives (an operator running
emitted SQL by hand; credentials supplied per request) — see `contreforts-config-api#25`.
