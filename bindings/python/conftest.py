"""Makes the `strata` package importable for the tests without installing it."""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).parent))
