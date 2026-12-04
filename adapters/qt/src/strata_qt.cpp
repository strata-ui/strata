// The shared Qt core (spec 19.8): frame pump, input forwarding and the C interface.
#include "host.h"

#include <QApplication>
#include <QCursor>
#include <QFocusEvent>
#include <QGuiApplication>
#include <QInputMethod>
#include <QInputMethodEvent>
#include <QKeyEvent>
#include <QLibraryInfo>
#include <QMetaObject>
#include <QMouseEvent>
#include <QTimer>
#include <QVersionNumber>
#include <QWheelEvent>
#include <QWindow>

#include <cstring>

namespace strata::qt {
namespace {

// Opcodes, event types and enum values from schema/strata.schema.toml (spec 06, 08, 07).
constexpr uint16_t SET_DATA = 0x0011;
constexpr uint16_t WINDOW_ACTION = 0x0030;
constexpr uint16_t HOST_RESIZE = 0x0080;
constexpr uint16_t HOST_POINTER = 0x0081;
constexpr uint16_t HOST_KEY = 0x0082;
constexpr uint16_t HOST_TEXT = 0x0083;
constexpr uint16_t HOST_FOCUS = 0x0085;
constexpr uint16_t HOST_VISIBILITY = 0x0086;
constexpr uint16_t PROP_HOST_SURFACE = 0x0593;

constexpr uint16_t EV_REDRAW_REQUESTED = 0x000E;
constexpr uint16_t EV_CURSOR_CHANGED = 0x002C;
constexpr uint16_t EV_FOCUS_EXIT = 0x003A;
constexpr uint16_t EV_IME_CARET_RECT = 0x0054;

constexpr uint32_t ACTION_SHOW = 0;
constexpr uint32_t SURFACE_WIN32_HWND = 1;
constexpr uint32_t SURFACE_X11_WINDOW = 4;
constexpr uint32_t SURFACE_APPKIT_NSVIEW = 2;
constexpr uint32_t INPUT_FORWARDED = 0;

constexpr uint32_t POINTER_DOWN = 0, POINTER_UP = 1, POINTER_MOVE = 2, POINTER_LEAVE = 3,
                   POINTER_WHEEL = 4;
constexpr uint32_t BUTTON_NONE = 0, BUTTON_PRIMARY = 1, BUTTON_SECONDARY = 2,
                   BUTTON_MIDDLE = 3, BUTTON_BACK = 4, BUTTON_FORWARD = 5;
constexpr uint32_t MOD_SHIFT = 1, MOD_CTRL = 2, MOD_ALT = 4, MOD_META = 8;
constexpr uint32_t FOCUS_LEAVE = 0, FOCUS_ENTER_FIRST = 1, FOCUS_ENTER_LAST = 2,
                   FOCUS_ENTER_RESTORE = 3;
constexpr uint32_t EXIT_NEXT = 0;

constexpr uint16_t EVENT_MORE = 1;
constexpr size_t EVENT_CAPACITY = 1 << 20;

uint32_t f32(float v) {
    uint32_t w;
    std::memcpy(&w, &v, sizeof w);
    return w;
}

void put32(std::vector<uint8_t>& out, uint32_t v) {
    for (int i = 0; i < 4; ++i) out.push_back(uint8_t(v >> (8 * i)));
}

uint32_t modifiers(Qt::KeyboardModifiers m) {
    uint32_t out = 0;
    if (m & Qt::ShiftModifier) out |= MOD_SHIFT;
    // on macOS Qt swaps Control and Meta; Strata names the keys as they are
#ifdef Q_OS_MACOS
    if (m & Qt::ControlModifier) out |= MOD_META;
    if (m & Qt::MetaModifier) out |= MOD_CTRL;
#else
    if (m & Qt::ControlModifier) out |= MOD_CTRL;
    if (m & Qt::MetaModifier) out |= MOD_META;
#endif
    if (m & Qt::AltModifier) out |= MOD_ALT;
    return out;
}

uint32_t button(Qt::MouseButton b) {
    switch (b) {
        case Qt::LeftButton: return BUTTON_PRIMARY;
        case Qt::RightButton: return BUTTON_SECONDARY;
        case Qt::MiddleButton: return BUTTON_MIDDLE;
        case Qt::BackButton: return BUTTON_BACK;
        case Qt::ForwardButton: return BUTTON_FORWARD;
        default: return BUTTON_NONE;
    }
}

/// The logical key of a Qt key (spec 04.5).
uint32_t logicalKey(int key) {
    constexpr uint32_t NAMED = 0x0011'0000;
    switch (key) {
        case Qt::Key_Return: case Qt::Key_Enter: return NAMED + 0;
        case Qt::Key_Tab: case Qt::Key_Backtab: return NAMED + 1;
        case Qt::Key_Backspace: return NAMED + 2;
        case Qt::Key_Escape: return NAMED + 3;
        case Qt::Key_Delete: return NAMED + 4;
        case Qt::Key_Insert: return NAMED + 5;
        case Qt::Key_Home: return NAMED + 6;
        case Qt::Key_End: return NAMED + 7;
        case Qt::Key_PageUp: return NAMED + 8;
        case Qt::Key_PageDown: return NAMED + 9;
        case Qt::Key_Clear: return NAMED + 11;
        case Qt::Key_Left: return NAMED + 12;
        case Qt::Key_Right: return NAMED + 13;
        case Qt::Key_Up: return NAMED + 14;
        case Qt::Key_Down: return NAMED + 15;
        case Qt::Key_CapsLock: return NAMED + 16;
        case Qt::Key_NumLock: return NAMED + 17;
        case Qt::Key_ScrollLock: return NAMED + 18;
        case Qt::Key_Print: return NAMED + 19;
        case Qt::Key_Pause: return NAMED + 20;
        case Qt::Key_Back: return NAMED + 21;
        case Qt::Key_Forward: return NAMED + 22;
        case Qt::Key_Help: return NAMED + 23;
        case Qt::Key_Menu: return NAMED + 24;
        case Qt::Key_Shift: return NAMED + 25;
        case Qt::Key_Control: return NAMED + 26;
        case Qt::Key_Alt: return NAMED + 27;
        case Qt::Key_Meta: return NAMED + 28;
        case Qt::Key_MediaTogglePlayPause: return NAMED + 29;
        case Qt::Key_MediaStop: return NAMED + 30;
        case Qt::Key_MediaNext: return NAMED + 31;
        case Qt::Key_MediaPrevious: return NAMED + 32;
        case Qt::Key_VolumeUp: return NAMED + 33;
        case Qt::Key_VolumeDown: return NAMED + 34;
        case Qt::Key_VolumeMute: return NAMED + 35;
        default: break;
    }
    if (key >= Qt::Key_F1 && key <= Qt::Key_F24) return 0x0011'0100 + uint32_t(key - Qt::Key_F1);
    // printable keys: Qt reports letters in upper case; Strata wants the unmodified character
    if (key > 0 && key < 0x110000) {
        if (key >= 'A' && key <= 'Z') return uint32_t(key - 'A' + 'a');
        return uint32_t(key);
    }
    return 0x0011'FFFF;
}

Qt::CursorShape cursorShape(uint32_t c) {
    // enum Cursor (spec 07)
    switch (c) {
        case 1: return Qt::PointingHandCursor;
        case 2: case 3: return Qt::IBeamCursor;
        case 4: return Qt::CrossCursor;
        case 5: return Qt::SizeAllCursor;
        case 6: return Qt::OpenHandCursor;
        case 7: return Qt::ClosedHandCursor;
        case 8: case 16: return Qt::ForbiddenCursor;
        case 9: return Qt::WaitCursor;
        case 10: return Qt::BusyCursor;
        case 11: return Qt::WhatsThisCursor;
        case 14: return Qt::DragCopyCursor;
        case 15: return Qt::DragLinkCursor;
        case 19: case 23: return Qt::SizeHorCursor;
        case 20: case 24: return Qt::SizeVerCursor;
        case 21: return Qt::SizeBDiagCursor;
        case 22: return Qt::SizeFDiagCursor;
        case 25: return Qt::SizeAllCursor;
        case 26: return Qt::BlankCursor;
        default: return Qt::ArrowCursor;
    }
}

}  // namespace

// --- Batch ------------------------------------------------------------------------------------

void Batch::record(uint16_t opcode, uint16_t prop, uint32_t node, uint32_t a, uint32_t b,
                   const uint32_t v[4]) {
    records_.push_back(uint8_t(opcode));
    records_.push_back(uint8_t(opcode >> 8));
    records_.push_back(uint8_t(prop));
    records_.push_back(uint8_t(prop >> 8));
    put32(records_, node);
    put32(records_, a);
    put32(records_, b);
    for (int i = 0; i < 4; ++i) put32(records_, v ? v[i] : 0);
}

void Batch::data(const void* bytes, uint32_t length, uint32_t out[2]) {
    out[0] = uint32_t(data_.size());
    out[1] = length;
    auto p = static_cast<const uint8_t*>(bytes);
    data_.insert(data_.end(), p, p + length);
    while (data_.size() % 4) data_.push_back(0);
}

std::vector<uint8_t> Batch::finish(uint32_t batch_id) const {
    std::vector<uint8_t> out;
    const uint32_t count = uint32_t(records_.size() / 32);
    out.insert(out.end(), {'S', 'T', 'R', 'A'});
    out.push_back(1);  // format_version
    out.push_back(0);
    out.push_back(2);  // flags: QUIET
    out.push_back(0);
    put32(out, count);
    put32(out, 32 + 32 * count);
    put32(out, uint32_t(data_.size()));
    put32(out, batch_id);
    put32(out, 0);
    put32(out, 0);
    out.insert(out.end(), records_.begin(), records_.end());
    out.insert(out.end(), data_.begin(), data_.end());
    return out;
}

// --- Host -------------------------------------------------------------------------------------

Host::Host(StrataContext* context, const StrataQtCoreApi& api)
    : context_(context), api_(api), events_(EVENT_CAPACITY) {}

Host::~Host() = default;

void Host::requestFrame() {
    if (pending_) return;
    pending_ = true;
    QMetaObject::invokeMethod(this, &Host::pump, Qt::QueuedConnection);
}

void Host::submit(const Batch& batch) {
    if (batch.empty()) return;
    const auto bytes = batch.finish(++batch_id_);
    api_.submit(context_, bytes.data(), bytes.size());
    requestFrame();
}

void Host::addSurface(uint32_t window, Surface* surface) { surfaces_.insert(window, surface); }

void Host::removeSurface(uint32_t window) { surfaces_.remove(window); }

void Host::pump() {
    pending_ = false;
    redraw_ = false;
    // spec 19.1 step 4: timeout 0, again while the core reports MORE
    for (int round = 0; round < 64; ++round) {
        size_t written = 0;
        const int32_t code =
            api_.frame(context_, 0, events_.data(), events_.size(), &written);
        if (code < 0 || written < 32) break;
        QByteArray buffer(reinterpret_cast<const char*>(events_.data()), qsizetype(written));
        handleAdapterEvents(buffer);
        emit eventsReady(buffer);
        uint16_t flags = 0;
        std::memcpy(&flags, events_.data() + 6, 2);
        if (!(flags & EVENT_MORE)) break;
    }
    // REDRAW_REQUESTED: another frame at the next display refresh
    if (redraw_) QTimer::singleShot(16, this, [this] { requestFrame(); });
}

void Host::handleAdapterEvents(const QByteArray& buffer) {
    const auto* p = reinterpret_cast<const uint8_t*>(buffer.constData());
    uint32_t count = 0;
    std::memcpy(&count, p + 8, 4);
    if (size_t(buffer.size()) < 32 + size_t(count) * 32) return;
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t* r = p + 32 + 32 * i;
        uint16_t type;
        uint32_t node, a, v[4];
        std::memcpy(&type, r, 2);
        std::memcpy(&node, r + 4, 4);
        std::memcpy(&a, r + 8, 4);
        std::memcpy(v, r + 16, 16);
        Surface* surface = surfaces_.value(node);
        switch (type) {
            case EV_REDRAW_REQUESTED: redraw_ = true; break;
            case EV_FOCUS_EXIT:
                if (surface) surface->exitFocus(a == EXIT_NEXT);
                break;
            case EV_CURSOR_CHANGED:
                if (surface) surface->setStrataCursor(a);
                break;
            case EV_IME_CARET_RECT:
                if (surface) {
                    float f[4];
                    std::memcpy(f, v, 16);
                    surface->setCaret(QRect(int(f[0]), int(f[1]), int(f[2]), int(f[3])));
                }
                break;
            default: break;
        }
    }
}

// --- Surface ----------------------------------------------------------------------------------

Surface::Surface(Host* host, QWidget* parent, uint32_t window)
    : QWidget(parent), host_(host), window_(window) {
    // a native child window the core draws on itself (spec 19.4)
    setAttribute(Qt::WA_NativeWindow);
    setAttribute(Qt::WA_PaintOnScreen);
    setAttribute(Qt::WA_NoSystemBackground);
    setAttribute(Qt::WA_OpaquePaintEvent);
    setAttribute(Qt::WA_InputMethodEnabled);
    setFocusPolicy(Qt::StrongFocus);
    setMouseTracking(true);
    host_->addSurface(window_, this);
}

Surface::~Surface() {
    if (host_) host_->removeSurface(window_);
}

void Surface::showEvent(QShowEvent*) {
    Batch b;
    if (!attached_) {
        // spec 04.4 SurfaceHandle: kind, input mode, handle0, handle1
        uint32_t handle[6] = {};
#if defined(Q_OS_WIN)
        handle[0] = SURFACE_WIN32_HWND;
#elif defined(Q_OS_MACOS)
        handle[0] = SURFACE_APPKIT_NSVIEW;
#else
        handle[0] = SURFACE_X11_WINDOW;
#endif
        handle[1] = INPUT_FORWARDED;
        const auto id = uint64_t(winId());
        handle[2] = uint32_t(id);
        handle[3] = uint32_t(id >> 32);
        uint32_t ref[2];
        b.data(handle, sizeof handle, ref);
        const uint32_t v[4] = {ref[0], ref[1], 0, 0};
        b.record(SET_DATA, PROP_HOST_SURFACE, window_, 0, 0, v);
        // the show connects the window to the surface; HOST_RESIZE needs that first
        b.record(WINDOW_ACTION, 0, window_, ACTION_SHOW, 0, nullptr);
        const float scale = float(devicePixelRatioF());
        const uint32_t size[4] = {f32(float(width())), f32(float(height())), f32(scale), 0};
        b.record(HOST_RESIZE, 0, window_, 0, 0, size);
        attached_ = true;
    } else {
        b.record(HOST_VISIBILITY, 0, window_, 1, 0, nullptr);
    }
    if (host_) host_->submit(b);
}

void Surface::hideEvent(QHideEvent*) {
    Batch b;
    b.record(HOST_VISIBILITY, 0, window_, 0, 0, nullptr);
    if (host_) host_->submit(b);
}

void Surface::resizeEvent(QResizeEvent*) {
    if (attached_) resizeHost();
}

void Surface::resizeHost() {
    Batch b;
    const uint32_t size[4] = {f32(float(width())), f32(float(height())),
                              f32(float(devicePixelRatioF())), 0};
    b.record(HOST_RESIZE, 0, window_, 0, 0, size);
    if (host_) host_->submit(b);
}

void Surface::paintEvent(QPaintEvent*) {
    // the core draws; an expose asks it for a frame
    if (host_) host_->requestFrame();
}

void Surface::key(QKeyEvent* event, bool pressed) {
    Batch b;
    const uint32_t v[4] = {0, 0, 0, 0};
    const uint32_t mods = modifiers(event->modifiers()) | (pressed ? 1u << 31 : 0u);
    b.record(HOST_KEY, 0, window_, logicalKey(event->key()), mods, v);
    // committed text of the key press (spec 19.2)
    const QString text = event->text();
    if (pressed && !text.isEmpty() && text.at(0).isPrint()) {
        const QByteArray utf8 = text.toUtf8();
        uint32_t ref[2];
        b.data(utf8.constData(), uint32_t(utf8.size()), ref);
        const uint32_t t[4] = {ref[0], ref[1], 0, 0};
        b.record(HOST_TEXT, 0, window_, 0, 0, t);
    }
    if (host_) host_->submit(b);
}

void Surface::keyPressEvent(QKeyEvent* event) { key(event, true); }

void Surface::keyReleaseEvent(QKeyEvent* event) { key(event, false); }

void Surface::inputMethodEvent(QInputMethodEvent* event) {
    // committed text goes in as text; the preedit is shown by the IME itself for now
    const QByteArray utf8 = event->commitString().toUtf8();
    if (utf8.isEmpty()) return;
    Batch b;
    uint32_t ref[2];
    b.data(utf8.constData(), uint32_t(utf8.size()), ref);
    const uint32_t t[4] = {ref[0], ref[1], 0, 0};
    b.record(HOST_TEXT, 0, window_, 0, 0, t);
    if (host_) host_->submit(b);
}

QVariant Surface::inputMethodQuery(Qt::InputMethodQuery query) const {
    if (query == Qt::ImCursorRectangle) return caret_;
    if (query == Qt::ImEnabled) return true;
    return QWidget::inputMethodQuery(query);
}

void Surface::pointer(uint32_t kind, uint32_t buttonValue, Qt::KeyboardModifiers mods,
                      QPointF at, QPointF wheel) {
    Batch b;
    const uint32_t v[4] = {f32(float(at.x())), f32(float(at.y())), f32(float(wheel.x())),
                           f32(float(wheel.y()))};
    // b: (PointerType << 8) | MouseButton, modifiers in bits 16..31; the mouse is type 0
    b.record(HOST_POINTER, 0, window_, kind, buttonValue | (modifiers(mods) << 16), v);
    if (host_) host_->submit(b);
}

void Surface::mousePressEvent(QMouseEvent* e) {
    setFocus(Qt::MouseFocusReason);
    pointer(POINTER_DOWN, button(e->button()), e->modifiers(), e->position());
}

void Surface::mouseReleaseEvent(QMouseEvent* e) {
    pointer(POINTER_UP, button(e->button()), e->modifiers(), e->position());
}

void Surface::mouseMoveEvent(QMouseEvent* e) {
    pointer(POINTER_MOVE, BUTTON_NONE, e->modifiers(), e->position());
}

void Surface::wheelEvent(QWheelEvent* e) {
    // logical px; a notch (120) is 40 px as in the native backend
    QPointF d = e->pixelDelta().isNull() ? QPointF(e->angleDelta()) * (40.0 / 120.0)
                                         : QPointF(e->pixelDelta());
    pointer(POINTER_WHEEL, BUTTON_NONE, e->modifiers(), e->position(), d);
}

void Surface::leaveEvent(QEvent*) { pointer(POINTER_LEAVE, BUTTON_NONE, {}, {}); }

void Surface::focusInEvent(QFocusEvent* event) {
    uint32_t how = FOCUS_ENTER_RESTORE;
    if (event->reason() == Qt::TabFocusReason) how = FOCUS_ENTER_FIRST;
    if (event->reason() == Qt::BacktabFocusReason) how = FOCUS_ENTER_LAST;
    Batch b;
    b.record(HOST_FOCUS, 0, window_, how, 0, nullptr);
    if (host_) host_->submit(b);
}

void Surface::focusOutEvent(QFocusEvent*) {
    Batch b;
    b.record(HOST_FOCUS, 0, window_, FOCUS_LEAVE, 0, nullptr);
    if (host_) host_->submit(b);
}

bool Surface::focusNextPrevChild(bool) {
    // Tab belongs to the Strata window; it reports FOCUS_EXIT when it leaves (spec 19.3)
    return false;
}

void Surface::exitFocus(bool next) { QWidget::focusNextPrevChild(next); }

void Surface::setCaret(const QRect& rect) {
    caret_ = rect;
    if (hasFocus()) QGuiApplication::inputMethod()->update(Qt::ImCursorRectangle);
}

void Surface::setStrataCursor(uint32_t cursor) { setCursor(cursorShape(cursor)); }

}  // namespace strata::qt

// --- C interface --------------------------------------------------------------------------------

extern "C" {

uint32_t strata_qt_abi_version(void) { return STRATA_QT_ABI_VERSION; }

int32_t strata_qt_host_create(StrataContext* context, const StrataQtCoreApi* api,
                              StrataQtHost** out_host) {
    if (!context || !api || !out_host || api->struct_size < sizeof(StrataQtCoreApi) ||
        !api->submit || !api->frame) {
        return STRATA_E_INVALID_ARGUMENT;
    }
    // spec 19.8: a QApplication, and a runtime Qt of the build's major version, not older
    if (!qobject_cast<QApplication*>(QCoreApplication::instance())) {
        qWarning("strata_qt: no QApplication exists");
        return STRATA_E_PLATFORM;
    }
    const auto runtime = QVersionNumber::fromString(QString::fromLatin1(qVersion()));
    const auto build = QVersionNumber::fromString(QStringLiteral(QT_VERSION_STR));
    if (runtime.majorVersion() != build.majorVersion() || runtime < build) {
        qWarning("strata_qt: runtime Qt %s does not fit the build's Qt %s", qVersion(),
                 QT_VERSION_STR);
        return STRATA_E_PLATFORM;
    }
    *out_host = new StrataQtHost{new strata::qt::Host(context, *api)};
    return STRATA_OK;
}

void strata_qt_host_destroy(StrataQtHost* host) {
    if (!host) return;
    delete host->host;
    delete host;
}

void* strata_qt_host_qobject(StrataQtHost* host) { return host ? host->host : nullptr; }

void strata_qt_host_request_frame(StrataQtHost* host) {
    if (host) host->host->requestFrame();
}

void* strata_qt_surface_create(StrataQtHost* host, void* parent_qwidget, uint32_t window_node) {
    if (!host || window_node == 0) return nullptr;
    auto* parent = static_cast<QWidget*>(parent_qwidget);
    return static_cast<QWidget*>(new strata::qt::Surface(host->host, parent, window_node));
}

}  // extern "C"
