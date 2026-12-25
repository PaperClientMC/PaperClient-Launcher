# Third party notices

Included as files:

- Figtree (font), SIL Open Font License 1.1, see licenses/Figtree-OFL.txt
- Lucide (icons), ISC License, see licenses/Lucide-ISC.txt

Compiled in:

- Tauri and its plugins, MIT or Apache-2.0, https://github.com/tauri-apps
- All Rust crates with version, license and source are in licenses/CRATES.md, their license texts in licenses/CRATES.txt

Four of those crates are under the Mozilla Public License 2.0 (https://mozilla.org/MPL/2.0/). They are used unchanged, and this is where their source is:

- cssparser 0.38.0, https://crates.io/crates/cssparser/0.38.0
- dtoa-short 0.3.5, https://crates.io/crates/dtoa-short/0.3.5
- option-ext 0.2.0, https://crates.io/crates/option-ext/0.2.0
- selectors 0.41.0, https://crates.io/crates/selectors/0.41.0

Part of the packages:

- The Windows installer is made with NSIS (zlib/libpng license) and contains the Microsoft Edge WebView2 bootstrapper, which belongs to Microsoft and has its own terms
- The AppImage carries system libraries such as WebKitGTK and GTK (LGPL). They are separate, unchanged files. The deb package uses the ones already installed.

Downloaded at runtime, not included:

- PaperClient, MIT
- Fabric Loader and Fabric API, Apache-2.0
