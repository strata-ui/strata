# 26 Security

## 26.1 Trust boundaries

| Source | Trust | Consequence |
| --- | --- | --- |
| command buffer of the app (in-process) | the app is trusted, but its buffer can be faulty | total and robust parser; errors only as diagnostics |
| command buffer over a transport | untrusted until authenticated | token, TLS, limits, file access blocked ([20](20-transport-web.md)) |
| resources (images, SVG, fonts, templates, style packages) | can come from third-party sources (downloads, mods, community themes) | memory-safe decoders, size and time limits |
| data from other apps (clipboard, drag and drop) | untrusted | size limits, format validation |
| agents | untrusted | endpoint off by default, consent, local only ([18](18-accessibility-agents.md)) |

## 26.2 Requirements for the core

- **No network:** The core MUST NOT open network connections, except on the web for explicitly requested resources and in `strata-host` for the transport. There is no telemetry.
- **Total parser:** No buffer, sub-format or resource MAY lead to a crash, an endless loop, unbounded memory or undefined behavior. All lengths are checked before access; the limits from [05](05-data-model.md) apply.
- **`unsafe` only at the edges:** Unsafe Rust code is only allowed in the modules for the C interface and the platform layer and MUST each carry a justification (`// SAFETY:`).
- **Decoders:** Images, fonts and SVG MUST be decoded with memory-safe libraries. SVG without scripts, without external references, with limits for nesting and element count.
- **Templates:** The expression language has no loops and no recursion; evaluation is bounded by a step limit per expression. Template files MUST NOT load other files except through resources registered by the app.
- **Style packages:** ZIP files are read without extracting them to disk; paths with `..` or absolute paths are invalid; limits for total size (64 MiB) and file count (4,096).
- **Shaders:** Only WGSL validated by naga with the interface from [14](14-rendering.md). If the GPU hangs (driver timeout), the core treats it as device loss. Style packages from third-party sources SHOULD be loaded with the resource flag `no_shaders`; the core then ignores all shaders in them.
- **URIs:** `OPEN_URI` always rejects `javascript:` and `data:` URIs (`PERMISSION_DENIED`). Which other schemes an app opens is the app's responsibility.
- **Passwords:** Contents of `input` with `password` appear neither in the semantics tree, nor in the agent endpoint, nor in recordings ([27](27-testing-tools.md)), nor in diagnostics.
- **Clipboard:** Reading only on an explicit query by the app; no automatic monitoring.

## 26.3 Verification

| Method | Scope | Frequency |
| --- | --- | --- |
| Fuzzing (cargo-fuzz) | buffer parser, every sub-format, KDL templates, style packages, image, font and SVG loading, transport framing | continuously in the background, short run in every CI run |
| Miri | parser and all modules with `unsafe` | every CI run |
| Sanitizers (address, thread) | core with a C test program | nightly |
| Dependency checks (cargo-deny, cargo-audit) | licenses, known vulnerabilities | every CI run |
| Conformance tests | including faulty buffers (negative tests) | every CI run |

## 26.4 Shipping

- Releases are built reproducibly, signed (e.g. Sigstore) and published with a software bill of materials (SBOM).
- Vulnerabilities are received through a dedicated reporting address (`SECURITY.md`); fixes are released for the current and the previous minor version.
