# OneRing 纯原生 Rust 轮盘引擎架构

## 1. 概述

OneRing 采用**纯原生 Rust（Win32 分层窗口 + Direct2D + DirectWrite）单二进制架构**，零 WebView2 与脚本运行时壳层。发布产物为独立可执行文件 `target/release/OneRing.exe`，具备启动毫秒级进入空闲消息泵、低级钩子热路径零锁与退出零卡顿、待机与静止期 **0% CPU** 等特性；同时支持可选的内置快速检索与 FileButler / Stacky 只读联动，保持轻量化与极简克制的功能边界（不包含桌宠/换装、剪贴板或便签）。

## 2. 目录结构与模块职责

```text
OneRing/
├── Cargo.toml                   # 纯 Rust 单二进制 OneRing（lto="thin", opt-level=3, strip=true）
├── build.rs                     # 自动查找 Windows SDK rc.exe 嵌入图标与 Per-Monitor V2 清单（缺失时优雅回退）
├── README.md                    # 项目说明
├── LICENSE                      # 开源许可
├── assets/
│   ├── app.ico                  # 程序与托盘图标
│   ├── app.rc                   # 资源脚本
│   └── app.manifest             # Per-Monitor V2 DPI Awareness 与 ComCtl32 v6 清单
├── installer/
│   └── OneRing.iss              # Inno Setup 6 安装与卸载脚本
├── docs/
│   └── architecture.md          # 本架构说明
└── src/
    ├── main.rs                  # 入口、DPI 感知、安装期 CLI 参数处理、单实例互斥锁、STA OLE、延迟初始化与消息循环
    ├── config.rs                # v2 紧凑配置模型、原子 JSON 写入、RingSlot + children 二层模型、快捷键显示名与撤销快照
    ├── hook.rs                  # 低级鼠标/键盘钩子（SHUTTING_DOWN 纳秒透传、热路径零锁、滚轮截获、打字即搜与顺序注入队列）
    ├── launcher.rs              # .lnk COM 解析缓存与 ShellExecuteW 直启
    ├── modules.rs               # 扩展协议分发器（FileButler / Stacky 等生态模块）
    ├── filebutler.rs            # FileButler 只读适配器（动态加载 winsqlite3.dll FTS5/短词直查、catalog_mem.bin 只读 mmap 与安装探测）
    ├── quick_search.rs          # 内置轻量文件索引与多词子串检索（池化内存结构、ORQIDX01 二进制快照与根目录集合签名校验）
    ├── search_overlay.rs        # 惰性初始化的原生 Direct2D 检索浮层（内置检索与 FileButler 共用，三段路由切换）
    ├── stacky.rs                # Stacky config.json / .usage_stats.json 只读映射、文件指纹热检测与时段推荐算法
    ├── polar.rs                 # 多显示器 DPI 感知定位、工作区钳位、画布边长与 DWM 预览矩形算法
    ├── tray.rs                  # 原生 Win32 系统托盘（Shell_NotifyIconW、TaskbarCreated 恢复、开机自启）
    ├── win32/
    │   ├── mod.rs
    │   ├── windows.rs           # 窗口枚举、子应用匹配、DWM 全屏豁免、可靠切窗
    │   ├── icons.rs             # 高清图标超采样（SHIL_JUMBO -> 96px）、.url 图标解析（UTF-8/BOM/GBK）与中心图片解码裁剪
    │   ├── dwm_preview.rs       # 独立原生 Win32 DWM 实时窗口缩略图浮窗
    │   └── backdrop.rs          # 呼出瞬间桌面截底 + 2x 降采样 + 盒式模糊与光学提纯
    ├── engine/
    │   ├── mod.rs
    │   ├── physics.rs           # ease_out_back / ease_out_cubic / 帧率无关指数阻尼 / 最短角差追随
    │   ├── layout.rs            # 镂空圆环几何 + 内环连续滚动/拖拽让位 + 悬浮侧翼玻璃卡排版与 Hover Bridge
    │   ├── state.rs             # 纯逻辑轮盘交互状态机（不依赖 HWND，通过 StateEffect 驱动副作用）
    │   ├── renderer.rs          # Direct2D + DirectWrite + UpdateLayeredWindow 镂空环与侧翼玻璃卡合成渲染
    │   └── window.rs            # 分层窗口宿主、WM_SETCURSOR 管理、动画停帧、OLE IDropTarget、IME 定位与右键菜单
    └── settings/
        └── mod.rs               # 原生 Direct2D 设置窗口（外观与形态、常规与触发、黑白名单、槽位与分组、数据源与扩展）
```

## 3. 核心视觉与交互设计

### 3.1 真正镂空圆环与独立悬浮中心（True Hollow Ring）
- **镂空环带（Annulus）**：默认紧凑基准 `inner_radius = 96`（有效区间 `76..=148`），环带内孔完全透明并直接透出真实桌面，具备清晰的环形剪影与高原创辨识度。
- **双材质支持（`appearance.glass_mode`）**：
  - `true`（默认，**液态玻璃**）：呼出前通过 `GetDC(None)` + `BitBlt` 抓取覆盖区域桌面像素（支持负坐标副屏），2x 均值降采样后做可分离盒式模糊并裁剪到镂空环带与侧翼卡内部，叠加细腻高光切边；
  - `false`（**纯净纸面**）：跳过抓屏模糊（零抓屏开销），呈现克制的亮白 / 深炭灰单色纸面与柔和弥散外投影。
- **独立悬浮圆心**：镂空内孔正中央留出清晰透明呼吸缝，悬浮一枚小巧圆形中枢，**绝不在圆心渲染应用文字**：
  - 默认展示极简 **OneRing 几何双环徽标**或动态时钟；
  - 配置 `appearance.center_image_path`（PNG/JPG/JPEG/BMP/ICO）时，居中 Cover 裁切并抗锯齿圆形裁剪显示自定义图片。
- **黑白单色内环槽位**：移除数字角标与彩色流光，运行状态仅在磁贴底部正中呈现单色小圆点，悬停时以高对比黑白描边高亮并柔和压暗其余磁贴。

### 3.2 悬浮侧翼玻璃卡与多风格子菜单
悬停拥有运行窗口或分组子应用的主槽位时，可在对应象限外侧呈现悬浮侧翼玻璃卡（或按配置切换 `OrbitalArc` / `DrilldownArc` 风格），并与 `FileButler` / `Stacky` 等扩展模块保持统一设计语言：
- **清晰分区**：顶部精简主槽位标题与极淡计数 -> 运行窗口区（单击秒切、悬停行触发 `dwm_preview` 实时缩略图）-> 极细分隔线 -> 分组子应用区（18px 清晰图标 + 水平应用名 + 运行点，单击启动、双击原地改名、拖拽组内排序或拖向镂空环带移出分组、拖出删除带 5 秒撤销）；
- **安全画布与防断触**：`polar::compute_overlay_size_logical(inner_radius, outer_gap)` 按 `((inner_radius + outer_gap + 254) * 2).clamp(740, 960)` 分配逻辑画布（默认 `96 / 40` 为 `780px`），完整容纳镂空环与侧翼玻璃卡；几何 `Hover Bridge` 覆盖主槽位至卡片的斜滑过渡走廊，零闪烁断触；
- **点击收起**：点击透明内孔、独立悬浮圆心或外部空白处均优雅收起轮盘。

### 3.3 轻量检索与生态只读联动
- **内置快速检索（`quick_search.rs` + `search_overlay.rs`）**：支持按系统默认目录及自定义根目录构建池化内存索引与 `ORQIDX01` 二进制快照（44 字节头，含根目录集合签名校验），并在原生 Direct2D 浮层中做多词子串即时检索；浮层按需惰性初始化，启动零额外开销。
- **FileButler 联动（`filebutler.rs`）**：支持「自动 / 独立极速 / FileButler」三段路由；动态加载系统 `winsqlite3.dll`（`SQLITE_OPEN_READONLY | SQLITE_OPEN_URI`，FTS5 trigram 与 1–2 字符短词降级，`cache_size = -1024`）只读直查 `catalog.db`，并支持通过 `CreateFileMappingW` 零拷贝只读映射 `catalog_mem.bin`（`FBMEM002`）快照；自动经标准目录、卸载注册表（`HKCU`/`HKLM`/`WOW6432Node`）、`FileButlerUsnSvc` 服务 `ImagePath` 与开始菜单快捷方式探测主程序路径，未接入时可自动回退内置检索。
- **Stacky 联动（`stacky.rs`）**：以严格只读方式解析 `%APPDATA%\Stacky\config.json` 中的 `folders` 配置及同级 `.usage_stats.json`，映射为轮盘槽位与子项，支持文件指纹热检测、托盘一键切换独立/联动模式与时段建议排序。

### 3.4 Win32 光标、消息泵与低级钩子可靠性
- **消除启动与呼出等待光圈**：原生 `WNDCLASSW`（轮盘、消息宿主、DWM 预览、设置窗、重命名弹窗与检索浮层）均注册 `IDC_ARROW` 且显式处理 `WM_SETCURSOR` 返回 `LRESULT(1)`；设置窗与检索浮层 D2D/DWrite 惰性创建，轮盘分层窗延迟至主消息循环进入空闲后 25ms（或首次呼出）初始化，主线程启动后毫秒级进入 `GetMessageW`。
- **退出零卡顿与低级钩子安全卸载**：
  - `hook.rs` 维护全局 `SHUTTING_DOWN: AtomicBool`（`Acquire/Release`），`WH_MOUSE_LL` / `WH_KEYBOARD_LL` 回调首行零锁纳秒级透传 `CallNextHookEx`；
  - `WM_MOUSEMOVE` 与常规按键热路径完全零锁无堆分配，其余共享状态使用 `try_lock()` 避免任何回调阻塞；
  - 钩子线程预先 `PeekMessageW(..., PM_NOREMOVE)` 建立消息队列；`HookController::stop(&self)` 幂等执行：先置 `SHUTTING_DOWN = true` -> 清理状态且严禁注入悬空鼠标按下事件 -> 发送 `WM_QUIT` 并同步等待 `UnhookWindowsHookEx` 完成；
  - `main.rs` 在托盘退出、`WM_CLOSE`、`WM_ENDSESSION`、`WM_DESTROY` 及消息循环退出第一步优先调用 `hook.stop()`。
- **防模态重入、IME 与 OLE 拖放**：
  - 托盘菜单与轮盘槽位右键菜单均在完全释放 `RefCell` 借用后进入模态 `TrackPopupMenuEx`，避免期间按 `Esc` / 滚轮 / 热键重入 panic；
  - 原地重命名临时解除 `WS_EX_NOACTIVATE`，同步调用 `ImmSetCompositionWindow` 与 `ImmSetCandidateWindow` 将中文输入法组合/候选窗精准定位在编辑行下方；
  - 注册原生 `OLE IDropTarget` 支持拖入 `.exe` / `.lnk` / 文件至内环新增或分组归入。

### 3.5 v2 配置模型与安装数据目录
- 配置文件 `config.json`（默认位于 `%APPDATA%\OneRing\config.json`，支持程序同级 `portable.flag` 或 `config.json` 便携模式，以及 `%APPDATA%\OneRing\datadir.txt` 安装重定向）采用 `CONFIG_VERSION = 2` 与同目录临时文件原子替换（`flush` -> `sync_all` -> `persist`）；
- 读取到 `version < 2` 且尺寸仍为旧默认 `innerRadius = 132, outerGap = 72` 时，自动平滑升级至紧凑默认 `96 / 40` 并原子回写为 `v2`，用户自定义尺寸及全部槽位/子应用原样保留；
- 已移除的历史配置字段由 `serde` 默认机制无损忽略，保持既有本地 `config.json` 向后兼容。

## 4. 构建与测试

```powershell
cargo check --offline --tests
cargo test --offline
cargo build --offline --release
```

Release 产物位于 `target\release\OneRing.exe`，安装器可通过 Inno Setup 6 编译 `installer\OneRing.iss` 生成。
