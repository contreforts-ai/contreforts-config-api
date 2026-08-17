# contreforts-config-api

HTTP API over the contreforts **configuration graph**.

`contreforts-kg` keeps companies, connectors, vector stores, knowledge bases,
agents and SPARQL templates in the `cfdata:graph/config` named graph. This crate
puts a REST surface on that graph, plus the read/write plumbing every consumer
would otherwise rebuild: a single-writer actor, a throttled read path and an
event bus.

It is *almost* only configuration: nothing here reconciles, embeds or retrieves.

This line used to read "It is **only** configuration. Nothing here syncs … and
[depends] on no connector crate at all." The second half had already been false
since `contreforts-config-api#4` — `contreforts-product` is a dependency and it
pulls in every enabled connector crate. The first half is false as of
`wipe-and-resync` (see below), the one route that drives a real
`contreforts_kg::SyncOrchestrator::pull_all`, by maintainer decision on
`contreforts/contreforts-workspace#20`: that operation needs **one**
implementation and a route is it, because a framework operator runs a deployment
they did not build and may have no shell on the machine.

```bash
GRAPH_STORE_PATH=./graph_store \
CONFIG_API_OIDC_ISSUER=https://issuer.example.com \
CONFIG_API_OIDC_JWKS_URL=https://issuer.example.com/.well-known/jwks.json \
cargo run -p contreforts-config-api
# → listening on 127.0.0.1:8581
```

Every mutating route requires a bearer JWT verified against that issuer/JWKS — see
[Authentication](#authentication) below. The two `CONFIG_API_OIDC_*` variables above are
required; the process refuses to start without them.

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
| `GET` `DELETE` | `/companies/{slug}/knowledge-bases/{label}` | `DELETE` removes the **definition**, and refuses while referenced |
| `POST` | `/companies/{slug}/knowledge-bases/{label}/wipe-and-resync` | Destroys the **data**, keeps the definition. See below. |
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
use std::time::Duration;
use contreforts_config_api::{AppState, AuthConfig, AuthVerifier, ConfigService, build_connector_validator, build_router, spawn_writer};
use contreforts_config_api::service::DEFAULT_READ_CONCURRENCY;
use contreforts_config::ConfigStore;

let store = ConfigStore::open("./config_store")?;
let (event_tx, _rx) = tokio::sync::broadcast::channel(256);
let validator = Arc::new(build_connector_validator()?);
let command_tx = spawn_writer(store.clone(), event_tx.clone(), 128, Arc::clone(&validator));
let service = Arc::new(ConfigService::new(
    store, command_tx, event_tx, DEFAULT_READ_CONCURRENCY, validator,
));

// Every mutating route requires a bearer JWT verified against this issuer/JWKS -- see
// "Authentication" below.
let auth = Arc::new(AuthVerifier::new(AuthConfig {
    issuer: "https://issuer.example.com".to_string(),
    jwks_url: "https://issuer.example.com/.well-known/jwks.json".to_string(),
    audience: None,
    jwks_ttl: Duration::from_secs(300),
}));
let router = build_router(AppState::new(service, auth));   // merge into your own Router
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
| `CONFIG_API_OIDC_ISSUER` | *(required)* | OIDC issuer that signs bearer tokens — must match callers' `iss` |
| `CONFIG_API_OIDC_JWKS_URL` | *(required)* | that issuer's JWKS endpoint |
| `CONFIG_API_OIDC_AUDIENCE` | *(unset → not checked)* | expected `aud` claim, when the issuer sets one |

---

## Authentication

Every route mounted here requires a valid bearer JWT (`Authorization: Bearer <token>`),
verified against `CONFIG_API_OIDC_ISSUER`/`CONFIG_API_OIDC_JWKS_URL`, **except**:

- every `GET`/`HEAD`/`OPTIONS` route, and
- `POST /graph/sparql/query` — a read despite its verb (`routes/graph.rs`'s own module doc:
  it never reaches the write actor).

That means `POST /graph/sparql/update` — this crate's escape hatch onto the raw store, still
capable of writing outside `cfdata:graph/config` (see `routes/graph.rs`'s own guard for what it
*does* restrict: reserved/instance graph targets, not who may call it) — now requires a token
like every other write, closing the gap this section used to describe: this API is secure on its
own terms, not only behind a reverse proxy.

The issuer/JWKS endpoint is configurable, not hardcoded (contreforts-config-api#61): any
OIDC-compliant provider publishing an RS256/ES256/EdDSA JWKS works. `dslabs/project-assistant`
points this at a Zitadel instance (workstream `identity`, project-assistant#12); nothing in this
crate assumes Zitadel specifically.

A verified token becomes an `AuthUser { subject, roles }`, reachable from a handler via
`Extension<AuthUser>`. No route in this crate checks a role yet — that is
authoriz**ation**, a decision this issue deliberately left to whichever product defines what its
roles actually mean.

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

---

## Wiping and re-syncing a knowledge base

`POST /companies/{slug}/knowledge-bases/{label}/wipe-and-resync` is criterion 2 of
`contreforts/contreforts-workspace#20`: the store gets cleared and connector data is re-pulled.
`GraphStore::wipe` and `SyncOrchestrator::pull_all` had existed for a while with **no caller
outside tests**, so the operation the epic requires could not be performed by anyone, with any
credentials. This route is the single implementation; a CLI is expected to be a client of it,
not a second one.

```
POST /api/v1/companies/acme/knowledge-bases/support/wipe-and-resync
{ "confirm": "support", "kinds": ["customer", "project", "issue"] }
```

**`confirm` must echo the addressed knowledge base's label.** This is the most destructive
operation in the product; a boolean `force: true` is typeable without ever reading which
knowledge base the URL names, which is the mistake the guard exists to catch. A mismatch is a
`400` that says what was expected, and wipes nothing.

**`kinds` is required and has no default.** `EntityKind` is an open newtype
(`contreforts-core#11` Q1), so no complete enumeration exists to default to, and defaulting to
core's own 15 terms would silently skip every term a connector declares for itself.

**Wipe is not delete** (`contreforts-workspace#58` D9). The `KnowledgeBaseConfig`, the
`KgInstanceConfig`, the company and every connector's stored configuration all survive — they
live in a physically separate Oxigraph store that `GraphStore::wipe` has no handle to. Deleting
a *definition* is `DELETE …/knowledge-bases/{label}`, and that one refuses while referenced.

**Wipe is per KG instance, not per knowledge base.** One instance is one physical store shared
by every knowledge base in it; `wipe` clears every named graph and the default graph. The
address is a knowledge base, the scope is its instance, and the report names both. An instance
shared with **another company's** knowledge base is refused with a `409`: the re-sync is
company-scoped, so proceeding would destroy data this route cannot re-derive.

**Every refusal happens before the wipe**, including the pre-flight that resolves every
`(connector, kind)` pair against the connectors' own declarations. A declared connector that
does not declare a requested kind aborts a sync mid-run, and `Indexer` clears a subject before
it writes with no transaction around either a document or the run — so that failure has to
surface while the old data is still there. If `pull_all` fails anyway (a network error, a remote
500), the response says the store was wiped and is now partially populated: there is no
migration machinery by design, and re-running the route is the supported repair.

The report carries triples removed, triples now, entities pulled per `(source, kind)`, which
connectors completed, which were skipped and why, warnings, and a duration. **No configuration
value of any kind appears in it** — this route reads every connector's full stored field map,
secrets included, because a connector cannot be constructed without its token
(`contreforts-config-api#53`).
