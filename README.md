# 网速

Windows 桌面小窗，用来看当前机器忙不忙。

窗口是深色玻璃方块，始终置顶，可以拖动。中间是下行网速，旁边是上行网速。下面三个圆环分别是 CPU、GPU 和内存占用，环里只有百分比，没有文字标签。右键菜单里只有退出。

关掉后再打开，窗口会回到上次的位置。

## 环境

- Windows 10 或更新版本
- [Node.js](https://nodejs.org/) 20 或更新
- [Rust](https://www.rust-lang.org/tools/install)（MSVC 工具链）
- [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)，勾选“使用 C++ 的桌面开发”
- [WebView2](https://developer.microsoft.com/microsoft-edge/webview2/)（Windows 10/11 通常已经带了）

## 构建

在仓库根目录执行：

```powershell
npm install
npm run tauri build
```

构建完成后，可执行文件在 `src-tauri\target\release\kind-cook.exe`。

如果只想生成程序、不打安装包：

```powershell
npm run tauri build -- --no-bundle
```

## 运行

开发时运行：

```powershell
npm install
npm run tauri dev
```

已经构建好的话，直接打开：

```powershell
.\src-tauri\target\release\kind-cook.exe
```

拖动窗口可移动。右键窗口，选择“退出”。

网速、CPU、内存和 GPU 都读本机数据，大约每秒更新一次。如果这台电脑读不到 GPU 计数器，GPU 圆环会空着，不会显示编造的数字。
