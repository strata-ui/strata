# 02 C interface

The entire native interface of Strata consists of four functions and a version query. Everything else goes through command and event buffers.

## 2.1 Header

```c
/* strata.h, ABI version 1 */
#ifndef STRATA_H
#define STRATA_H
#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define STRATA_ABI_VERSION 1

typedef struct StrataContext StrataContext;

typedef enum StrataRenderer {
    STRATA_RENDERER_AUTO = 0,
    STRATA_RENDERER_GPU = 1,
    STRATA_RENDERER_SOFTWARE = 2
} StrataRenderer;

typedef enum StrataInitFlags {
    STRATA_INIT_DEBUG          = 1u << 0, /* extra checks, lint diagnostics */
    STRATA_INIT_HEADLESS       = 1u << 1, /* no display, render to memory (tests) */
    STRATA_INIT_EMBEDDED       = 1u << 2, /* the host drives the event loop (see spec/19) */
    STRATA_INIT_NO_SYSTEM_MENU = 1u << 3, /* macOS: do not create the standard menu bar */
    STRATA_INIT_WEB_DOM        = 1u << 4  /* web: DOM backend instead of canvas (see spec/20) */
} StrataInitFlags;

typedef struct StrataConfig {
    uint32_t    struct_size;     /* MUST be sizeof(StrataConfig) */
    uint32_t    abi_version;     /* MUST be STRATA_ABI_VERSION */
    uint32_t    flags;           /* StrataInitFlags */
    uint32_t    renderer;        /* StrataRenderer */
    const char* app_id;          /* UTF-8, e.g. "dev.cutleast.modmigrator"; required */
    const char* app_name;        /* UTF-8, display name; required */
    const char* app_version;     /* UTF-8 or NULL */
    const char* resource_root;   /* UTF-8 path for relative resource paths, or NULL */
    uint32_t    max_event_coalesce_ms; /* 0 = default (one frame) */
    uint32_t    reserved[7];     /* MUST be 0 */
} StrataConfig;

/* Return codes: 0 = success, negative = error (see spec/24) */
#define STRATA_OK                     0
#define STRATA_E_INVALID_ARGUMENT    -1
#define STRATA_E_BAD_MAGIC           -2
#define STRATA_E_UNSUPPORTED_VERSION -3
#define STRATA_E_MALFORMED_BUFFER    -4
#define STRATA_E_NOT_UI_THREAD       -5
#define STRATA_E_SHUT_DOWN           -6
#define STRATA_E_PLATFORM            -7
#define STRATA_E_OUT_OF_MEMORY       -8
#define STRATA_E_GPU_UNAVAILABLE     -9
#define STRATA_E_ALREADY_INITIALIZED -10
#define STRATA_E_INTERNAL            -11

uint32_t strata_abi_version(void);

int32_t strata_init(const StrataConfig* config, StrataContext** out_context);

int32_t strata_submit(StrataContext* context,
                      const uint8_t* buffer, size_t length);

int32_t strata_frame(StrataContext* context, int32_t timeout_ms,
                     uint8_t* events, size_t capacity, size_t* written);

void strata_shutdown(StrataContext* context);

#ifdef __cplusplus
}
#endif
#endif
```

## 2.2 Functions

### `strata_abi_version`

Returns the ABI version of the loaded library. Bindings MUST check it before `strata_init` and abort with a clear error message if it does not match. May be called from any thread at any time.

### `strata_init`

- Creates a context. At most one context MAY exist per process at a time; a second call returns `STRATA_E_ALREADY_INITIALIZED`.
- The calling thread becomes the **UI thread**. On macOS and iOS this MUST be the main thread of the process, otherwise `STRATA_E_NOT_UI_THREAD`.
- With `STRATA_RENDERER_AUTO` the core picks the GPU and falls back to the CPU renderer on failure. With `STRATA_RENDERER_GPU` a failure returns `STRATA_E_GPU_UNAVAILABLE`.
- After success, the first `strata_frame` delivers at least the events `CAPABILITIES` and `SYSTEM_SETTINGS`.
- Strings in `StrataConfig` are copied; the app may free them afterwards.

### `strata_submit`

- Hands over a command buffer ([03](03-buffer-format.md)).
- The core MUST have copied or processed the buffer completely before it returns. The app MAY reuse the memory immediately afterwards.
- May be called **from any thread**. Buffers are queued and applied in the next frame in global arrival order ([10](10-frame-model.md)).
- Checks only the header synchronously (magic, version, lengths). Errors there return a negative code and the buffer is discarded. Errors in individual commands are reported asynchronously as `DIAGNOSTIC`.
- A `submit` from another thread wakes up a blocking `strata_frame`.

### `strata_frame`

- May only be called on the UI thread.
- Sequence: process operating system events, apply pending batches, compute style, text, layout and scene, render when needed, write events into the app's buffer.
- `timeout_ms`: `0` returns immediately after one pass; `-1` blocks until at least one event is available; a positive value blocks at most that long.
- Return value: number of events written (≥ 0) or a negative error code.
- `written` receives the number of bytes written.
- If `capacity` is too small for all events, the core writes as many complete events as fit and sets the flag `MORE` in the event header. The app SHOULD then call again immediately with `timeout_ms = 0`. A single event is never split.
- Recommended buffer size: 256 KiB. Minimum size: 4 KiB (otherwise `STRATA_E_INVALID_ARGUMENT`).
- In embedded mode (`STRATA_INIT_EMBEDDED`) `strata_frame` never blocks; `timeout_ms` is treated as 0.

### `strata_shutdown`

- Closes all windows, frees all resources and destroys the context.
- May only be called on the UI thread.
- After it returns, `context` is invalid. Concurrent `strata_submit` calls from other threads MUST either complete before the shutdown or return `STRATA_E_SHUT_DOWN`; they MUST NOT crash.

## 2.3 Typical loop

```c
StrataConfig cfg = { sizeof(StrataConfig), STRATA_ABI_VERSION, 0, STRATA_RENDERER_AUTO,
                     "dev.example.app", "Example", "1.0", NULL, 0, {0} };
StrataContext* ctx;
if (strata_init(&cfg, &ctx) != STRATA_OK) return 1;

uint8_t events[256 * 1024];
size_t written;
build_initial_ui(ctx);            /* writes buffers and calls strata_submit */

for (;;) {
    int32_t n = strata_frame(ctx, -1, events, sizeof events, &written);
    if (n < 0) break;
    if (handle_events(ctx, events, written) == QUIT) break;  /* may call strata_submit */
}
strata_shutdown(ctx);
```

## 2.4 Rules for implementations

- No Rust panic MAY cross the C boundary. Every exported function MUST catch panics and return `STRATA_E_INTERNAL`; the context is then considered corrupted and accepts only `strata_shutdown`.
- Exported functions MUST NOT block indefinitely, except `strata_frame` with `timeout_ms = -1`.
- The library MUST be shipped as a dynamic library (`strata.dll`, `libstrata.dylib`, `libstrata.so`) and as a static library.
- Symbols MUST start with `strata_`. Other exports are forbidden.
- Rust apps MAY use the core directly as a crate without the C ABI ([23](23-bindings.md)); the buffer format stays the same.
