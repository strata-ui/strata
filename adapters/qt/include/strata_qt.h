/* strata_qt.h: the C interface of the shared Qt core (spec 19.8), ABI version 1.
 *
 * The Qt core embeds Strata windows into Qt Widgets apps. It does not link the Strata core:
 * the language side passes the functions of the core it has already loaded. All functions
 * MUST be called on the Qt UI thread.
 */
#ifndef STRATA_QT_H
#define STRATA_QT_H
#include <stddef.h>
#include <stdint.h>

#include "strata.h"

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32)
#  if defined(STRATA_QT_BUILD)
#    define STRATA_QT_API __declspec(dllexport)
#  else
#    define STRATA_QT_API __declspec(dllimport)
#  endif
#else
#  define STRATA_QT_API __attribute__((visibility("default")))
#endif

#define STRATA_QT_ABI_VERSION 1

typedef struct StrataQtHost StrataQtHost;

/* Functions of the Strata core that is already loaded (spec 19.8). */
typedef struct StrataQtCoreApi {
    uint32_t struct_size; /* MUST be sizeof(StrataQtCoreApi) */
    int32_t (*submit)(StrataContext* context, const uint8_t* buffer, size_t length);
    int32_t (*frame)(StrataContext* context, int32_t timeout_ms,
                     uint8_t* events, size_t capacity, size_t* written);
} StrataQtCoreApi;

STRATA_QT_API uint32_t strata_qt_abi_version(void);

/* Creates the host of a context created with STRATA_INIT_EMBEDDED. Fails with
 * STRATA_E_PLATFORM without a QApplication or with a runtime Qt older than the build's or of
 * another major version, with STRATA_E_INVALID_ARGUMENT for null arguments. */
STRATA_QT_API int32_t strata_qt_host_create(StrataContext* context, const StrataQtCoreApi* api,
                                            StrataQtHost** out_host);
STRATA_QT_API void strata_qt_host_destroy(StrataQtHost* host);

/* The QObject* that carries the signal eventsReady(QByteArray). */
STRATA_QT_API void* strata_qt_host_qobject(StrataQtHost* host);

/* Called after the language side's own strata_submit: all requests of one event loop
 * iteration become one pump. */
STRATA_QT_API void strata_qt_host_request_frame(StrataQtHost* host);

/* A QWidget* owned by parent_qwidget that shows the window node window_node. The app MUST
 * have submitted the CREATE of that window before. */
STRATA_QT_API void* strata_qt_surface_create(StrataQtHost* host, void* parent_qwidget,
                                             uint32_t window_node);

#ifdef __cplusplus
}
#endif
#endif
