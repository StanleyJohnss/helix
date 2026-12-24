# Choosing a macOS window host

Helix uses AppKit and SwiftUI for the interface. The Rust service remains independent. This adds a Swift build step and a language boundary, and ties the interface to macOS. It keeps the composer and WebKit surface in the native accessibility hierarchy without maintaining an extra bridge between AppKit and AccessKit.

## Window experiment · 19 December 2026

**Verified locally** on arm64 macOS 27.0.1 with Xcode and the Metal tools. The [standalone probe](../scripts/gpui/) opened a real GPUI 0.3.0 window. A second process used the same two controls in an AppKit window. Each ran for about two seconds with a local HTML fixture, a temporary WebKit data store and synthetic input. No account, service registration or Accessibility permission was required.

- Both windows loaded the page and kept keyboard focus in the editor. Programmatic selection, marked text and replacement preserved the Cyrillic test word and the 🌀 emoji.
- Four local chunks updated the GPUI view. A variable-height `ListState` with 100,000 entries jumped to row 50,000. The four sample intervals produced 18, 8, 13 and 7 row-render callbacks.
- The GPUI AccessKit tree included the heading. The editor returned its own accessibility label and role. Walking `accessibilityChildren` from the window showed the heading and window controls, but omitted both native views. Direct AppKit hosting exposed `AXTextArea composer` and `AXGroup page` by object identity. This difference repeated on a second run.

The check covers the hierarchy visible to the process. Actual VoiceOver navigation and keyboard input from a physical IME still require a separate pass in Helix. The list measurements describe only the probe.

## Reproduce

The default Rust 1.98.0 here failed with E0658 on `str::trim_prefix` in `gpui-macros`. A scratch compatibility change exposed a second E0658 on `std::mem::DropGuard` in `gpui`. Rust 1.99.1 also rejected both APIs. The successful runs used unmodified crates with a temporary Rust 1.100.1 toolchain. The experiment has its own Cargo workspace and is optional.

With Rust 1.100.1 available through rustup, run these commands from the project root in an unlocked desktop session. Each window takes focus and closes automatically.

```sh
cargo +1.100.1 run -j 3 --manifest-path scripts/gpui/Cargo.toml
cargo +1.100.1 run -j 3 --manifest-path scripts/gpui/Cargo.toml -- --appkit
```
