<div align="center">
  <img src="docs/images/logo.png" width="96" alt="OneRing">
  <h1>OneRing</h1>
  <p><b>纯原生 Rust 构建的 Windows 径向快捷启动器——低内存常驻，静止期零 CPU 占用。</b></p>
  <p>
    <a href="https://github.com/7SteveJohn/OneRing/releases/latest"><img src="https://img.shields.io/github/v/release/7SteveJohn/OneRing?color=4f8cff&label=release" alt="release"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2ea44f" alt="license"></a>
    <img src="https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0078D6" alt="platform">
    <img src="https://img.shields.io/badge/Rust-Pure%20Native%20D2D-1f2937" alt="tech">
    <img src="https://img.shields.io/badge/RAM-~9%20MB-2ea44f" alt="memory">
  </p>
  <p>
    <a href="#下载与版本选择"><b>下载</b></a>
    &nbsp;·&nbsp; <a href="#界面展示">界面展示</a>
    &nbsp;·&nbsp; <a href="#核心特性">核心特性</a>
    &nbsp;·&nbsp; <a href="#快捷操作速查">快捷操作</a>
    &nbsp;·&nbsp; <a href="#构建安装程序便携包与源码编译">构建与编译</a>
    &nbsp;·&nbsp; <a href="#配置与数据位置">配置与数据位置</a>
    &nbsp;·&nbsp; <a href="#致谢">致谢</a>
  </p>
</div>

---

OneRing 基于 Win32 分层窗口 + Direct2D 纯软件光栅化 + DirectWrite 构建，无需 GPU 驱动栈与外部运行时，典型常驻私有提交内存约 8–10 MB。

## 界面展示

### 双层镂空轮盘与双材质

![OneRing 双层镂空轮盘与双材质对比](docs/images/wheel-materials.png)

支持液态毛玻璃与纯净纸面双材质切换，带 45° 定向光学切边与边缘折射效果；中心圆盘静止时显示时钟与时段副标，悬停槽位即时切换为名称与子项数量。

### 三种二级菜单形态

![OneRing 三种二级菜单形态对比](docs/images/submenu-styles.png)

可在设置页切换悬浮侧翼卡（`SatelliteIsland`）、同心外环（`OrbitalArc`）与钻取扇弧（`DrilldownArc`），并附实时矢量预览。

### 双线并行内置文件检索

![OneRing 双线并行文件检索浮层](docs/images/search-overlay.png)

轮盘展开后直接打字或点击「文件检索」槽位即可呼出极简原生搜索浮层，支持语义文件徽标、微键帽提示及自适应动作按钮。

### 原生 Direct2D 设置中心

![OneRing 设置中心界面](docs/images/settings-panel.png)

柔雾暖纸亮色与中性炭黑深色双套色板，集中管理轮盘形态、触发方式、黑白名单、槽位分组以及可选外部数据源联动。

## 核心特性

- **双层镂空轮盘**：支持应用启动、运行窗口切换、分组子应用与拖拽排序/删除，默认提供 6 个对称槽位（含 2 个二级分组示例）。
- **三种二级菜单形态**：可在设置页切换悬浮侧翼卡（`SatelliteIsland`）、同心外环（`OrbitalArc`）与钻取扇弧（`DrilldownArc`），并附实时矢量预览。
- **材质与视觉**：支持液态毛玻璃与纯净纸面双材质，45° 定向光学切边与柔和图标接触投影；支持系统深浅色切换。
- **智能动态中枢**：中心圆盘静止显示时钟与时段副标，悬停槽位可切换为名称与子项数；左键展开「此刻建议」（独立模式内置 4 时段衰减学习与运行中应用冷启动兜底，支持自动融合 / 仅 OneRing / 仅 Stacky 切换与右键「不再推荐」），右键直达设置窗口。
- **只读联动 Stacky**：可选将 Stacky `config.json` 与 `.usage_stats.json` 作为只读数据源，呼出前按文件指纹热刷新，不写回外部配置；独立模式数据完全隔离。
- **双线并行文件检索**：内置原生 Direct2D 搜索浮层，支持「自动 / 独立极速 / FileButler」三段路由。未接入外部索引库时自动启用内置独立极速引擎（紧凑列式 Arena 内存结构配合本地二进制快照）；探测到可用 FileButler 索引时优先只读零拷贝映射 `catalog_mem.bin`（`FBMEM002` v1），不可用时自动回退动态调用系统 `winsqlite3.dll` 只读直查 `catalog.db`（FTS5 trigram + 拼音/路径检索，页缓存限制 1 MB，后台异步查询支持随时打断）。
- **配置与数据隔离**：支持标准 `%APPDATA%\OneRing`、安装重定向（`datadir.txt`）与便携模式（`portable.flag`），独立索引库存储目录亦可在设置页自由指定。
- **检查更新与自动升级**：托盘菜单与设置页内置一键检查更新，零常驻轮询；支持可选自定义下载镜像前缀与 SHA-256 完整性校验，安装版校验通过后自动拉起升级向导，便携版引导下载新版压缩包。
- **低开销与可靠性**：纯软件 Direct2D 光栅化（`D2D1_RENDER_TARGET_TYPE_SOFTWARE`），不拉起 GPU 驱动栈；低级钩子热路径零锁，支持全屏豁免、黑白名单、空白点击关闭与全局暂停监听。启动外部应用优先经系统桌面壳委派执行，保持进程树与权限上下文独立。

## 下载与版本选择

前往 [GitHub Releases](https://github.com/7SteveJohn/OneRing/releases/latest) 按需选择以下版本（Windows 10 / 11 64 位，支持 Per-Monitor V2 DPI）：

| 文件 | 适用场景 | 特点说明 |
| --- | --- | --- |
| `OneRing-Setup-0.2.0.exe` | 常规安装（推荐） | 免管理员权限安装向导，安装时可自主选择安装目录、数据与索引目录及初始检索范围，自动创建开始菜单快捷方式 |
| `OneRing-Portable-0.2.0.zip` | 绿色便携 / U 盘随身 | 内置 `OneRing.exe`、`portable.flag` 与 `LICENSE`；解压到任意文件夹后运行即自动启用便携模式，配置与索引库自包含在解压目录内，不写入 `%APPDATA%` |

快速上手步骤：

1. 安装并运行 `OneRing.exe`（便携版解压后直接双击运行）。
2. 首次运行会自动呼出一次轮盘并显示轻量提示，之后启动保持静默驻留系统托盘。
3. 默认触发方式为鼠标侧键 `XButton1`（按住呼出），可在设置页调整为热键、中键或右键长按，以及按住/切换模式。
4. 轮盘展开后直接输入字母或数字即可切入内置文件检索；也可在设置页「数据源与扩展」一键向轮盘添加「文件检索」槽位。

> **关于未签名提示**：当前版本未做代码签名，Windows SmartScreen 首次运行时可能提示「未知发布者」，点击「更多信息 -> 仍要运行」即可。

## 快捷操作速查

| 场景 | 操作 | 作用 |
| --- | --- | --- |
| 全局 | `XButton1`（默认，可改） | 按住或切换呼出轮盘 |
| 轮盘中心圆盘 | 左键点击 | 展开「此刻建议」 |
| 轮盘中心圆盘 | 右键点击 | 打开设置窗口 |
| 轮盘展开态 | 直接键入字母或数字 | 自动切入内置文件检索浮层 |
| 搜索浮层 | `↑` / `↓` 或滚轮 | 切换选中结果 |
| 搜索浮层 | `Enter` | 打开选中文件 |
| 搜索浮层 | `Ctrl+Enter` | 在资源管理器中定位所在目录 |
| 搜索浮层 | `Esc` | 关闭搜索浮层 |
| 系统托盘图标 | 右键点击 | 打开设置、暂停监听或退出 |

## 构建安装程序、便携包与源码编译

环境要求：Rust 1.77+ 与 Windows SDK（可选，用于 `build.rs` 嵌入图标与清单，缺失时自动回退）；构建安装向导另需 Inno Setup 6（`ISCC.exe`）。

```powershell
cargo check --offline --tests
cargo test --offline
cargo build --offline --release
"$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\OneRing.iss
```

产物位于 `target\release\OneRing.exe` 与 `installer\OneRing-Setup-0.2.0.exe`。安装向导支持免管理员权限安装，并在安装时提供以下自主选择：

1. 安装目录（任意盘符）；
2. 数据与索引库存储位置（默认 `%APPDATA%\OneRing`，可改至任意其他盘，升级自动保留原路径）；
3. 独立极速检索范围（可勾选或取消系统默认目录，并可选指定自定义检索根目录；装完后仍可在设置页随时切换）。

静默安装亦支持 `/DATADIR=<目录>` 与 `/LAUNCHAFTER=1` 参数。

制作绿色便携包 `installer\OneRing-Portable-0.2.0.zip` 时，将 `target\release\OneRing.exe`、空文件 `portable.flag` 与 `LICENSE` 直接放入压缩包根目录即可（不要多套一层父文件夹）。

## 配置与数据位置

- OneRing 数据目录解析优先级（三级）：
  1. **便携模式**：若 `OneRing.exe` 同级目录存在 `portable.flag` 或 `config.json`，配置与默认索引快照直接读写到程序同级目录；
  2. **安装重定向**：若 `%APPDATA%\OneRing\datadir.txt` 存在且非空（支持 UTF-8 BOM、双引号与 `%VAR%` 环境变量展开，读取首个非空行），则重定向到该目录；
  3. **默认回退**：`%APPDATA%\OneRing`。
- OneRing 独立配置文件：`<数据目录>\config.json`（原子写入，版本化平滑升级）。
- OneRing 本地推荐统计：`<数据目录>\usage_stats.json`（事件驱动原子落盘，记录应用使用频次与手动屏蔽项；在设置页可一键清空，不影响槽位配置与外部 Stacky 数据）。
- OneRing 独立极速检索快照：默认 `<数据目录>\quick_index.bin`（固定头签名校验 + 原子落盘，损坏或根目录变更时自动重扫；使用 FileButler 引擎时不加载至内存）。可在设置页「数据源与扩展 -> 文件检索 · 双线并行」自定义「索引库存储目录」，切换时会自动取消旧扫描并按新路径加载或重建，点击「默认」可一键恢复。
- Stacky 只读联动路径（仅在启用 Stacky 模式时读取）：`%APPDATA%\Stacky\config.json` 与同级 `.usage_stats.json`（可在设置页自定义路径）。
- FileButler 只读联动路径：数据目录自动读取 `%APPDATA%\FileButler\datadir.txt`（缺省回退 `%APPDATA%\FileButler`）下的 `catalog_mem.bin` 与 `catalog.db`；主程序 `FileButler.exe` 自动依次探测自定义路径、标准安装目录、数据目录邻近位置、卸载注册表（`HKCU`/`HKLM`/`WOW6432Node`）、`FileButlerUsnSvc` 服务 `ImagePath` 以及用户/系统开始菜单快捷方式（含一层子目录），覆盖任意自定义盘符安装。两者均可在设置页手动指定。

## 架构说明

模块划分、渲染与 Win32 交互细节见 [docs/architecture.md](docs/architecture.md)。

## 致谢

- 感谢 **PiPie** 在径向轮盘交互设计上带来的灵感启发。

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
