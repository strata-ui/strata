# Bundled fonts

The emergency font of spec 12.1. It is compiled into the core so that text renders without
system fonts; headless contexts use only these fonts (spec 27.1).

| File                   | Font              | Version | Source                                                                              | License                 |
| ---------------------- | ----------------- | ------- | ----------------------------------------------------------------------------------- | ----------------------- |
| `NotoSans-Regular.ttf` | Noto Sans Regular | 2.015   | [notofonts/latin-greek-cyrillic](https://github.com/notofonts/latin-greek-cyrillic) | SIL OFL 1.1 (`OFL.txt`) |

SHA-256 of `NotoSans-Regular.ttf`: `f3961a9cde016d41a4879aecda1474d3a36d6bf54fa0e4643de029cc2248b0e8`.

The file was taken from the crates.io package `oxifont-bundled` 0.2.2, which redistributes the
upstream release unchanged. Before the first release a maintainer compares it with the upstream
release file (same hash) and records that here.

Bundled fonts keep their own license and ship with it (spec 29.1, docs/rules/dependencies.md);
`OFL.txt` must be distributed with every binary that contains the core.
