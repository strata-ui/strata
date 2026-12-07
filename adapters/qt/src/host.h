// The shared Qt core (spec 19.8): the host of one Strata context and its surfaces.
#pragma once

#include <QByteArray>
#include <QHash>
#include <QKeyEvent>
#include <QObject>
#include <QPointer>
#include <QRect>
#include <QTimer>
#include <QWidget>

#include <cstdint>
#include <memory>
#include <vector>

#include "strata_qt.h"

namespace strata::qt {

class Surface;

/// Writes one command buffer (spec 03): header, 32-byte records, data area.
class Batch {
public:
    void record(uint16_t opcode, uint16_t prop, uint32_t node, uint32_t a, uint32_t b,
                const uint32_t v[4]);
    /// Appends bytes to the data area; returns the DataRef words (offset, length).
    void data(const void* bytes, uint32_t length, uint32_t out[2]);
    bool empty() const { return records_.empty(); }
    std::vector<uint8_t> finish(uint32_t batch_id) const;

private:
    std::vector<uint8_t> records_;
    std::vector<uint8_t> data_;
};

/// One per Strata context: the frame pump (spec 19.1), the adapter events and the delivery
/// of the event buffers (spec 19.8).
class Host : public QObject {
    Q_OBJECT

public:
    Host(StrataContext* context, const StrataQtCoreApi& api);
    ~Host() override;

    /// Merges every request of one event loop iteration into one pump.
    void requestFrame();
    /// Submits a batch of the Qt core's own and asks for a frame.
    void submit(const Batch& batch);
    /// Submits a batch and runs one frame at once (spec 19.1 step 5: before a surface goes).
    void submitNow(const Batch& batch);
    void addSurface(uint32_t window, Surface* surface);
    void removeSurface(uint32_t window, Surface* surface);

signals:
    /// One event buffer, in order, on the UI thread (spec 19.8).
    void eventsReady(QByteArray buffer);

private slots:
    void pump();

public:
    /// strata_qt_host_destroy: no core call after this; the object goes with deleteLater,
    /// so a destroy from inside an eventsReady slot is safe.
    void shutdown();

private:
    void runFrames();
    void handleAdapterEvents(const QByteArray& buffer);

    /// Null after shutdown().
    StrataContext* context_;
    StrataQtCoreApi api_;
    bool pending_ = false;
    bool pumping_ = false;
    /// A pump came while one ran (a nested event loop): run again when it is done.
    bool again_ = false;
    bool redraw_ = false;
    uint32_t batch_id_ = 0x5100'0000;
    QHash<uint32_t, QPointer<Surface>> surfaces_;
    /// One redraw at the next display refresh at a time (REDRAW_REQUESTED).
    QTimer refresh_;
    std::vector<uint8_t> events_;
};

/// A native child widget an embedded Strata window draws on (spec 19.4); it forwards the
/// input of its widget (spec 19.2).
class Surface : public QWidget {
    Q_OBJECT

public:
    Surface(Host* host, QWidget* parent, uint32_t window);
    ~Surface() override;

    QPaintEngine* paintEngine() const override { return nullptr; }
    /// Layouts give the surface room like any content widget; apps size it as they like.
    QSize sizeHint() const override { return {320, 240}; }
    QSize minimumSizeHint() const override { return {16, 16}; }
    QVariant inputMethodQuery(Qt::InputMethodQuery query) const override;

    /// FOCUS_EXIT: Tab leaves the surface, the host moves focus on.
    void exitFocus(bool next);
    /// IME_CARET_RECT: where the candidate window goes.
    void setCaret(const QRect& rect);
    /// CURSOR_CHANGED.
    void setStrataCursor(uint32_t cursor);
    /// KEY_UNHANDLED: Strata did not use the key; the parent widgets get it (spec 19.2).
    void keyUnhandled(uint32_t logical);
    /// COMPOSITION cancel from the core: the platform IME drops its preedit.
    void compositionCancelled();

protected:
    bool event(QEvent* event) override;
    void showEvent(QShowEvent* event) override;
    void hideEvent(QHideEvent* event) override;
    void resizeEvent(QResizeEvent* event) override;
    void paintEvent(QPaintEvent* event) override;
    void keyPressEvent(QKeyEvent* event) override;
    void keyReleaseEvent(QKeyEvent* event) override;
    void inputMethodEvent(QInputMethodEvent* event) override;
    void mousePressEvent(QMouseEvent* event) override;
    void mouseReleaseEvent(QMouseEvent* event) override;
    void mouseMoveEvent(QMouseEvent* event) override;
    void wheelEvent(QWheelEvent* event) override;
    void leaveEvent(QEvent* event) override;
    void focusInEvent(QFocusEvent* event) override;
    void focusOutEvent(QFocusEvent* event) override;
    bool focusNextPrevChild(bool next) override;

private:
    void key(QKeyEvent* event, bool pressed);
    void pointer(uint32_t kind, uint32_t button, Qt::KeyboardModifiers mods, QPointF at,
                 QPointF wheel = {});
    void resizeHost();
    /// HOST_IME with an ImeState (spec 04.4).
    void ime(Batch& b, uint32_t phase, const QString& text, uint32_t start, uint32_t end);

    /// The host may go first (the app destroys it before the widgets): then input stays
    /// with Qt and nothing is submitted.
    QPointer<Host> host_;
    uint32_t window_;
    bool attached_ = false;
    /// An IME composition runs (HOST_IME START sent, no COMMIT or CANCEL yet).
    bool composing_ = false;
    QRect caret_;
    /// Key presses not answered yet, by logical key, for KEY_UNHANDLED.
    QHash<uint32_t, std::shared_ptr<QKeyEvent>> pressed_;
};

}  // namespace strata::qt

struct StrataQtHost {
    QPointer<strata::qt::Host> host;
};
