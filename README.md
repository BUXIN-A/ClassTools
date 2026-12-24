# ClassTools 班级工具

ClassTools 是一个用 Rust + egui 编写的 Windows 桌面班级工具集：常驻托盘的管理器统一承载倒计时、一言、一文、班级工具与网络小新闻，各模块可单独启用，配置、数据、日志集中存放，并内置基于 GitHub Release 的自动更新。

- 作者：Bu Xin
- 邮箱：buxin0912@qq.com
- 仓库：https://github.com/BUXIN-A/ClassTools

---

## 安装

### 便携版

解压 `ClassTools-v3.0.1-win64.zip` 到任意可写目录，运行 `ClassTools.exe`。首次运行会在程序目录自动创建 `config.json` 与 `data\`、`temp\`、`log\`。

### 安装程序

运行 `ClassTools-v3.0.1-win64-Setup.exe`：

- 默认安装到 `%LOCALAPPDATA%\Programs\ClassTools`，当前用户安装，无需管理员权限
- 可创建开始菜单与桌面快捷方式，安装完成后可勾选直接启动
- 卸载时一并清理 `config.json`（含 `config.v2.backup.json`、`config.invalid.json`）、`data\`、`temp\`、`log\` 与开机自启项

### 系统要求

- Windows 10 / 11（x64）
- 无需安装额外运行时，单个 `ClassTools.exe` 即可运行

---

## 快速上手

- 启动后直接收进托盘，不主动弹出管理器；左键托盘图标打开管理器，右键菜单「打开管理器 / 退出」
- 关闭管理器窗口只是收进托盘，程序继续在后台运行；要彻底退出请用托盘菜单「退出」或「关于」页的「退出程序」按钮
- 单实例运行：重复双击 exe 会把已运行实例的管理器唤到前台，新进程立即退出
- 管理器左侧为导航：总览、倒计时、一文、网络小新闻、班级工具、关于；总览页管理开机自启、日志、临时数据、“显示位置检查”（提示桌面组件是否重叠）与目录入口
- 界面固定深色主题，不跟随系统浅色主题，所有自绘控件与内置输入控件配色一致
- 渲染使用 DX12（wgpu）；需要圆角/透明的普通浮窗通过 Win32 窗口区域裁剪实现圆角，不再依赖 GPU 透明合成

---

## 功能特性

### 倒计时

- 自定义标题与目标时间；循环单位：关闭 / 每年 / 每月 / 每日 / 每小时 / 每分钟 / 每秒，到期后按真实日历顺延
- 可选择是否把起始日计入天数
- 显示格式：`时:分:秒`、`N年M月D日 时:分:秒`、`N天 时:分:秒`，过期显示「已结束」
- 独立字体与字号（支持 `data\fonts\` 下的本地字体）、背景色与文字颜色
- 窗口：九宫格锚点 + 像素偏移、始终置顶、尺寸模式（固定宽自适应高 / 完全自适应 / 自定义）
- 圆角：`-1` 为胶囊形，或 0–60 的圆角半径；圆角区域由系统窗口区域裁剪，圆角外透出桌面

### 一言

- 来源：仅本地 / 仅网络 / 本地和网络
- 本地语句放在 `data\hitokoto\`（`*.txt`，UTF-8，每行一句）；目录为空时自动生成 `default.txt`
- 网络语句来自 `v1.hitokoto.cn`，提供全部 13 种类型（含「全部」）筛选，刷新间隔可配置
- 切换时渐隐渐显；已看过的句子优先跳过，一轮全部看过后自动清空记录
- 可单独设置一言字体与加粗

### 一文

- 文章池位于 `data\article\*.txt`，空行或单独一行 `/*/` 分隔文章；目录为空时自动生成 `default.txt`
- 窗口：九宫格锚点 + 偏移、置顶、尺寸模式、字体、字号、背景色与文字色、圆角（0–60，默认 12）
- 内置两种选择器（不再需要外部插件）：
  - **普通**：从未看过的文章中随机抽取，刷新间隔可配置
  - **星期时段**：按星期与时段映射文章，当天不属于任何时段时隐藏窗口，跨天重新判断
- 选择器配置由统一 schema（`bool` / `int` / `choice` / `dayRangeList`）描述，管理器自动生成设置界面
- 已看记录写入 `temp\article\`，一轮看完后清空

### 班级工具

在管理器中开启「班级工具」后，屏幕出现始终置顶的圆形悬浮球。

**悬浮球**

- 直径 40–128 逻辑像素可调（默认 64），透明背景 + 圆形程序图标，不透明度 0.5–1.0 可调
- 使用 Win32 **分层窗口**（`WS_EX_LAYERED` + `UpdateLayeredWindow` 每像素 alpha）绘制，不经过 egui/wgpu 的窗口合成，**没有黑色方块底**；圆外与图标外像素 alpha 为 0，透明区域自动点击穿透到下方窗口
- 鼠标左键拖动移动位置（拖动过程由窗口消息手动处理，不进入系统模态循环），位置写入配置并在下次启动恢复（限制在当前显示器工作区内）
- 单击（未发生拖动）以球心为圆心**环形展开**已启用的工具图标，从 12 点方向顺时针排列；再次单击悬浮球收起
- 展开窗口、环形半径与工具图标按球直径等比缩放（展开窗口 = 直径 × 3.875，环半径 = 直径 × 1.375）
- 展开/收起动画（约 200ms）可在管理器中关闭，关闭后立即切换布局
- 管理器可分别开关「班级抽取」「黑板」是否出现在展开环中；黑板打开期间悬浮球自动隐藏

**班级抽取**

- 数据源：下拉列出 `data\class\` 下所有 `.csv` / `.json`（文件名为数据来源名），支持「刷新」与「选择文件…」导入任意位置的名单
- 窗口：打开后默认始终置顶（可在设置页关闭“始终置顶”），无系统边框；标题栏可拖动，仅保留一个显眼的红色关闭按钮（关闭只隐藏窗口）
- 选项：重复抽取开关、抽取方式（手动停止 / 等待 3 秒自动停止）、单次抽取人数（1–100）
- 分类选择：每个维度一个多选列表，维度内取并集、维度间取交集，未勾选任何值表示该维度不限制
- 点击「开始抽取」后结果按人数滚动显示，按钮变为「停止」；手动停止或 3 秒到达后显示最终结果
- 非重复模式排除当前数据源已抽取过的姓名，候选不足时抽取全部剩余并提示，无剩余时提示重置
- 「保留抽取结果」开关（默认开启）：关闭窗口后再次打开仍显示上次的抽取结果；关闭开关则关闭窗口即清空结果框
- 「抽取历史」按钮：点击弹出列表，固定显示最近 5 行（时间 · 数据源 · 姓名），可滚动；历史最多保存最近 50 次，随 `temp\class_tools\state.json` 持久化，弹窗内可「清空历史」（不影响已抽取名单）
- 「重置」清空当前数据源的已抽取名单；名单按数据源分别保存到 `temp\class_tools\state.json`，重启后继续生效（保留抽取结果只影响结果框，已抽取名单始终保留到重置）
- 数据源非法（缺列、id/姓名重复、格式错误）时跳过非法记录，并在界面与日志中提示

**黑板**

- 全屏覆盖当前显示器、始终置顶、无边框，背景默认黑板绿 `#20463A`，可配置
- 左下角「退出黑板」；底部工具栏：选择、笔迹、橡皮、漫游
  - 笔迹模式拖动书写；悬停画布时显示当前笔径的圆形线框光标预览；再次点击「笔迹」打开颜色与粗细浮层（默认白色、粗细 4，范围 1–32），浮层顶部实时预览当前颜色与粗细的示例笔迹
  - 橡皮模式拖动擦除；再次点击「橡皮」可调整橡皮粗细（默认 24，范围 8–80），并可「清空当前页」一键清除当前页全部笔迹（其他页与页码不受影响）
  - 选择模式拖出选框选中笔迹，在选框内拖动整体移动，点击空白清除选择
  - 漫游模式拖动平移当前页视图（不改变笔迹坐标）
- 右下角：新建页、上一页 / 下一页、页码（当前 / 总数）；各页笔迹互不混合
- 支持鼠标与触屏；笔迹模式下可启用掌拒（识别方式：关闭 / 按接触面积，面积阈值可调），手掌触点按橡皮处理
- **笔记保留**：笔记属于程序运行期间的会话数据，关闭黑板窗口、停用再启用「班级工具」模块都不会清空，再次打开会恢复上次的内容与当前页（模式回到笔迹，选择与浮层状态重置）；只有退出程序才会丢失
- **导出 / 导入**：右上角「导出笔记 / 导入笔记」把笔记保存为 JSON（默认目录 `data\blackboard\`，文件名 `黑板笔记-YYYYMMDD-HHMMSS.json`）或从文件恢复
  - 打开系统文件对话框期间黑板自动隐藏，对话框关闭（选择文件或取消）后恢复置顶，避免全屏置顶窗口把对话框压在后面
  - 当前画板已有笔迹时，导入会先提示「导入将覆盖当前笔记」，点「确认导入」才替换，「取消」保持原样；画板为空时直接导入
  - 导入前校验格式标识、版本、数量上限（200 页 / 每页 5000 条笔迹 / 每条 10000 点 / 总计 500000 点）与坐标、线宽、颜色取值，文件读取上限 32 MB；校验失败只提示错误，不会破坏现有笔记
  - 导出采用「临时文件 + 替换」，避免写入中断留下半截文件；结果以提示条显示在按钮下方（成功显示完整路径，失败显示中文原因）

### 网络小新闻

- 数据来自 60s API（`https://60s.viki.moe/v2/60s`），请求超时 10 秒并重试一次，失败时保留当前内容并提示，首次可展示 `temp\news\last.json` 中的离线缓存
- 以**内嵌桌面小窗**形式常驻显示（与倒计时、一文类似，启用模块即显示、停用即隐藏，无独立大窗口）：
  - 外观：字体大小（8–32）、背景色、文字色；布局：九宫格锚点 + 偏移、宽（160–1200）、高（100–1200）、始终置顶（默认开启）
  - 可拖动移动位置（松手后按锚点反算偏移并保存）；圆角区域由系统窗口区域裁剪
- 每 N 秒（`rotate_sec`，默认 15，范围 5–600）随机取**过去一年（不含今天）**中某一天的新闻并更新显示：请求在途时跳过本轮，失败时保留当前内容并只记录日志；顶部刷新图标可立即“换一天”
- 内容超出小窗可视高度时只显示当前页内容，每隔 M 秒（`scroll_sec`，默认 5，范围 1–120）向下平滑滚动一屏，到底后停顿并回到顶部；底部状态行显示“随机回顾 · N 秒后切换”与“滚动 x/y”
- 随机回顾结果做内存缓存（约 30 天，超出按插入顺序淘汰），重复日期不再请求；`temp\news\last.json` 只在必要时更新，不会每次切换都写盘
- 管理器模块页提供外观/布局/内容/缓存配置与「清空缓存」

### 托盘、单实例与开机自启

- 托盘常驻：左键打开管理器，右键菜单「打开管理器 / 退出」
- 单实例：命名互斥体 + 命名事件，重复启动只唤起已运行实例
- 开机自启以注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的值 `ClassTools` 为唯一事实来源；配置中不保存自启状态，外部禁用后会显示为关闭

### 检查更新

- 「关于」页点击「检查更新」查询 GitHub 最新 Release，展示版本号、更新说明与附件列表
- 附件优先选择 zip（`*-Setup.exe` 不会用于自动安装）
- 下载到系统「下载」文件夹，显示进度与已下载大小，可随时取消；取消或失败会删除未完成文件
- 支持「直连 / 镜像」切换线路，镜像前缀默认 `https://gh-proxy.com/`，可在关于页修改
- 下载完成后校验 zip 完整性；点击「安装并重启」后程序退出，辅助脚本备份旧文件为 `.old` 并解压覆盖，保留 `config.json`、`data\`、`temp\`、`log\`，随后自动重启，下次启动清理 `.old`
- 安装目录必须可写；不可写时请改用安装程序或手动解压
- 更新过程写入运行日志，辅助脚本日志位于 `%TEMP%\classtools_update.log`

---

## 班级名单数据格式

名单文件放在 `data\class\`，文件名即数据来源名；也可以通过「选择文件…」导入任意位置的 `.csv` / `.json`（会复制到 `data\class\`）。

### CSV

```csv
id,name,组,年级
1,张三,1,高一
2,李四,3,高二
```

- 首行为表头，必须包含 `id` 与 `name`（大小写不敏感），其余列都是分类维度，列名即维度显示名（如「组」「年级」）
- `id` 为唯一整数，`name` 唯一；空单元格表示该维度无值；空行跳过

### JSON

```json
{
  "source": "example-file",
  "data": [
    {
      "id": 1,
      "name": "John",
      "category": [{ "info": "group", "value": "1" }]
    }
  ]
}
```

- `source` 可省略，缺省使用文件名；`id`、`name` 必填
- `category` 可选，元素键名固定为 `info`（维度）与 `value`（值），空条目忽略
- 维度顺序按首次出现顺序确定

非法记录（缺少 id/name、id 或姓名重复、id 不是整数、JSON 结构错误等）会被跳过，其余数据照常加载，界面与日志中会给出提示。

---

## 目录结构

```text
ClassTools.exe
config.json              # 配置（首次运行自动生成，schemaVersion 3）
README.md
LICENSE
data\
  hitokoto\              # 本地一言（*.txt，UTF-8，每行一句）
  article\               # 一文文章池（*.txt，空行分隔文章）
  class\                 # 班级名单数据源（*.csv / *.json）
  blackboard\            # 黑板笔记导出（*.json，首次「导出笔记」时创建）
  fonts\                 # 本地字体（ttf/otf/ttc/otc）
temp\
  countdown\             # 一言已看记录
  article\               # 一文已看记录与星期时段状态
  class_tools\           # 班级抽取记录 state.json
  news\                  # 新闻离线缓存 last.json
  legacy_migration.done  # 旧版数据迁移完成标记（含时间与统计）
log\
  2026-12-20_21-05-33.log        # 每次启动一个运行日志
  crash_2026-12-20_21-07-10.log  # 崩溃报告（仅崩溃时生成）
```

- 首次运行自动创建上述目录，不覆盖已有文件
- 优先使用 exe 所在目录；目录不可写时整体回退到 `%LOCALAPPDATA%\ClassTools\` 下的同名结构（管理器总览页会显示实际根目录）
- 从旧版 Countdown（v2.3.5 及更早）升级：`config.json` 会在启动时自动迁移为 schemaVersion 3，旧配置备份为 `config.v2.backup.json`；旧版散落在程序目录下的 `article\`、`hitokoto\`、`fonts\`、`temp\` 会在首次运行时自动复制到 `data\article\`、`data\hitokoto\`、`data\fonts\` 与 `temp\` 对应位置（`temp\article.txt` → `temp\article\seen.txt`，`temp\hitokoto_local.txt`、`temp\hitokoto_network.txt` → `temp\countdown\`），只复制不移动，原目录保留，失败仅记录日志
- 迁移只执行一次，完成后写入 `temp\legacy_migration.done`（含时间与统计）；如需重新迁移，删除该文件后重启即可

---

## 配置文件

`config.json` 使用 `schemaVersion = 3`，按分组保存：

| 分组 | 内容 |
| --- | --- |
| `log` | 日志开关、级别（error/warn/info/debug）、保留天数 |
| `update` | 镜像开关与镜像前缀 |
| `temp` | 临时数据清理模式（按项数 / 按大小）、大小单位、一文与一言上限、超限处理方式与删除数量 |
| `modules.<id>` | 各模块自己的配置，互不影响：`countdown`、`article`、`news`、`class_tools` |

- 模块配置集中在 `modules.<模块 id>`，切换模块或升级版本不会丢失已配置内容
- 写入采用「临时文件 → 原子替换」，进程中断不会留下半截配置
- `config.json` 不是合法 JSON 时，程序使用默认配置启动并把损坏文件改名为 `config.invalid.json`

---

## 日志与崩溃报告

- 每次启动创建一个 `log\年-月-日_时-分-秒.log`，每行包含时间、级别、模块与消息
- 日志级别与保留天数在总览页配置；启动时清理超过保留天数的历史日志
- 关闭日志后不再创建与写入运行日志文件
- 发生 panic 时，无论日志是否开启都会生成 `log\crash_年-月-日_时-分-秒.log`（含版本、系统、panic 消息与位置、回溯、当前日志路径），弹窗提示报告位置后退出进程

---

## 从源码构建

### 环境

- Rust 1.85+（edition 2024）
- Windows SDK（`build.rs` 使用 `rc.exe` 把图标、版本信息与 DPI 清单嵌入 exe）

### 构建与测试

```powershell
cargo build --release      # 产物：target\release\ClassTools.exe
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

版本号唯一来源是 `Cargo.toml` 的 `[package] version`，`build.rs` 会把它写入 exe 文件属性。

### 打包发布物

```powershell
# 构建 + 生成便携 zip（找到 ISCC 时同时编译安装程序）
powershell -ExecutionPolicy Bypass -File scripts\package.ps1

# 跳过构建，仅重新打包
powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipBuild

# 未安装 Inno Setup 6，只生成 zip
powershell -ExecutionPolicy Bypass -File scripts\package.ps1 -SkipInstaller
```

- 产物：`dist\ClassTools-vX.Y.Z-win64.zip`（zip 根目录直接是 `ClassTools.exe`、`README.md`、`LICENSE`）与 `dist\ClassTools-vX.Y.Z-win64-Setup.exe`
- 安装脚本：`installer\ClassTools.iss`；脚本会通过 `/DMyAppVersion` 把 `Cargo.toml` 的版本同步给安装包
- 未安装 Inno Setup 6 时打包脚本会打印手动编译命令，也可自行执行：

```powershell
& "C:\Program Files (x86)\Inno Setup 6\ISCC.exe" /DMyAppVersion=3.0.1 installer\ClassTools.iss
```

---

## 开发结构

```text
src/main.rs        入口：路径 → 配置 → 日志 → 旧数据迁移 → 崩溃钩子 → 单实例 → 字体 → 网络 → 管理器
src/app.rs         eframe App：管理器窗口、模块启停与调度、托盘
src/core/          统一服务：paths / config / logging / migrate / crash / history / fonts /
                   http / autostart / single_instance / update / theme / window / module
src/modules/       countdown（含一言）、article（内置选择器）、news、class_tools
                   （ball 悬浮球、picker 班级抽取、blackboard 黑板）
src/ui/            管理器窗口、通用控件、schema 驱动设置界面、更新窗口、图标与位置检查（layout_check）
assets/            图标与 DPI 清单
installer/         Inno Setup 安装脚本
scripts/           打包脚本与图标生成脚本
AGENT.md           代码设计规范与协作约定（修改代码前请先阅读）
```

图标全部自绘，需要重新生成时执行（会覆盖 `assets\icon.png`、`assets\icon.ico`、`assets\icon_ball.png`）：

```powershell
powershell -ExecutionPolicy Bypass -File scripts\generate_icon.ps1
```

### 新增一个模块

1. 在 `src/modules/` 下实现 `core::module::Module`：至少提供 `id`、`name`、`description`，按需实现 `has_window`、`start`、`stop`、`tick`、`on_config_changed`、`settings_ui`、`named_fonts`
2. 在 `src/core/config.rs` 的 `default_modules()` 中补上该模块的默认配置 JSON（保证首次运行即有默认值）
3. 在 `src/modules/registry.rs` 的 `create_modules()` 中追加实例（顺序即管理器导航顺序）

模块通过 `ModuleCtx` 访问路径、配置、日志、历史记录、字体与网络；设置页中修改配置后调用 `save_module_config` 写回，管理器会自动生成导航与配置页，无需改动管理器代码。

---

## 常见问题

**双击后没有窗口？**
程序单实例运行，且启动后直接收进托盘、关闭管理器也只是收进托盘；请检查任务栏托盘图标，左键点击即可打开。

**数据为什么写到了 `%LOCALAPPDATA%\ClassTools`？**
exe 所在目录不可写（例如放在 Program Files 且未提权）时，程序会整体回退到该目录；总览页「目录」区域会显示当前实际根目录。

**配置损坏或想恢复默认？**
删除 `config.json` 后重启即可；损坏的旧文件会被自动改名为 `config.invalid.json` 保留。旧版配置迁移的备份是 `config.v2.backup.json`。

**开机自启开关自动变回关闭？**
自启状态以注册表为准。在任务管理器「启动应用」中禁用或删除 ClassTools 后，管理器会如实显示为关闭。

**一文窗口不显示？**
可能是「星期时段」选择器当天不属于任何时段；也可能是文章池为空（可在 `data\article\` 放入 `*.txt`）。

**新闻小窗显示「获取失败，保留当前内容」？**
当前网络请求失败，界面保留上一次成功获取的内容，下次切换间隔到达后会自动重试；也可能是首次运行时处于离线状态。

**检查更新提示安装目录不可写？**
便携版请放到可写目录，或改用安装程序安装到当前用户目录后更新。

---

## 许可

本项目基于 [MIT License](LICENSE) 开源。

作者：Bu Xin · 邮箱：buxin0912@qq.com · 仓库：https://github.com/BUXIN-A/ClassTools
