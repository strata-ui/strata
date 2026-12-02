# Dependencies

Purpose: every dependency is code we maintain without controlling it.
These rules keep the set small, compatibly licensed, reproducible and current.

Scope: organisation-wide.

## Adding a dependency

- **Justify every new runtime dependency** in the MR: what it does, why the standard library or an existing dependency is not enough, its maintenance health (activity, maintainers, release history), and what it pulls in transitively. _Enforced by: review._
- **Prefer what spec 01.3 names.** The core uses the building blocks listed there (winit, Taffy, Parley, Vello, AccessKit, ...); alternatives need an RFC. They stay behind internal interfaces ([architecture.md](architecture.md#dependency-direction-in-the-core)). _Enforced by: review._
- **Memory-safe decoders** for untrusted data: images, fonts and SVG are decoded with safe Rust libraries (spec 26.2). _Enforced by: review._
- **Tools are dev dependencies** and never ship in a released artifact. _Enforced by: review of manifests._

## Licenses

- **Everything we ship is compatible with MIT OR Apache-2.0** (spec 29.1). The allowlist is in [deny.toml](../../deny.toml): MIT, Apache-2.0, BSD, ISC, Zlib, Unicode and similar permissive licenses. Copyleft licenses (GPL, LGPL, AGPL, MPL) need a maintainer decision recorded in `deny.toml` as an exception. Bundled fonts keep their own license (OFL) and ship with it (spec 29.1). _Enforced by: cargo-deny `licenses` in CI; for npm and PyPI packages: review until a license checker runs in CI._

## Versions and updates

- **Lockfiles are committed** (`Cargo.lock`, `package-lock.json`, and the Python lockfile once bindings exist) and CI installs exactly from them (`--locked`, `npm ci`). Why: reproducible builds (spec 26.4). _Enforced by: CI flags._
- **Ranges in manifests, exact pins for formatters.** Manifests use caret ranges; tools whose output must not drift are pinned exactly: Rust toolchain ([rust-toolchain.toml](../../rust-toolchain.toml)), ruff (`required-version`), Prettier (exact version). _Enforced by: rustup, ruff, review of `package.json`._
- **Known vulnerabilities fail CI.** _Enforced by: cargo-deny `advisories` (RustSec) in every run; npm and PyPI: vulnerability alerts of the dependency bot._
- **Regular updates.** A dependency bot (proposal: Renovate running on the GitLab instance, weekly, grouped per ecosystem) proposes updates; security updates are merged first. _Enforced by: bot configuration (to be added with the first lockfile)._
- **One version per crate where possible.** Duplicate versions in the dependency tree are reported. _Enforced by: cargo-deny `bans` (`multiple-versions = "warn"`)._
- **CI inputs are pinned.** `include: project` names a full commit SHA, and CI images are pinned by digest with the tag in a comment. Why: tags and branches can be moved. _Enforced by: review (the current CI files use image tags until digests are resolved, see the notes in their headers)._
- **Remove what is unused** in the MR that stops using it. _Enforced by: review (proposal: cargo-machete in CI)._
