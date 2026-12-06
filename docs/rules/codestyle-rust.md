# Rust code style

Purpose: toolchain, formatter, lint set and idioms for all Rust code (core, host, bindings, tools).
General rules are in [codestyle-general.md](codestyle-general.md), the error model in [error-handling.md](error-handling.md), `unsafe` in [security.md](security.md).

Scope: organisation-wide.

## Toolchain and MSRV

- **Edition 2024** for every crate, inherited from `[workspace.package]`. _Enforced by: [workspace-lints.toml](snippets/workspace-lints.toml) (later the root `Cargo.toml`)._
- **Pinned development toolchain.** [rust-toolchain.toml](../../rust-toolchain.toml) names an exact stable release so rustfmt and clippy give identical results everywhere. It moves to the newest stable at least every 12 weeks, in a `build(deps)` PR that also fixes new lint findings. _Enforced by: rustup reads the file; review for the cadence._
- **MSRV policy (proposal, maintainers may change it).** The minimum supported Rust version is `rust-version` in `[workspace.package]`. It trails the pinned toolchain by about six months (four stable releases), is never below 1.85 (first release with edition 2024) and never below what a core dependency requires. Raising it is its own `build(deps)` PR with a changelog entry; after 1.0 only in minor releases. Why: wide platform support (D-009) also means older distribution compilers. _Enforced by: Cargo refuses older compilers; the `msrv` CI job builds with exactly that version._
- **Nightly only where required.** Miri and cargo-fuzz run on the nightly pinned in [.github/nightly-toolchain](../../.github/nightly-toolchain); nothing else needs nightly features. _Enforced by: CI builds on the pinned stable._

## Formatting and lints

- **rustfmt** with [rustfmt.toml](../../rustfmt.toml), stable options only. _Enforced by: `cargo fmt --all --check` in CI._
- **One lint set.** Lint levels live in `[workspace.lints]` ([snippet](snippets/workspace-lints.toml)): rustc lints for docs and API hygiene, clippy `pedantic`, and selected restriction lints. Settings such as test exemptions and disallowed types are in [clippy.toml](../../clippy.toml). _Enforced by: `cargo clippy --workspace --all-targets --all-features -- -D warnings`._
- **Every crate inherits the lints.** Each member crate declares `[lints] workspace = true` and relaxes nothing crate-wide. _Enforced by: `strata_rules.py check`._
- **`#[expect]` over `#[allow]`.** Suppress with `#[expect(lint, reason = "...")]` so stale suppressions surface; use `#[allow]` only for lints that fire on some targets only. _Enforced by: clippy `allow_attributes_without_reason` (reason), review (choice of attribute)._

## Idioms

- **Newtypes for IDs and units.** `NodeId`, `PropertyId`, logical pixels and codepoint indices (spec README, "Notation") get their own types; bare integers do not cross module boundaries. Why: units and index kinds are easy to confuse. _Enforced by: review._
- **Checked conversions.** Use `try_from` or a documented helper instead of `as` where a value can be truncated or change sign. _Enforced by: clippy pedantic cast lints._
- **Small public surface.** Items are private or `pub(crate)` by default; `pub` only for the crate's API. _Enforced by: rustc `unreachable_pub`._
- **Error types.** Libraries define error enums with `thiserror` and propagate with `?`; `anyhow` only in binaries and tools. _Enforced by: review._
- **Lazy statics.** Use `std::sync::OnceLock` or `LazyLock`, not macro crates. _Enforced by: review; [dependencies.md](dependencies.md)._
- **Additive features.** Cargo features only add functionality and every combination builds; CI builds default and all features. _Enforced by: CI._
- **Iterators first.** Prefer iterators and slice methods; index loops only in measured hot code ([performance.md](performance.md)). _Enforced by: clippy `needless_range_loop`, review._

## Documentation

- **Doc sections.** Rustdoc uses `# Errors`, `# Panics` and `# Safety` sections where they apply, and intra-doc links resolve; what must be documented is in [documentation.md](documentation.md). _Enforced by: clippy `missing_errors_doc`, `missing_panics_doc`, `missing_safety_doc`; `cargo doc` with `-D warnings`._
