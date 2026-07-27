# contreforts-product

The build-time product graph: a truthful statement of what this binary
actually contains. Part of the bootstrap epic
(contreforts/contreforts-workspace#20), phase C item C3 --
contreforts/contreforts-config-api#4.

Connectors describe themselves in Turtle (contreforts-connector-forgejo#9
is the only one that does today), and `contreforts-declaration`
(contreforts-core#14) defines what a valid self-description *is*. This
crate's `build.rs` collects every enabled connector's declaration,
validates each one, rejects two connectors that mint the same term, and
unions the rest into one product graph:

```rust
pub const PRODUCT_GRAPH_TTL: &str;
pub const PRODUCT_GRAPH_TRIPLE_COUNT: usize;
pub const CONTRIBUTORS: &[ContributorInfo];
```

See `src/assemble.rs` for the full design writeup, and `src/lib.rs` for
why `contreforts-kg` (which cannot depend on this crate or on the
connectors) and `dslabs/erp-sync` are this crate's two runtime consumers.

## This nesting is provisional

This crate lives nested inside `contreforts-config-api`, at `product/` --
the workspace member path is `crates/contreforts-config-api/product`.
Every other crate in this org is one-crate-per-repo; this one breaks that
deliberately, for the same reason `contreforts-declaration` does
(`crates/contreforts-core/declaration`, contreforts-core#14): to avoid
standing up a new repository before the mechanism has proven itself. It is
expected to be replaced by, or extended into, its own repository once
phase C is complete and the shape of this crate has stopped moving -- do
not mistake this nesting for a considered end state.

This crate does not depend on `contreforts-config-api` in any way (no
`path = "../"`, no use of anything `contreforts-config-api` exports),
specifically so that promotion to its own repository is a `git mv` plus
one `Cargo.toml` line, not a refactor. See
contreforts/contreforts-config-api#4 for the full discussion.

## Building and testing

This crate is not itself listed in `contreforts-workspace`'s root
`Cargo.toml` `members` yet -- that is a separate PR, sequenced after this
one merges (see the issue). To build or test it locally before that PR
lands, add `"crates/contreforts-config-api/product"` to that `members`
list and run, from the workspace root:

```bash
cargo test -p contreforts-product                    # connector feature off: empty graph, must succeed
cargo test -p contreforts-product --features forgejo  # forgejo declaration included
```
