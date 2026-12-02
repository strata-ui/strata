# 14 Rendering

## 14.1 Paint order of a node

For every visible node the core draws in this order:

1. Outer shadows from `box_shadow` (last list entry at the bottom)
2. In-app material: blur of what is already drawn, inside the node shape (`backdrop_blur`, `backdrop_saturation`)
3. `background_color`
4. `background` (PaintList, from bottom to top)
5. `shader`
6. Inner shadows from `box_shadow`
7. Border (`border_width`, `border_color`, `border_style`)
8. Own content: glyphs (`text`, `input`), image, path, draw list or canvas image
9. Children in paint order ([11](11-layout.md), 11.8), clipped to the inner edge of the border with `overflow clip` (with corner radii)
10. Outline (`outline_*`)

Background, shader, inner shadows and border follow the shape from `corner_radius` and `corner_smoothing`. `corner_smoothing` > 0 produces a superellipse whose corners match the iOS shape at 0.6.

## 14.2 Layers

A node is drawn with its subtree into a separate layer and then composited when at least one of these holds: `opacity` < 1, `blur` > 0, `blend_mode` ≠ `normal`, `mask` or `clip_path` set. The layer is blended onto what lies below with `opacity` and `blend_mode`. Transforms do not create a layer as long as none of the conditions holds. The core MAY cache layers and reuse them when the subtree is unchanged.

## 14.3 Anti-aliasing and colors

- All shapes and lines are anti-aliased analytically. Edges that lie on the pixel grid MUST be sharp.
- Output in sRGB. On HDR displays, Strata content is shown as SDR content at system brightness. Extended color space: after 1.0 (proposal).
- Blending and gradients: see [04](04-value-encoding.md), section 4.3.

## 14.4 Images

- Images are stored with premultiplied alpha and filtered with mipmaps when downscaled (`image_rendering smooth`) or with nearest neighbor (`pixelated`).
- SVG resources are rasterized at the displayed size in device pixels and rasterized again when the size or scale factor changes.
- `tint` colors single-color icons: result color = `tint` RGB, alpha = image alpha × `tint` alpha.
- `nine_slice`: corners unscaled, edges stretched in one direction, the center in both.

## 14.5 In-app materials

`backdrop_blur` blurs everything that was already drawn below the node **within the same window**, clipped to the node shape. Only a system material (`backdrop` on the window, [17](17-platform.md)) or a `transparent` window shows the desktop behind the window. If the setting "reduce transparency" is active and `follow_system_settings` is set, the core draws only the background color at full opacity instead of the blur.

Note: in-app blur costs an additional render pass per node. Bindings SHOULD recommend in their documentation to use it for bars and overlays, not for list items.

## 14.6 Shaders

A `shader` is a resource with WGSL source that has exactly one fragment entry point `main` with the following interface:

```wgsl
struct StrataUniforms {
    size: vec2<f32>,          // logical size of the border box
    scale: f32,               // scale factor (physical per logical)
    time: f32,                // seconds since context start
    pointer: vec2<f32>,       // pointer, local in px, (-1, -1) when outside
    pointer_pressed: f32,     // 1.0 when the primary button is pressed
    state: u32,               // StateMask of the node
    params: array<vec4<f32>, 8>, // shader_param_0 to shader_param_7
}

@group(0) @binding(0) var<uniform> strata: StrataUniforms;
// only with the resource flag shader_backdrop:
@group(0) @binding(1) var strata_backdrop: texture_2d<f32>;
@group(0) @binding(2) var strata_sampler: sampler;

@fragment
fn main(@location(0) local: vec2<f32>) -> @location(0) vec4<f32> {
    // local: position in px inside the border box
    // return: color in gamma-encoded sRGB, premultiplied alpha
}
```

Rules:

- The core MUST validate and translate the shader with naga at registration. Errors produce `RESOURCE_FAILED` with the translator's message.
- Only the bindings listed above are allowed. Storage buffers, storage textures, atomics and further entry points are forbidden.
- A shader without the flag `shader_animated` is only evaluated again when size, parameters, state or pointer change. With the flag, the core redraws the window every frame as long as the node is visible.
- `strata_backdrop` contains what is already drawn below the node (as with `backdrop_blur`), in device pixels.
- On the CPU renderer and on platforms without shader support (feature bit 24) the shader is skipped (`UNSUPPORTED_ON_PLATFORM`).

## 14.7 Draw lists (`draw_list`)

A `canvas` can show a draw list. Format: a sequence of commands, each a `u32 op` followed by its arguments; all coordinates in px relative to the content box.

| op | Name | Arguments |
| --- | --- | --- |
| 1 | `BEGIN_PATH` | none |
| 2 | `MOVE_TO` | f32 x, y |
| 3 | `LINE_TO` | f32 x, y |
| 4 | `QUAD_TO` | f32 cx, cy, x, y |
| 5 | `CUBIC_TO` | f32 c1x, c1y, c2x, c2y, x, y |
| 6 | `ARC_TO` | f32 rx, ry, x_rotation_deg, u32 large_arc, u32 sweep, f32 x, y |
| 7 | `CLOSE` | none |
| 8 | `RECT` | f32 x, y, w, h (adds a rectangle to the path) |
| 9 | `ROUNDED_RECT` | f32 x, y, w, h, r_tl, r_tr, r_br, r_bl |
| 10 | `ELLIPSE` | f32 cx, cy, rx, ry |
| 11 | `FILL` | f32 rgba[4], u32 fill_rule |
| 12 | `FILL_PAINT` | u32 offset, u32 length (DataRef to a PaintList with one entry), u32 fill_rule |
| 13 | `STROKE` | f32 rgba[4], f32 width, u32 cap, u32 join, f32 miter_limit |
| 14 | `SAVE` | none |
| 15 | `RESTORE` | none |
| 16 | `TRANSFORM` | f32 a, b, c, d, e, f (affine matrix, appended) |
| 17 | `CLIP` | u32 fill_rule (clips to the current path) |
| 18 | `IMAGE` | u32 resource, f32 x, y, w, h, f32 opacity |
| 19 | `TEXT` | u32 offset, u32 length (UTF-8), f32 x, y (baseline), f32 size, f32 rgba[4], u32 weight, u32 family_offset, u32 family_length (StringList) |
| 20 | `SET_OPACITY` | f32 opacity (for the following draw commands until `RESTORE`) |

Unknown commands end the evaluation of the list with `MALFORMED_DATA`. For large, constantly changing drawings an app SHOULD use `canvas_image` with `RESOURCE_WRITE` or a shader.

## 14.8 Renderers

- **GPU:** wgpu with Direct3D 12 (Windows), Metal (macOS, iOS), Vulkan (Linux, Android), OpenGL ES 3 as a fallback, WebGPU or WebGL 2 on the web.
- **CPU:** a complete software renderer without shader support, for systems without a usable GPU, virtual machines and headless tests.
- **Device loss:** If the GPU is lost (driver restart, sleep), the core MUST recreate all GPU resources from its own data without involving the app, and reports `DIAGNOSTIC` (info).
- **Headless:** renders with the CPU renderer into memory. Results MUST be bit-exact reproducible for the same input (fixed fonts, no time dependency except through a clock set by the test).
