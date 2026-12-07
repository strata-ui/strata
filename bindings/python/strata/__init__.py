"""Strata for Python (spec 23): layers 0 and 1 generated from the schema, layer 2 by hand.

Layer 1: `Batch` and `read_events`. Layer 2: `strata.ui` (elements, components with state,
keyed diffing, handlers, `App.run` and `App.run_async`) and `strata.signal`.
"""

from strata._generated import ids
from strata._generated.reader import Event, ReadError, read_events
from strata._generated.writer import Batch, string_list

__all__ = ["Batch", "Event", "ReadError", "ids", "read_events", "string_list"]
