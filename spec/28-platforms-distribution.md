# 28 Platforms and distribution

## 28.1 Target platforms (D-009: broad minimum versions)

| Platform | Minimum version | Architectures | GPU backend | Window system | Status at 1.0 |
| --- | --- | --- | --- | --- | --- |
| Windows | Windows 10 version 1809 | x86-64, ARM64 | Direct3D 12 (feature level 11_0), Vulkan | Win32 | full |
| macOS | macOS 12 | x86-64, ARM64 (universal) | Metal | AppKit | full |
| Linux | glibc 2.31 (e.g. Ubuntu 20.04, Debian 11) | x86-64, AArch64 | Vulkan 1.1, OpenGL ES 3.0 | Wayland, X11 | full |
| Android | Android 10 (API 29) | ARM64, x86-64 | Vulkan 1.1, OpenGL ES 3.0 | NativeActivity or GameActivity | full |
| Web | the current two major versions of Chrome, Edge, Firefox, Safari | Wasm | WebGPU, WebGL 2 | canvas, DOM | full |
| iOS | iOS 16 (proposal) | ARM64 | Metal | UIKit | after 1.0 |

Features that only exist in newer versions (Mica, Snap Layouts, Liquid Glass, predictive back, blur on Wayland) are detected through capabilities and have fallbacks ([17](17-platform.md)).

**Without a suitable GPU** (virtual machines, remote desktop, old drivers) the core uses the CPU renderer with `renderer auto`. It MUST support all features except shaders and reach 60 frames per second at Full HD for typical interfaces.

## 28.2 Native library

| Platform | File |
| --- | --- |
| Windows | `strata.dll` (+ `strata.lib` for static linking) |
| macOS | `libstrata.dylib` (universal) |
| Linux | `libstrata.so` (glibc), `libstrata-musl.so` optional |
| Android | `libstrata.so` per ABI in an AAR |
| Web | `strata_bg.wasm` with a JavaScript wrapper |

Target size: below 8 MB per platform without fonts ([10](10-frame-model.md)). The standard style with Inter ships as a separate file and is not embedded in the library.

## 28.3 Packages (names provisional, check availability before publishing)

| Ecosystem | Package | Content |
| --- | --- | --- |
| PyPI | `strata-ui-core` | layers 0 and 1, wheels with the native library: `win_amd64`, `win_arm64`, `macosx_12_0_universal2`, `manylinux_2_31_x86_64`, `manylinux_2_31_aarch64`, `musllinux_1_2_*` |
| PyPI | `strata-ui` | layer 2, pure Python, depends on `strata-ui-core` |
| PyPI | `strata-ui-qt` | shared Qt core per platform plus `ctypes` wrapper for PySide6 and PyQt6 ([19](19-embedding.md), 19.8); extras `pyside6`, `pyqt6` |
| vcpkg, Conan | `strata-qt` | shared Qt core for Qt C++ apps, built against the app's Qt (from milestone 3) |
| crates.io | `strata-core`, `strata-sys`, `strata`, `strata-ui` | core, raw binding, layer 1, layer 2 |
| npm | `@strata-ui/core` | Node, Deno, Bun with prebuilt libraries per platform (optional dependencies) |
| npm | `@strata-ui/web`, `@strata-ui/jsx`, `@strata-ui/widgets` | web core, JSX runtime, widgets |
| Maven Central | `dev.strata:strata-android` | AAR with library and activity (for Android apps in any language) |
| GitLab releases of `strata/strata` | `strata-host`, `strata-replay`, `strata-preview`, `strata-gen`, `strata-tokens`, `strata-mcp` | tools |

## 28.4 Notes for app packages

| Platform | What the app MUST provide |
| --- | --- |
| Windows | AppUserModelID equal to `app_id` (for notifications and jump lists); when packaged as MSIX, the matching identity |
| macOS | bundle with `CFBundleIdentifier` equal to `app_id`, signing and notarization for distribution, document type entries for file associations |
| Linux | a `.desktop` file whose name matches `app_id` (Wayland uses it to associate windows, icons and notifications); with Flatpak, access through portals |
| Android | activity from `strata-android`; manifest with `enableOnBackInvokedCallback`; target API at least 35 |
| Web | serve the Wasm file with the MIME type `application/wasm`; a secure context for WebGPU (HTTPS or localhost) |
