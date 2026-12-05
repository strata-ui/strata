"""Strata for Python (spec 23): layers 0 and 1 generated from the schema, layer 2 by hand.

Layer 1: `Batch` with typed setters and the sub-format encoders of `formats`, `read_events`
with one event class per type (`TextChanged`, `events`), `IdAllocator`, `Queries` (futures)
and `Diagnostics`. Layer 2: `strata.ui` (elements, components with state, keyed diffing,
handlers, `App.run` and `App.run_async`) and `strata.signal`.
"""

from strata._generated import formats, ids
from strata._generated import reader as events
from strata._generated.allocator import IdAllocator
from strata._generated.diagnostics import DiagnosticError, Diagnostics
from strata._generated.ffi import StrataError, VersionError
from strata._generated.queries import Queries
from strata._generated.reader import Event, ReadError, read_events
from strata._generated.writer import Batch, string_list

__all__ = [
    "Batch",
    "DiagnosticError",
    "Diagnostics",
    "Event",
    "IdAllocator",
    "Queries",
    "ReadError",
    "StrataError",
    "VersionError",
    "events",
    "formats",
    "ids",
    "read_events",
    "string_list",
]
