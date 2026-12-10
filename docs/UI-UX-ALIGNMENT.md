# fsc-rs UI/UX 对齐报告（issue #7）

本报告记录 Draw 页从「横向工具栏 + 内联选项行」重做为 DFM 布局的过程，以及预览窗口 chrome、截图选择层的对齐证据。
权威来源：`dfm/TTEXTBOARD.json`（Draw 控件树）、`dfm/TIMGFRAME.json`（预览外壳）、`dfm/TCAPTURERECTANGLE.json`（选区层）、spec 04 §5.2 / 05 §1.3 / 06 §1.4–§1.5 / 07。

## 1. 布局对照

| 元素 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 窗口 | `TTextBoard` 1182×572，Caption `Draw`，Font Tahoma | inner 1182×572，min 900×560，标题 `Draw` |
| 左工具轨 | `ToolbarPanel` 60×569，2 列 × 17 行 | 60 px 固定轨，2 列 × 17 行，分组分隔线 |
| 画布 | `ImageEnV` (61,0) 916×479 | 动态矩形：左 60、右 205、上 0、下 80；1182×572 时为 916×492 |
| 底部页 | `PagesPanel` (61,482) 1119×80，单页签 | 底部 80 px，单页签 + 24 px 内容条 |
| OK / Cancel | (997,38) 73×30 / (997,73) 73×25 | 右列 88×28 / 88×24，行距与 DFM 同序 |
| 右列 | 动作列 + 状态摘要 | OK/Cancel、Image/Objects/Selection、Zoom 读数与 −/+/1:1 |

画布与页面板之间按整高切分（492 + 80 = 572），未保留 DFM 的 3 px 间隔与底部 10 px 余量；在 1182×572 下画布比 DFM 高 13 px，这是有意的可读性取舍，其余锚点一致。

## 2. 交互与视觉修正

1. **不再遮挡**：旧实现 17 个工具在 1268×922 下折成 4 行、超出 120 px 顶栏，第 4 行被选项面板压住；新实现用绝对矩形分区，工具轨、画布、页面板、动作列互不重叠。
2. **选项按工具/对象分页**：`current_page()` 先看单选对象（spec 06 §1.5），否则看当前工具（§1.4）。矩形/椭圆按填充态切 `Rectangle`/`Filled Rectangle`、`Oval`/`Filled Oval`，文本按矩形/椭圆框切页。
3. **工具全部可用**：`Tool::Bracket`、`Magnifier`、`LMarker`、`Marker` 的 `implemented()` 为 true；Bracket 画八种臂布局，Magnifier 按 2–4x 采样镜头，Marker 画半透明块（Rect/Round/Oval + Border/Indent/Pixel），LMarker 画 1–60 px 半透明线（Flat/Round）。不再有占位按钮。
4. **快捷键**：从 DFM `Hint` 表恢复 F1 Select、F2 Select Canvas、F3/Ctrl+F3 文本框、F4 Text、F5 Step、F6/Ctrl+F6 线、F7/Ctrl+F7 铅笔/橡皮、F8/Ctrl+F8 折线/多边形、F9/Ctrl+F9 矩形、F10/Ctrl+F10 椭圆、F11/F12 荧光笔；tooltip 同步显示。
5. **打开即 100% 居中**：不再自动 Fit，图像按 1:1 放在画布中心；`Fit`/`1:1`/`±25%` 与 Ctrl+滚轮仍可用。
6. **画布底色**：`EditorBackgroundColor` 按 COLORREF `0x00BBGGRR` 解出，`EditorChessBoard` 打开时画 8 px 棋盘格；未设置时用 spec 04 §5.2 的 `C8C8C8`。
7. **状态与提示**：页签标题、页内提示（Select 页的说明文字）、右列对象/选区计数、缩放读数都在固定位置，不随窗口高度漂移。
8. **高 DPI**：所有尺寸用 egui point，1.25/1.5 缩放下按 `pixels_per_point` 统一换算；截屏与命中测试均以客户区 point 为准。
9. **插入表情 / 鼠标指针**：右列 `Insert` 区两个按钮打开选择器；Emoji 40 个系统字形、Cursor 19 种 DFM 菜单光标，插入到图像中心并进入对象页。
10. **颜色面板**：19 色 swatch + RGB 内联编辑 + Hex + 系统取色器；任一颜色字段共用同一个 fly-out。
11. **阴影设置**：`…` 按钮打开 `Shadow Options`（偏移 X/Y、Blur、Opacity、Color、Reset），通用图形对象也开始绘制阴影。
12. **预览窗口 chrome**：`TIMGFRAME.MainDock` 三行命令带（File / View / 图像信息）+ `PageControl1` 的 `Screenshot` 标签条 + 底部状态条；8 个按钮与快捷键走同一动作函数，不是画上去的死控件。
13. **选项条不溢出**：页面内容按 `with_main_wrap` 在 80 px 页内换行；文本页补 `Opacity`（写 `Style.transparency`，实机 alpha 生效）；椭圆文本框与纯文本不再显示 Background/Round（spec 07 §2.5/§2.6），形态差异在 UI 上可见。

### 2.1 预览窗口与选区层

| 表面 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 预览外壳 | `TIMGFRAME` 994×450，`MainDock` 三条 dock、`StatusBar`、`MPanel` | `preview.rs` 顶部 98 px 三行命令带（File / View / image info）+ 22 px 标签条 + 20 px 状态条；图像区按剩余高度 Fit/居中 |
| 预览动作 | Open/Save/Draw/Zoom/Fit/Close | Save 打开 Win32 另存为对话框（`FSC_RS_OUT` 保留为测试钩子）；右键菜单 Save…/Draw…/Close（`TIMGFRAME.PopupMenu`）；Draw、−、+、Fit、1:1、Width、Close 与 Ctrl+S、D、F、W、Esc 共用动作 |
| 选区层 | `TCAPTURERECTANGLE`：XOR 黄十字、橡皮筋、`W x H` 标签、双角 tips | `capture/overlay.rs` 的 `draw_crosshair`、`draw_band_rect`、`draw_size_label`、`draw_tips`；十字线宽 1/3、颜色 `0x00FFFF` 与 DFM 一致 |
| 尺寸标签 | 选区外 `W x H`、淡黄底 | `draw_size_label` 在选区右下/左上避让，字号随 DPI |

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

- `cargo test`：**165 passed, 0 failed**（新增 6 个用例：Marker 半透明块、LMarker 线、Bracket/Magnifier 创建、Emoji/Cursor 插入中心、预览工具带命中、阴影模糊边缘）。
- `tests/e2e-*.ps1` 串行实机（Windows 真机、FSC_RS_TRACE）：
  - `e2e-draw`：D → 首帧 28.0 ms（阈值 100 ms），PASS
  - `e2e-annot`：矩形回写，DIFF 684，PASS
  - `e2e-option`：笔色改蓝后回写，边框 blue=222 / red=0，PASS
  - `e2e-textopt`：文本 + 蓝色字，DIFF 850 / BLUE 283，PASS
  - `e2e-number`：3 个序号图章，DIFF 4017，PASS
  - `e2e-crop`：选区裁剪 401×302 @ (247,149) 与源图窗口逐像素一致，PASS
  - `e2e-roundtrip`：D → OK / Cancel 往返，D#1=100 ms / D#2=61 ms，PASS
- `pipeline-check.ps1 -Repo . -Level L1`：不符合 0。

## 5. SPEC [U] 项的实现口径

- 左轨图标按 DFM PNG 形状矢量绘制，Bracket、Magnifier 在小尺寸下加 tooltip 与 page 标题，点击行为与 DFM 菜单一致。
- Emoji / Cursor 走 RGBA 位图管线：Emoji 从系统彩色字形生成 40 个可放置位图，Cursor 从 DFM 的 19 个菜单标签生成 19 个剪影位图；DFM 资源包里的 61/19 张原始位图不在本仓库，条目语义与菜单顺序保持一致。
- 阴影支持 `Blur 0–40`：按半径分层衰减绘制，`Opacity` 乘进每层 alpha；`Shadow Options` 的偏移、颜色、Reset 全部写回 style 并可撤销。
- 调色板是 19 色 swatch + RGB/Hex 内联编辑 + 系统取色器；popup 的 egui sizing pass 只影响首帧，测试与截图读稳定帧。
- 预览窗口按 `TIMGFRAME` 的 `MainDock`（三行）/`PageControl1`（`Screenshot` 标签）/`StatusBar` 结构绘制；按钮命中与快捷键共用动作函数；Save 走 `GetSaveFileNameW`，`FSC_RS_OUT` 只作为 e2e 的无对话框钩子。
- 截图选择层的 XOR 十字线、橡皮筋、`W x H` 尺寸标签、双角 tips 均在 `capture/overlay.rs`；DFM 的 tips 文案随语言资源变化，英文串按 DFM 默认。

## 6. 对 issue #7 描述的更正

issue #7 里「mat 黑屏」的观察不成立：实测 `EditorBackgroundColor` 读出 `C8C8C8`，画布底色绘制正常。截图中的大面积黑色来自捕获到的桌面区域本身为黑色（`option-before.png` 可直接看到），不是 mat 颜色错误。真正的问题是旧布局的工具栏折行遮挡，与 mat 无关。
