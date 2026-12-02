# Performance

Purpose: performance is one of the four goals (spec 01.1) with a measurable budget (spec 10.7).
These rules keep hot paths fast and make every regression visible before merge.

Scope: organisation-wide. Hot paths exist in the core and in binding layer 1.

## Hot paths

Hot paths: buffer parsing and command application, the property store, layout, scene building, render submission, and the layer-1 writers and readers of every binding.

- **No allocation per command.** The parser and the apply loop reuse buffers and tables; allocation is allowed per batch or frame, not per command. Why: the budget is 20 ns per command (spec 10.7). _Enforced by: benchmarks `submit_10k_set` and `bulk_10k`, review._
- **Incremental pipeline.** Each stage works only on what changed since the last frame; a frame without changes does no style, layout or render work (spec 10.3). _Enforced by: tests that assert no work on idle frames, benchmarks, review._
- **Nothing expensive per command.** No locks, system calls, I/O or log formatting on per-command paths; logging at most per batch and only when enabled. _Enforced by: review, benchmarks._
- **Data-oriented layout.** The core stores nodes and properties as tables (struct of arrays, IDs as indices, spec 29.5 step 4), not as pointer graphs. _Enforced by: review._
- **Layer 1 writes in place.** Bindings write with precompiled structs or `DataView`s into a growing buffer, without per-call allocation (spec 23.6). _Enforced by: benchmark `binding_write_rate` against the targets in spec 23.3._

## Measuring

- **Numbers for performance claims.** A `perf` MR, or any MR touching a hot path, includes before and after results of the relevant benchmarks from the same machine. _Enforced by: review, MR template._
- **Benchmarks have the spec 27.2 names** and live in `bench/` (Rust: criterion harness, proposal). _Enforced by: review._
- **Regressions fail CI.** A slowdown beyond the threshold in spec 27.2 fails the build. A deliberate trade-off needs maintainer approval and updates the stored baseline in the same MR. _Enforced by: benchmark CI job (to be added with the first benchmark, spec 29.5 step 5; storage and comparison tool still open)._
- **Profile before optimizing.** Micro-optimizations need a benchmark that shows the gain; otherwise prefer the simpler code. _Enforced by: review._
