# Tauri Git

Lightweight desktop widget for Windows to track local git repos. Add a root directory to recursively search for repos and watch for changes. Send notifications to a Discord webhook optionally.

<img src="./docs/readme_preview.png">

## Install

- Windows 10 or 11
- WebView2 (preinstalled on most PCs, use installer if missing)
- [Git](https://git-scm.com/) on PATH, [VS Code](https://code.visualstudio.com/) with `code` on PATH (optional, for opening repos)

## Build

- [Rust](https://rustup.rs/) (MSVC toolchain)
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with the "Desktop development with C++" workload
- [Node.js](https://nodejs.org/), for the Tauri CLI