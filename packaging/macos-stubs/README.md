# macOS link stubs (for building otherhand for the Mac on Linux)

otherhand's network library (iroh) links Apple's CoreFoundation, Security, SystemConfiguration and
Foundation frameworks and libobjc on macOS. Building for the Mac from Linux with zig has no Apple
SDK to link against, and the SDK is Apple's, not ours to copy. These `.tbd` files are tiny text
stubs we wrote: each lists only the symbol *names* the build needs from a framework, so the linker
can finish. They contain no Apple code. At run time macOS loads the real frameworks from the Mac.

- `scripts/build-desktop-apps.sh` passes this folder to the linker (`-F`, and `-L` for `lib/`).
- The symbol lists came from the linker's own "undefined symbol" errors, so they are exactly what
  the crates reference. If a dependency update adds a reference, the link fails with
  `undefined symbol: _Name`: add that name to the matching `.tbd`.
- Nothing here is used on Linux or Windows builds.
