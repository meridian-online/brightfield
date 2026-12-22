# winit, vendored

This is winit 0.30.13 as crates.io publishes it (winit commit `e9809ef54b18499bb4f2cac945719ecc2a61061b`, recorded in `.cargo_vcs_info.json`), with one private macOS API taken out. The workspace's `Cargo.toml` puts it in place of the crates.io copy through `[patch.crates-io]`.

## The change

On macOS, `Window::set_blur` and `WindowAttributes::with_blur` do nothing. As published, they blur what is behind a transparent window by calling `CGSSetWindowBackgroundBlurRadius` and `CGSMainConnectionID`, two CoreGraphics functions Apple does not make public. Brightfield never asks for blur.

The files that differ from the published crate:

- `src/platform_impl/macos/ffi.rs`: the declarations of the two functions, and the two imports only they used, are gone.
- `src/platform_impl/macos/window_delegate.rs`: `set_blur` keeps its signature, so its callers compile unchanged, and has an empty body.
- `BRIGHTFIELD.md`, this file, and `BRIGHTFIELD.patch`, the change as a diff against the published files. `scripts/check-vendored-winit.sh` applies it to the published crate and requires the result to equal these files byte for byte. `.cargo-ok`, Cargo's unpack marker, is left out.

## Why it is vendored

App Review scans a Mac App Store submission's binaries for private symbols and refused Brightfield for `_CGSSetWindowBackgroundBlurRadius`. The published crate links it whether or not an app asks for blur, and has no feature that leaves it out. winit's 0.31 pre-releases put it behind a feature, but eframe 0.35 needs winit 0.30, and 0.30.13 was the last 0.30 release when this was written.

`scripts/package-store-selftest.sh` fails a Store bundle with any program or library that imports a `CGS` or `SLS` function, the prefixes of the private window server interfaces.

## Moving to a new version

When eframe moves to a winit whose private APIs are behind a feature Brightfield leaves off, delete this directory, its `[patch.crates-io]` entry, `scripts/check-vendored-winit.sh` and the `vendored-winit` step. The Store self-test stays.

For another 0.30 release, copy the new winit out of Cargo's registry (`~/.cargo/registry/src/*/winit-<version>`) over this directory, apply `BRIGHTFIELD.patch` to it (`patch -p0 -V none < BRIGHTFIELD.patch`, from this directory), and move the version and the published sha256 in `scripts/check-vendored-winit.sh`.
