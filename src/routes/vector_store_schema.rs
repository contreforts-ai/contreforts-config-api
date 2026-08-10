//! Inspect and provision a vector store's **backing schema** — the database
//! object the configuration points at.
//!
//! `contreforts-config-api#25`, implementing `contreforts/contreforts-workspace#4`,
//! and the prerequisite for `contreforts/contreforts-vecdb#6`: that issue stops
//! the storage crate creating `rag_chunks`, on the grounds that the retained ACL
//! model is one knowledge base = one store = one PostgreSQL role, so a schema
//! gets provisioned on purpose rather than conjured by whichever process
//! connects first. Which leaves a hole — a connector saved through
//! [`crate::routes::vector_stores`] would describe a table nothing can create —
//! and this module is the supported way to fill it.
//!
//! The DDL is generated **here** and not in the storage crate precisely because
//! it comes from the connector's configuration: table name, column type and
//! dimension all live in the config graph.
//!
//! # The three decisions, already taken — see the issue, and do not re-open them
//!
//! **1. DDL credentials are a separate `admin_url`.** The query `url` runs as a
//! restricted role by design (`contreforts-vecdb#13`); creating tables with it
//! would make the read-only model decorative. The accepted price, stated here
//! because it has to be visible in the code: **config-graph write access becomes
//! a path to arbitrary DDL.** It is optional, and a store without one is
//! reported as not provisionable rather than failing obscurely.
//!
//! It is **never served back**. [`ConfigGraph::get_vector_store_admin_url`] is
//! the only reader and it is called on one line of this module, in the
//! provisioning path. [`SchemaReport`] carries `provisionable: bool` — whether
//! one is configured — and not the value.
//!
//! **2. Nothing destructive.** Create-if-missing and report-the-truth. No drop,
//! no recreate, **no alter**. A table that exists with a different geometry is
//! reported and left exactly as it is: dropping one destroys a corpus that cost
//! GPU-days, and altering one silently reinterprets stored vectors. That is an
//! operator decision taken in `psql`, not something an API call resolves.
//!
//! **3. `contreforts-kg#8` landed first**, so `VectorStoreConnectorConfig`
//! already carries `column_type` beside `dimension` and the geometry is
//! expressible. It also already refuses an unindexable pair *at save time*, so
//! this module does not re-check it: a stored connector's geometry is indexable
//! by construction.
//!
//! # What is read, and what is assumed
//!
//! Nothing about the live table is assumed. The actual column type and dimension
//! come from `format_type(a.atttypid, a.atttypmod)` over `pg_attribute`, which
//! renders exactly `vector(1024)`, `halfvec(2048)` or `bit(4096)` — verified
//! against pgvector on PostgreSQL 16. `information_schema.columns` is not used:
//! it reports a `vector` column's `udt_name` and leaves the dimension out
//! entirely, so a reader built on it would report a geometry it never saw.

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use serde::Serialize;

use contreforts_config::{VectorStoreColumnType, VectorStoreConnectorConfig, VectorStoreKind};

use crate::error::ApiError;
use crate::routes::companies::load_company;
use crate::routes::vector_stores::load;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route(
        "/companies/{slug}/vector-stores/{label}/schema",
        get(inspect).post(provision),
    )
}

/// The table a pgvector store reads when its configuration names none.
///
/// The same default `contreforts-vecdb` applies, restated here because that
/// crate's constant is private and this one has to generate DDL for the table
/// the store will actually open. A divergence would create the wrong table and
/// report success.
pub(crate) const DEFAULT_TABLE: &str = "rag_chunks";

/// The embedding column every statement in `contreforts-vecdb`'s pgvector
/// backend reads.
pub(crate) const EMBEDDING_COLUMN: &str = "embedding";

/// The geometry a column actually has, read from the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActualGeometry {
    /// The SQL type name as the server renders it: `vector`, `halfvec`, `bit`.
    pub column_type: String,
    /// The type modifier — the number of axes. `None` for a column declared
    /// without one, which is legal (`embedding vector`) and which
    /// `contreforts-vecdb` treats as "the server decides the width".
    pub dimension: Option<u32>,
}

/// What the connector says the geometry should be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfiguredGeometry {
    pub column_type: String,
    pub dimension: u32,
}

/// The truthful report. Every field is an observation or a configured value;
/// none of them is a credential.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SchemaReport {
    /// The table this store will open, after the default is applied.
    pub table: String,
    pub exists: bool,
    /// `None` when the table does not exist, or exists without an `embedding`
    /// column — the second case is reported rather than treated as absence,
    /// since a table of the right name holding the wrong thing is exactly what
    /// an operator needs to be told about.
    pub actual: Option<ActualGeometry>,
    pub configured: ConfiguredGeometry,
    /// Whether `actual` is `configured`. `false` whenever the table is missing:
    /// a schema that is not there does not match one that is described.
    pub matches: bool,
    /// Whether an `admin_url` is configured — **not** what it is.
    pub provisionable: bool,
    /// Everything an operator has to know that is not a boolean: a missing
    /// extension, a table holding the wrong geometry, a store that cannot be
    /// provisioned. Written for a human, and never carrying a credential.
    pub notes: Vec<String>,
}

/// `name`, if it is a plain unquoted SQL identifier — optionally
/// schema-qualified — and an error naming it otherwise.
///
/// A table name cannot be a bind parameter, so [`create_table_ddl`]
/// interpolates it. `contreforts-vecdb#18` was exploitation-verified on exactly
/// this shape, and its fix is `pub(crate)` in that crate and unreachable from
/// here — so this crate needs its own guard rather than a comment pointing at
/// somebody else's.
///
/// **It accepts `schema.table`**, which is the form the deployment uses. A
/// single-part regex like `^[A-Za-z_][A-Za-z0-9_]{0,62}$` is not a stricter
/// version of this rule, it is a *wrong* one: it rejects every qualified name,
/// which would take working configuration out of service.
///
/// 63 characters per part is PostgreSQL's `NAMEDATALEN - 1`. A longer name is
/// refused here rather than silently truncated by the server, which is what
/// makes `CREATE TABLE` and the later `to_regclass` lookup talk about the same
/// relation.
///
/// Validated rather than quoted, and that is deliberate: `contreforts-vecdb`
/// interpolates the same name **unquoted** into every statement it issues, so
/// PostgreSQL case-folds it. Quoting here would create `"RagChunks"` for a store
/// that will go looking for `ragchunks` — a different relation, and a
/// provisioning call that reports success for a table the store cannot see.
pub(crate) fn qualified_sql_identifier(name: &str) -> Result<&str, String> {
    fn is_plain_part(part: &str) -> bool {
        if part.is_empty() || part.len() > 63 {
            return false;
        }
        let mut chars = part.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    let accepted = match name.split_once('.') {
        Some((schema, table)) => is_plain_part(schema) && is_plain_part(table),
        None => is_plain_part(name),
    };
    if accepted {
        Ok(name)
    } else {
        Err(format!(
            "table name {name:?} is not a plain SQL identifier (`table` or `schema.table`, \
             ASCII letters, digits and `_`, not starting with a digit, at most 63 characters \
             per part). This name is interpolated into the DDL rather than bound \
             (contreforts-vecdb#18) and will not be interpolated."
        ))
    }
}

/// The unqualified part of `table`, for naming an index after it.
///
/// An index lives in its table's schema, so its own name must not be qualified:
/// `CREATE INDEX kb.rag_chunks_idx ON kb.rag_chunks` is a syntax error, where
/// `CREATE INDEX rag_chunks_idx ON kb.rag_chunks` puts the index in `kb`.
pub(crate) fn index_base(table: &str) -> &str {
    table.rsplit_once('.').map_or(table, |(_, part)| part)
}

/// The `USING hnsw (...)` operator class for `column_type`.
///
/// Not derivable from [`VectorStoreColumnType::as_str`], which gives the SQL
/// type name and nothing about distance. It is a `match` and not a lookup so
/// that a new column type does not compile until someone has decided which
/// metric it is indexed under — and that decision is not free: `bit` is indexed
/// by **Hamming distance**, not cosine, which is why
/// `contreforts-vecdb#35` pairs it with exact rescoring in the retrieval path
/// rather than treating it as a drop-in width.
pub(crate) fn hnsw_operator_class(column_type: VectorStoreColumnType) -> &'static str {
    match column_type {
        VectorStoreColumnType::Vector => "vector_cosine_ops",
        VectorStoreColumnType::Halfvec => "halfvec_cosine_ops",
        VectorStoreColumnType::Bit => "bit_hamming_ops",
    }
}

/// The statements that create `table` with the configured geometry.
///
/// Every statement is `IF NOT EXISTS`, which is what makes provisioning
/// idempotent: running it against an already-correct table succeeds and changes
/// nothing. It is *not* what makes it safe against a mismatched one — nothing
/// here would alter a column — so the caller checks the geometry first and
/// refuses. See [`provision`].
///
/// The column list mirrors `contreforts-vecdb`'s pgvector backend exactly: `id`,
/// `iri`, `text`, `graph`, `embedding`, `metadata`, `created_at`. A column this
/// omits is a column every `search` and `upsert` would fail on.
///
/// The type name comes from [`VectorStoreColumnType::as_str`] and the dimension
/// from the connector. Neither is restated as a literal here: the measured HNSW
/// limits live on that type (`contreforts-kg#8`) and are already enforced at
/// save time, so a geometry reaching this function is indexable by
/// construction.
pub(crate) fn create_table_ddl(
    table: &str,
    column_type: VectorStoreColumnType,
    dimension: u32,
) -> Vec<String> {
    let sql_type = column_type.as_str();
    let base = index_base(table);
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS {table} (\n\
             \x20   id TEXT PRIMARY KEY,\n\
             \x20   iri TEXT,\n\
             \x20   text TEXT NOT NULL,\n\
             \x20   graph TEXT,\n\
             \x20   {EMBEDDING_COLUMN} {sql_type}({dimension}),\n\
             \x20   metadata JSONB NOT NULL DEFAULT '{{}}',\n\
             \x20   created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()\n\
             )"
        ),
        format!(
            "CREATE INDEX IF NOT EXISTS {base}_embedding_hnsw_idx ON {table} \
             USING hnsw ({EMBEDDING_COLUMN} {})",
            hnsw_operator_class(column_type)
        ),
        format!("CREATE INDEX IF NOT EXISTS {base}_graph_idx ON {table} (graph)"),
        format!("CREATE INDEX IF NOT EXISTS {base}_iri_idx ON {table} (iri text_pattern_ops)"),
    ]
}

/// Split `vector(1024)` — `format_type`'s rendering — into its parts.
///
/// A type with no modifier (`vector`) yields `None` for the dimension rather
/// than a guess. Anything unparseable keeps the whole string as the type name,
/// because reporting a type the server named and admitting the dimension is
/// unknown is more useful than reporting nothing.
pub(crate) fn parse_format_type(rendered: &str) -> ActualGeometry {
    match rendered.split_once('(') {
        Some((name, rest)) => ActualGeometry {
            column_type: name.trim().to_string(),
            dimension: rest.trim_end_matches(')').trim().parse().ok(),
        },
        None => ActualGeometry {
            column_type: rendered.trim().to_string(),
            dimension: None,
        },
    }
}

/// Whether the live geometry is the configured one.
///
/// A column with **no** dimension modifier does not match a configured one:
/// `contreforts-vecdb` would accept rows of any width into it, which is a
/// different store from the one the configuration describes, and reporting them
/// equal would be the "absence presenting as success" this whole epic keeps
/// paying for.
pub(crate) fn geometry_matches(actual: &ActualGeometry, configured: &ConfiguredGeometry) -> bool {
    actual.column_type == configured.column_type && actual.dimension == Some(configured.dimension)
}

/// The table a store will open: its configured name, or the default.
pub(crate) fn resolved_table(config: &VectorStoreConnectorConfig) -> &str {
    let named = config.table.as_deref().unwrap_or("").trim();
    if named.is_empty() {
        DEFAULT_TABLE
    } else {
        named
    }
}

fn configured_geometry(config: &VectorStoreConnectorConfig) -> ConfiguredGeometry {
    ConfiguredGeometry {
        column_type: config.column_type.as_str().to_string(),
        dimension: config.dimension,
    }
}

/// Refuse a store whose backing schema is not a PostgreSQL table at all.
///
/// `InMemory` has no schema, and a Chroma collection is written by an entirely
/// different process (`contreforts-vecdb#7`, read-only). Reporting either as
/// "table missing" would invite an operator to provision something that cannot
/// exist.
fn require_pgvector(config: &VectorStoreConnectorConfig) -> Result<(), ApiError> {
    if config.kind == VectorStoreKind::Pgvector {
        return Ok(());
    }
    Err(ApiError::BadRequest(format!(
        "vector store '{}' is {:?}, which has no PostgreSQL schema to inspect or provision. \
         Only a pgvector store has a backing table.",
        config.label, config.kind
    )))
}

/// Connect with `url` and read what is actually there.
///
/// Uses the store's **query** url deliberately: inspection is a read, and it
/// must not require the DDL credential — an operator has to be able to ask
/// "is my schema right" without one being configured at all.
async fn read_schema(
    url: &str,
    table: &str,
    configured: &ConfiguredGeometry,
) -> Result<(bool, Option<ActualGeometry>, Vec<String>), ApiError> {
    let pool = sqlx::PgPool::connect(url)
        .await
        .map_err(|e| ApiError::Internal(format!("connecting to the vector store: {e}")))?;
    let mut notes = Vec::new();

    // `to_regtype` answers without raising, unlike a `NULL::vector` cast: this
    // is the reporting path, and a missing extension is a finding rather than a
    // failure.
    let has_type: bool = sqlx::query_scalar("SELECT to_regtype($1) IS NOT NULL")
        .bind(&configured.column_type)
        .fetch_one(&pool)
        .await
        .map_err(|e| {
            ApiError::Internal(format!(
                "probing the `{}` type: {e}",
                configured.column_type
            ))
        })?;
    if !has_type {
        notes.push(format!(
            "the `{}` type is not reachable from this connection's search_path: run \
             `CREATE EXTENSION vector` in this database, as a role permitted to, before \
             provisioning",
            configured.column_type
        ));
    }

    // `to_regclass` takes the name as **text**, so the table name is a bound
    // parameter here and is interpolated nowhere on the inspection path. Only
    // the DDL has to interpolate it, and `qualified_sql_identifier` guards that.
    let rendered: Option<String> = sqlx::query_scalar(
        "SELECT format_type(a.atttypid, a.atttypmod)
         FROM pg_attribute a
         WHERE a.attrelid = to_regclass($1)
           AND a.attname = $2
           AND a.attnum > 0
           AND NOT a.attisdropped",
    )
    .bind(table)
    .bind(EMBEDDING_COLUMN)
    .fetch_optional(&pool)
    .await
    .map_err(|e| ApiError::Internal(format!("reading the geometry of `{table}`: {e}")))?;

    let exists: bool = sqlx::query_scalar("SELECT to_regclass($1) IS NOT NULL")
        .bind(table)
        .fetch_one(&pool)
        .await
        .map_err(|e| ApiError::Internal(format!("looking up `{table}`: {e}")))?;

    if exists && rendered.is_none() {
        notes.push(format!(
            "table `{table}` exists but has no `{EMBEDDING_COLUMN}` column: it is not a \
             vector store table, and nothing here will alter it"
        ));
    }

    Ok((exists, rendered.as_deref().map(parse_format_type), notes))
}

/// Assemble the report from what was read.
fn report(
    table: &str,
    exists: bool,
    actual: Option<ActualGeometry>,
    configured: ConfiguredGeometry,
    provisionable: bool,
    mut notes: Vec<String>,
) -> SchemaReport {
    let matches = actual
        .as_ref()
        .is_some_and(|actual| geometry_matches(actual, &configured));
    if let Some(actual) = actual.as_ref()
        && !matches
    {
        notes.push(format!(
            "table `{table}` holds {}{} where the connector describes {}({}). This is \
             reported and left alone: altering the column would silently reinterpret every \
             stored vector, and dropping the table would destroy the corpus. Resolve it \
             deliberately, in psql.",
            actual.column_type,
            actual
                .dimension
                .map(|d| format!("({d})"))
                .unwrap_or_else(|| " with no dimension".to_string()),
            configured.column_type,
            configured.dimension
        ));
    }
    if !provisionable {
        notes.push(
            "this store has no admin_url, so it cannot be provisioned through the API. Add \
             one — a PostgreSQL URL with DDL rights, distinct from the query url — or create \
             the table by hand."
                .to_string(),
        );
    }
    SchemaReport {
        table: table.to_string(),
        exists,
        actual,
        configured,
        matches,
        provisionable,
        notes,
    }
}

/// Everything both handlers need before they touch a database.
async fn prepared(
    state: &AppState,
    slug: &str,
    label: &str,
) -> Result<(VectorStoreConnectorConfig, String, String, bool), ApiError> {
    load_company(state, slug).await?;
    let config = load(state, slug, label).await?;
    require_pgvector(&config)?;

    let table = qualified_sql_identifier(resolved_table(&config))
        .map_err(ApiError::BadRequest)?
        .to_string();
    let url = config
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .ok_or_else(|| {
            ApiError::BadRequest(format!(
                "vector store '{label}' has no url, so there is no database to inspect"
            ))
        })?
        .to_string();

    // Whether one exists -- never the value. This is the only call to the
    // credential reader outside `provision`.
    let (company, name) = (slug.to_string(), label.to_string());
    let provisionable = state
        .service
        .read_config(move |cfg| cfg.get_vector_store_admin_url(&company, &name))
        .await?
        .is_some();

    Ok((config, table, url, provisionable))
}

/// `GET …/schema` — what is actually there, and whether it matches.
///
/// A read, and only a read. It never touches `admin_url`'s value and works
/// without one being configured.
async fn inspect(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<SchemaReport>, ApiError> {
    let (config, table, url, provisionable) = prepared(&state, &slug, &label).await?;
    let configured = configured_geometry(&config);
    let (exists, actual, notes) = read_schema(&url, &table, &configured).await?;
    Ok(Json(report(
        &table,
        exists,
        actual,
        configured,
        provisionable,
        notes,
    )))
}

/// `POST …/schema` — create the table when it is missing.
///
/// **Idempotent, and never destructive.** Three outcomes and no others:
///
/// * the table is missing → it is created with the configured geometry, and the
///   report comes back with `exists: true, matches: true`;
/// * the table is there and matches → nothing is issued at all, and the same
///   report comes back. Not "the DDL ran and `IF NOT EXISTS` absorbed it": the
///   statements are not sent, so a mismatched *index* is not silently created
///   over somebody's table either;
/// * the table is there and does **not** match → `409`, carrying the report.
///   Decision 2: a geometry mismatch is an operator decision, and this endpoint
///   will not alter a column or drop a table to resolve it.
async fn provision(
    State(state): State<AppState>,
    Path((slug, label)): Path<(String, String)>,
) -> Result<Json<SchemaReport>, ApiError> {
    let (config, table, url, provisionable) = prepared(&state, &slug, &label).await?;
    let configured = configured_geometry(&config);
    let (exists, actual, notes) = read_schema(&url, &table, &configured).await?;
    let before = report(
        &table,
        exists,
        actual,
        configured.clone(),
        provisionable,
        notes,
    );

    if before.exists {
        if before.matches {
            // Already right. Issuing the DDL anyway would be harmless for the
            // table and not for the indexes, and "changes nothing" is easier to
            // guarantee by sending nothing.
            return Ok(Json(before));
        }
        return Err(ApiError::Conflict(format!(
            "vector store '{label}': the backing schema does not match the connector, and \
             nothing here will alter it. {}",
            before.notes.join(" ")
        )));
    }

    let (company, name) = (slug.clone(), label.clone());
    let admin_url = state
        .service
        .read_config(move |cfg| cfg.get_vector_store_admin_url(&company, &name))
        .await?
        .ok_or_else(|| {
            ApiError::BadRequest(format!(
                "vector store '{label}' has no admin_url, so it cannot be provisioned through \
                 the API. Add one -- a PostgreSQL URL with DDL rights, distinct from the query \
                 url, which runs as a restricted role by design (contreforts-vecdb#13)."
            ))
        })?;

    let admin = sqlx::PgPool::connect(&admin_url).await.map_err(|e| {
        // The url is a credential: the driver's message can carry it, so it is
        // not forwarded. `contreforts-vecdb::secret::redact_url_secrets` is
        // private to that crate, and guessing at a redaction here would be the
        // kind of thing that is wrong once and silent forever.
        tracing::error!(error = %e, "connecting with the vector store's admin url failed");
        ApiError::Internal(
            "connecting with the store's admin_url failed; the reason is in the server log, \
             withheld here because the url carries a credential"
                .into(),
        )
    })?;

    for statement in create_table_ddl(&table, config.column_type, config.dimension) {
        sqlx::query(&statement)
            .execute(&admin)
            .await
            .map_err(|e| ApiError::Internal(format!("provisioning `{table}`: {e}")))?;
    }

    // Re-read rather than assume. The report a caller gets back is an
    // observation of what is now there, which is the only thing that makes
    // "provisioning succeeded" mean anything.
    let (exists, actual, notes) = read_schema(&url, &table, &configured).await?;
    Ok(Json(report(
        &table,
        exists,
        actual,
        configured,
        provisionable,
        notes,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    // -----------------------------------------------------------------------
    // The identifier guard (contreforts-vecdb#18's class, in this crate)
    // -----------------------------------------------------------------------

    /// The qualified form is accepted, because it is what the deployment uses.
    ///
    /// Stated first and on its own: the issue records that a single-part regex
    /// was the *wrong* fix, and a guard that rejected `schema.table` would take
    /// working configuration out of service while looking stricter.
    #[test]
    fn a_schema_qualified_name_is_accepted() {
        for name in [
            "rag_chunks",
            "kb.rag_chunks",
            "_private.t1",
            "a",
            "A_1.b_2",
            &format!("{}.{}", "s".repeat(63), "t".repeat(63)),
        ] {
            assert!(
                qualified_sql_identifier(name).is_ok(),
                "{name:?} is a plain identifier and has to be accepted"
            );
        }
    }

    /// The payloads recorded on `contreforts-vecdb#18`, and the rest of the
    /// class.
    ///
    /// A guard that has only seen passing input is not tested — so this is the
    /// half that matters, and it includes the two exploitation-verified
    /// payloads verbatim.
    #[test]
    fn an_injectable_name_is_refused_with_its_own_name_in_the_message() {
        for name in [
            // contreforts-vecdb#18's recorded payloads.
            "rag_chunks; DROP TABLE rag_chunks; --",
            "rag_chunks\"; DROP TABLE rag_chunks; --",
            // The rest of the class.
            "",
            ".",
            "a.",
            ".b",
            "a.b.c",
            "1abc",
            "rag chunks",
            "rag-chunks",
            "\"RagChunks\"",
            "rag_chunks--",
            "public.rag_chunks; --",
            "rag_chunks/*",
            "rag_chunks\nDROP TABLE t",
            // 64 characters: one past NAMEDATALEN - 1, which the server would
            // truncate rather than refuse.
            &"t".repeat(64),
            &format!("kb.{}", "t".repeat(64)),
        ] {
            let message = qualified_sql_identifier(name)
                .expect_err(&format!("{name:?} must not be interpolated into DDL"));
            assert!(
                message.contains("not a plain SQL identifier"),
                "{name:?}: {message}"
            );
        }
    }

    /// A refused name never reaches a statement, which is the property the
    /// guard exists for rather than the message it produces.
    #[test]
    fn the_ddl_is_only_ever_built_from_an_accepted_name() {
        let hostile = "rag_chunks; DROP TABLE rag_chunks; --";
        assert!(qualified_sql_identifier(hostile).is_err());
        // And the accepted path really does interpolate, so the guard is the
        // only thing standing between the two.
        let ddl = create_table_ddl("kb.rag_chunks", VectorStoreColumnType::Vector, 1024);
        assert!(
            ddl[0].contains("kb.rag_chunks"),
            "the name is interpolated, which is why it is validated: {}",
            ddl[0]
        );
    }

    // -----------------------------------------------------------------------
    // DDL generation
    // -----------------------------------------------------------------------

    /// The geometry comes from the configuration, and the column list is the
    /// one the storage crate reads.
    #[test]
    fn the_ddl_carries_the_configured_geometry_and_every_column_the_backend_reads() {
        let ddl = create_table_ddl("rag_chunks", VectorStoreColumnType::Vector, 1024);
        let create = &ddl[0];
        assert!(create.contains("embedding vector(1024)"), "{create}");
        for column in [
            "id TEXT PRIMARY KEY",
            "iri TEXT",
            "text TEXT NOT NULL",
            "graph TEXT",
            "metadata JSONB NOT NULL DEFAULT '{}'",
            "created_at TIMESTAMPTZ NOT NULL DEFAULT NOW()",
        ] {
            assert!(
                create.contains(column),
                "a column the pgvector backend reads is missing from the DDL: {column}\n{create}"
            );
        }
    }

    /// Each column type gets its own type name and its own operator class.
    ///
    /// `bit` is the one that matters: it is indexed by **Hamming** distance and
    /// not cosine, so an index built with `vector_cosine_ops` over it would
    /// either fail to create or rank by a metric the retrieval path does not
    /// use.
    #[test]
    fn each_column_type_gets_its_own_type_name_and_operator_class() {
        for (column_type, dimension, sql_type, opclass) in [
            (
                VectorStoreColumnType::Vector,
                1024,
                "vector",
                "vector_cosine_ops",
            ),
            (
                VectorStoreColumnType::Halfvec,
                2048,
                "halfvec",
                "halfvec_cosine_ops",
            ),
            (VectorStoreColumnType::Bit, 4096, "bit", "bit_hamming_ops"),
        ] {
            let ddl = create_table_ddl("t", column_type, dimension);
            assert!(
                ddl[0].contains(&format!("embedding {sql_type}({dimension})")),
                "{sql_type}: {}",
                ddl[0]
            );
            assert!(ddl[1].contains(opclass), "{sql_type}: {}", ddl[1]);
        }
    }

    /// An index is named after the table's unqualified part and created in the
    /// table's schema.
    ///
    /// `CREATE INDEX kb.rag_chunks_idx ON kb.rag_chunks` is a syntax error, so
    /// this is not cosmetic.
    #[test]
    fn an_index_on_a_qualified_table_is_not_itself_qualified() {
        assert_eq!(index_base("kb.rag_chunks"), "rag_chunks");
        assert_eq!(index_base("rag_chunks"), "rag_chunks");
        for statement in create_table_ddl("kb.rag_chunks", VectorStoreColumnType::Vector, 1024)
            .iter()
            .skip(1)
        {
            assert!(
                statement.starts_with("CREATE INDEX IF NOT EXISTS rag_chunks_"),
                "the index name must not carry the schema: {statement}"
            );
            assert!(
                statement.contains("ON kb.rag_chunks"),
                "the table must: {statement}"
            );
        }
    }

    /// Every statement is `IF NOT EXISTS`, which is what makes a second run a
    /// no-op at the database rather than an error.
    #[test]
    fn every_statement_is_idempotent() {
        for statement in create_table_ddl("t", VectorStoreColumnType::Vector, 1024) {
            assert!(statement.contains("IF NOT EXISTS"), "{statement}");
        }
    }

    // -----------------------------------------------------------------------
    // Reading the live geometry
    // -----------------------------------------------------------------------

    /// `format_type`'s renderings, as PostgreSQL 16 with pgvector produced them.
    #[test]
    fn the_servers_rendering_of_a_column_type_is_parsed_into_a_geometry() {
        for (rendered, column_type, dimension) in [
            ("vector(1024)", "vector", Some(1024)),
            ("halfvec(2048)", "halfvec", Some(2048)),
            ("bit(4096)", "bit", Some(4096)),
            // Legal, and not the same as any configured geometry.
            ("vector", "vector", None),
        ] {
            assert_eq!(
                parse_format_type(rendered),
                ActualGeometry {
                    column_type: column_type.to_string(),
                    dimension,
                },
                "for {rendered:?}"
            );
        }
    }

    /// A column with no dimension does not match a configured one.
    ///
    /// It would accept rows of any width, which is a different store from the
    /// one the configuration describes. Reporting them equal is the "absence
    /// presenting as success" failure, and it is the case a `dimension: Option`
    /// makes easy to get wrong by defaulting.
    #[test]
    fn a_dimensionless_column_matches_no_configured_geometry() {
        let configured = ConfiguredGeometry {
            column_type: "vector".into(),
            dimension: 1024,
        };
        assert!(geometry_matches(
            &parse_format_type("vector(1024)"),
            &configured
        ));
        assert!(!geometry_matches(&parse_format_type("vector"), &configured));
        assert!(!geometry_matches(
            &parse_format_type("vector(1536)"),
            &configured
        ));
        assert!(!geometry_matches(
            &parse_format_type("halfvec(1024)"),
            &configured
        ));
    }

    // -----------------------------------------------------------------------
    // The report
    // -----------------------------------------------------------------------

    fn configured() -> ConfiguredGeometry {
        ConfiguredGeometry {
            column_type: "vector".into(),
            dimension: 1024,
        }
    }

    /// A missing table does not "match": there is nothing there to match.
    #[test]
    fn a_missing_table_never_reports_a_match() {
        let r = report("t", false, None, configured(), true, vec![]);
        assert!(!r.exists);
        assert!(!r.matches);
        assert!(r.actual.is_none());
    }

    /// A mismatch is reported in full, and the report says it will not be
    /// resolved here.
    #[test]
    fn a_mismatch_is_reported_with_both_geometries_and_no_offer_to_fix_it() {
        let r = report(
            "t",
            true,
            Some(parse_format_type("vector(1536)")),
            configured(),
            true,
            vec![],
        );
        assert!(r.exists);
        assert!(!r.matches);
        let note = r.notes.join(" ");
        assert!(note.contains("vector(1536)"), "{note}");
        assert!(note.contains("vector(1024)"), "{note}");
        assert!(note.contains("left alone"), "{note}");
    }

    /// A store with no admin URL says so, in words an operator can act on.
    #[test]
    fn a_store_with_no_admin_url_is_reported_as_not_provisionable() {
        let r = report("t", false, None, configured(), false, vec![]);
        assert!(!r.provisionable);
        assert!(
            r.notes.iter().any(|n| n.contains("admin_url")),
            "{:?}",
            r.notes
        );
    }

    /// **The report carries no credential.** Asserted over the serialized JSON
    /// and not over the struct, because it is the JSON that leaves the process.
    ///
    /// `provisionable` is a boolean by construction, so there is no value for
    /// this to catch today — which is exactly why it is here: a future field
    /// carrying the url "just for diagnostics" is the change this fails on.
    #[test]
    fn no_report_ever_serializes_a_credential() {
        const SECRET: &str = "postgres://admin:hunter2@db.internal:5432/kb";
        let r = report(
            "t",
            true,
            Some(parse_format_type("vector(1536)")),
            configured(),
            true,
            vec![format!("connecting failed")],
        );
        let json = serde_json::to_string(&r).expect("serializes");
        for fragment in ["hunter2", "db.internal", SECRET, "admin:"] {
            assert!(
                !json.contains(fragment),
                "a credential fragment reached the response body: {fragment}\n{json}"
            );
        }
        assert!(
            json.contains("\"provisionable\":true"),
            "whether one exists is reported; what it is, never: {json}"
        );
    }

    // -----------------------------------------------------------------------
    // The default table
    // -----------------------------------------------------------------------

    /// A store that names no table gets the same default the storage crate
    /// applies, so the table provisioned is the table opened.
    #[test]
    fn an_unnamed_table_resolves_to_the_backends_own_default() {
        let mut config = VectorStoreConnectorConfig {
            label: "primary".into(),
            kind: VectorStoreKind::Pgvector,
            url: Some("postgres://localhost/db".into()),
            table: None,
            collection: None,
            credential_ref: None,
            dimension: 1024,
            column_type: VectorStoreColumnType::Vector,
            admin_url: None,
        };
        assert_eq!(resolved_table(&config), DEFAULT_TABLE);
        config.table = Some("   ".into());
        assert_eq!(
            resolved_table(&config),
            DEFAULT_TABLE,
            "a blank name is not a name"
        );
        config.table = Some("kb.chunks".into());
        assert_eq!(resolved_table(&config), "kb.chunks");
    }

    /// A store with no PostgreSQL schema is refused rather than reported as
    /// "table missing", which would invite provisioning something that cannot
    /// exist.
    #[test]
    fn a_non_pgvector_store_has_no_schema_to_inspect() {
        for kind in [VectorStoreKind::InMemory, VectorStoreKind::Chroma] {
            let config = VectorStoreConnectorConfig {
                label: "primary".into(),
                kind: kind.clone(),
                url: Some("http://127.0.0.1:8010".into()),
                table: None,
                collection: Some("documents".into()),
                credential_ref: None,
                dimension: 1024,
                column_type: VectorStoreColumnType::Vector,
                admin_url: None,
            };
            let err = require_pgvector(&config).expect_err("no schema to inspect");
            assert!(
                err.to_string().contains("no PostgreSQL schema"),
                "{kind:?}: {err}"
            );
        }
    }
}
