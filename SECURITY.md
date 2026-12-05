# Security policy

Strata runs inside other people's processes and reads untrusted data, so we treat security reports with priority ([spec 26](spec/26-security.md)).

## Supported versions

Security fixes are released for the current and the previous minor version (spec 26.4).
Before 1.0, that means the two most recent `0.x` minor versions.

## Reporting a vulnerability

Do not report vulnerabilities in public issues, merge requests or chats.

Open a **confidential issue** in [strata/strata](https://code.moddingforge.com/strata/strata/-/issues/new) (tick "This issue is confidential" before you submit it). Only the maintainers can see it.

Please include:

- the affected component (core, `strata-host`, a binding, the generator) and version or commit,
- the platform,
- a description of the problem and its impact,
- steps or an input (for example a command buffer) that reproduce it.

The maintainers answer in the issue and agree on the fix and its disclosure with you.
