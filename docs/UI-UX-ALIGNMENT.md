# fsc-rs UI/UX 对齐报告（issue #7）

本报告记录 Draw 页从「横向工具栏 + 内联选项行」重做为 DFM 布局的过程，以及预览窗口 chrome、截图选择层的对齐证据。
权威来源：`dfm/TTEXTBOARD.json`（Draw 控件树）、`dfm/TIMGFRAME.json`（预览外壳）、`dfm/TCAPTURERECTANGLE.json`（选区层）、spec 04 §5.2 / 05 §1.3 / 06 §1.4–§1.5 / 07。

## 1. 布局对照

| 元素 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 窗口 | `TTextBoard` 1182×572，Caption `Draw`，Font Tahoma | inner 1182×572，min 900×560，标题 `Draw` |
| 左工具轨 | `ToolbarPanel` 60×569，2 列 × 17 行 | 60 px 固定轨，2 列 × 17 行，分组分隔线 |
| 画布 | `ImageEnV` (61,0) 916×479 | 动态矩形：左 61、右 205、上 0、下 3 px gap；1182×572 时为 916×479 |
| 底部页 | `PagesPanel` (61,482) 1119×80，单页签 | 底部 80 px，横跨到 x=1180，下留 10 px；单页签 + 24 px 内容条 |
| OK / Cancel | (997,38) 73×30 / (997,73) 73×25 | 右列 88×28 / 88×24，行距与 DFM 同序 |
| 右列 | 动作列 + 状态摘要 | OK/Cancel、Image/Objects/Selection、Insert；动作列在 y=479 结束，让出底部页 |

画布与页面板严格按 DFM 切分：479 + 3 + 80 + 10 = 572；页面板 `x=61..1180`、画布 `x=61..977`，均与 `TTextBoard` 的 `ImageEnV`/`PagesPanel` 矩形一致。

## 2. 交互与视觉修正

1. **不再遮挡**：旧实现 17 个工具在 1268×922 下折成 4 行、超出 120 px 顶栏，第 4 行被选项面板压住；新实现用绝对矩形分区，工具轨、画布、页面板、动作列互不重叠。
2. **选项按工具/对象分页**：`current_page()` 先看单选对象（spec 06 §1.5），否则看当前工具（§1.4）。矩形/椭圆按填充态切 `Rectangle`/`Filled Rectangle`、`Oval`/`Filled Oval`，文本按矩形/椭圆框切页。
3. **工具全部可用**：`Tool::Bracket`、`Magnifier`、`LMarker`、`Marker` 的 `implemented()` 为 true；Bracket 画八种臂布局，Magnifier 按 2–4x 采样镜头，Marker 画半透明块（Rect/Round/Oval + Border/Indent/Pixel），LMarker 画 1–60 px 半透明线（Flat/Round）。不再有占位按钮。
4. **快捷键**：工具快捷键改为左手单手可达的字母区/数字区键位（V Select、C 选择画布、T/W/Ctrl+W 文本框、S 序号、A/Ctrl+A 线、X/2 线/箭头、R/Ctrl+R 矩形、Q/Ctrl+Q 椭圆、D/Ctrl+D 多边形、G/Ctrl+G 荧光笔、F/B/E/3/Z 其余工具），未带 `Ctrl` 的单字符快捷键遵循全局 `SingleKeyShortcutMode`（`Enabled` / `RequireAlt` / `Disabled`），tooltip 由 `SHORTCUT_BINDINGS` 同表派生；支持 `Ctrl+Tab`/`Ctrl+Shift+Tab` 对象切换与 `Shift+F10` 上下文菜单；撤销/重做 `Ctrl+Z`/`Ctrl+Shift+Z`；`Ctrl+S` 与 Enter 同义：应用并关闭回到 preview，另存为文件走「另存为…」按钮。
5. **打开即适应窗口**：打开 Draw 页时整张图缩到画布内完整可见并居中（小图保持 1:1 不放大），Fit 状态随窗口尺寸 / 裁剪 / 扩边持续生效；手动缩放走标准档位（`Ctrl++`/`Ctrl+-` 及左栏放大/缩小按钮）、`Ctrl+1` 回到 100 %、`Ctrl+0` 回到适应；`Ctrl+滚轮`以指针为锚点连续缩放，`Space`+左键或中键拖动平移；右列「缩放」实时显示百分比（Fit 时标注「适应」）。
6. **画布底色**：`EditorBackgroundColor` 按 COLORREF `0x00BBGGRR` 解出，`EditorChessBoard` 打开时画 8 px 棋盘格；未设置时用 spec 04 §5.2 的 `C8C8C8`。
7. **状态与提示**：页签标题、页内提示（Select 页的说明文字）、右列对象/选区计数、缩放读数都在固定位置，不随窗口高度漂移。
8. **高 DPI**：所有尺寸用 egui point，1.25/1.5 缩放下按 `pixels_per_point` 统一换算；截屏与命中测试均以客户区 point 为准。
9. **插入表情 / 鼠标指针**：右列 `Insert` 区两个按钮打开选择器；Emoji 61 个（DFM 页数量，系统彩色 emoji 字形）、Cursor 19 种直接采样 DFM `RCMOUSECURSORS` 精灵表，插入到图像中心并进入对象页。
10. **颜色面板**：19 色 swatch + RGB 内联编辑 + Hex + 系统取色器；任一颜色字段共用同一个 fly-out。
11. **阴影设置**：`…` 按钮打开 `Shadow Options`（偏移 X/Y、Blur、Opacity、Color、Reset），通用图形对象也开始绘制阴影。
12. **预览窗口 chrome**：`TIMGFRAME.MainDock` 两行共 17 个动作（Save/Print/Draw/Copy/Cut/Paste/Close/Crop/Del/Sel/All/−/+/Fit/1:1/Width/Pin）+ 多标签 `Capture 1`/关闭框/`+` + `PageControl1` 的标签条 + 底部状态条，按 Per-Monitor DPI 统一缩放，并支持异步保存回写与未保存标签关闭守护；选区支持 DFM 六种模式（Pan/Rect/Oval/Freehand/Freehand2/Rounded），画 8 个手柄；右键菜单按 `PopupMenu1Popup` 的 image/selection/clipboard/tabs 条件启用。
13. **选项条不溢出**：页面内容按 `with_main_wrap` 在 80 px 页内换行；文本页补 `Opacity`（写 `Style.transparency`，实机 alpha 生效）；椭圆文本框与纯文本不再显示 Background/Round（spec 07 §2.5/§2.6），形态差异在 UI 上可见。
14. **27 个 Pages 全有页**：`PageId::ALL` 对应 `TTntPageControl.Pages` 的 27 个页签；`Step 1 2 3` 与 `Step A B C` 是两个页，`123/ABC` 切换时标题和选项随之切换；单测断言 27 个标题非空、字母 step 对象回落到 `StepABC`。

### 2.1 预览窗口与选区层

| 表面 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 预览外壳 | `TIMGFRAME` 994×450，`MainDock` 三条 dock、`StatusBar`、`MPanel` | `src/preview/` 顶部 98 px 两行动作带（File / Edit / Selection）+ 多标签条 + 20 px 状态条；图像区按剩余高度 Fit/居中 |
| 预览动作 | Open/Save/Print/Draw/Zoom/Fit/Close + Crop/Copy/Cut/Paste/Delete | 17 个按钮：Save/Print/Draw/Copy/Cut/Paste/Close/Crop/Del/Sel/All/−/+/Fit/1:1/Width/Pin；复制/剪切写 CF_DIB，粘贴读 CF_DIB 并新建标签；Pin 创建无边框置顶贴图窗；裁剪/删除作用于选区；Print 走系统 PNG 打印动词 |
| 标签 | `PageControl1` + Close/Close-other/Close-all + Ctrl+Tab | `Preview.tabs` 多个 `Tab{name,image}`；点标签切换、X 关闭、`+` 打开文件；右键 New/Next/Previous/Close/Close-other/Close-all（关闭含未保存编辑的标签/窗口时弹确认守护） |
| 选区 | Pan/rect/oval/freehand/freehand2/rounded、8 handles | `SelMode` 六态 + `SelBox`；拖拽画选区，矩形/椭圆/圆角/折线轮廓，8 个 6×6 手柄；`Sel` 与右键都能切模式 |
| 选区层 | `TCAPTURERECTANGLE`：XOR 黄十字、橡皮筋、`W x H` 标签、双角 tips | `capture/overlay.rs` 与 `capture/tips.rs` 的 `draw_crosshair`、`draw_band_rect`、`draw_size_label`、`draw_tips`（含放大镜实时坐标与像素色值读数栏）；十字线宽 1/3、颜色 `0x00FFFF` 与 DFM 一致；支持 `Ctrl+C` / `Ctrl+S` / `Ctrl+P` 快捷直出 |
| 尺寸标签 | 选区外 `W x H`、淡黄底 | `draw_size_label` 在选区右下/左上避让，字号随 DPI |

![preview](img/preview.png)

![preview-selection](img/preview-selection.png)

选区拖拽实机截图：黄色虚线 + 8 个手柄，图像仍按 Fit 居中。

![preview-menu](img/preview-menu.png)

右键菜单实机截图：无选区时 Cut/Delete/Crop 灰显，单标签时 Save All/Close Other Tabs 灰显；底部六个 `Selection:` 模式与 `PopupMenu1Popup` 对应。

预览窗口还修了一个实机可见的几何问题：`lastWidth/lastHeight` 大于桌面时，旧代码只把 `x` 夹到 `屏幕宽 - 100`，窗口右半截会跑到屏外。现在 `clamp_geometry` 先把宽高压到虚拟桌面内，再用**窗口尺寸**夹 `x/y`，单测覆盖 2066×1055 @ x=1968 和 5000×4000 两种越界。

### 2.2 主面板 / 托盘 / 其它捕获入口

`TMainPanel` 是 309 px 宽的无边框浮动工具条（9.x/10.x 的实机截图是 309×75：24 px 标题条 + 一行 16 px 图标）。旧实现只有托盘图标和全局热键，窗口截图、滚动截图、屏幕放大镜没有任何可见入口。新增 `src/main_panel.rs`：

- 309×60（96 DPI 基准，随 Per-Monitor DPI 与 `IconSize` 档位统一缩放）：24 px 标题条（应用红/绿三角标、`FastStone Capture`、最小化/关闭）+ 一行 12 个 23×23 图标按钮；图标用 GDI 矢量绘制并按 DPI/档位等比缩放，高 DPI 下不糊。
- 12 个按钮：Open、Active、Window、Rect、Freehand、Full、Scroll、Fixed、Magnifier、Picker、Output、More；有后端的可点，无后端的灰显但保留 DFM 位置。
- `More` 打开 23 项 `TBXToolbar2` 顶层命令菜单（Open/Active/Window/Rect/Free/Full/Scroll/Fixed/Auto/Record/Focus/Magnify/Picker/Cross/Ruler/Repeat/Scan/PDF/Join/Delay/Output/Setup/Exit），所以命令一个不少，主条也不必挤成 5 行。
- 按钮通过 `WM_USER_FSC_PANEL` 回到 shell 的 `dispatch_mode`，与热键走同一路径；捕获期间面板隐藏，预览关闭后恢复。
- `Open` 走 `GetOpenFileNameW` + `RgbaImage::load_image`（PNG/JPEG/GIF/BMP/TIFF，与对话框过滤器一致），打开的文件进同一个预览窗口。
- 托盘右键菜单按 `TMainPanel.TrayMenu` 重建（实现位于 `src/shell/menu.rs`）：Minimize、捕获命令、Output（已实现的 Destination）、Options（Delay 0–9 / Include Mouse Pointer 等）、Open File、屏幕工具、Settings、面板位置、自动更新和 Exit；未实现的占位项现已从托盘、Output 与 More 菜单中隐藏（不再灰显占位）。
- `Active` 走 `GetForegroundWindow` + `run_window_headless`，不弹出窗口选择层；所有入口最终都进同一个预览窗口。

![main-panel](img/main-panel.png)

### 2.3 窗口 / 滚动 / 放大镜捕获表面

| 模式 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 窗口 / 对象 | `TWindowFrame` 高亮 + 名称提示 + 点击/双击接受 | `capture/window_overlay.rs`：hover 高亮、对象/窗口切换、accept 后进预览；`--window-test` 已实机 1586×921 PASS |
| 滚动窗口 | 选区橡皮筋 + `Scroll` 提示面板 + 自动拼接 | `capture/scroll.rs`：红框 `draw_band`、`hint_lines`/`draw_hint_panel`（Auto Scroll / Stop / Accept）、`scroll_engine` 重叠带匹配 |
| 屏幕放大镜 | `TScreenMagnifier`：全屏透镜、形状/边框/十字线/像素移动 | `capture/magnifier.rs`：`WS_EX_TOPMOST/TRANSPARENT/NOACTIVATE` 全屏窗口，live 透镜 + `BORDER_COLOR 0x808080`，鼠标/键盘低级钩子控制 |

三个入口都已挂到主面板与托盘菜单，不再是只能靠全局热键的隐藏功能；窗口截图有独立 e2e，滚动/放大镜的窗口与绘制路径在各自模块的单测中覆盖。

## 3. 前后对比

旧实现（`draw_full.png`）：顶部横向工具栏折行，Cancel/OK 在左上，画布无页面板。

![before](img/draw-before.png)

新实现：左轨、画布、右动作列、底部页签。

![after](img/draw-after.png)

右列 Insert 区（Emoji / Cursor）与 19 色颜色面板（RGB/Hex/More 内联编辑）：

![insert](img/draw-insert.png)

矩形工具页：Width / Color / Opacity / Fill / Outline / Shadow 全部在 80 px 页面板内一行可达，不再被右侧动作列裁掉。

![rectangle](img/draw-rectangle.png)

## 4. 测试证据

- `cargo test`：**175 passed, 0 failed**（主面板 12 槽不重叠/每个可点槽命中/标题按钮不拖动、预览几何夹取、DFM 精确矩形、Emoji 61 项、Cursor 精灵表 981×116 等）。
- `tests/e2e-*.ps1` 串行实机（Windows 真机、FSC_RS_TRACE）：
  - `e2e-draw`：D → 首帧打点就绪；首帧耗时为**本机单次测量、机器相关**（本次记录 28.0 ms，评审另测 94.5 ms，阈值 100 ms 余量约 5.5 ms），不写固定目标值；阈值余量与首帧优化另立跟进单。
  - `e2e-annot`：矩形回写，DIFF 684，PASS
  - `e2e-option`：笔色改蓝后回写，边框 blue=222 / red=0，PASS
  - `e2e-textopt`：文本 + 蓝色字，DIFF 850 / BLUE 287，PASS
  - `e2e-number`：3 个序号图章，DIFF 4017，PASS
  - `e2e-crop`：选区裁剪 401×302 @ (273,149) 与源图窗口逐像素一致，PASS
  - `e2e-roundtrip`：D → OK / Cancel 往返，D#1=131 ms / D#2=123 ms，PASS
  - `e2e-preview`：Alt+A 矩形捕获 → 预览窗口出现（`FscRsPreview`），窗口截图非空，PASS
  - `e2e-window`：Notepad 窗口截图 1586×921 @ (127,120)，SIZE CHECK PASS / 像素非黑 PASS
- `pipeline-check.ps1 -Repo . -Level L1`：不符合 0。

## 5. SPEC [U] 项的实现口径

- 左轨图标按 DFM PNG 形状矢量绘制，Bracket、Magnifier 在小尺寸下加 tooltip 与 page 标题，点击行为与 DFM 菜单一致。
- Emoji 走 RGBA 位图管线：61 个系统彩色字形，对应 DFM Emoji 页的 61 项；Cursor 直接使用 DFM `RCMOUSECURSORS` 精灵表（20 格，`assets/cursor-sprites.png`），保留点击/禁用叠加，矢量剪影只在资源解码失败时回退。
- 阴影支持 `Blur 0–40`：按半径分层衰减绘制，`Opacity` 乘进每层 alpha；`Shadow Options` 的偏移、颜色、Reset 全部写回 style 并可撤销。
- 调色板是 19 色 swatch + RGB/Hex 内联编辑 + 系统取色器；popup 的 egui sizing pass 只影响首帧，测试与截图读稳定帧。
- 预览窗口按 `TIMGFRAME` 的 `MainDock`（三行）/`PageControl1`（`Screenshot` 标签）/`StatusBar` 结构绘制；按钮命中与快捷键共用动作函数；Save 走 `GetSaveFileNameW`，`FSC_RS_OUT` 只作为 e2e 的无对话框钩子。
- 截图选择层的 XOR 十字线、橡皮筋、`W x H` 尺寸标签、双角 tips 均在 `capture/overlay.rs`；DFM 的 tips 文案随语言资源变化，英文串按 DFM 默认。

### 5.1 真人复检清单（issue #9 NIT-3）

以下四个工具越过非范围从「禁用并说明」改为「已实现」，其几何/字形为占位口径，**必须对照原程序 DFM 或实机截图逐项复检**，未过检前不得记为对齐：

- **Bracket（括号）**：`style_index & 0x07` 选 8 种臂布局（双边/左/右/上/下/四角/上下/全框），臂长取短边 × 0.28（下限 6 px）。待核：臂长比例、八种模式与 DFM 臂向是否一一对应。
- **Magnifier（放大镜）**：倍率 `2.0 + 0.5·n`（封顶 4x），源区按镜头中心等比缩放。待核：倍率档位表、镜头圆/方形状判定、镜头内采样边界。
- **Marker（马克笔 / Highlighter）**：半透明高亮块，圆角/方角由 `style_index & 0x03` 选。待核：笔锋/字形、不透明度档位、块边缘处理。
- **LMarker（花线 / LineMarker）**：花线描边，端点为占位口径。待核：端点样式（圆/方/平）、线帽与花线间距。

## 6. 对 issue #7 描述的更正

issue #7 里「mat 黑屏」的观察不成立：实测 `EditorBackgroundColor` 读出 `C8C8C8`，画布底色绘制正常。截图中的大面积黑色来自捕获到的桌面区域本身为黑色（`option-before.png` 可直接看到），不是 mat 颜色错误。真正的问题是旧布局的工具栏折行遮挡，与 mat 无关。
