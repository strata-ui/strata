# 25 Versioning and compatibility

Strata has four independent version numbers:

| Version | Where | Meaning |
| --- | --- | --- |
| Library version | packages, `kernel_version` in capabilities | SemVer of the implementation |
| ABI version | `strata_abi_version()`, `StrataConfig.abi_version` | C interface; changes only with incompatible changes to the functions or to `StrataConfig` |
| Format version | `format_version` in the buffer header | layout of header, records and data area |
| Schema version | `schema_version` in the schema, hash in the transport | catalog of commands, properties, events, enums |

## 25.1 Rules from 1.0 on

**Compatible (minor version of the schema):**

- new commands, properties, events, query kinds, diagnostic codes,
- new enum values at the end of an enum,
- new flag bits,
- new fields in reserved areas of sub-formats, as long as 0 means the previous behavior,
- new node types.

**Incompatible (major version of the schema and a new format version):**

- changing or removing an ID,
- changing the meaning or type of a field,
- changing a default value,
- reordering enum values.

## 25.2 Behavior with version differences

| Case | Behavior |
| --- | --- |
| binding newer than the core (same format version) | unknown opcodes and properties are skipped with a warning; the binding can check through `CAPABILITIES` (`kernel_version`) what is available |
| core newer than the binding | the binding skips unknown events (new types); bindings MUST tolerate unknown event types |
| different format version | `strata_submit` returns `STRATA_E_UNSUPPORTED_VERSION`; the transport rejects at `HELLO` |
| different ABI version | the binding aborts while loading, with a message |

## 25.3 Deprecated elements

- Deprecated elements are marked in the schema with `deprecated = "since 1.4: use X instead"`.
- Generators MUST carry the marker over into the target language (Python `warnings.deprecated`, Rust `#[deprecated]`, TypeScript `@deprecated`).
- An element may be removed at the earliest in the next major version and at the earliest 12 months after it was marked.

## 25.4 Before 1.0

Until 1.0.0, all IDs MAY change. Every pre-release increments `schema_version` (e.g. `1.0.0-draft.2`); bindings and core MUST then use exactly the same schema version.
