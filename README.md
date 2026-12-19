# 🌌 FromZero Launcher

[![Tauri v2](https://img.shields.io/badge/Tauri-v2.x-blue.svg?style=flat-square&logo=tauri)](https://tauri.app)
[![Rust](https://img.shields.io/badge/Rust-1.75+-orange.svg?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%7C%2011-green.svg?style=flat-square&logo=windows)](https://microsoft.com)
[![License](https://img.shields.io/badge/License-MIT-brightgreen.svg?style=flat-square)](LICENSE)

**FromZero Launcher** 是适用于 Windows 10/11 的快捷启动器，基于 **Tauri v2、Rust 和原生 JavaScript** 构建。按快捷键即可搜索应用、浏览文件、预览文档或调用搜索引擎。

---

## 🎨 核心特性与优雅设计

### 1. 拟物化液态玻璃视觉 (Liquid Glass & Fluent Design)
* **系统级高级模糊**：Rust 后端直接调用 Windows 原生 DWM 接口，在 Win10/11 窗口底层完美渲染出清澈通透的 **Acrylic（亚克力）** 物理磨砂玻璃纹理。
* **柔和渐变与动态边框**：窗口周围环绕着根据系统明暗主题自适应的渐变高光边框，与内部级联式卡片动效融为一体，呼出与隐藏流畅自然。
* **无感失焦收起**：失去输入焦点后在 120ms 内优雅渐隐隐藏，绝不驻留屏幕干扰视线。

### 2. 交互分流：单击预览，双击运行 (Double-Click Execution)
为了提供专业且安全的文件交互逻辑，Launcher 引入了**动作分流机制**：
* **单击选中**：选中列表项并仅更新右侧的**多模态预览面板**，避免任何误触导致的不安全可执行程序执行。
* **双击或回车 (Enter)**：确认为目标项目后，双击或按下回车将通过安全沙箱调用系统默认程序打开文件、运行白名单程序或执行动作。

### 3. 多模态本地内容实时预览 (Interactive Previews)
右侧预览面板会根据选中文件的类型智能呈现高还原度的多模态内容：
* **🖼️ 图片预览**：支持 `.png`、`.jpg`、`.gif`、`.webp`、`.svg` 等主流格式的自适应缩略图渲染。
* **📄 PDF 预览**：后端安全读取 PDF 字节流并转化为沙箱级 Blob URL，在独立 `<iframe>` 中完整展示 PDF 排版与图表。
* **🎵 音频预览**：深度适配 `.ogg`（语音素材、音效）、`.mp3`、`.wav` 等音频文件，在右侧原位生成包含播放/暂停、进度条、音量调节的高清音频播放器。
* **💻 文本预览**：对代码文件或文本文档自动呈现首 40 行内容（限制文本长度以保证大文件瞬时载入的流畅度）。
* **📁 目录预览**：选中文件夹时，预览区域将直接树状列出该目录下的前 20 项子目录或文件。

### 4. 键盘和鼠标选择
* 按 ↑ 或 ↓ 移动选择，按 Enter 打开。选中文件或目录后按 Shift+Enter 可在资源管理器中打开上级目录。
* 移动鼠标可以切换预览。滚动列表或追加文件结果时，静止的指针不会改变选择。
* 修改查询或按 Esc 会取消等待中的打开操作。输入法组词期间，回车只交给输入法处理。

### 5. 应用、拼音和文件搜索
* **应用优先**。首次启动时先加载开始菜单，再在后台查找其他盘和自定义目录中的应用。后续启动优先读取缓存。输入 `微信`、`wx` 或 `weixin` 即可搜索，按匹配度显示前 7 个应用。
* **文件补充**。普通查询至少有两个字符时，暂停输入约 180 毫秒后会搜索桌面、文档、下载和图片目录。匹配的文件追加在应用之后，直接打开应用无需等待文件扫描。
* **专门查找文件**。输入 `f 关键词` 或 `find 关键词` 可同时搜索其他本地固定盘和可移动盘，支持单字。搜索深度和结果数量有限，映射的网络盘不参与扫描。
* **目录导航**。输入 `C:\Windows\` 浏览目录，输入 `C:\Windows\sys` 在该目录内筛选。最多显示排序靠前的 50 项。浏览目录时，在路径末尾按 Backspace 可返回上级目录。

### 6. 网络重定向与系统控制指令 (Web Redirect & System Command)
* **搜索引擎重定向**：支持类似 `g Tauri`（Google 检索）、`b Rust`（百度检索）的前缀直接调用默认浏览器。
* **系统指令集**：通过 `>` 触发控制指令：`> lock`（锁屏）、`> sleep`（休眠）、`> shutdown`（关机）及 `> restart`（重启）。

---

## 🏗️ 核心技术架构设计

```
                         Tauri IPC (Command Channel)
       ┌─────────────────────────────────────────────────────────────┐
       │                                                             │
       ▼                                                             ▼
┌──────────────┐          ┌──────────────────────┐        ┌──────────────────────┐
│  Webview     │          │  Tauri Rust Core     │        │  Windows OS          │
│  (Frontend)  │          │  (Backend)           │        │  (System APIs)       │
├──────────────┤          ├──────────────────────┤        ├──────────────────────┤
│ Vanilla JS   │  Invoke  │ spawn_blocking       │  Call  │ DWM Acrylic Blur     │
│ CSS Grid     │ ────────►│ (Tokio Thread Pool)  │ ──────►│ GetLogicalDrives     │
│ Blob Manager │          │ Async File IO        │        │ ShellExecuteW        │
└──────────────┘          └──────────────────────┘        └──────────────────────┘
```

* **Tokio 异步 IO 隔离**：高频的盘符扫描与文件读取任务全部封装在 `spawn_blocking` 中执行，彻底杜绝主 UI 线程阻塞。
* **无感增量重绘管道**：PowerShell 异步抽取的快捷方式高清 PNG 图标缓存至本地，并在提取完成后通过 `icon-ready` 事件局部更新 DOM，绝不引发全表刷新从而导致输入光标或键盘聚焦失效。
* **内存安全 Blob 周期管理**：PDF 与音频的预览采用动态对象化管理。在切换选中或关闭面板时，JS 会自动 Revoke 之前创建的 Blob URL，避免长期驻留导致垃圾回收（GC）堆积和内存溢出。

---

## 🚀 开发者指南

### 环境依赖
* **Node.js** (推荐 v20+) - 用于前端构建及 Tauri CLI 调度。
* **Rust** (推荐当前稳定版) 及 Microsoft C++ Build Tools - 用于编译底层高性能二进制模块。

### 1. 本地开发调试
```bash
# 安装开发依赖
npm ci

# 启动热重载开发模式 (Tauri Dev)
npm run tauri dev
```
启动后，按全局默认快捷键 **`Ctrl+Alt+Space`** (或自定义快捷键) 即可随时在系统前台唤起或渐隐隐藏启动器。

### 2. 验证修改
```bash
npm run check
npm test
npm run test:browser
```
浏览器测试使用 Node.js 20+ 和本机的 Microsoft Edge。测试载入项目页面，模拟 Tauri 接口和延迟返回的文件，不会启动真实应用或执行系统指令。使用 Chrome 时可在 PowerShell 中先设置 `$env:BROWSER_CHANNEL = "chrome"`。

### 3. 生成 Windows 版本
```bash
npm run tauri build
```
编译成功后，在 `src-tauri/target/release/` 下可找到主程序 `fromzero-launcher.exe`。

---

## 📂 项目模块规格说明

```
fromzero-launcher/
├── README.md               # 本项目技术规格及使用指南文档
├── package.json            # 前端依赖配置与构建脚本
├── src-tauri/
│   ├── Cargo.toml          # Rust 依赖及静态/动态库构建定义
│   ├── tauri.conf.json     # Tauri 全局配置文件 (包含 CSP 与权限作用域)
│   ├── capabilities/       # Tauri v2 细粒度权限安全配给
│   └── src/
│       ├── lib.rs          # 核心生命周期、单实例、bgframe 帧协议、托盘事件集成
│       ├── commands.rs     # 系统安全锁、异步文件查找、目录导航、捕获预热接口
│       ├── capture.rs      # Windows Graphics Capture 会话管理（复用 + 裁剪热更新）
│       ├── indexer.rs      # 开始菜单解析、便携应用扫描、拼音索引与后台图标提取
│       ├── settings.rs     # 全局持久化设置（自定义快捷键、视觉参数）原子化读写
│       ├── dwm.rs          # Windows 原生 DWM 属性接口动态包装实现
│       └── preview/        # 文件预览管线（office / archive 文本抽取）
└── src/
    ├── index.html          # 主窗口骨架结构与设置抽屉面板
    ├── styles.css          # Fluent Design 视觉风格、磨砂边框高光与分栏动画样式
    ├── main.js             # 入口模块：初始化、全局键盘路由、事件接线
    └── js/
        ├── tauri.js        # Tauri API 提取与浏览器开发 mock
        ├── state.js        # 跨模块共享状态与版本常量
        ├── dom.js          # DOM 引用缓存与安全清空工具
        ├── glass.js        # WebGL 液态玻璃管线、帧泵、捕获生命周期看门狗
        ├── search.js       # 搜索路由、结果渲染、最近应用、动作执行
        ├── preview.js      # 多模态文件预览渲染器与 LRU 缓存
        └── settings-ui.js  # 设置面板、滑块单表驱动、快捷键录制
```

---

## 📜 开源协议

本项目基于 [MIT License](LICENSE) 协议开源，允许任何形式的个人与商业合理二次开发与重构。
