// Entry point for `node --test tests/`: Node 22 runs a directory argument as a module, so this
// file loads every suite. Newer Node versions find the *.test.mjs files themselves.
import "./conformance.test.mjs";
import "./host.test.mjs";
import "./protocol.test.mjs";
