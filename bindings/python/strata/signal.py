"""Qt-like signals for layer 2 (spec 23.6 Python): `clicked.connect(handler)`.

A signal is plain Python: the core never calls into the app (rule N1). Layer 2 reads the
events of a frame and emits the matching signals afterwards, on the UI thread.
"""

from __future__ import annotations

from typing import TYPE_CHECKING, Generic, TypeVar

if TYPE_CHECKING:
    from collections.abc import Callable

__all__ = ["Signal"]

T = TypeVar("T")


class Signal(Generic[T]):
    """A list of slots called in connection order with one value."""

    __slots__ = ("_slots",)

    def __init__(self) -> None:
        """A signal without slots."""
        self._slots: list[Callable[[T], object]] = []

    def connect(self, slot: Callable[[T], object]) -> Callable[[T], object]:
        """Calls `slot` on every `emit`; returns it, so `connect` works as a decorator."""
        self._slots.append(slot)
        return slot

    def disconnect(self, slot: Callable[[T], object]) -> None:
        """Removes `slot` (its first connection); raises `ValueError` if it is not connected."""
        self._slots.remove(slot)

    def emit(self, value: T) -> None:
        """Calls the slots; a slot connected or removed during the emit takes effect next time."""
        for slot in tuple(self._slots):
            slot(value)

    def __len__(self) -> int:
        """The number of connections."""
        return len(self._slots)
