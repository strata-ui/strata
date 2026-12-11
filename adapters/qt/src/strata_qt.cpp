// The shared Qt core (spec 19.8): frame pump, input forwarding and the C interface.
#include "host.h"

#include <QApplication>
#include <QCursor>
#include <QFocusEvent>
#include <QGuiApplication>
#include <QInputMethod>
#include <QInputMethodEvent>
#include <QKeyEvent>
#include <QMetaObject>
#include <QMouseEvent>
#include <QThread>
#include <QVersionNumber>
#include <QWheelEvent>

#include <cstring>

#ifdef Q_OS_WIN
#ifndef NOMINMAX
#define NOMINMAX
#endif
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif

namespace strata::qt {
namespace {

// Opcodes, event types and enum values from schema/strata.schema.toml (spec 06, 08, 07).
constexpr uint16_t DESTROY = 0x0002;
constexpr uint16_t SET_DATA = 0x0011;
constexpr uint16_t WINDOW_ACTION = 0x0030;
constexpr uint16_t HOST_RESIZE = 0x0080;
constexpr uint16_t HOST_POINTER = 0x0081;
constexpr uint16_t HOST_KEY = 0x0082;
constexpr uint16_t HOST_TEXT = 0x0083;
constexpr uint16_t HOST_IME = 0x0084;
constexpr uint16_t HOST_FOCUS = 0x0085;
constexpr uint16_t HOST_VISIBILITY = 0x0086;
constexpr uint16_t PROP_HOST_SURFACE = 0x0593;

constexpr uint16_t EV_REDRAW_REQUESTED = 0x000E;
constexpr uint16_t EV_CURSOR_CHANGED = 0x002C;
constexpr uint16_t EV_FOCUS_EXIT = 0x003A;
constexpr uint16_t EV_KEY_UNHANDLED = 0x003B;
constexpr uint16_t EV_COMPOSITION = 0x0053;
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
// Modifiers; MODS_ because windows.h defines MOD_SHIFT and friends
constexpr uint32_t MODS_SHIFT = 1, MODS_CTRL = 2, MODS_ALT = 4, MODS_META = 8, MODS_PRIMARY = 16;
constexpr uint32_t FOCUS_LEAVE = 0, FOCUS_ENTER_FIRST = 1, FOCUS_ENTER_LAST = 2,
                   FOCUS_ENTER_RESTORE = 3;
constexpr uint32_t EXIT_NEXT = 0;
constexpr uint32_t IME_START = 0, IME_UPDATE = 1, IME_COMMIT = 2, IME_CANCEL = 3;
constexpr uint32_t LOCATION_STANDARD = 0, LOCATION_LEFT = 1, LOCATION_RIGHT = 2,
                   LOCATION_NUMPAD = 3;

constexpr uint16_t EVENT_MORE = 1;
constexpr size_t EVENT_CAPACITY = 1 << 20;
constexpr int MAX_ROUNDS = 64;
constexpr int REFRESH_MS = 16;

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
    if (m & Qt::ShiftModifier) out |= MODS_SHIFT;
    // on macOS Qt swaps Control and Meta; Strata names the keys as they are, and the
    // primary modifier is Command there (spec 04.5)
#ifdef Q_OS_MACOS
    if (m & Qt::ControlModifier) out |= MODS_META | MODS_PRIMARY;
    if (m & Qt::MetaModifier) out |= MODS_CTRL;
#else
    if (m & Qt::ControlModifier) out |= MODS_CTRL | MODS_PRIMARY;
    if (m & Qt::MetaModifier) out |= MODS_META;
#endif
    if (m & Qt::AltModifier) out |= MODS_ALT;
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

/// Named keys (spec 04.5), or 0 for a character key.
uint32_t namedKey(int key) {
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
    return 0;
}

/// The logical key of a key event (spec 04.5): the character of the key without modifiers
/// in the current layout.
uint32_t logicalKey(const QKeyEvent* event) {
    if (const uint32_t named = namedKey(event->key())) return named;
#ifdef Q_OS_WIN
    // Qt's key() is the shifted character for some keys ('!' for Shift+1) and upper case for
    // letters; the layout's unshifted character is what Strata wants
    const UINT ch = MapVirtualKeyW(UINT(event->nativeVirtualKey()), MAPVK_VK_TO_CHAR) & 0xFFFF;
    if (ch >= 0x20 && !(ch >= 0xD800 && ch <= 0xDFFF)) {
        return uint32_t(QChar::toLower(char32_t(ch)));
    }
#endif
    const int key = event->key();
    if (key > 0 && key < 0x110000 && !(key >= 0xD800 && key <= 0xDFFF)) {
        return uint32_t(QChar::toLower(char32_t(key)));
    }
    return 0x0011'FFFF;
}

/// Set-1 scancodes (extended keys as 0x1xx, as Qt reports them on Windows) to USB HID
/// keyboard usages (spec 04.5 physical code).
constexpr struct {
    uint16_t scan;
    uint8_t usage;
} SCAN_TO_HID[] = {
    {0x01, 0x29}, {0x02, 0x1E}, {0x03, 0x1F}, {0x04, 0x20}, {0x05, 0x21}, {0x06, 0x22},
    {0x07, 0x23}, {0x08, 0x24}, {0x09, 0x25}, {0x0A, 0x26}, {0x0B, 0x27}, {0x0C, 0x2D},
    {0x0D, 0x2E}, {0x0E, 0x2A}, {0x0F, 0x2B}, {0x10, 0x14}, {0x11, 0x1A}, {0x12, 0x08},
    {0x13, 0x15}, {0x14, 0x17}, {0x15, 0x1C}, {0x16, 0x18}, {0x17, 0x0C}, {0x18, 0x12},
    {0x19, 0x13}, {0x1A, 0x2F}, {0x1B, 0x30}, {0x1C, 0x28}, {0x1D, 0xE0}, {0x1E, 0x04},
    {0x1F, 0x16}, {0x20, 0x07}, {0x21, 0x09}, {0x22, 0x0A}, {0x23, 0x0B}, {0x24, 0x0D},
    {0x25, 0x0E}, {0x26, 0x0F}, {0x27, 0x33}, {0x28, 0x34}, {0x29, 0x35}, {0x2A, 0xE1},
    {0x2B, 0x31}, {0x2C, 0x1D}, {0x2D, 0x1B}, {0x2E, 0x06}, {0x2F, 0x19}, {0x30, 0x05},
    {0x31, 0x11}, {0x32, 0x10}, {0x33, 0x36}, {0x34, 0x37}, {0x35, 0x38}, {0x36, 0xE5},
    {0x37, 0x55}, {0x38, 0xE2}, {0x39, 0x2C}, {0x3A, 0x39}, {0x3B, 0x3A}, {0x3C, 0x3B},
    {0x3D, 0x3C}, {0x3E, 0x3D}, {0x3F, 0x3E}, {0x40, 0x3F}, {0x41, 0x40}, {0x42, 0x41},
    {0x43, 0x42}, {0x44, 0x43}, {0x45, 0x53}, {0x46, 0x47}, {0x47, 0x5F}, {0x48, 0x60},
    {0x49, 0x61}, {0x4A, 0x56}, {0x4B, 0x5C}, {0x4C, 0x5D}, {0x4D, 0x5E}, {0x4E, 0x57},
    {0x4F, 0x59}, {0x50, 0x5A}, {0x51, 0x5B}, {0x52, 0x62}, {0x53, 0x63}, {0x56, 0x64},
    {0x57, 0x44}, {0x58, 0x45}, {0x11C, 0x58}, {0x11D, 0xE4}, {0x135, 0x54}, {0x138, 0xE6},
    {0x147, 0x4A}, {0x148, 0x52}, {0x149, 0x4B}, {0x14B, 0x50}, {0x14D, 0x4F}, {0x14F, 0x4D},
    {0x150, 0x51}, {0x151, 0x4E}, {0x152, 0x49}, {0x153, 0x4C}, {0x15B, 0xE3}, {0x15C, 0xE7},
    {0x15D, 0x65},
};

/// The physical code (spec 04.5), 0 where the platform's scancode is not mapped yet.
uint32_t physicalCode(const QKeyEvent* event) {
#ifdef Q_OS_WIN
    const uint32_t scan = event->nativeScanCode();
    for (const auto& entry : SCAN_TO_HID) {
        if (entry.scan == scan) return 0x0007'0000u | entry.usage;
    }
#else
    (void)event;
#endif
    return 0;
}

uint32_t location(const QKeyEvent* event) {
    if (event->modifiers() & Qt::KeypadModifier) return LOCATION_NUMPAD;
#ifdef Q_OS_WIN
    switch (event->nativeScanCode()) {
        case 0x2A: case 0x1D: case 0x38: case 0x15B: return LOCATION_LEFT;
        case 0x36: case 0x11D: case 0x138: case 0x15C: return LOCATION_RIGHT;
        default: break;
    }
#endif
    return LOCATION_STANDARD;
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

/// The surface kind of this Qt platform plugin, or 0 where the core cannot draw on it
/// (Wayland, offscreen).
uint32_t surfaceKind() {
#if defined(Q_OS_WIN)
    return SURFACE_WIN32_HWND;
#elif defined(Q_OS_MACOS)
    return SURFACE_APPKIT_NSVIEW;
#else
    return QGuiApplication::platformName() == QLatin1String("xcb") ? SURFACE_X11_WINDOW : 0;
#endif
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
    : context_(context), api_(api), events_(EVENT_CAPACITY) {
    refresh_.setSingleShot(true);
    connect(&refresh_, &QTimer::timeout, this, &Host::requestFrame);
}

Host::~Host() = default;

void Host::shutdown() {
    context_ = nullptr;
    refresh_.stop();
    surfaces_.clear();
}

void Host::requestFrame() {
    if (pending_ || !context_) return;
    pending_ = true;
    QMetaObject::invokeMethod(this, &Host::pump, Qt::QueuedConnection);
}

void Host::submit(const Batch& batch) {
    if (batch.empty() || !context_) return;
    const auto bytes = batch.finish(++batch_id_);
    api_.submit(context_, bytes.data(), bytes.size());
    requestFrame();
}

void Host::submitNow(const Batch& batch) {
    if (batch.empty() || !context_) return;
    const auto bytes = batch.finish(++batch_id_);
    api_.submit(context_, bytes.data(), bytes.size());
    // inside a pump (a slot destroyed the widget) the running pump's next round or the
    // requested one applies it
    if (pumping_) {
        requestFrame();
        return;
    }
    QPointer<Host> self(this);
    pumping_ = true;
    runFrames();
    if (!self) return;
    pumping_ = false;
    if (again_) {
        again_ = false;
        requestFrame();
    }
}

void Host::addSurface(uint32_t window, Surface* surface) { surfaces_.insert(window, surface); }

void Host::removeSurface(uint32_t window, Surface* surface) {
    // a newer surface for the same window keeps its entry
    if (surfaces_.value(window) == surface) surfaces_.remove(window);
}

void Host::pump() {
    // a slot that runs a nested event loop must not start a second pump: the request stays
    // pending and the running pump asks again when it is done
    if (pumping_) {
        pending_ = false;
        again_ = true;
        return;
    }
    pending_ = false;
    QPointer<Host> self(this);
    pumping_ = true;
    runFrames();
    if (!self) return;
    pumping_ = false;
    if (again_) {
        again_ = false;
        requestFrame();
    }
}

void Host::runFrames() {
    QPointer<Host> self(this);
    redraw_ = false;
    // spec 19.1 step 4: timeout 0, again while the core reports MORE
    bool more = false;
    for (int round = 0; round < MAX_ROUNDS; ++round) {
        if (!context_) return;
        size_t written = 0;
        const int32_t code =
            api_.frame(context_, 0, events_.data(), events_.size(), &written);
        more = false;
        if (code < 0 || written < 32) break;
        uint16_t flags = 0;
        std::memcpy(&flags, events_.data() + 6, 2);
        more = (flags & EVENT_MORE) != 0;
        QByteArray buffer(reinterpret_cast<const char*>(events_.data()), qsizetype(written));
        handleAdapterEvents(buffer);
        emit eventsReady(buffer);
        // the slot may have destroyed the host
        if (!self) return;
        if (!more) break;
    }
    // events left over after the last round: the next iteration of the event loop goes on
    if (more) requestFrame();
    // REDRAW_REQUESTED: another frame at the next display refresh, one timer at a time
    if (redraw_ && !refresh_.isActive()) refresh_.start(REFRESH_MS);
}

void Host::handleAdapterEvents(const QByteArray& buffer) {
    const auto* p = reinterpret_cast<const uint8_t*>(buffer.constData());
    uint32_t count = 0;
    std::memcpy(&count, p + 8, 4);
    if (size_t(buffer.size()) < 32 + size_t(count) * 32) return;
    for (uint32_t i = 0; i < count; ++i) {
        const uint8_t* r = p + 32 + 32 * i;
        uint16_t type, sub;
        uint32_t node, a, v[4];
        std::memcpy(&type, r, 2);
        std::memcpy(&sub, r + 2, 2);
        std::memcpy(&node, r + 4, 4);
        std::memcpy(&a, r + 8, 4);
        std::memcpy(v, r + 16, 16);
        Surface* surface = surfaces_.value(node);
        switch (type) {
            case EV_REDRAW_REQUESTED: redraw_ = true; break;
            case EV_FOCUS_EXIT:
                if (surface) surface->exitFocus(a == EXIT_NEXT);
                break;
            case EV_COMPOSITION:
                // the core ended a composition on its own (focus moved to another input,
                // the app changed the value): the platform IME must drop its preedit too.
                // The event names the input, not the window, so every composing surface
                // hears it; one that is not composing ignores it.
                if (sub == IME_CANCEL) {
                    for (const auto& s : std::as_const(surfaces_)) {
                        if (s) s->compositionCancelled();
                    }
                }
                break;
            case EV_KEY_UNHANDLED:
                if (surface) surface->keyUnhandled(a);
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
    if (!host_) return;
    host_->removeSurface(window_, this);
    if (attached_) {
        // spec 19.1 step 5: the window node goes before its surface, so the core never
        // draws on a native window that is gone
        Batch b;
        b.record(DESTROY, 0, window_, 0, 0, nullptr);
        host_->submitNow(b);
    }
}

bool Surface::event(QEvent* event) {
#if QT_VERSION >= QT_VERSION_CHECK(6, 6, 0)
    // moved to a screen with another scale: the core renders at the new one
    if (event->type() == QEvent::DevicePixelRatioChange && attached_) resizeHost();
#endif
    return QWidget::event(event);
}

void Surface::showEvent(QShowEvent*) {
    Batch b;
    if (!attached_) {
        const uint32_t kind = surfaceKind();
        if (kind == 0) {
            qWarning("strata_qt: the Qt platform '%s' has no surface the core can draw on",
                     qPrintable(QGuiApplication::platformName()));
            return;
        }
        // spec 04.4 SurfaceHandle: kind, input mode, handle0, handle1
        uint32_t handle[6] = {};
        handle[0] = kind;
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
    if (!attached_) return;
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
    if (!host_ || !attached_) {
        event->ignore();
        return;
    }
    const uint32_t logical = logicalKey(event);
    Batch b;
    const uint32_t v[4] = {physicalCode(event), location(event), 0, 0};
    const uint32_t mods = modifiers(event->modifiers()) | (pressed ? 1u << 31 : 0u);
    b.record(HOST_KEY, 0, window_, logical, mods, v);
    if (pressed) {
        // kept until Strata answers: KEY_UNHANDLED gives it back to Qt
        pressed_.insert(logical, std::shared_ptr<QKeyEvent>(event->clone()));
        // committed text of the key press (spec 19.2); control characters are no text,
        // surrogate pairs (emoji) are
        const QString text = event->text();
        if (!text.isEmpty() && text.at(0).unicode() >= 0x20 && text.at(0).unicode() != 0x7F) {
            const QByteArray utf8 = text.toUtf8();
            uint32_t ref[2];
            b.data(utf8.constData(), uint32_t(utf8.size()), ref);
            const uint32_t t[4] = {ref[0], ref[1], 0, 0};
            b.record(HOST_TEXT, 0, window_, 0, 0, t);
        }
    }
    host_->submit(b);
    event->accept();
}

void Surface::keyPressEvent(QKeyEvent* event) { key(event, true); }

void Surface::keyReleaseEvent(QKeyEvent* event) { key(event, false); }

void Surface::keyUnhandled(uint32_t logical) {
    const auto stored = pressed_.take(logical);
    if (!stored) return;
    // the parent widgets get the key as if the surface had ignored it (spec 19.2)
    if (QWidget* parent = parentWidget()) {
        QCoreApplication::postEvent(parent, stored->clone());
    }
}

void Surface::ime(Batch& b, uint32_t phase, const QString& text, uint32_t start,
                  uint32_t end) {
    // spec 04.4 ImeState: DataRef preedit, cursor start and end in code points
    const QByteArray utf8 = text.toUtf8();
    uint32_t preedit[2];
    b.data(utf8.constData(), uint32_t(utf8.size()), preedit);
    const uint32_t state[4] = {preedit[0], preedit[1], start, end};
    uint32_t ref[2];
    b.data(state, sizeof state, ref);
    const uint32_t v[4] = {ref[0], ref[1], 0, 0};
    b.record(HOST_IME, 0, window_, phase, 0, v);
}

void Surface::compositionCancelled() {
    if (!composing_) return;
    composing_ = false;
    if (hasFocus()) QGuiApplication::inputMethod()->reset();
}

void Surface::inputMethodEvent(QInputMethodEvent* event) {
    // replacementStart/Length are not supported: Strata takes no surrounding-text edits
    // from the host (ImSurroundingText is not answered, so IMEs do not ask for them)
    if (!host_ || !attached_) return;
    Batch b;
    const QString commit = event->commitString();
    const QString preedit = event->preeditString();
    if (!commit.isEmpty()) {
        if (composing_) {
            ime(b, IME_COMMIT, commit, 0, 0);
            composing_ = false;
        } else {
            const QByteArray utf8 = commit.toUtf8();
            uint32_t ref[2];
            b.data(utf8.constData(), uint32_t(utf8.size()), ref);
            const uint32_t t[4] = {ref[0], ref[1], 0, 0};
            b.record(HOST_TEXT, 0, window_, 0, 0, t);
        }
    }
    if (!preedit.isEmpty()) {
        // Qt gives the caret in UTF-16 units; Strata counts code points
        qsizetype cursor = preedit.size();
        for (const auto& attribute : event->attributes()) {
            if (attribute.type == QInputMethodEvent::Cursor) {
                cursor = qBound(qsizetype(0), qsizetype(attribute.start), preedit.size());
            }
        }
        const auto at = uint32_t(preedit.left(cursor).toUcs4().size());
        ime(b, composing_ ? IME_UPDATE : IME_START, preedit, at, at);
        composing_ = true;
    } else if (composing_ && commit.isEmpty()) {
        // the IME dropped its composition
        ime(b, IME_CANCEL, {}, 0, 0);
        composing_ = false;
    }
    host_->submit(b);
}

QVariant Surface::inputMethodQuery(Qt::InputMethodQuery query) const {
    if (query == Qt::ImCursorRectangle) return caret_;
    if (query == Qt::ImEnabled) return true;
    return QWidget::inputMethodQuery(query);
}

void Surface::pointer(uint32_t kind, uint32_t buttonValue, Qt::KeyboardModifiers mods,
                      QPointF at, QPointF wheel) {
    if (!attached_) return;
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
    if (!attached_) return;
    uint32_t how = FOCUS_ENTER_RESTORE;
    if (event->reason() == Qt::TabFocusReason) how = FOCUS_ENTER_FIRST;
    if (event->reason() == Qt::BacktabFocusReason) how = FOCUS_ENTER_LAST;
    Batch b;
    b.record(HOST_FOCUS, 0, window_, how, 0, nullptr);
    if (host_) host_->submit(b);
}

void Surface::focusOutEvent(QFocusEvent*) {
    pressed_.clear();
    if (!attached_) return;
    Batch b;
    // a composition does not outlive the focus
    if (composing_) {
        ime(b, IME_CANCEL, {}, 0, 0);
        composing_ = false;
    }
    b.record(HOST_FOCUS, 0, window_, FOCUS_LEAVE, 0, nullptr);
    if (host_) host_->submit(b);
}

bool Surface::focusNextPrevChild(bool) {
    // Tab belongs to the Strata window; it reports FOCUS_EXIT when it leaves (spec 19.3)
    return false;
}

void Surface::exitFocus(bool next) {
    // a FOCUS_EXIT that arrives after the user clicked elsewhere moves nothing
    if (hasFocus()) QWidget::focusNextPrevChild(next);
}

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
    auto* app = qobject_cast<QApplication*>(QCoreApplication::instance());
    if (!app) {
        qWarning("strata_qt: no QApplication exists");
        return STRATA_E_PLATFORM;
    }
    // the host lives on the UI thread: its timers, widgets and signals belong there
    if (QThread::currentThread() != app->thread()) {
        qWarning("strata_qt: the host must be created on the thread of the QApplication");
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
    if (host->host) {
        host->host->shutdown();
        // inside a pump (a slot destroys its host) the object must outlive the emit; without
        // a running event loop (after exec() returned) a deferred delete would never run
        if (host->host->pumping() || QThread::currentThread()->loopLevel() > 0) {
            host->host->deleteLater();
        } else {
            delete host->host.data();
        }
    }
    delete host;
}

void* strata_qt_host_qobject(StrataQtHost* host) {
    return host ? static_cast<QObject*>(host->host.data()) : nullptr;
}

void strata_qt_host_request_frame(StrataQtHost* host) {
    if (host && host->host) host->host->requestFrame();
}

void* strata_qt_surface_create(StrataQtHost* host, void* parent_qwidget, uint32_t window_node) {
    if (!host || !host->host || window_node == 0) return nullptr;
    auto* parent = static_cast<QWidget*>(parent_qwidget);
    return static_cast<QWidget*>(new strata::qt::Surface(host->host, parent, window_node));
}

}  // extern "C"
