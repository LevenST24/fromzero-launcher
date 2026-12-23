# FromZero Launcher

[![License](https://img.shields.io/badge/License-MIT-brightgreen.svg?style=flat-square)](LICENSE)

Windows 10/11 上的启动器：按 `Ctrl+Alt+Space` 呼出，输入几个字就能打开应用、找文件、搜网页。窗口是一整块液态玻璃，边缘会实时折射后面的画面。

**下载**：到 [Releases](https://github.com/LevenST24/fromzero-launcher/releases/latest) 选一个。`portable.exe` 免安装，双击就能用；`setup.exe` 和 `.msi` 是安装包。

界面用系统的 WebView2 显示。Windows 11 自带，Windows 10 一般也已经装好；没有的话，安装包会自动装上，免安装版需要先装 [WebView2 运行时](https://developer.microsoft.com/microsoft-edge/webview2/)。

## 能做什么

### 打开应用

- 输入名字、全拼或首字母：`wx` 能找到“微信”，`vsc` 能找到 “Visual Studio Code”。常用的应用排在前面。
- 应用来自开始菜单和桌面上的快捷方式、Windows 自带和应用商店的应用、Steam 等平台的游戏快捷方式，以及其他盘上的绿色软件和游戏。
- 没有输入内容时，首页显示最近用过的应用，用方向键选，回车打开。

### 找文件

- 直接输入文件名，会在桌面、文档、下载、图片和它们的子文件夹里找；`f 关键词` 或 `find 关键词` 还会找其他盘。
- 几个词不分先后，也认拼音：`2025 报告`、`baogao` 都能找到“报告_2025.docx”。
- 输入 `D:\` 这样的路径可以逐层浏览，`Backspace` 回到上一级。
- 单击选中并预览，双击或回车打开。安装包、其他程序和批处理文件会先问一次再运行，PowerShell、VBS 等脚本不会运行。
- Shift+回车打开所在的文件夹，对应用也有效。

### 预览

| 类型 | 显示什么 |
|---|---|
| 图片、PDF、音频、视频 | 直接查看或播放，能播放的格式取决于系统 |
| Word、PowerPoint、Excel | 文字内容；Excel 显示第一张表的前 40 行、12 列 |
| 压缩包（zip、rar、7z、tar、tar.gz） | 里面的文件列表 |
| 代码和文本 | 前 40 行，支持 UTF-8、UTF-16 和 GBK |
| 文件夹 | 前 20 项 |

### 搜网页

| 输入 | 去哪里 |
|---|---|
| `g 关键词` | Google |
| `b 关键词` | 百度 |
| `bi 关键词` | 必应 |
| `gh 关键词` | GitHub |

### 系统命令

`> lock` 锁屏，`> sleep` 睡眠，`> shutdown` 关机，`> restart` 重启。也可以直接输入“锁屏”“睡眠”“关机”“重启”。关机和重启会先确认。

## 设置

点搜索框右边的按钮或按 `Ctrl+,`，可以改快捷键、深浅色主题、开机自启动，以及玻璃的折射、光影、颜色和窗口形状。

设置保存在 `%APPDATA%\com.levenst.fromzero-launcher\settings.json`。

## 常见问题

- **按快捷键没反应**：可能被别的程序占用了。启动器会改用 `Ctrl+Shift+Space`，并在窗口底部和设置里说明。
- **截图和录屏里看不到启动器**：玻璃要折射窗口后面的画面，所以窗口把自己排除在屏幕捕获之外。

## 开发

需要 [Node.js](https://nodejs.org) 20 以上、[Rust](https://rustup.rs) 稳定版和 Microsoft C++ 生成工具，只能在 Windows 上编译。

```bash
npm install
npm run tauri dev     # 开发模式
npm run tauri build   # 生成 exe 和安装包，在 src-tauri/target/release 下
```

检查和测试，每个 PR 都会自动跑：

```bash
npm run check                                      # JS 语法、Rust 格式和 clippy
cargo test --manifest-path src-tauri/Cargo.toml
npm run test:browser                               # 在 Edge 里测搜索界面
pwsh tests/smoke.ps1 <exe>                         # 打开编译好的启动器，真的按键用一遍
```

界面是原生 JS，没有打包步骤，在 `src/`；其余都在 `src-tauri/src/`：

| 位置 | 做什么 |
|---|---|
| `src/js/search.js` | 搜索、结果列表、打开应用和文件 |
| `src/js/preview.js` | 预览 |
| `src/js/settings-ui.js` | 设置窗口 |
| `src/js/glass.js` | 呼出和收起；不支持原生玻璃时用 WebGL 画 |
| `lib.rs` | 窗口、托盘、快捷键 |
| `commands.rs` | 界面调用的命令：浏览、打开、保存设置等 |
| `walk.rs` | 按名字找文件 |
| `indexer.rs` | 收集应用和图标 |
| `matching.rs`、`usage.rs` | 应用匹配和常用排序 |
| `shell.rs` | 读快捷方式、取图标、打开程序 |
| `preview/` | 读取文件内容 |
| `native_glass.rs`、`native_glass/` | Direct3D 11 画的玻璃 |
| `capture.rs`、`shared_frame.rs` | 屏幕捕获，把画面交给 WebGL |

## 许可

[MIT](LICENSE)
