# OneRing

纯原生 Rust（Win32 分层窗口 + Direct2D + DirectWrite）构建的 Windows 径向快捷启动器。单可执行文件分发，低内存常驻，静止期零 CPU 占用。

## 核心特性

- **双层镂空轮盘**：支持应用启动、运行窗口切换、分组子应用与拖拽排序/删除，默认提供 6 个对称槽位（含 2 个二级分组示例）。
- **三种二级菜单形态**：可在设置页切换悬浮侧翼卡（`SatelliteIsland`）、同心外环（`OrbitalArc`）与钻取扇弧（`DrilldownArc`），并附实时矢量预览。
- **材质与视觉**：支持液态毛玻璃与纯净纸面双材质，45° 定向光学切边与柔和图标接触投影；支持系统深浅色切换，设置页与搜索浮层采用柔雾暖纸亮色与纯中性炭黑深色。
- **智能动态中枢**：中心圆盘静止显示时钟与时段副标，悬停槽位即时切换为名称与子项数；左键可展开「此刻建议」，右键直达设置窗口。
- **只读联动 Stacky**：可选将 Stacky `config.json` 与 `.usage_stats.json` 作为只读数据源，呼出前按文件指纹热刷新，不写回外部配置；独立模式数据完全隔离。
- **配置与数据目录**：默认位于 `%APPDATA%\OneRing`，支持便携模式（程序同级放置 `portable.flag` 或 `config.json`）与 `%APPDATA%\OneRing\datadir.txt` 安装重定向；独立索引库存储目录亦可在设置页自由指定。
- **双线并行文件检索**：内置极简原生 Direct2D 搜索浮层，支持「自动 / 独立极速 / FileButler」三段路由。未接入外部索引库时自动启用内置独立极速引擎（扫描桌面、下载、文档、开始菜单与用户追加目录，紧凑列式 Arena 内存结构配合本地二进制快照）；探测到可用 FileButler `catalog.db` 时自动动态调用系统 `winsqlite3.dll` 只读直查（FTS5 trigram + 拼音/路径检索，页缓存限制 1 MB，后台异步查询支持随时打断）。轮盘展开时直接打字或点击「文件检索」槽位即可呼出，回车打开文件、`Ctrl+Enter` 打开所在目录，底栏自适应提供「刷新索引」或「在 FileButler 中打开」。
- **低开销与可靠性**：纯软件 Direct2D 光栅化（`D2D1_RENDER_TARGET_TYPE_SOFTWARE`），不拉起 GPU 驱动栈，典型常驻私有提交内存约 8–10 MB；低级钩子热路径零锁，支持全屏豁免、黑白名单、空白点击关闭与全局暂停监听。

## 快速上手

1. 从 GitHub Releases 下载并运行 `OneRing.exe`（Windows 10/11，支持 Per-Monitor V2 DPI）。
2. 首次运行会自动呼出一次轮盘并显示轻量提示，之后启动保持静默驻留系统托盘。
3. 默认触发方式为鼠标侧键 `XButton1`（按住呼出），可在设置页调整为热键、中键或右键长按，以及按住/切换模式。
4. 轮盘展开后直接输入字母或数字即可切入内置文件检索；也可在设置页「数据源与扩展」一键向轮盘添加「文件检索」槽位。
5. 右键点击系统托盘图标或轮盘中心圆盘即可打开设置窗口。

## 构建安装程序与源码编译

环境要求：Rust 1.77+ 与 Windows SDK（可选，用于 `build.rs` 嵌入图标与清单，缺失时自动回退）；构建安装向导另需 Inno Setup 6（`ISCC.exe`）。

```powershell
cargo check --offline --tests
cargo test --offline
cargo build --offline --release
"$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" installer\OneRing.iss
```

产物位于 `target\release\OneRing.exe` 与 `installer\OneRing-Setup-0.1.0.exe`。安装向导支持免管理员权限安装，并在安装时提供以下自主选择：
1. 安装目录（任意盘符）；
2. 数据与索引库存储位置（默认 `%APPDATA%\OneRing`，可改至任意其他盘，升级自动保留原路径）；
3. 独立极速检索范围（可勾选或取消系统默认目录，并可选指定自定义检索根目录；装完后仍可在设置页随时切换）。

静默安装亦支持 `/DATADIR=<目录>` 与 `/LAUNCHAFTER=1` 参数。

## 配置与数据位置

- OneRing 数据目录解析优先级（三级）：
  1. **便携模式**：若 `OneRing.exe` 同级目录存在 `portable.flag` 或 `config.json`，配置与默认索引快照直接读写到程序同级目录；
  2. **安装重定向**：若 `%APPDATA%\OneRing\datadir.txt` 存在且非空（支持 UTF-8 BOM、双引号与 `%VAR%` 环境变量展开，读取首个非空行），则重定向到该目录；
  3. **默认回退**：`%APPDATA%\OneRing`。
- OneRing 独立配置文件：`<数据目录>\config.json`（原子写入，版本化平滑升级）。
- OneRing 独立极速检索快照：默认 `<数据目录>\quick_index.bin`（固定头签名校验 + 原子落盘，损坏或根目录变更时自动重扫；使用 FileButler 引擎时不加载至内存）。可在设置页「数据源与扩展 -> 文件检索 · 双线并行」自定义「索引库存储目录」，切换时会自动取消旧扫描并按新路径加载或重建，点击「默认」可一键恢复。
- Stacky 只读联动路径（仅在启用 Stacky 模式时读取）：`%APPDATA%\Stacky\config.json` 与同级 `.usage_stats.json`（可在设置页自定义路径）。
- FileButler 只读联动路径：数据目录自动读取 `%APPDATA%\FileButler\datadir.txt`（缺省回退 `%APPDATA%\FileButler`）下的 `catalog.db`；主程序 `FileButler.exe` 自动依次探测自定义路径、标准安装目录、数据目录邻近位置、卸载注册表（`HKCU`/`HKLM`/`WOW6432Node`）、`FileButlerUsnSvc` 服务 `ImagePath` 以及用户/系统开始菜单快捷方式（含一层子目录），覆盖任意自定义盘符安装。两者均可在设置页手动指定。

## 架构说明

模块划分、渲染与 Win32 交互细节见 [docs/architecture.md](docs/architecture.md)。

## 开源协议

本项目基于 [MIT License](LICENSE) 开源。
