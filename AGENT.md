# ClassTools 开发规范（AGENT.md）

本文件是 ClassTools 仓库的代码设计规范与协作约定。任何自动化代理或开发者修改代码前都应先阅读并遵守；与既有代码风格冲突时以本文件为准，并同步更新文档与测试。

## 1. 项目概览

- 定位：Windows 桌面班级工具集（倒计时 / 一言、一文、网络小新闻、班级工具：悬浮球 / 班级抽取 / 黑板）。
- 技术栈：Rust（edition 2024，MSRV 1.85）+ eframe/egui 0.32 自绘深色界面；系统能力使用 windows / windows-registry / tray-icon / fontdb / rfd；网络使用 ureq（rustls）；压缩包使用 zip。
- 形态：单进程「管理器 + 模块」。管理器负责托盘、单实例、配置、日志、模块生命周期；全部桌面组件由模块自行创建与维护。
- 平台：仅面向 Windows 10/11 x64，允许使用 Win32 API，但必须带 `SAFETY` 注释并限制在必要时。

## 2. 构建、检查与发布

```powershell
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
cargo build --release --offline
powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipBuild
```

- 版本号唯一来源：`Cargo.toml` 的 `[package] version`；同步修改 `installer/ClassTools.iss` 的 `MyAppVersion` 默认值、`assets/app.manifest` 的版本号、README 与 CHANGELOG。
- 发布：创建带注释的 `vX.Y.Z` 标签并推送，`gh release create vX.Y.Z dist\ClassTools-vX.Y.Z-win64.zip --title vX.Y.Z --notes-file ...`；Release 必须为 non-draft 且 Latest。
- 自动更新约定：便携 zip 内 `ClassTools.exe`、`README.md`、`LICENSE` 必须位于压缩包根目录；自动更新优先选择 `.zip` 附件并主动排除 `*Setup.exe`。
- 不得 force push、不得改写历史、不得自动修改 git 配置；提交信息简短、符合 `feat:` / `fix:` / `build:` 风格。
- 未经用户明确要求，不要启动 exe 或对桌面做自动化点击；验证优先使用单元测试与 headless egui 测试。

## 3. 目录与职责

```text
src/main.rs                 入口：环境变量 → 路径 → 配置 → 日志 → 迁移 → 崩溃钩子 → 单实例 → 字体 → 网络 → eframe
src/app.rs                  eframe App：托盘、模块启停/调度、配置节流保存、更新窗口、退出
src/core/                   与界面无关的公共服务，禁止依赖 src/ui 或具体模块
  paths.rs                  运行期目录（exe 目录或 %LOCALAPPDATA%\ClassTools 回退）
  config.rs                 schemaVersion 3 根配置、默认模块 JSON、v2 迁移、原子读写
  logging.rs / crash.rs     日志与崩溃报告
  history.rs                已看记录与临时数据清理策略
  fonts.rs / theme.rs       字体服务与统一深色主题
  http.rs / update.rs       网络客户端、更新查询/下载/安装脚本
  autostart.rs / single_instance.rs / migrate.rs
  window.rs                 锚点定位、工作区、圆角区域裁剪（Win32 SetWindowRgn）
  module.rs                 Module trait 与 ModuleCtx
src/modules/                业务模块；每个模块只改自己目录
  countdown/                倒计时 + 一言
  article/                  一文 + 内置 normal/week 选择器
  news/                     网络小新闻（内嵌桌面小窗）
  class_tools/              ball（原生分层悬浮球）、picker（班级抽取）、blackboard（黑板）
  registry.rs               模块注册顺序（= 管理器导航顺序）
src/ui/                     管理器窗口、通用控件、schema 表单、图标、浮窗、更新窗口、位置检查
assets/                     图标、DPI 清单
installer/ scripts/         安装脚本与打包/图标生成脚本
```

依赖方向：`main → app → modules / ui → core`。`core` 不得反向引用 `modules` / `ui`。

## 4. 配置规范

- 模块配置保存在 `config.json` 的 `modules.<id>`，字段统一 `snake_case`。
- 每个模块维护自己的 `XxxConfig`（`#[derive(Serialize, Deserialize, Clone, PartialEq)]` + `#[serde(default)]`）。**字段必须与 `core::config::default_modules()` 中该模块的默认 JSON 逐字段一致**，由各模块的 `config_matches_default_module_json` 测试保证；改字段时两处必须同步。
- 重命名字段时为旧键保留 `#[serde(alias = "...")]`，不要静默丢用户配置。
- 提供 `normalized()`：非法枚举回退默认、数值裁剪到合法范围、颜色校验 `#RRGGBB`；读取与保存前都规范化。
- 配置读写统一走 `ModuleCtx::module_config()` / `save_module_config()`（后者会写回 `config.modules` 并置脏标记，由 App 节流落盘）；不要直接修改 `config.modules`。
- 模块写回配置时必须保留管理器维护的 `enabled` 字段（使用 `module_enabled(ctx.config, id)`），不能覆盖管理器的开关。
- 设置页范式：克隆当前配置 → 控件直接改副本 → 有变化时 `normalized()` 后保存并应用到运行状态；不要只改副本却忘记保存。
- 开机自启状态只来自注册表，禁止写入配置文件。
- 禁止在运行时数据中保存绝对机器路径以外的敏感信息；日志不输出完整响应体或令牌。

## 5. 模块规范

`core::module::Module` 接口：`id`、`name`、`description`、`has_window`、`open_window`、`start`、`stop`、`tick`、`on_config_changed`、`settings_ui`、`named_fonts`。

- `id` 同时是配置键与日志模块标识，一旦发布不得更改。
- `has_window` 仅用于“拥有需要用户手动打开的独立窗口”的模块；桌面常驻组件（倒计时、一文、新闻、悬浮球）设为 `false`。当前所有模块均为 `false`。
- `start` 必须可重复调用、幂等；`stop` 必须关闭该模块创建的全部视口、隐藏悬浮球/窗口、丢弃在途网络接收端，但保留需要跨启停保留的内存状态（如黑板笔记）与磁盘缓存。
- `tick` 由 App 每帧调用（仅启用中的模块），负责绘制模块窗口、轮询后台线程结果与推进计时；静止时使用 `request_repaint_after`，动画中才逐帧 `request_repaint`，禁止无意义忙等。
- 模块异常（网络失败、文件损坏、解析错误）只记录日志并给出中文用户提示，不得 panic；严禁在 UI 路径使用 `unwrap()` / `expect()` 处理外部输入。
- 网络请求必须在后台线程执行，通过 `mpsc` 回传结果；同一时间只允许一个在途请求（重复触发时跳过）。
- 共享字体：实现 `named_fonts()` 返回 `(族名, 字体名)`，由 App 统一注入 `FontDefinitions`；模块内不要直接调用 `ctx.set_fonts`。
- 新增模块步骤：`src/modules/<id>/mod.rs` 实现 `Module` → `src/core/config.rs::default_modules()` 增加默认 JSON → `src/modules/registry.rs::create_modules()` 追加实例（需要 `Default`）。

## 6. 界面与绘图规范

- 颜色、圆角、间距优先使用 `core::theme` 常量；管理器与模块设置页使用 `ui::widgets` 的 `section`、`labeled_row`、`toggle_row`、`chip_dropdown`、`number_field`、`text_field`、`color_field`、`font_field`、`primary_button` / `secondary_button` / `danger_button`、`page_header`，不要在管理器里直接写裸 `ui.button` 或硬编码浅色。
- 主题固定为深色：`theme::apply` 调用 `ctx.set_theme(ThemePreference::Dark)` 并通过 `all_styles_mut` 同时写入 dark/light 两套样式；任何新控件都必须在这两套样式下一致。
- 图标一律使用 `ui::icons::paint` 与 `Icon` 枚举（可扩展枚举并补充测试），不要用文字字形充当图标。
- 浮窗统一使用 `ui::floating::FloatingWindow`；视口 id 全局唯一，格式 `<模块>.<窗口>`（如 `countdown.main`、`news.mini`、`class_tools.picker`）。
- 位置统一为“九宫格锚点 + 像素偏移（逻辑像素 points）”：用 `core::window::anchor_pos` + `clamp_to_work_area`，工作区由 `primary_work_area()` 按 `pixels_per_point` 换算；可拖动窗口在拖动结束后用“锚点不变、反算偏移”的方式写回配置，不要破坏锚点。
- 圆角与透明：本机/远程会话下 wgpu 表面可能不支持透明合成，透明视口圆角外会显示黑色。需要透明或圆角的窗口必须：
  - 常规浮窗使用 `core::window::apply_rounded_region(ctx, 窗口标题, 圆角 points)` 做 Win32 区域裁剪，并整窗填充背景色；
  - 逐像素透明/非矩形窗口（如悬浮球）使用 Win32 分层窗口（`WS_EX_LAYERED` + `UpdateLayeredWindow`）自绘预乘 BGRA 位图，不要依赖 egui 透明视口。
- 全屏窗口（黑板）尺寸使用 `monitor - (1,1)` 规避特定显卡下满屏不刷新的问题；打开系统文件对话框前应临时隐藏自身置顶全屏窗口并在关闭后恢复。
- 桌面组件默认位置必须互不重叠：倒计时顶部居中、一文右侧居中、新闻小窗左上（16,16）、悬浮球右下角（24 边距）。修改默认位置时同步更新 `ui/layout_check.rs` 的检查与测试，管理器总览页会提示重叠。
- 新增/修改窗口尺寸、颜色、间隔等参数时，优先在模块配置中提供可配置项并在 `settings_ui` 中暴露，范围在 `normalized()` 中夹紧。

## 7. 日志与错误处理

- 使用 `log` 宏（`error!/warn!/info!/debug!`），模块日志会自动带模块路径；启动、模块启停、网络失败、配置/文件错误、更新流程等关键节点记录 info/warn。
- 面向用户的错误文案使用中文，简洁说明原因与可采取的操作；日志保留技术细节。
- 禁止吞掉错误：可恢复错误记录 warn 并提示；不可恢复的初始化错误返回 `anyhow::Result` 给上层处理。
- 崩溃由全局 panic hook 写入 `log\crash_*.log` 并弹窗；代码中仍应避免可预见的 panic。

## 8. 测试规范

- 纯逻辑（时间计算、解析、抽取算法、滚动偏移、配置迁移/规范化、位置/圆角计算等）必须有单元测试，测试不访问网络、不依赖真实系统时间（注入日期/时钟）。
- 内置测试数据尽量少而精，仅用于解析/格式校验。
- UI 使用 headless egui 帧驱动测试验证：窗口可创建、按钮可点击、不 panic、布局不重叠。
- 每个新增字段/配置变化都要更新一致性测试；每个 bug 修复尽量补回归测试。
- 提交前四件套必须全部通过：`cargo fmt --check`、`cargo clippy --offline --all-targets -- -D warnings`、`cargo test --offline`、`cargo build --release --offline`。

## 9. 经验与踩坑记录

- `ModuleCtx::save_module_config` 之后有 300ms 节流落盘；启动阶段写入的配置不会重复落盘。
- 托盘/管理器关闭窗口只是收进托盘（最小化 + 不占任务栏）；退出走托盘菜单或关于页按钮，保存配置后立即 `process::exit(0)`，不要依赖 `on_exit`。
- 悬浮球为原生分层窗口，`WM_LBUTTONDOWN/MOUSEMOVE/LBUTTONUP` 手动拖动（禁止 `SendMessage(WM_NCLBUTTONDOWN, HTCAPTION)` 模态循环，会卡死）；透明像素天然点击穿透。
- 通过不激活窗口（如悬浮球）打开的窗口可能没有前台焦点，egui 的 `ViewportCommand::StartDrag` 在无焦点时会被跳过；这类窗口（如班级抽取）使用 `core::window::ManualDrag`（Win32 `GetCursorPos` + `SetWindowPos`）手动拖动，并在首次显示时请求一次焦点。
- 黑板掌拒通过窗口子类化拦截 `WM_POINTER*`，回调只写全局缓冲，界面线程每帧 `drain`，不要在回调里访问 UI 状态。
- 设置页使用克隆配置时，返回值/前后比较必须判断是否变化，否则改动不会保存。
- 不要与旧版 C++ 代码混用：旧实现保留在 `countdown` 分支，`main` 分支仅 Rust。
