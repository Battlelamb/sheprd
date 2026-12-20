// WebAssembly bridge for `sheprd::Component` (`android/core-luau/src/main/cpp/component.cpp`).
// Embeds `design/components/kit.luau` at build time and exposes a narrow C ABI so
// the share viewer's dedicated Luau Web Worker runs sandboxed `@sheprd/ui` components
// using the exact same VM, budgets, and binary wire format as iOS and Android.

#include "component.h"

#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <exception>
#include <new>
#include <string>

#include <emscripten/emscripten.h>

namespace {

// Generated at build time from `design/components/kit.luau`.
const unsigned char kKitBytes[] = {
#include "kit_luau.inc"
};

const std::string& kit_source() {
    static const std::string source(
        reinterpret_cast<const char*>(kKitBytes),
        sizeof(kKitBytes));
    return source;
}

template <typename Fn>
int guarded(sheprd::Component* component, Fn&& fn) {
    if (component == nullptr) {
        return 0;
    }
    try {
        return fn(*component) ? 1 : 0;
    } catch (const std::bad_alloc&) {
        component->out = "the component ran out of memory";
        return 0;
    } catch (const std::exception& error) {
        component->out = error.what();
        return 0;
    } catch (...) {
        component->out = "the component failed";
        return 0;
    }
}

} // namespace

extern "C" {

EMSCRIPTEN_KEEPALIVE
void* luau_alloc(size_t size) {
    return std::malloc(size == 0 ? 1 : size);
}

EMSCRIPTEN_KEEPALIVE
void luau_free(void* ptr) {
    std::free(ptr);
}

EMSCRIPTEN_KEEPALIVE
sheprd::Component* component_create(uint32_t memory, uint32_t interrupts, uint32_t milliseconds) {
    try {
        return new sheprd::Component(sheprd::Limits{
            static_cast<size_t>(memory),
            static_cast<uint64_t>(interrupts),
            static_cast<uint64_t>(milliseconds),
        });
    } catch (...) {
        return nullptr;
    }
}

EMSCRIPTEN_KEEPALIVE
void component_destroy(sheprd::Component* component) {
    delete component;
}

EMSCRIPTEN_KEEPALIVE
int component_load(sheprd::Component* component, const char* source, size_t length) {
    return guarded(component, [source, length](sheprd::Component& c) {
        std::string text(source == nullptr ? "" : source, source == nullptr ? 0 : length);
        return c.load(kit_source(), text);
    });
}

EMSCRIPTEN_KEEPALIVE
int component_update(sheprd::Component* component, const uint8_t* message, size_t length) {
    return guarded(component, [message, length](sheprd::Component& c) {
        std::string bytes(
            message == nullptr ? "" : reinterpret_cast<const char*>(message),
            message == nullptr ? 0 : length);
        return c.update(bytes);
    });
}

EMSCRIPTEN_KEEPALIVE
int component_view(sheprd::Component* component) {
    return guarded(component, [](sheprd::Component& c) {
        return c.view();
    });
}

EMSCRIPTEN_KEEPALIVE
const uint8_t* component_out_ptr(const sheprd::Component* component) {
    if (component == nullptr || component->out.empty()) {
        return nullptr;
    }
    return reinterpret_cast<const uint8_t*>(component->out.data());
}

EMSCRIPTEN_KEEPALIVE
size_t component_out_len(const sheprd::Component* component) {
    return component == nullptr ? 0 : component->out.size();
}

} // extern "C"
