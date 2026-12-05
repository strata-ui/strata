# Test fonts

Fonts that conformance cases load with `RESOURCE_CREATE` kind `font`. They are made for the tests and carry the license of this repository.

## StrataVarTest.ttf

Family `Strata Var Test`, one variable `wght` axis from 100 to 900 with the default instance at 100.
It maps `I` (a rectangle 700 units high with 50 units of side bearing on each side) and space; units per em are 1000.
The stem of `I` is 60 units wide at weight 100 and 500 units at 900; advances vary with it (`HVAR`).
Used by [render/text-variable-weight](../render/text-variable-weight.json): drawn at any instance other than the one it was shaped with, the stems no longer match the advances.

Built with fontTools from two masters: `fontTools.fontBuilder.FontBuilder` per master (`setupGlyf` with the rectangle from `TTGlyphPen`, `setupHorizontalMetrics`, `setupNameTable`, `setupOS2` with `usWeightClass` 100 and 900), then `fontTools.varLib.build` on a designspace with the axis above.
