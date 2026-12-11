// strata_qt.hpp: the public C++ API of the shared Qt core (spec 19.8 "C++"), classes on top
// of the C interface in strata_qt.h.
//
//     StrataContext* context = ...;            // strata_init with STRATA_INIT_EMBEDDED
//     strata::qt::QtHost host(context, strata::qt::coreApi());
//     QObject::connect(host.events(), &strata::qt::EventSource::eventsReady, this,
//                      [](const QByteArray& buffer) { /* read the events */ });
//     QWidget* view = host.createSurface(parent, windowNode);
//
// The app links strata_qt and the Strata core; every call runs on the Qt UI thread.
//
// Do not list this header in the app's own moc input (CMake AUTOMOC sources, qmake HEADERS):
// EventSource's meta-object is compiled into strata_qt and exported from it once.
#pragma once

#include <QByteArray>
#include <QObject>
#include <QWidget>

#include <cstdint>
#include <stdexcept>
#include <string>
#include <utility>

#include "strata_qt.h"

namespace strata::qt {

/// The object that delivers the event buffers: one per host, on the UI thread (spec 19.8).
class STRATA_QT_API EventSource : public QObject {
    Q_OBJECT

public:
    using QObject::QObject;

Q_SIGNALS:
    /// One event buffer, in order (spec 03.4).
    void eventsReady(QByteArray buffer);
};

/// A function of the Qt core failed; `code()` is the return code of spec 24.1.
class Error : public std::runtime_error {
public:
    Error(int32_t code, const std::string& what) : std::runtime_error(what), code_(code) {}

    /// The return code (`STRATA_E_*`).
    int32_t code() const noexcept { return code_; }

private:
    int32_t code_;
};

/// The functions of the Strata core the app links (spec 19.8: the Qt core never links it).
inline StrataQtCoreApi coreApi() {
    StrataQtCoreApi api{};
    api.struct_size = sizeof(StrataQtCoreApi);
    api.submit = &strata_submit;
    api.frame = &strata_frame;
    return api;
}

/// The Qt host of one embedded context (spec 19.8). Destroy it before the context: the Qt
/// core calls the context until then.
class QtHost {
public:
    /// Creates the host; throws `Error` without a QApplication, off the UI thread or with a
    /// Qt that does not fit the build (spec 19.8).
    QtHost(StrataContext* context, const StrataQtCoreApi& api) {
        if (strata_qt_abi_version() != STRATA_QT_ABI_VERSION) {
            throw Error(STRATA_E_UNSUPPORTED_VERSION, "strata_qt has another ABI version");
        }
        const int32_t code = strata_qt_host_create(context, &api, &host_);
        if (code != STRATA_OK) {
            throw Error(code, "strata_qt_host_create failed");
        }
    }

    QtHost(const QtHost&) = delete;
    QtHost& operator=(const QtHost&) = delete;
    QtHost(QtHost&& other) noexcept : host_(std::exchange(other.host_, nullptr)) {}
    QtHost& operator=(QtHost&& other) noexcept {
        if (this != &other) {
            reset();
            host_ = std::exchange(other.host_, nullptr);
        }
        return *this;
    }
    ~QtHost() { reset(); }

    /// Destroys the host now; safe from an eventsReady slot (spec 19.8).
    void reset() noexcept {
        if (host_ != nullptr) {
            strata_qt_host_destroy(std::exchange(host_, nullptr));
        }
    }

    /// The sender of `eventsReady`, or nullptr after `reset`.
    EventSource* events() const {
        return host_ == nullptr
                   ? nullptr
                   : qobject_cast<EventSource*>(static_cast<QObject*>(strata_qt_host_qobject(host_)));
    }

    /// After the app's own strata_submit: one pump in this event loop iteration.
    void requestFrame() const {
        if (host_ != nullptr) {
            strata_qt_host_request_frame(host_);
        }
    }

    /// A native child widget of `parent` that shows window node `window` (created by the app
    /// before). Destroying the widget destroys the window node (spec 19.1 step 5).
    QWidget* createSurface(QWidget* parent, uint32_t window) const {
        void* widget = host_ == nullptr ? nullptr : strata_qt_surface_create(host_, parent, window);
        if (widget == nullptr) {
            throw Error(STRATA_E_INVALID_ARGUMENT, "strata_qt_surface_create failed");
        }
        return static_cast<QWidget*>(widget);
    }

    /// The C handle, for code that uses strata_qt.h directly.
    StrataQtHost* handle() const noexcept { return host_; }

private:
    StrataQtHost* host_ = nullptr;
};

}  // namespace strata::qt
