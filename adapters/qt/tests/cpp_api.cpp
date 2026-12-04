// The C++ API of strata-qt (spec 19.8 "C++") against a real core: a Host on an embedded
// context, a batch, and its BATCH_APPLIED through EventSource::eventsReady. Runs offscreen
// (no surface is attached there), so it needs no display.
#include <QApplication>
#include <QElapsedTimer>
#include <QTest>

#include <cstring>
#include <vector>

#include "strata_qt.hpp"

namespace {

constexpr uint16_t CREATE = 0x0001;
constexpr uint32_t NODE_BOX = 2;
constexpr uint16_t EV_BATCH_APPLIED = 0x0001;

std::vector<uint8_t> batch(uint32_t id) {
    std::vector<uint8_t> out(64, 0);
    std::memcpy(out.data(), "STRA", 4);
    out[4] = 1;  // format version
    const uint32_t count = 1, offset = 64, length = 0;
    std::memcpy(out.data() + 8, &count, 4);
    std::memcpy(out.data() + 12, &offset, 4);
    std::memcpy(out.data() + 16, &length, 4);
    std::memcpy(out.data() + 20, &id, 4);
    const uint32_t node = 1;
    std::memcpy(out.data() + 32, &CREATE, 2);
    std::memcpy(out.data() + 36, &node, 4);
    std::memcpy(out.data() + 40, &NODE_BOX, 4);
    return out;
}

bool applied(const QByteArray& buffer, uint32_t id) {
    uint32_t count = 0;
    std::memcpy(&count, buffer.constData() + 8, 4);
    for (uint32_t i = 0; i < count && 32 + 32 * (i + 1) <= uint32_t(buffer.size()); ++i) {
        uint16_t type = 0;
        uint32_t a = 0;
        std::memcpy(&type, buffer.constData() + 32 + 32 * i, 2);
        std::memcpy(&a, buffer.constData() + 32 + 32 * i + 8, 4);
        if (type == EV_BATCH_APPLIED && a == id) return true;
    }
    return false;
}

}  // namespace

int main(int argc, char** argv) {
    qputenv("QT_QPA_PLATFORM", "offscreen");
    QApplication app(argc, argv);
    StrataConfig config{};
    config.struct_size = sizeof(StrataConfig);
    config.abi_version = 1;
    config.flags = STRATA_INIT_EMBEDDED;
    config.app_id = "dev.strata.tests.qt-cpp";
    config.app_name = "Qt C++ test";
    StrataContext* context = nullptr;
    if (strata_init(&config, &context) != STRATA_OK) return 2;
    int result = 1;
    {
        strata::qt::QtHost host(context, strata::qt::coreApi());
        bool seen = false;
        QObject::connect(host.events(), &strata::qt::EventSource::eventsReady, &app,
                         [&seen](const QByteArray& buffer) { seen = seen || applied(buffer, 77); });
        const auto bytes = batch(77);
        if (strata_submit(context, bytes.data(), bytes.size()) != STRATA_OK) return 3;
        host.requestFrame();
        QElapsedTimer timer;
        timer.start();
        while (!seen && timer.elapsed() < 5000) QTest::qWait(10);
        // a moved host keeps working, the moved-from one is empty; a self-move changes nothing
        strata::qt::QtHost moved(std::move(host));
        auto& alias = moved;
        moved = std::move(alias);
        const bool empty = host.events() == nullptr && moved.events() != nullptr;
        // reset from inside an eventsReady slot is safe (the host goes after the emit)
        bool reset = false;
        QObject::connect(moved.events(), &strata::qt::EventSource::eventsReady, &app,
                         [&moved, &reset](const QByteArray&) {
                             if (!reset) {
                                 reset = true;
                                 moved.reset();
                             }
                         });
        const auto again = batch(78);
        if (strata_submit(context, again.data(), again.size()) != STRATA_OK) return 3;
        moved.requestFrame();
        timer.restart();
        while (!reset && timer.elapsed() < 5000) QTest::qWait(10);
        QTest::qWait(20);
        try {
            (void)host.createSurface(nullptr, 1);
        } catch (const strata::qt::Error& e) {
            result = seen && empty && reset && moved.handle() == nullptr &&
                             e.code() == STRATA_E_INVALID_ARGUMENT
                         ? 0
                         : 1;
        }
    }
    strata_shutdown(context);
    return result;
}
