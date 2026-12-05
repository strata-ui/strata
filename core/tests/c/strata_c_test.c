/* C test program for the C interface (spec 02, spec 29.5 step 6, spec 26.3).
 *
 * Drives the core only through strata.h: strata_abi_version, strata_init, strata_submit,
 * strata_frame and strata_shutdown, their error codes (spec 24.1) and the event buffer with
 * the flag MORE (spec 02.2, 03.2). Build and run it with core/tests/c/run.py, which passes
 * every schema ID this file needs as a -D define read from schema/strata.schema.toml (N3).
 *
 * Exit code 0 when every check passed; each failed check prints one line to stderr.
 */
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#include "strata.h"

#if !defined(STRATA_TEST_FORMAT_VERSION) || !defined(STRATA_TEST_OP_CREATE) ||               \
    !defined(STRATA_TEST_NODE_TYPE_BOX) || !defined(STRATA_TEST_EVENT_BATCH_APPLIED) ||    \
    !defined(STRATA_TEST_EVENT_DIAGNOSTIC) || !defined(STRATA_TEST_DIAG_NODE_EXISTS) ||    \
    !defined(STRATA_TEST_HEADER_SIZE) || !defined(STRATA_TEST_RECORD_SIZE)
#error "build with core/tests/c/run.py: it defines the schema IDs (N3)"
#endif

/* spec 03.2: bit 0 of the event header flags */
#define EVENT_FLAG_MORE 0x0001u
/* spec 02.2: the smallest event buffer strata_frame accepts */
#define MIN_EVENT_BUFFER 4096u
#define EVENT_BUFFER (256u * 1024u)
/* empty batches submitted at once to overflow a MIN_EVENT_BUFFER with BATCH_APPLIED */
#define MANY_BATCHES 200u
#define MANY_FIRST_ID 1000u

static int failures = 0;

#define CHECK(cond)                                                                           \
    do {                                                                                      \
        if (!(cond)) {                                                                        \
            fprintf(stderr, "%s:%d: check failed: %s\n", __FILE__, __LINE__, #cond);          \
            failures++;                                                                       \
        }                                                                                     \
    } while (0)

#define CHECK_CODE(expr, code)                                                                \
    do {                                                                                      \
        int32_t got_ = (expr);                                                                \
        if (got_ != (code)) {                                                                 \
            fprintf(stderr, "%s:%d: %s returned %d, expected %s (%d)\n", __FILE__, __LINE__,  \
                    #expr, (int)got_, #code, (int)(code));                                    \
            failures++;                                                                       \
        }                                                                                     \
    } while (0)

static uint8_t events[EVENT_BUFFER];

static void put_u16(uint8_t* at, uint16_t v) {
    at[0] = (uint8_t)(v & 0xFFu);
    at[1] = (uint8_t)(v >> 8);
}

static void put_u32(uint8_t* at, uint32_t v) {
    at[0] = (uint8_t)(v & 0xFFu);
    at[1] = (uint8_t)((v >> 8) & 0xFFu);
    at[2] = (uint8_t)((v >> 16) & 0xFFu);
    at[3] = (uint8_t)(v >> 24);
}

static uint16_t get_u16(const uint8_t* at) {
    return (uint16_t)(at[0] | (at[1] << 8));
}

static uint32_t get_u32(const uint8_t* at) {
    return (uint32_t)at[0] | ((uint32_t)at[1] << 8) | ((uint32_t)at[2] << 16) |
           ((uint32_t)at[3] << 24);
}

/* A command buffer of spec 03.1: header and `records` zeroed records, no data area. */
static size_t command_buffer(uint8_t* out, uint32_t records, uint32_t batch_id) {
    size_t length = STRATA_TEST_HEADER_SIZE + (size_t)STRATA_TEST_RECORD_SIZE * records;
    memset(out, 0, length);
    memcpy(out, "STRA", 4); /* spec 03.1 magic for commands */
    put_u16(out + 4, STRATA_TEST_FORMAT_VERSION);
    put_u32(out + 8, records);
    put_u32(out + 12, (uint32_t)length);
    put_u32(out + 16, 0);
    put_u32(out + 20, batch_id);
    return length;
}

/* Record `index` of a command buffer: opcode, node and argument a (spec 03.3). */
static void command(uint8_t* buffer, uint32_t index, uint16_t opcode, uint32_t node, uint32_t a) {
    uint8_t* rec = buffer + STRATA_TEST_HEADER_SIZE + (size_t)STRATA_TEST_RECORD_SIZE * index;
    put_u16(rec, opcode);
    put_u32(rec + 4, node);
    put_u32(rec + 8, a);
}

/* One event record (spec 03.4). */
typedef struct Event {
    uint16_t type;
    uint32_t node, a, b;
} Event;

/* Checks the event buffer header of one frame; returns the flags. */
static uint16_t check_events(size_t written, int32_t count) {
    CHECK(count >= 0);
    CHECK(written >= STRATA_TEST_HEADER_SIZE);
    if (count < 0 || written < STRATA_TEST_HEADER_SIZE) {
        return 0;
    }
    CHECK(memcmp(events, "STRE", 4) == 0); /* spec 03.1 magic for events */
    CHECK(get_u16(events + 4) == STRATA_TEST_FORMAT_VERSION);
    CHECK(get_u32(events + 8) == (uint32_t)count);
    uint32_t data_offset = get_u32(events + 12);
    CHECK(data_offset == STRATA_TEST_HEADER_SIZE + STRATA_TEST_RECORD_SIZE * (uint32_t)count);
    CHECK((size_t)data_offset + get_u32(events + 16) == written);
    return get_u16(events + 6);
}

static Event event_at(int32_t index) {
    const uint8_t* rec =
        events + STRATA_TEST_HEADER_SIZE + (size_t)STRATA_TEST_RECORD_SIZE * (size_t)index;
    Event e;
    e.type = get_u16(rec);
    e.node = get_u32(rec + 4);
    e.a = get_u32(rec + 8);
    e.b = get_u32(rec + 12);
    return e;
}

static StrataConfig config(void) {
    StrataConfig cfg;
    memset(&cfg, 0, sizeof cfg);
    cfg.struct_size = (uint32_t)sizeof(StrataConfig);
    cfg.abi_version = STRATA_ABI_VERSION;
    cfg.flags = STRATA_INIT_HEADLESS;
    cfg.renderer = STRATA_RENDERER_AUTO;
    cfg.app_id = "dev.strata.ctest";
    cfg.app_name = "C test";
    return cfg;
}

/* spec 02.1, 02.2, 24.1: the configuration is checked before a context exists. */
static void init_errors(void) {
    StrataContext* ctx = NULL;
    StrataConfig cfg = config();
    CHECK_CODE(strata_init(NULL, &ctx), STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_init(&cfg, NULL), STRATA_E_INVALID_ARGUMENT);
    cfg.struct_size -= 4;
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_E_INVALID_ARGUMENT);
    cfg = config();
    cfg.abi_version = STRATA_ABI_VERSION + 1;
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_E_UNSUPPORTED_VERSION);
    cfg = config();
    cfg.reserved[6] = 1;
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_E_INVALID_ARGUMENT);
    cfg = config();
    cfg.app_id = NULL;
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_E_INVALID_ARGUMENT);
    CHECK(ctx == NULL);
}

/* spec 02.2, 03.1: strata_submit checks the header synchronously. */
static void submit_errors(StrataContext* ctx) {
    static uint8_t buf[256];
    size_t length = command_buffer(buf, 1, 1);
    int other = 0;
    CHECK_CODE(strata_submit(ctx, NULL, length), STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_submit((StrataContext*)&other, buf, length), STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_submit(ctx, buf, 3), STRATA_E_BAD_MAGIC);
    buf[0] = 'X';
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_E_BAD_MAGIC);
    length = command_buffer(buf, 1, 1);
    put_u16(buf + 4, STRATA_TEST_FORMAT_VERSION + 1);
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_E_UNSUPPORTED_VERSION);
    length = command_buffer(buf, 1, 1);
    CHECK_CODE(strata_submit(ctx, buf, length - 4), STRATA_E_MALFORMED_BUFFER);
    CHECK_CODE(strata_submit(ctx, buf, 20), STRATA_E_MALFORMED_BUFFER);
    put_u32(buf + 12, 0); /* data_offset != 32 + 32 x record_count */
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_E_MALFORMED_BUFFER);
    length = command_buffer(buf, 1, 1);
    put_u32(buf + 24, 1); /* reserved0 */
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_E_MALFORMED_BUFFER);
}

/* spec 02.2: strata_frame refuses missing pointers and buffers below 4 KiB. */
static void frame_errors(StrataContext* ctx) {
    size_t written = 0;
    int other = 0;
    CHECK_CODE(strata_frame(ctx, 0, NULL, EVENT_BUFFER, &written), STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_frame(ctx, 0, events, EVENT_BUFFER, NULL), STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_frame(ctx, 0, events, MIN_EVENT_BUFFER - 1, &written),
               STRATA_E_INVALID_ARGUMENT);
    CHECK_CODE(strata_frame((StrataContext*)&other, 0, events, EVENT_BUFFER, &written),
               STRATA_E_INVALID_ARGUMENT);
}

/* spec 03.6, 08: a batch is applied in the next frame; a faulty command is skipped with a
 * DIAGNOSTIC, and BATCH_APPLIED counts the errors. */
static void batch_applied(StrataContext* ctx) {
    static uint8_t buf[256];
    size_t length = command_buffer(buf, 2, 7);
    command(buf, 0, STRATA_TEST_OP_CREATE, 1, STRATA_TEST_NODE_TYPE_BOX);
    command(buf, 1, STRATA_TEST_OP_CREATE, 1, STRATA_TEST_NODE_TYPE_BOX);
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_OK);
    size_t written = 0;
    int32_t count = strata_frame(ctx, 0, events, EVENT_BUFFER, &written);
    check_events(written, count);
    int applied = 0, diagnostic = 0;
    for (int32_t i = 0; i < count; i++) {
        Event e = event_at(i);
        if (e.type == STRATA_TEST_EVENT_BATCH_APPLIED && e.a == 7) {
            applied++;
            CHECK(e.b == 1);
        }
        if (e.type == STRATA_TEST_EVENT_DIAGNOSTIC) {
            diagnostic++;
            CHECK(e.a == 1); /* index of the second CREATE */
            CHECK(e.b == STRATA_TEST_DIAG_NODE_EXISTS);
        }
    }
    CHECK(applied == 1);
    CHECK(diagnostic == 1);
}

/* spec 02.2, 03.2: events that do not fit set MORE; no event is split or lost. */
static void more_flag(StrataContext* ctx) {
    static uint8_t buf[64];
    for (uint32_t i = 0; i < MANY_BATCHES; i++) {
        size_t length = command_buffer(buf, 0, MANY_FIRST_ID + i);
        CHECK_CODE(strata_submit(ctx, buf, length), STRATA_OK);
    }
    uint32_t next = MANY_FIRST_ID;
    int frames = 0, more = 0;
    for (;;) {
        size_t written = 0;
        int32_t count = strata_frame(ctx, 0, events, MIN_EVENT_BUFFER, &written);
        uint16_t flags = check_events(written, count);
        CHECK(written <= MIN_EVENT_BUFFER);
        for (int32_t i = 0; i < count; i++) {
            Event e = event_at(i);
            if (e.type == STRATA_TEST_EVENT_BATCH_APPLIED) {
                CHECK(e.a == next); /* in order, none lost */
                CHECK(e.b == 0);
                next++;
            }
        }
        frames++;
        if ((flags & EVENT_FLAG_MORE) == 0 || count <= 0 || frames > 100) {
            break;
        }
        more++;
    }
    CHECK(more > 0);
    CHECK(next == MANY_FIRST_ID + MANY_BATCHES);
}

int main(void) {
    CHECK(strata_abi_version() == STRATA_ABI_VERSION);
    init_errors();

    StrataContext* ctx = NULL;
    StrataConfig cfg = config();
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_OK);
    if (ctx == NULL) {
        fprintf(stderr, "no context, stopping\n");
        return 1;
    }
    StrataContext* second = NULL;
    CHECK_CODE(strata_init(&cfg, &second), STRATA_E_ALREADY_INITIALIZED);

    submit_errors(ctx);
    frame_errors(ctx);
    batch_applied(ctx);
    more_flag(ctx);

    strata_shutdown(ctx);
    static uint8_t buf[64];
    size_t length = command_buffer(buf, 0, 1);
    size_t written = 0;
    CHECK_CODE(strata_submit(ctx, buf, length), STRATA_E_SHUT_DOWN);
    CHECK_CODE(strata_frame(ctx, 0, events, EVENT_BUFFER, &written), STRATA_E_SHUT_DOWN);

    /* spec 02.2: a new context may be created after shutdown */
    ctx = NULL;
    CHECK_CODE(strata_init(&cfg, &ctx), STRATA_OK);
    if (ctx != NULL) {
        CHECK_CODE(strata_submit(ctx, buf, length), STRATA_OK);
        strata_shutdown(ctx);
    }

    if (failures != 0) {
        fprintf(stderr, "%d checks failed\n", failures);
        return 1;
    }
    printf("strata C test: all checks passed\n");
    return 0;
}
