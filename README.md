# 网速

桌面小窗，用来看当前机器忙不忙。Windows 和 macOS 用同一套界面。

窗口始终置顶，可以拖动，深海军蓝底。中间是下行网速，下面是上行网速。再下面三个圆环分别标着 CPU、GPU 和内存，环里是百分比。右键菜单里只有退出。

关掉后再打开，窗口会回到上次的位置。

## 共同准备

- [Node.js](https://nodejs.org/) 20 或更新
- [Rust](https://www.rust-lang.org/tools/install)

## Windows

还需要：

- Windows 10 或更新版本
- Rust 的 MSVC 工具链
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)，勾选“使用 C++ 的桌面开发”
- [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)（Windows 10/11 通常已经带了）

构建：

```powershell
npm install
npm run tauri build
```

可执行文件在 `src-tauri\target\release\kind-cook.exe`。只生成程序、不打安装包：

```powershell
npm run tauri build -- --no-bundle
```

运行：

```powershell
npm install
npm run tauri dev
```

已经构建好的话，直接打开 `.\src-tauri\target\release\kind-cook.exe`。

## macOS

还需要：

- macOS 12 或更新版本
- Xcode Command Line Tools：`xcode-select --install`
- Rust

构建：

```bash
npm install
npm run tauri build
```

程序在 `src-tauri/target/release/bundle/macos/`。只生成程序、不打安装包：

```bash
npm run tauri build -- --no-bundle
```

运行：

```bash
npm install
npm run tauri dev
```

已经构建好的话，打开 `src-tauri/target/release/kind-cook`，或打开生成的 `.app`。

## 使用

拖动窗口可移动。右键窗口，选择“退出”。

网速、CPU、内存和 GPU 都读本机数据，大约每秒更新一次。如果这台电脑读不到 GPU 计数器，GPU 圆环会空着，不会显示编造的数字。
