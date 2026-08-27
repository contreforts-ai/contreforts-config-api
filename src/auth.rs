//! Bearer-token authentication for this crate's mutating routes.
//!
//! contreforts-config-api#61: before this module, `AppState` carried nothing about *who* was
//! calling -- `POST /graph/sparql/update` (and every other write) was reachable by anyone who
//! could reach the process, with the reverse proxy as the only gate (see this crate's README's
//! former "A note on `/graph/sparql/update`" section). This module makes the API secure on its
//! own terms: every mutating route now requires a valid bearer JWT, verified against a
//! configurable OIDC issuer/JWKS endpoint -- not a hardcoded one, because
//! dslabs/project-assistant#12 will point this at a Zitadel instance that does not exist yet at
//! the time this issue is being done. Nothing here is Zitadel-specific; any OIDC-compliant
//! issuer publishing an RS256, ES256 or EdDSA JWKS works.
//!
//! # What [`auth_gate`] protects
//!
//! It is layered once, over the whole `/api/v1` router (`routes::build_router`), and lets every
//! `GET`, `HEAD` and `OPTIONS` request through unauthenticated, plus one specific exception:
//! `POST /graph/sparql/query` is a read (see `routes/graph.rs`'s own module doc -- it goes
//! through `ConfigService::sparql_query`, never the write actor) despite its HTTP verb, so it is
//! open on the same terms as the `GET` routes. Every other request -- concretely, every `POST`,
//! `PUT`, `PATCH` and `DELETE` route this crate mounts, `POST /graph/sparql/update` chief among
//! them -- requires a valid token.
//!
//! # Identity, not (yet) authorization
//!
//! A verified token becomes an [`AuthUser`] (subject + roles), inserted into the request's
//! extensions so a handler can pull it out with `Extension<AuthUser>` -- but no route in this
//! crate checks `AuthUser::has_role` today. Zitadel's actual role-claim shape is
//! dslabs/project-assistant#12's decision to make, not this issue's; wiring per-route role
//! checks ahead of that would mean guessing at names this crate would then have to rename. What
//! this issue closes is authentic**ation** -- proving who is asking, cryptographically -- which
//! is the blocking gap the issue names (no user, no role at all, not even a wrong one).

use std::collections::HashSet;
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::{
    Json,
    extract::{Request, State},
    http::{Method, StatusCode, header::AUTHORIZATION},
    middleware::Next,
    response::{IntoResponse, Response},
};
use jsonwebtoken::jwk::{AlgorithmParameters, EllipticCurve, Jwk, JwkSet};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::RwLock;

use crate::state::AppState;

/// Where and how to verify bearer tokens: an OIDC issuer and its JWKS endpoint.
///
/// Deliberately not hardcoded (contreforts-config-api#61): [`AuthConfig::from_env`] is what
/// [`crate::server::run`] uses; anything embedding this crate directly can build one with
/// whatever it already knows about its identity provider instead.
#[derive(Clone, Debug)]
pub struct AuthConfig {
    /// Must match the token's `iss` claim exactly.
    pub issuer: String,
    /// Fetched (and re-fetched on a `kid` miss, or once the TTL below has elapsed) to verify
    /// signatures.
    pub jwks_url: String,
    /// When set, must match the token's `aud` claim; when unset, `aud` is not checked at all --
    /// some deployments' access tokens carry no audience, and there is nothing to compare
    /// against without one configured.
    pub audience: Option<String>,
    /// How long a fetched JWKS is trusted before being refetched on its own schedule. A `kid`
    /// miss (see [`AuthVerifier::verify`]) always forces an immediate refetch regardless of
    /// this, so a key rollover on the issuer's side is never blocked on this TTL.
    pub jwks_ttl: Duration,
    /// How long a single JWKS fetch may take before it is treated as unavailable. Bounds an
    /// unresponsive issuer's endpoint from tying up an outbound connection indefinitely --
    /// notably relevant because AuthVerifier::verify's kid-miss path lets an unauthenticated
    /// caller trigger a fetch with nothing more than an unrecognized kid in an otherwise
    /// unverified token.
    pub http_timeout: Duration,
}

impl AuthConfig {
    /// Reads `CONFIG_API_OIDC_ISSUER` and `CONFIG_API_OIDC_JWKS_URL` -- both required; an unset
    /// one is a startup error, not a silently-open API. `CONFIG_API_OIDC_AUDIENCE` is optional.
    pub fn from_env() -> anyhow::Result<Self> {
        use anyhow::Context;
        let issuer = std::env::var("CONFIG_API_OIDC_ISSUER").context(
            "CONFIG_API_OIDC_ISSUER must be set -- the OIDC issuer that signs bearer tokens for \
             this API (e.g. a Zitadel instance's issuer URL). contreforts-config-api#61: this \
             API authenticates every mutating route by default, so there is no env-absent \
             fallback that leaves it open.",
        )?;
        let jwks_url = std::env::var("CONFIG_API_OIDC_JWKS_URL")
            .context("CONFIG_API_OIDC_JWKS_URL must be set -- that issuer's JWKS endpoint")?;
        let audience = std::env::var("CONFIG_API_OIDC_AUDIENCE")
            .ok()
            .filter(|s| !s.is_empty());
        Ok(Self {
            issuer,
            jwks_url,
            audience,
            jwks_ttl: Duration::from_secs(300),
            http_timeout: Duration::from_secs(10),
        })
    }
}

/// The authenticated caller, extracted from a verified token's claims by [`auth_gate`] and
/// inserted into the request's extensions -- pull it out of a handler with
/// `Extension<AuthUser>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthUser {
    /// The token's `sub` claim.
    pub subject: String,
    /// Every role the token asserts. Reads a top-level `roles` array (`Vec<String>`) if
    /// present, and folds in a top-level `role` string if that is present too -- covers both
    /// shapes a claims-mapping rule can produce without committing to Zitadel's own claim
    /// name(s) before dslabs/project-assistant#12 exists to say what those will actually be.
    /// Neither present is not an error: an authenticated caller with zero asserted roles is a
    /// valid (if useless, until some route checks a role) identity.
    pub roles: Vec<String>,
}

impl AuthUser {
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
}

/// Claims this crate reads directly. `exp`/`iss`/`aud`/`nbf` are validated by `jsonwebtoken`
/// itself against the raw token (see its `decode` doc) independently of this struct's fields --
/// it does not need to name them to have them enforced.
#[derive(Debug, Deserialize)]
struct Claims {
    sub: String,
    #[serde(default)]
    roles: Vec<String>,
    #[serde(default)]
    role: Option<String>,
}

/// Why a request was refused. Kept separate from [`crate::error::ApiError`]: this is a
/// pre-handler, pre-extraction rejection (raised by middleware, not a route body), and every
/// variant maps to the same `{"error": "<message>"}` wire shape `ApiError` already uses, so nothing
/// about the response contract changes for a caller.
#[derive(Debug)]
pub enum AuthError {
    /// No `Authorization: Bearer <token>` header at all.
    Missing,
    /// Present, but malformed, expired, wrongly signed, or issued by/for the wrong
    /// issuer/audience.
    Invalid,
    /// The token could not be checked because its issuer's JWKS could not be fetched -- not the
    /// caller's fault, so this is `503`, not `401`.
    JwksUnavailable,
}

impl AuthError {
    fn message(&self) -> &'static str {
        match self {
            AuthError::Missing => "missing bearer token",
            AuthError::Invalid => "invalid or expired bearer token",
            AuthError::JwksUnavailable => {
                "authentication provider unavailable -- could not fetch the signing keys needed \
                 to verify this token"
            }
        }
    }

    fn status(&self) -> StatusCode {
        match self {
            AuthError::Missing | AuthError::Invalid => StatusCode::UNAUTHORIZED,
            AuthError::JwksUnavailable => StatusCode::SERVICE_UNAVAILABLE,
        }
    }
}

impl IntoResponse for AuthError {
    fn into_response(self) -> Response {
        let status = self.status();
        (status, Json(json!({ "error": self.message() }))).into_response()
    }
}

struct CachedJwks {
    set: Arc<JwkSet>,
    fetched_at: Instant,
}

/// Verifies bearer tokens against a configured issuer's JWKS, fetched over HTTP and cached.
pub struct AuthVerifier {
    config: AuthConfig,
    http: reqwest::Client,
    cache: RwLock<Option<CachedJwks>>,
}

impl AuthVerifier {
    pub fn new(config: AuthConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(config.http_timeout)
            .build()
            .expect("reqwest client with a timeout builds");
        Self {
            config,
            http,
            cache: RwLock::new(None),
        }
    }

    /// Build a verifier that never calls the network -- the JWKS is fixed at construction time.
    /// contreforts-config-api#61: this is what makes [`AuthVerifier::verify`] unit-testable
    /// without a live OIDC provider (a live Zitadel instance in particular, which does not exist
    /// yet -- see this module's own doc comment) -- see `tests` below, and
    /// `tests/common/mod.rs`'s `harness()` in the crate's integration tests.
    pub fn with_static_jwks(config: AuthConfig, jwks: JwkSet) -> Self {
        let http = reqwest::Client::builder()
            .timeout(config.http_timeout)
            .build()
            .expect("reqwest client with a timeout builds");
        Self {
            config,
            http,
            cache: RwLock::new(Some(CachedJwks {
                set: Arc::new(jwks),
                fetched_at: Instant::now(),
            })),
        }
    }

    async fn jwks(&self, force_refresh: bool) -> Result<Arc<JwkSet>, AuthError> {
        if !force_refresh {
            let cached = self.cache.read().await;
            if let Some(cached) = cached.as_ref()
                && cached.fetched_at.elapsed() < self.config.jwks_ttl
            {
                return Ok(Arc::clone(&cached.set));
            }
        }
        let response = self
            .http
            .get(&self.config.jwks_url)
            .send()
            .await
            .map_err(|_| AuthError::JwksUnavailable)?;
        let set: JwkSet = response
            .json()
            .await
            .map_err(|_| AuthError::JwksUnavailable)?;
        let set = Arc::new(set);
        *self.cache.write().await = Some(CachedJwks {
            set: Arc::clone(&set),
            fetched_at: Instant::now(),
        });
        Ok(set)
    }

    /// Verify `token`'s signature against the configured issuer's JWKS, then its `iss`/`aud`/
    /// `exp` claims (and reject outright if `sub`, `iss`, or a configured `aud` is simply
    /// absent -- see this function's body for why that check has to be explicit), and return
    /// the identity it asserts.
    pub async fn verify(&self, token: &str) -> Result<AuthUser, AuthError> {
        let header = decode_header(token).map_err(|_| AuthError::Invalid)?;
        let kid = header.kid.ok_or(AuthError::Invalid)?;

        let mut jwks = self.jwks(false).await?;
        let mut jwk = jwks.find(&kid);
        if jwk.is_none() {
            // The signing key rotated since this was last cached -- refetch once before
            // rejecting outright, so a legitimate key rollover on the issuer's side does not
            // 401 every caller until the TTL happens to expire on its own.
            jwks = self.jwks(true).await?;
            jwk = jwks.find(&kid);
        }
        let jwk = jwk.ok_or(AuthError::Invalid)?;

        let algorithm = jwk_algorithm(jwk).ok_or(AuthError::Invalid)?;
        let decoding_key = DecodingKey::from_jwk(jwk).map_err(|_| AuthError::Invalid)?;

        let mut validation = Validation::new(algorithm);
        validation.validate_nbf = true;
        validation.set_issuer(&[&self.config.issuer]);
        // `Validation`'s own default only requires "exp" -- a token missing "iss" or "sub"
        // outright (not merely mismatched) otherwise passes issuer/subject checks silently,
        // because `jsonwebtoken` treats "claim absent" and "nothing to compare against" the
        // same way. Required explicitly here, not left at the default, so that gap does not
        // become "any token this issuer never actually signs a claim onto is accepted."
        let mut required: HashSet<String> = ["exp", "iss", "sub"]
            .into_iter()
            .map(String::from)
            .collect();
        match &self.config.audience {
            Some(aud) => {
                validation.set_audience(&[aud]);
                required.insert("aud".to_string());
            }
            None => validation.validate_aud = false,
        }
        validation.required_spec_claims = required;

        let data =
            decode::<Claims>(token, &decoding_key, &validation).map_err(|_| AuthError::Invalid)?;

        let mut roles = data.claims.roles;
        if let Some(role) = data.claims.role
            && !roles.contains(&role)
        {
            roles.push(role);
        }
        Ok(AuthUser {
            subject: data.claims.sub,
            roles,
        })
    }
}

/// The algorithm a JWK is meant to be used with. Prefers the key's own declared `alg` (`common
/// .key_algorithm`) when present -- not every issuer sets it on every key, it is optional per
/// RFC 7517 §4.4 -- and otherwise falls back to the one asymmetric algorithm each key *type*
/// conventionally signs with: RS256 for RSA, ES256/ES384 for a P-256/P-384 EC key. A key type
/// this falls through for (an octet/symmetric key published in a JWKS -- unusual, since JWKS is
/// a *public*-key format -- an EC curve `ring` cannot verify, or an OKP key without a declared
/// `alg`) is rejected rather than guessed at further.
fn jwk_algorithm(jwk: &Jwk) -> Option<Algorithm> {
    if let Some(alg) = jwk.common.key_algorithm {
        return Algorithm::from_str(&alg.to_string()).ok();
    }
    match &jwk.algorithm {
        AlgorithmParameters::RSA(_) => Some(Algorithm::RS256),
        AlgorithmParameters::EllipticCurve(params) => match params.curve {
            EllipticCurve::P256 => Some(Algorithm::ES256),
            EllipticCurve::P384 => Some(Algorithm::ES384),
            _ => None,
        },
        _ => None,
    }
}

fn extract_bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// `true` for a request [`auth_gate`] lets through without a token: every `GET`/`HEAD`/
/// `OPTIONS` (read-only by HTTP convention), plus `POST /graph/sparql/query` specifically (a
/// read despite its verb -- see this module's own doc comment for why).
fn is_open(req: &Request) -> bool {
    let method = req.method();
    if *method == Method::GET || *method == Method::HEAD || *method == Method::OPTIONS {
        return true;
    }
    // `ends_with`, not an exact match against a `/api/v1`-prefixed literal: this is layered on
    // the router *before* `Router::nest("/api/v1", ...)` wraps it (`routes::build_router`), and
    // matching the suffix keeps this correct regardless of where -- or whether -- this router
    // ends up nested, without hardcoding that prefix a second time. This crate mounts exactly
    // one path ending this way, so the suffix is unambiguous.
    *method == Method::POST && req.uri().path().ends_with(crate::routes::graph::SPARQL_QUERY_PATH)
}

/// Axum middleware: reject with [`AuthError`] unless [`is_open`], otherwise require and verify a
/// bearer token via `state.auth`, inserting the resulting [`AuthUser`] into the request's
/// extensions before calling `next`.
///
/// Layered once, over the whole `/api/v1` router -- see `routes::build_router` and this module's
/// own doc comment for exactly what that does and does not cover.
pub async fn auth_gate(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    if is_open(&req) {
        return next.run(req).await;
    }

    let token = match extract_bearer(req.headers()) {
        Some(token) => token.to_string(),
        None => return AuthError::Missing.into_response(),
    };

    match state.auth.verify(&token).await {
        Ok(user) => {
            req.extensions_mut().insert(user);
            next.run(req).await
        }
        Err(err) => err.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::jwk::{
        CommonParameters, KeyAlgorithm, PublicKeyUse, RSAKeyParameters, RSAKeyType,
    };
    use jsonwebtoken::{EncodingKey, Header, encode};

    /// A throwaway 2048-bit RSA keypair, generated once with `openssl genrsa` for this test file
    /// only -- never used for anything but signing tokens these tests mint and immediately
    /// verify. Its public half (`TEST_N`/`TEST_E` below) is what [`test_jwks`] publishes.
    const TEST_PRIVATE_KEY_PEM: &str = "-----BEGIN PRIVATE KEY-----\n\
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCibbyIIJ1VQKPZ\n\
7nv+c2jrx/EROg+/r4zZQlK3QOtDPF+k2Ng1QGuhB1w+1to9CwDi6sMLqwmfpsGF\n\
CNtQHJ2FZVtZnV6PAEQowYFrIQmg7/jnQwp0rQTLiokvU9YM49JXv1XG/tx46LWa\n\
AUqcCcJ/0OuvTQSko8kx52NBAjX8aFWFSMF6aBA4v4j4OMVTgT7LzvSbacq3QrL6\n\
zQVf4k+YALCWPWnlpAbTr8jiRwkdUJX6ruta+pSHQlwRSKbzRMR0xPZmvh549jLo\n\
rHEr6y6hL3zDrYzXBU+kX0MSSQXLjsROMlbe3Lx4Nt9kENmvRX5Dn3ZbsKjaqJDd\n\
9ekh9ArhAgMBAAECggEAECxwpDZpLDLETgBJAPiBd07gsngvVsU2d3C690vj0T1b\n\
Ablk6AKK5Q0sUoaG0yK8GxxIwSnuCqNqbCKKYgMDbWO/EaCRqJgccVl5V09CG/Ah\n\
PvfmO+F5k4HvMJL+wqhRytJ+ylKY5gI4CQZ9ZSW0pBEL0tgOsQ0tDMbPU4sSkJgz\n\
XU+qqZHn11cMas1kew2PdmT5o55BCLzwZMX7mPCCnp5BkS1V4loPbwMv7dadL88i\n\
NWyqJ0EMrh7XaANmvGjQ1P0lSc1iKywphdY9UbqPeMVgKlUppn2MzI21p5aQ1RjP\n\
RLh7MmpgHwdheHA6F3CZTJEIci+XkdlLZyefYWrOtQKBgQDURSdjczwurLDkqB6z\n\
6U1rGi9W7fey32ar/O64THgPW/U39SWwkt6nxtys2Jl4KkhAGUpalF5VEuuqDeZ9\n\
7QNoDKf1wSHl9arH+CJlGPtBQPZ9BJmnZSDMlxhk3ne4yBJRpUTXDBhrNvyAWNN9\n\
M7rObeULWkV7M1BMxe3sJq+qZQKBgQDD5AJWiSebybXRG9OZ7MFxmlzvTM8H7R9t\n\
f8LYf96pSQtbJrEKACqPx5waSALylYRlqvyk8Vy6goJlSV23stye5ecSNDsotgtR\n\
wSZekwF0cFePoYZ3QPxNigZ+ltLN8Z8XsiqNkUBRycPjp9C5f5Co8ZPk+GoAUR1Q\n\
cXkJHJC4zQKBgQDFh5zBxOhKHtV10qTPktlCQ1muMUABKjbm8TZMNoy67j3hVrU9\n\
/U5JHpsYFW+rDN2zGFXCuLKXxEWdN9Y3dKlo1+4smQ6sadIEx/lpzrdw370AVZmO\n\
1mKRQEGpDASo5TV22K6Y116Z1s9duEsGBW9ezZEI4XYq0XN2HfHrgYySqQKBgHX/\n\
QZ1IzvAbqAbHAUZmA/xfZH3NQaRfpJ+75u2s0L4ePtXwT5JbmUe0kIaQPB5ODEuF\n\
nNvqe9XpSYyjje1as2SPzgn8JmqWhekANRGg8a5nAYeGX84z+gbnDpRwW5ksY43N\n\
h65xAVKC/BmE+8jRW504r8KsFIYOVl8fiy3+4/o9AoGAdsyInzQY4I/b3ycRWZK9\n\
C6XL4B/U3QhBKzrbkzVJYEMS0lZ/sV3427jfGWkcoR37fgRnwuGkWxjuREcWMB/I\n\
byMq4L0RBRj5wygIz/T+6HEpyuG1X+L1ZTaVsYvKKQUYrPLYyGxRUlk272lhcGMH\n\
QQNbfLU1Z3V7gWtkCOxNrgg=\n\
-----END PRIVATE KEY-----\n";

    const TEST_N: &str = "om28iCCdVUCj2e57_nNo68fxEToPv6-M2UJSt0DrQzxfpNjYNUBroQdcPtbaPQsA4urDC6sJn6bBhQjbUBydhWVbWZ1ejwBEKMGBayEJoO_450MKdK0Ey4qJL1PWDOPSV79Vxv7ceOi1mgFKnAnCf9Drr00EpKPJMedjQQI1_GhVhUjBemgQOL-I-DjFU4E-y870m2nKt0Ky-s0FX-JPmACwlj1p5aQG06_I4kcJHVCV-q7rWvqUh0JcEUim80TEdMT2Zr4eePYy6KxxK-suoS98w62M1wVPpF9DEkkFy47ETjJW3ty8eDbfZBDZr0V-Q592W7Co2qiQ3fXpIfQK4Q";
    const TEST_E: &str = "AQAB";
    const TEST_KID: &str = "test-key-1";
    const TEST_ISSUER: &str = "https://issuer.test.invalid/";

    fn test_jwks() -> JwkSet {
        JwkSet {
            keys: vec![Jwk {
                common: CommonParameters {
                    key_id: Some(TEST_KID.to_string()),
                    key_algorithm: Some(KeyAlgorithm::RS256),
                    public_key_use: Some(PublicKeyUse::Signature),
                    ..Default::default()
                },
                algorithm: AlgorithmParameters::RSA(RSAKeyParameters {
                    key_type: RSAKeyType::RSA,
                    n: TEST_N.to_string(),
                    e: TEST_E.to_string(),
                }),
            }],
        }
    }

    fn test_config() -> AuthConfig {
        AuthConfig {
            issuer: TEST_ISSUER.to_string(),
            // Never dialed in these tests: the JWKS is seeded statically below, and every
            // negative case here uses a `kid` the static set already has, so `verify` never
            // takes the refetch path that would call out to this.
            jwks_url: "http://jwks.test.invalid/unused".to_string(),
            audience: None,
            jwks_ttl: Duration::from_secs(3600),
            http_timeout: Duration::from_secs(5),
        }
    }

    fn verifier() -> AuthVerifier {
        AuthVerifier::with_static_jwks(test_config(), test_jwks())
    }

    /// Mint a token this module's own `verifier()` will accept, unless `tweak` changes a claim
    /// to make it invalid.
    fn mint(tweak: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>)) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut claims = serde_json::Map::new();
        claims.insert("sub".into(), json!("operator-1"));
        claims.insert("iss".into(), json!(TEST_ISSUER));
        claims.insert("exp".into(), json!(now + 3600));
        claims.insert("iat".into(), json!(now));
        claims.insert("roles".into(), json!(["config-admin"]));
        tweak(&mut claims);

        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(TEST_KID.to_string());
        let key = EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY_PEM.as_bytes())
            .expect("test RSA private key parses");
        encode(&header, &serde_json::Value::Object(claims), &key).expect("mint test token")
    }

    #[tokio::test]
    async fn jwks_cache_hit_reuses_the_same_allocation_instead_of_cloning() {
        let v = verifier();
        let first = v.jwks(false).await.expect("cached jwks");
        let second = v.jwks(false).await.expect("cached jwks again");
        assert!(
            Arc::ptr_eq(&first, &second),
            "a cache hit should hand back the same Arc, not a deep clone"
        );
    }

    #[tokio::test]
    async fn jwks_fetch_times_out_instead_of_hanging_forever() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        // Accept the connection but never write a response back -- simulates an unresponsive
        // JWKS endpoint, the scenario an attacker-forced refetch (verify()'s kid-miss path) can
        // hit with no valid signature required.
        std::thread::spawn(move || {
            let _ = listener.accept();
            std::thread::sleep(Duration::from_secs(30));
        });

        let mut config = test_config();
        config.jwks_url = format!("http://{addr}/jwks.json");
        config.http_timeout = Duration::from_millis(200);
        let verifier = AuthVerifier::new(config);

        let token = mint(|_| {});
        let result = tokio::time::timeout(Duration::from_secs(2), verifier.verify(&token)).await;
        let err = result
            .expect("verify should return within the outer 2s bound, not hang forever")
            .expect_err("an unresponsive JWKS endpoint is rejected, not silently trusted");
        assert!(matches!(err, AuthError::JwksUnavailable));
    }

    #[tokio::test]
    async fn accepts_a_validly_signed_token_and_reads_its_subject_and_roles() {
        let token = mint(|_| {});
        let user = verifier()
            .verify(&token)
            .await
            .expect("valid token verifies");
        assert_eq!(user.subject, "operator-1");
        assert_eq!(user.roles, vec!["config-admin".to_string()]);
        assert!(user.has_role("config-admin"));
        assert!(!user.has_role("nobody-has-this-role"));
    }

    #[tokio::test]
    async fn folds_a_singular_role_claim_into_roles() {
        let token = mint(|claims| {
            claims.remove("roles");
            claims.insert("role".into(), json!("read-only"));
        });
        let user = verifier()
            .verify(&token)
            .await
            .expect("valid token verifies");
        assert_eq!(user.roles, vec!["read-only".to_string()]);
    }

    #[tokio::test]
    async fn rejects_an_expired_token() {
        let token = mint(|claims| {
            claims.insert("exp".into(), json!(1));
        });
        let err = verifier()
            .verify(&token)
            .await
            .expect_err("expired token is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[tokio::test]
    async fn rejects_a_token_not_yet_valid() {
        let token = mint(|claims| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs();
            claims.insert("nbf".into(), json!(now + 3600));
        });
        let err = verifier()
            .verify(&token)
            .await
            .expect_err("not-yet-valid token is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[tokio::test]
    async fn rejects_a_token_from_the_wrong_issuer() {
        let token = mint(|claims| {
            claims.insert(
                "iss".into(),
                json!("https://not-the-configured-issuer.test.invalid/"),
            );
        });
        let err = verifier()
            .verify(&token)
            .await
            .expect_err("wrong issuer is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[tokio::test]
    async fn rejects_a_token_missing_a_required_claim() {
        let token = mint(|claims| {
            claims.remove("sub");
        });
        let err = verifier()
            .verify(&token)
            .await
            .expect_err("missing sub is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[tokio::test]
    async fn rejects_a_token_whose_signature_does_not_match_the_published_key() {
        // Same `kid`, same claims, signed with a *different* key than the one `test_jwks`
        // publishes under that `kid` -- the tampering a stolen-but-unsigned-by-us token, or a
        // confused-deputy re-signing attempt, would produce.
        let other_key_pem = "-----BEGIN PRIVATE KEY-----\n\
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCvi81HUnuf25Zf\n\
fNrN0yZnbP05lkxnoMdCGLVgcRqjbyc0Vtf5LH7EKYOVM/FG/U1ivPec8BFtMpAp\n\
a62EaNF6VIr94JHLfs5CPBOsFuIhFQhg49E5abAO5kmKkUooXreLCLC7xGzy5WX7\n\
sEW/1rRmFSprws+IQZ/NA6rSrIY4bEQRuRKgtWAlT72kW33TEYo1EZDgsj84vt0s\n\
e/i4ee5ar2N7JA0hwLJ+PxNiRvbaJVa2s53l5vufuYWARj2UNIj7y9wwORnV1nPO\n\
HcQjNNiOJBcJKfh+iL39RcmyW7Mb2t0RQFYuFBwoVdQxVhAwGs19d5soeUTYeiIV\n\
ETOFmf65AgMBAAECggEAIDWRxPYapj5jZSJSwESvjXcHMF+GJdZvcQ55Cxi9l0Kw\n\
Cg+sIXU7TjFCyifFa63S2tzKvwIiZGuMXXk7FWopE127QfFINvMNk8QTpPXu6DyE\n\
dMigLT1Z1yYEVNcrKOSWHz3JNa6JAfk6wNc7OQODRp64EZ0lOH43/KUhXPXYS7Yt\n\
4crKXobkBLHMG3m6BQswKIY5vOyL6afyyLAkp7UBns3g/w8Kx22yNLST9xeMFFGk\n\
M+pj8fgT2jLs/IpUdKJH9G6ez3uWW4Yk/0dDIvfP72SD9qj3ktVMqNSUzKG/1qcm\n\
SwdZkizvwPbKhWxptOOBOHcCKVIRlyvx+BApK/D/rQKBgQDbQBYNErq5Bf/GE6Mz\n\
DeuG/Lyht9OlhfpYM/XdzNKt8GRLsD/x+6NjAN7dt2VfqWsKAXRmq+kL7C8CLZoQ\n\
pfy1aFviBhpDVNwS3o+5kGmuKNfBmX8zVhVs+nwl0XEa3L3In5Y+k3QrJjRNb3kZ\n\
f6SspBXAk467O6C8owr3a3yB1QKBgQDM+GP5lqjftTGfidNd85IrUGxY1POClDnB\n\
mEf/IV+uJRpL57HfLV0z2PevgjJlcfQuB1paINJwxfH3CXkId8TyZKWgcCS/xmXB\n\
uXVOB4Twbk399wFi8uZNABmdznqMkkU0zNVVj54z2T0ERRObAVtT8yHa6lMN9sOq\n\
3AFzRtXXVQKBgH+m72/LINYLDSE5W8Kk7yWXzwflLJ/pwplKH3N1BpDpLqv2wTRV\n\
i4pf/mJenfI1hLG9qRUCMFyVtcTx4gqhaeIBEcYmQXJEXSHLXSjwUOdqtjvs7+dm\n\
znC14kRujgjSztiZOfPTDEb3JmqTZZGYBLvTiSqnfum6TNqnnwHxHfvFAoGABPdv\n\
1Lhl1yXY0fjQ+lHQlOQZ+/0M+XkF/T7nX7M7Ukjr3jL7CGFdBMiZF9ObzQF53TOo\n\
aM6qyrjBKC8+k4nzZ7wwlzagbVUtWghYY0+jVQAXO7QkgHVKR0tdU4mRRp60tpbQ\n\
BIa6Wp9E7zmNRBBAWkRl6ZwL7yavjxBNqLFqtRECgYEAhwakTjVCuLI9cZHarj9Y\n\
91tvJarqgFxJcMeriAiSzbJapa/r5IwthyPenNHb2NIOlab+oAgR7/AOVdGpG8Dk\n\
1MP+8k20gsigNLnJh4wHpn/LNdK/NyzXYMHAHzFklTVff8evM5O5MeyFyZAk3lz6\n\
8Xqk+VmPDS6s0mZ/Z0An2I8=\n\
-----END PRIVATE KEY-----\n";
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some(TEST_KID.to_string());
        let key =
            EncodingKey::from_rsa_pem(other_key_pem.as_bytes()).expect("other test RSA key parses");
        let token = encode(
            &header,
            &json!({"sub": "operator-1", "iss": TEST_ISSUER, "exp": now + 3600}),
            &key,
        )
        .expect("mint token signed by the wrong key");

        let err = verifier()
            .verify(&token)
            .await
            .expect_err("signature verified against the wrong key is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[tokio::test]
    async fn rejects_a_token_with_no_kid() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        // No `header.kid` set at all -- `verify` has no key to even try.
        let header = Header::new(Algorithm::RS256);
        let key = EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY_PEM.as_bytes()).unwrap();
        let token = encode(
            &header,
            &json!({"sub": "operator-1", "iss": TEST_ISSUER, "exp": now + 3600}),
            &key,
        )
        .expect("mint token with no kid");

        let err = verifier()
            .verify(&token)
            .await
            .expect_err("no kid is rejected");
        assert!(matches!(err, AuthError::Invalid));
    }

    #[test]
    fn extract_bearer_rejects_a_missing_header() {
        let headers = axum::http::HeaderMap::new();
        assert_eq!(extract_bearer(&headers), None);
    }

    #[test]
    fn extract_bearer_rejects_a_non_bearer_scheme() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(AUTHORIZATION, "Basic dXNlcjpwYXNz".parse().unwrap());
        assert_eq!(extract_bearer(&headers), None);
    }

    #[test]
    fn extract_bearer_reads_the_token_out_of_a_well_formed_header() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(AUTHORIZATION, "Bearer abc.def.ghi".parse().unwrap());
        assert_eq!(extract_bearer(&headers), Some("abc.def.ghi"));
    }

    #[test]
    fn sparql_query_exemption_is_driven_by_the_route_s_own_constant() {
        let req = Request::builder()
            .method(Method::POST)
            .uri(format!("/api/v1{}", crate::routes::graph::SPARQL_QUERY_PATH))
            .body(axum::body::Body::empty())
            .unwrap();
        assert!(is_open(&req));
    }
}
