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
