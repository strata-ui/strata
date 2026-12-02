# TypeScript code style

Purpose: formatter, linter, compiler settings and idioms for all TypeScript and JavaScript code (`@strata-ui/*` packages, tooling configs).
General rules are in [codestyle-general.md](codestyle-general.md), the error model in [error-handling.md](error-handling.md).

Scope: organisation-wide.

## Tools

- **Prettier formats** TypeScript, JavaScript, JSON, YAML and Markdown with [.prettierrc.json](../../.prettierrc.json) (print width 100); the version is pinned exactly in [package.json](../../package.json). _Enforced by: `npx prettier --check .` in CI._
- **ESLint** uses [eslint.config.js](../../eslint.config.js): `@eslint/js` recommended, typescript-eslint `strictTypeChecked` and `stylisticTypeChecked`, JSDoc presence for exported API, and a few explicit rules. No formatting rules; that is Prettier's job. _Enforced by: `npx eslint --max-warnings 0 .` in CI._
- **tsc in strict mode plus extras** ([tsconfig.base.json](../../tsconfig.base.json)): `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`, `noImplicitOverride`, `verbatimModuleSyntax` and others. _Enforced by: `tsc --noEmit` per project in CI._
- **Package configs only add.** Each package `tsconfig.json` extends the base and may add `lib` (for example `DOM` in `@strata-ui/web`), paths and output settings, never relax a check. _Enforced by: review; the base file is a rule path (`rules` label)._
- **ESM only**, `"type": "module"`; tooling runs on Node 22.12 or newer. Runtime targets of the packages are in spec 23.6. _Enforced by: `engines` in package.json, tsc `module: NodeNext`._

## Idioms

- **No `any` and no non-null assertions.** Use `unknown` with narrowing, and handle `undefined` from indexing. _Enforced by: typescript-eslint strict rules, `noUncheckedIndexedAccess`._
- **Events are discriminated unions** (`{ type: "TextChanged", ... }`, spec 23.5) and every `switch` over them is exhaustive. _Enforced by: `@typescript-eslint/switch-exhaustiveness-check`._
- **Type-only imports** use `import type`. _Enforced by: `verbatimModuleSyntax`, `@typescript-eslint/consistent-type-imports`._
- **Explicit types at module boundaries.** Exported functions declare parameter and return types. Why: the public API must not change by inference. _Enforced by: `@typescript-eslint/explicit-module-boundary-types`._
- **Named exports only** in library code. Why: stable names across re-exports and bundlers. _Enforced by: ESLint `no-restricted-exports`._
- **Doc comments use TSDoc tags** (`@param`, `@returns`, `@throws`); what must be documented is in [documentation.md](documentation.md). _Enforced by: the JSDoc rules in eslint.config.js._
- **Throw `Error` subclasses only.** _Enforced by: `@typescript-eslint/only-throw-error` (strict config)._
- **Binary data through `DataView` and typed arrays**, no per-call allocation in layer 1 (spec 23.6, [performance.md](performance.md)). _Enforced by: `binding_write_rate` benchmark, review._
