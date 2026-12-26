<div align="center">

# FromZero Launcher

Windows 上的启动器：按 <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> 呼出，打几个字就能开应用、找文件、搜网页。

[![最新版本](https://img.shields.io/github/v/release/LevenST24/fromzero-launcher?label=%E7%89%88%E6%9C%AC&style=flat-square)](https://github.com/LevenST24/fromzero-launcher/releases/latest)
![Windows 10/11](https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?style=flat-square)
[![MIT](https://img.shields.io/badge/%E8%AE%B8%E5%8F%AF-MIT-brightgreen?style=flat-square)](LICENSE)

[官网](https://levenst.tech/demos/fromzero/) · [下载](#下载) · [功能](#功能) · [按键](#按键) · [设置](#设置) · [隐私](#隐私) · [常见问题](#常见问题) · [自己编译](#自己编译)

<img src="docs/images/glass.webp" width="720" alt="启动器窗口的玻璃边缘随后面的画面实时折射">

</div>

窗口是一整块玻璃：中间直接透出后面的画面，边缘把它折弯。后面的东西动，玻璃里也跟着动。

## 下载

到 [Releases](https://github.com/LevenST24/fromzero-launcher/releases/latest) 选一个：

| 文件 | 说明 |
|---|---|
| `…-portable.exe` | 免安装，约 6 MB，双击就能用 |
| `…-setup.exe` | 安装包，只装给当前用户，不用管理员权限 |
| `….msi` | 安装包，装给所有用户，要管理员权限 |

- **系统**：64 位的 Windows 10（2004 或更新）和 Windows 11。
- **WebView2**：界面靠它显示。Windows 11 自带，Windows 10 一般也有；没有的话，安装包会联网装上，免安装版要先自己装 [WebView2 运行时](https://developer.microsoft.com/microsoft-edge/webview2/)。
- **第一次打开**：程序没有代码签名，Windows 可能会拦一下，点“更多信息”，再点“仍要运行”。

打开后它待在托盘里。左键点图标也能呼出，右键可以退出。

## 功能

### 打开应用

<img src="docs/images/apps.webp" width="720" alt="输入 js，列出计算器、记事本、Node.js 等应用">

- 名字、全拼、首字母都行，也可以混着打：`wx`、`weixin` 找到“微信”，`vsc` 找到 Visual Studio Code。`yinyue` 能找到“音乐”，多音字不用猜。
- 用得越多排得越前，很久不用的会慢慢退回去。
- 不输入时，首页放着最近用过的应用，最多 12 个。刚装上还没用过时，先列出几个应用。
- 不只看开始菜单：桌面快捷方式、应用商店的应用、所有 Steam 库里的游戏、其他硬盘上的绿色软件都会收进来。还漏了什么，可以在设置里加目录。

想让某个应用固定排第一，在设置的“应用关键词”里填 `ps=Adobe Photoshop 2025`，等号后面写列表里的完整应用名。多个用分号分隔。只影响普通搜索，关键词要完整输入才生效。

### 找文件

<img src="docs/images/files.webp" width="720" alt="输入“旅行”，左边是找到的文件，右边是选中图片的预览">

- 直接打文件名，会找桌面、文档、下载、图片、音乐和视频，子文件夹里的也算。
- `f 关键词` 或 `find 关键词` 还会找其他硬盘和 U 盘。
- 几个词不分先后，中文名也认拼音：`2025 报告`、`baogao` 都能找到“报告_2025.docx”。
- 不用等它建索引，搜到的总是当时的文件。
- C 盘的其他地方不会搜，可以输入路径浏览。

为了限制时间和内存，大目录可能只搜到一部分。底部显示“部分目录未搜完”时，可以直接输入目标文件夹的路径再筛选。普通搜索最多列出 15 个文件结果，`f` 搜索最多列出 20 个，超过时底部会提示。

### 浏览文件夹

输入 `D:\` 或 `%APPDATA%` 这样的路径，就能一层层往里走。接着打字是筛选，<kbd>Backspace</kbd> 回到上一级。带引号的路径可以直接粘贴。

打开程序、安装包和批处理之前会先问一次；PowerShell、VBS 这类脚本不会运行。

### 预览

选中文件，右边就是内容，不用打开。

| 类型 | 能看到什么 |
|---|---|
| 图片 | png、jpg、gif、webp、avif、bmp、svg、ico，25 MB 以内 |
| PDF | 整份文件，40 MB 以内 |
| Word、PowerPoint | 前面一部分文字 |
| Excel | 第一张有内容的表，前 40 行、12 列 |
| 音频、视频 | 直接播放，mp3、flac、mp4、webm 等 |
| 压缩包 | zip、7z、rar、tar、tar.gz 里有哪些文件，不用解压 |
| 代码和文本 | 前 40 行，UTF-8、UTF-16、GBK 和日文的 Shift-JIS 都不乱码 |
| 文件夹 | 前 20 项 |

旧格式的 doc、xls、ppt 看不了。

### 搜网页

| 输入 | 去哪里 |
|---|---|
| `g 关键词` | Google |
| `b 关键词` | 必应 |
| `gpt 关键词` | ChatGPT，不登录也能用 |
| `gh 关键词` | GitHub |

不用记前缀也行：直接打字，按 <kbd>Ctrl</kbd>+<kbd>Enter</kbd> 问 ChatGPT，按 <kbd>Alt</kbd>+<kbd>Enter</kbd> 去必应搜，本机有没有找到东西都可以。找到的东西不多时，最后两行也能去必应和 ChatGPT。输入 `github.com` 这样的网址，回车就打开。

普通搜索还在等本地文件时，直接按回车会先等文件。搜索因时间或数量限制提前结束且没有本地结果时，请用方向键主动选中网页再打开。在“常规”里关闭“显示网页搜索建议”后，网址、网页搜索前缀和两个搜索快捷键仍然可用。

### 锁屏、睡眠、关机

直接打“锁屏”“睡眠”“关机”“重启”，或者 `> lock`、`> sleep`、`> shutdown`、`> restart`。关机和重启会再问一次。

## 按键

| 按键 | 做什么 |
|---|---|
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Space</kbd> | 呼出，再按收起。可以在设置里改 |
| <kbd>↑</kbd> <kbd>↓</kbd> | 选择 |
| <kbd>Enter</kbd> 或双击 | 打开 |
| <kbd>Shift</kbd>+<kbd>Enter</kbd> | 打开所在的文件夹。应用商店的应用没有，会直接打开 |
| <kbd>Ctrl</kbd>+<kbd>Enter</kbd> | 用打的字问 ChatGPT |
| <kbd>Alt</kbd>+<kbd>Enter</kbd> | 用打的字在必应搜索 |
| <kbd>Backspace</kbd> | 浏览文件夹时回到上一级 |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | 设置 |
| <kbd>Esc</kbd> | 收起 |

用中文输入法时，`》`、`D：`、`、` 会当成 `>`、`D:`、`\`，不用切回英文。

## 设置

| 设置 | 浅色主题 |
|---|---|
| <img src="docs/images/settings.webp" alt="设置里的玻璃材质页"> | <img src="docs/images/light.webp" alt="浅色主题下的首页"> |

点搜索框右边的按钮，或按 <kbd>Ctrl</kbd>+<kbd>,</kbd>。

- **常规**：快捷键、深色和浅色主题、开机自启动、额外的应用目录。
- **玻璃材质**：折射、模糊、色散、高光、染色、透明度等。拖动时马上能看到效果，不满意可以取消，也可以恢复本页默认。
- **布局**：圆角、搜索框和内容区的高度。

要加别的搜索网站，在 `%APPDATA%\com.levenst.fromzero-launcher\settings.json` 的 `web_engines` 里加一行，前缀用小写英文字母（`f` 和 `find` 除外），关键词的位置写 `{}`，再从托盘退出、重新打开启动器。没有这个文件的话，先在设置里点一次“保存”。

```json
"bili": "https://search.bilibili.com/all?keyword={}"
```

## 隐私

启动器自己不联网：没有统计，不检查更新，打字时也不会把内容发出去。打开网页搜索结果或使用网页搜索快捷键时，才会把关键词交给浏览器。

存在电脑上的有设置、应用列表、图标、每个应用打开过几次和上次打开的时间，还有显示界面的 WebView2 自己的数据，都在 `%APPDATA%` 和 `%LOCALAPPDATA%` 下的 `com.levenst.fromzero-launcher` 里。搜过什么、找到过哪些文件都不记。

玻璃要用到窗口后面的画面，这些画面只在内存里，收起后就丢掉。

## 常见问题

**按快捷键没反应**\
多半是被别的程序占用了。这时会先用 `Ctrl+Shift+Space`，窗口底部、设置和托盘图标上都会写明；原来的一空出来就自动换回去。

**截图和录屏里看不到启动器，或者是一块黑的**\
玻璃要折射后面的画面，得先把自己排除在屏幕捕获之外，不然会拍到自己。

**有的应用搜不到**\
不在开始菜单和桌面上、又装在系统盘里的绿色软件不会自动收进来。把它所在的文件夹加到设置的“额外的应用目录”里就行。

**怎么彻底删掉**\
先在设置里关掉开机自启动，从托盘退出，再卸载或删掉 exe，最后删掉上面说的两个 `com.levenst.fromzero-launcher` 文件夹。

其他问题和建议，欢迎提 [Issue](https://github.com/LevenST24/fromzero-launcher/issues)。

## 自己编译

用 [Tauri 2](https://tauri.app) 写成：后台是 Rust，界面是原生 JS，玻璃用 Direct3D 11 画。只能在 Windows 上编译，需要 [Node.js](https://nodejs.org) 20 以上、最新稳定版 [Rust](https://rustup.rs) 和 Microsoft C++ 生成工具。

```bash
npm install
npm run tauri dev     # 边改边看
npm run tauri build   # exe 和安装包，在 src-tauri/target/release 下
```

<details>
<summary>检查和测试</summary>

每个 PR 都会自动跑：

```bash
npm run check                                      # JS 语法、Rust 格式和 clippy
cargo test --manifest-path src-tauri/Cargo.toml
npm run test:browser                               # 在 Edge 里测搜索界面
npm run test:notes                                 # 发布说明的脚本
pwsh tests/smoke.ps1 <exe>                         # 打开编译好的启动器，真的按键用一遍
```

</details>

<details>
<summary>代码在哪</summary>

界面在 `src/`，其余都在 `src-tauri/src/`：

| 位置 | 做什么 |
|---|---|
| `src/js/search.js` | 搜索、结果列表、打开应用和文件 |
| `src/js/preview.js` | 预览 |
| `src/js/settings-ui.js` | 设置窗口 |
| `src/js/glass.js` | 呼出和收起；用不了 Direct3D 时改用 WebGL 画玻璃 |
| `lib.rs` | 窗口、托盘、快捷键 |
| `commands.rs` | 界面调用的命令：浏览、打开、保存设置等 |
| `walk.rs`、`order.rs` | 按名字找文件，排序 |
| `indexer.rs`、`libraries.rs` | 收集应用、游戏和图标 |
| `matching.rs`、`usage.rs` | 应用匹配和常用排序 |
| `shell.rs` | 读快捷方式、取图标、打开程序 |
| `preview/` | 读取文件内容 |
| `native_glass.rs`、`native_glass/` | Direct3D 11 画的玻璃 |
| `capture.rs`、`shared_frame.rs` | 屏幕捕获，把画面交给 WebGL |
| `settings.rs` | 设置的读取、保存和默认值 |

</details>

## 许可

[MIT](LICENSE)
