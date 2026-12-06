"""Strata for Python: layers 0 and 1 (spec 23), generated from the schema.

Layer 2 (components, signals) comes later; until then apps use `Batch` and `read_events`.
"""

from strata._generated import ids
from strata._generated.reader import Event, ReadError, read_events
from strata._generated.writer import Batch, string_list

__all__ = ["Batch", "Event", "ReadError", "ids", "read_events", "string_list"]
