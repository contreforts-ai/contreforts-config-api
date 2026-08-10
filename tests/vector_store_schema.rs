//! `contreforts-config-api#25` — inspecting and provisioning a vector store's
//! backing schema, over HTTP.
//!
//! The DDL generation and the identifier guard are unit-tested in
//! `src/routes/vector_store_schema.rs`, without a server. What needs one is
//! everything this file asserts: that a report describes a table that is really
//! there, that provisioning creates it, that running it twice changes nothing,
//! and that a mismatch is refused rather than resolved.
//!
//! # The skip that would look like a pass
//!
//! Every test needing PostgreSQL opens only when `CONTREFORTS_VECDB_TEST_PG_URL`
//! is set — the same variable `contreforts-vecdb`'s own suite uses, deliberately,
//! so one `docker compose -f dev/docker-compose.yml up -d` serves both:
//!
//! ```bash
//! export CONTREFORTS_VECDB_TEST_PG_URL=postgres://contreforts:contreforts@127.0.0.1:5435/contreforts_test
//! cargo test -p contreforts-config-api --test vector_store_schema
//! ```
//!
//! With it unset these return early and report `ok`, which is indistinguishable
//! from having run. That is `contreforts-vecdb#25`'s complaint and it applies
//! here too; the tests that need **no** server are written so they run
//! unconditionally, so a bare `cargo test` still measures the guard, the DDL and
//! the write-only credential.
//!
//! # Isolation
//!
//! Each test provisions into its own nonced schema and drops it afterwards, on
//! success and on unwind alike. One development database serves several
//! checkouts, and two concurrent runs must both pass.

mod common;

use axum::http::{Method, StatusCode};
use common::{harness, request, seed_company};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};

const PG_URL: &str = "CONTREFORTS_VECDB_TEST_PG_URL";

fn pg_url() -> Option<String> {
    std::env::var(PG_URL).ok().filter(|u| !u.trim().is_empty())
}

/// A schema name no other run of this suite will pick: pid, plus a per-process
/// sequence. The same shape `contreforts-vecdb`'s conformance suite uses, for
/// the same reason.
fn nonced_schema() -> String {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    format!(
        "cfg_api_{}_{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// Drops its schema on the way out, whether the test passed or panicked.
struct SchemaGuard {
    url: String,
    schema: String,
}

impl Drop for SchemaGuard {
    fn drop(&mut self) {
        let (url, schema) = (self.url.clone(), self.schema.clone());
        // A `Drop` cannot await, and the test's runtime may already be winding
        // down, so this gets a runtime of its own. Failures are logged and not
        // panicked on: a panic here would replace the test's own failure with
        // this one.
        let _ = std::thread::spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("cleanup: no runtime for dropping {schema}: {e}");
                    return;
                }
            };
            rt.block_on(async {
                match sqlx::PgPool::connect(&url).await {
                    Ok(pool) => {
                        if let Err(e) =
                            sqlx::query(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
                                .execute(&pool)
                                .await
                        {
                            eprintln!("cleanup: dropping {schema} failed: {e}");
                        }
                    }
                    Err(e) => eprintln!("cleanup: connecting to drop {schema} failed: {e}"),
                }
            });
        })
        .join();
    }
}

async fn create_schema(url: &str, schema: &str) -> SchemaGuard {
    let pool = sqlx::PgPool::connect(url).await.expect("connect");
    sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {schema}"))
        .execute(&pool)
        .await
        .expect("create schema");
    // pgvector's own extension, which the fixtures need and which provisioning
    // deliberately does not create for itself.
    sqlx::query("CREATE EXTENSION IF NOT EXISTS vector")
        .execute(&pool)
        .await
        .expect("create extension");
    SchemaGuard {
        url: url.to_string(),
        schema: schema.to_string(),
    }
}

/// Store a pgvector connector pointing at `schema.rag_chunks`.
async fn seed_store(
    router: &axum::Router,
    slug: &str,
    label: &str,
    schema: &str,
    url: &str,
    admin_url: Option<&str>,
    dimension: u32,
) {
    let mut body = json!({
        "label": label,
        "kind": "pgvector",
        "url": url,
        "table": format!("{schema}.rag_chunks"),
        "dimension": dimension,
        "column_type": "vector",
    });
    if let Some(admin) = admin_url {
        body["admin_url"] = json!(admin);
    }
    let (status, response) = request(
        router,
        Method::POST,
        &format!("/api/v1/companies/{slug}/vector-stores"),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "seeding store: {response}");
}

async fn schema_report(router: &axum::Router, slug: &str, label: &str) -> (StatusCode, Value) {
    request(
        router,
        Method::GET,
        &format!("/api/v1/companies/{slug}/vector-stores/{label}/schema"),
        None,
    )
    .await
}

async fn provision(router: &axum::Router, slug: &str, label: &str) -> (StatusCode, Value) {
    request(
        router,
        Method::POST,
        &format!("/api/v1/companies/{slug}/vector-stores/{label}/schema"),
        None,
    )
    .await
}

// ---------------------------------------------------------------------------
// No server needed — these run on every checkout
// ---------------------------------------------------------------------------

/// **`admin_url` never appears in a response body.**
///
/// Asserted against the serialized JSON of every endpoint that returns a store,
/// not by reading the struct: it is the JSON that leaves the process, and a
/// `#[serde(skip_serializing_if)]` removed by a future edit is invisible to a
/// struct-level check.
///
/// Runs without PostgreSQL because it never inspects a schema — only the
/// configuration round trip, which is where the credential would leak.
#[tokio::test]
async fn the_admin_url_never_appears_in_any_response_body() {
    const SECRET: &str = "postgres://ddl_role:hunter2@db.internal:5432/kb";
    let h = harness();
    seed_company(&h.router, "acme").await;

    let (status, created) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/vector-stores",
        Some(json!({
            "label": "primary",
            "kind": "pgvector",
            "url": "postgres://reader@localhost/kb",
            "table": "rag_chunks",
            "dimension": 1024,
            "column_type": "vector",
            "admin_url": SECRET,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");

    let (_, one) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/vector-stores/primary",
        None,
    )
    .await;
    let (_, all) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/vector-stores",
        None,
    )
    .await;
    let (_, connectors) = request(
        &h.router,
        Method::GET,
        "/api/v1/companies/acme/connectors",
        None,
    )
    .await;

    for (endpoint, body) in [
        // The echo of the write is the one people forget: it is the request's
        // own body coming back, credential included, without ever passing
        // through the graph reader that elides it.
        ("POST /vector-stores", &created),
        ("GET /vector-stores/{label}", &one),
        ("GET /vector-stores", &all),
        ("GET /connectors", &connectors),
    ] {
        let json = serde_json::to_string(body).expect("serialize");
        for fragment in [SECRET, "hunter2", "ddl_role", "db.internal"] {
            assert!(
                !json.contains(fragment),
                "{endpoint} leaked a credential fragment {fragment:?}: {json}"
            );
        }
    }
}

/// A store with no PostgreSQL schema is refused rather than reported as
/// "table missing", which would invite provisioning something that cannot
/// exist.
#[tokio::test]
async fn a_non_pgvector_store_has_no_schema_endpoint_to_speak_of() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    let (status, body) = request(
        &h.router,
        Method::POST,
        "/api/v1/companies/acme/vector-stores",
        Some(json!({
            "label": "mem",
            "kind": "in_memory",
            "url": null,
            "table": null,
            "dimension": 1024,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    for (method, label) in [(Method::GET, "inspect"), (Method::POST, "provision")] {
        let (status, body) = request(
            &h.router,
            method,
            "/api/v1/companies/acme/vector-stores/mem/schema",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{label}: {body}");
        assert!(
            body.to_string().contains("no PostgreSQL schema"),
            "{label}: {body}"
        );
    }
}

/// An unknown store is a 404 on both verbs, rather than an obscure failure
/// somewhere in the database layer.
#[tokio::test]
async fn an_unknown_store_is_not_found_on_both_verbs() {
    let h = harness();
    seed_company(&h.router, "acme").await;
    for method in [Method::GET, Method::POST] {
        let (status, _) = request(
            &h.router,
            method,
            "/api/v1/companies/acme/vector-stores/absent/schema",
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
}

// ---------------------------------------------------------------------------
// Live PostgreSQL
// ---------------------------------------------------------------------------

/// A missing table is reported as missing, and provisioning creates it with the
/// configured geometry — read back from the catalog, not assumed.
#[tokio::test]
async fn provisioning_creates_the_table_with_the_configured_geometry() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_store(
        &h.router,
        "acme",
        "primary",
        &schema,
        &url,
        Some(&url),
        1024,
    )
    .await;

    let (status, before) = schema_report(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{before}");
    assert_eq!(before["exists"], json!(false), "{before}");
    assert_eq!(
        before["matches"],
        json!(false),
        "a missing table cannot match: {before}"
    );
    assert_eq!(before["provisionable"], json!(true), "{before}");

    let (status, after) = provision(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["exists"], json!(true), "{after}");
    assert_eq!(after["matches"], json!(true), "{after}");
    assert_eq!(
        after["actual"],
        json!({ "column_type": "vector", "dimension": 1024 }),
        "the geometry is read back from the catalog, not echoed: {after}"
    );

    // And the table is genuinely usable by the backend, which is the thing the
    // report is standing in for.
    let pool = sqlx::PgPool::connect(&url).await.expect("connect");
    let columns: Vec<(String,)> = sqlx::query_as(
        "SELECT a.attname::text FROM pg_attribute a
         WHERE a.attrelid = to_regclass($1) AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY a.attnum",
    )
    .bind(format!("{schema}.rag_chunks"))
    .fetch_all(&pool)
    .await
    .expect("read columns");
    let names: Vec<String> = columns.into_iter().map(|(c,)| c).collect();
    for expected in [
        "id",
        "iri",
        "text",
        "graph",
        "embedding",
        "metadata",
        "created_at",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "the pgvector backend reads `{expected}` and it is not there: {names:?}"
        );
    }
}

/// Provisioning twice succeeds and changes nothing.
///
/// "Changes nothing" is asserted against the catalog rather than against the
/// status code: an endpoint that dropped and recreated the table would also
/// answer `200` twice, and would have destroyed a corpus in between.
#[tokio::test]
async fn provisioning_is_idempotent_and_the_second_run_changes_nothing() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_store(
        &h.router,
        "acme",
        "primary",
        &schema,
        &url,
        Some(&url),
        1024,
    )
    .await;

    let (status, _) = provision(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK);

    // A row nothing in this endpoint is allowed to lose.
    let pool = sqlx::PgPool::connect(&url).await.expect("connect");
    sqlx::query(&format!(
        "INSERT INTO {schema}.rag_chunks (id, text, embedding) \
         VALUES ('canary', 'do not destroy me', array_fill(0.5::real, ARRAY[1024])::vector)"
    ))
    .execute(&pool)
    .await
    .expect("insert canary");

    let (status, second) = provision(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["matches"], json!(true), "{second}");

    let (survivors,): (i64,) = sqlx::query_as(&format!("SELECT count(*) FROM {schema}.rag_chunks"))
        .fetch_one(&pool)
        .await
        .expect("count");
    assert_eq!(
        survivors, 1,
        "provisioning an already-correct table must not touch its contents"
    );
}

/// A geometry mismatch is reported and the table is **not** altered.
///
/// Decision 2 of the issue, and the assertion that matters is the last one: a
/// `409` with the column quietly widened underneath would pass a status-code
/// check and still have reinterpreted every stored vector.
#[tokio::test]
async fn a_geometry_mismatch_is_reported_and_the_table_is_left_alone() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    // A table that exists with the *old* geometry, which is the real situation:
    // 1536 is what the migration this replaces hardcoded.
    let pool = sqlx::PgPool::connect(&url).await.expect("connect");
    sqlx::query(&format!(
        "CREATE TABLE {schema}.rag_chunks (id TEXT PRIMARY KEY, embedding vector(1536))"
    ))
    .execute(&pool)
    .await
    .expect("create the mismatched table");

    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_store(
        &h.router,
        "acme",
        "primary",
        &schema,
        &url,
        Some(&url),
        1024,
    )
    .await;

    let (status, report) = schema_report(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["exists"], json!(true), "{report}");
    assert_eq!(report["matches"], json!(false), "{report}");
    assert_eq!(
        report["actual"],
        json!({ "column_type": "vector", "dimension": 1536 }),
        "{report}"
    );

    let (status, refused) = provision(&h.router, "acme", "primary").await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "a mismatched table must be refused, not resolved: {refused}"
    );

    let (rendered,): (String,) = sqlx::query_as(
        "SELECT format_type(a.atttypid, a.atttypmod)
         FROM pg_attribute a
         WHERE a.attrelid = to_regclass($1) AND a.attname = 'embedding'",
    )
    .bind(format!("{schema}.rag_chunks"))
    .fetch_one(&pool)
    .await
    .expect("read the column back");
    assert_eq!(
        rendered, "vector(1536)",
        "the column was altered; nothing in this endpoint is allowed to do that"
    );
}

/// A store with no `admin_url` reports "not provisionable" and fails cleanly
/// when provisioning is attempted, rather than erroring obscurely.
#[tokio::test]
async fn a_store_without_an_admin_url_cannot_be_provisioned_and_says_so() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_store(&h.router, "acme", "primary", &schema, &url, None, 1024).await;

    let (status, report) = schema_report(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(
        report["provisionable"],
        json!(false),
        "inspection must work without a DDL credential: {report}"
    );
    assert!(
        report["notes"].to_string().contains("admin_url"),
        "the report has to say what is missing: {report}"
    );

    let (status, refused) = provision(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
    assert!(refused.to_string().contains("admin_url"), "{refused}");
}

/// The provisioning endpoint refuses a table name it would have to interpolate
/// unsafely — including `contreforts-vecdb#18`'s recorded payloads — and does
/// so before any DDL reaches the server.
///
/// Over HTTP rather than only as a unit test, because the guard is only worth
/// anything if the handler actually calls it.
#[tokio::test]
async fn an_injectable_table_name_is_refused_over_http_before_any_ddl_runs() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    let h = harness();
    seed_company(&h.router, "acme").await;

    // A canary the payload would drop if it were interpolated.
    let pool = sqlx::PgPool::connect(&url).await.expect("connect");
    sqlx::query(&format!("CREATE TABLE {schema}.canary (id TEXT)"))
        .execute(&pool)
        .await
        .expect("create canary");

    for (n, payload) in [
        format!("{schema}.canary; DROP TABLE {schema}.canary; --"),
        format!("{schema}.canary\"; DROP TABLE {schema}.canary; --"),
        format!("{schema}.rag chunks"),
        format!("{schema}.rag-chunks"),
    ]
    .into_iter()
    .enumerate()
    {
        let label = format!("hostile{n}");
        let (status, body) = request(
            &h.router,
            Method::POST,
            "/api/v1/companies/acme/vector-stores",
            Some(json!({
                "label": label,
                "kind": "pgvector",
                "url": url,
                "table": payload,
                "dimension": 1024,
                "column_type": "vector",
                "admin_url": url,
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "storing {payload:?}: {body}");

        for method in [Method::GET, Method::POST] {
            let (status, body) = request(
                &h.router,
                method.clone(),
                &format!("/api/v1/companies/acme/vector-stores/{label}/schema"),
                None,
            )
            .await;
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "{method} on {payload:?} was not refused: {body}"
            );
            assert!(
                body.to_string().contains("not a plain SQL identifier"),
                "{payload:?}: {body}"
            );
        }
    }

    let (alive,): (bool,) = sqlx::query_as("SELECT to_regclass($1) IS NOT NULL")
        .bind(format!("{schema}.canary"))
        .fetch_one(&pool)
        .await
        .expect("look up the canary");
    assert!(
        alive,
        "a payload reached the server as DDL and dropped a table"
    );
}

/// A schema-qualified name works end to end — the form the deployment uses, and
/// the one a single-part identifier regex would have taken out of service.
///
/// Every other live test here already uses one; this asserts it as the property
/// rather than relying on it as scaffolding, so a guard narrowed to
/// `^[A-Za-z_][A-Za-z0-9_]*$` fails on a test that names the reason.
#[tokio::test]
async fn a_schema_qualified_table_is_provisioned_in_its_own_schema() {
    let Some(url) = pg_url() else { return };
    let schema = nonced_schema();
    let _guard = create_schema(&url, &schema).await;

    let h = harness();
    seed_company(&h.router, "acme").await;
    seed_store(
        &h.router,
        "acme",
        "primary",
        &schema,
        &url,
        Some(&url),
        1024,
    )
    .await;

    let (status, report) = provision(&h.router, "acme", "primary").await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(report["table"], json!(format!("{schema}.rag_chunks")));

    let pool = sqlx::PgPool::connect(&url).await.expect("connect");
    let (in_schema,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
                        WHERE n.nspname = $1 AND c.relname = 'rag_chunks')",
    )
    .bind(&schema)
    .fetch_one(&pool)
    .await
    .expect("look up the table");
    assert!(
        in_schema,
        "the table was not created in the schema its name names"
    );

    // The indexes live there too, and are not themselves qualified.
    let indexes: Vec<(String,)> = sqlx::query_as(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = $1 AND c.relkind = 'i' ORDER BY c.relname",
    )
    .bind(&schema)
    .fetch_all(&pool)
    .await
    .expect("list indexes");
    let names: Vec<String> = indexes.into_iter().map(|(c,)| c).collect();
    for expected in [
        "rag_chunks_embedding_hnsw_idx",
        "rag_chunks_graph_idx",
        "rag_chunks_iri_idx",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "index `{expected}` is missing from schema `{schema}`: {names:?}"
        );
    }
}
