// Conventional Commits for merge request titles (they become the squash commit on master).
// Rules: docs/rules/git-and-prs.md. Everything except `scopes` is organisation-wide; a satellite
// repository extends the synced copy of this file and overrides only `scope-enum`.

/** Scopes of the `strata` repository: scope name and the paths it covers. */
const scopes = {
  core: "core/ (changes spanning several core modules)",
  parser: "core: command buffer parser",
  nodes: "core: node table and tree rules",
  style: "core: property store, states, inheritance",
  text: "core: fonts, shaping, text input",
  layout: "core: layout",
  scene: "core: scene building",
  render: "core: renderers",
  a11y: "core: semantics tree, accessibility",
  platform: "core: platform layer",
  ffi: "core: C ABI",
  host: "host/ (strata-host)",
  schema: "schema/ and the generated spec tables",
  gen: "tools/strata-gen and its language backends",
  py: "bindings/python",
  rs: "bindings/rust",
  ts: "bindings/typescript",
  qt: "bindings/python strata-qt adapter",
  web: "WebAssembly build and @strata-ui/web",
  styles: "styles/",
  conformance: "conformance/",
  bench: "bench/",
  examples: "examples/",
  spec: "spec/ and spec/rfcs/",
  tools: "tools/ except the generator",
  rules: "docs/rules/, templates/, AGENTS.md, CLAUDE.md, lint and format configs",
  ci: ".gitlab-ci.yml, .gitlab/ci/ and .gitlab/scripts/",
  deps: "dependency and toolchain updates",
  repo: "repository-wide changes no other scope covers",
};

export default {
  extends: ["@commitlint/config-conventional"],
  rules: {
    "type-enum": [
      2,
      "always",
      [
        "build",
        "chore",
        "ci",
        "docs",
        "feat",
        "fix",
        "perf",
        "refactor",
        "revert",
        "style",
        "test",
      ],
    ],
    "scope-empty": [2, "never"],
    "scope-enum": [2, "always", Object.keys(scopes)],
    "header-max-length": [2, "always", 72],
  },
};
