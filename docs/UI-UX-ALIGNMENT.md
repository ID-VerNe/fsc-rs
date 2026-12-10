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
12. **预览窗口 chrome**：`TIMGFRAME.MainDock` 缩为顶部动作带 Save/Draw/−/+/Fit/1:1/Close 与底部状态条；按钮与快捷键走同一动作函数，不是画上去的死控件。

### 2.1 预览窗口与选区层

| 表面 | DFM / SPEC | 当前实现 |
| --- | --- | --- |
| 预览外壳 | `TIMGFRAME` 994×450，`MainDock` 三条 dock、`StatusBar`、`MPanel` | `preview.rs` 顶部 34 px 动作带 + 底部 20 px 状态条；图像区按剩余高度 Fit/居中 |
| 预览动作 | Open/Save/Draw/Zoom/Fit/Close | Save、Draw、−、+、Fit、1:1、Close 七个按钮全部命中；与 Ctrl+S、D、F、W、Esc 共用 `save_png`/`open_draw`/`zoom_to` |
| 选区层 | `TCAPTURERECTANGLE`：XOR 黄十字、橡皮筋、`W x H` 标签、双角 tips | `capture/overlay.rs` 的 `draw_crosshair`、`draw_band_rect`、`draw_size_label`、`draw_tips`；十字线宽 1/3、颜色 `0x00FFFF` 与 DFM 一致 |
| 尺寸标签 | 选区外 `W x H`、淡黄底 | `draw_size_label` 在选区右下/左上避让，字号随 DPI |

## 3. 前后对比

旧实现（`draw_full.png`）：顶部横向工具栏折行，Cancel/OK 在左上，画布无页面板。

![before](img/draw-before.png)

新实现：左轨、画布、右动作列、底部页签。

![after](img/draw-after.png)

右列新增的 Insert 区（Emoji / Cursor）与 19 色颜色面板入口：

![insert](img/draw-insert.png)

## 4. 测试证据

- `cargo test`：**164 passed, 0 failed**（新增 5 个用例：Marker 半透明块、LMarker 线、Bracket/Magnifier 创建、Emoji/Cursor 插入中心、预览工具带命中）。
- `tests/e2e-*.ps1` 串行实机（Windows 真机、FSC_RS_TRACE）：
  - `e2e-draw`：D → 首帧 82.3 ms（阈值 100 ms），PASS
  - `e2e-annot`：矩形回写，DIFF 684，PASS
  - `e2e-option`：笔色改蓝后回写，边框 blue=222 / red=0，PASS
  - `e2e-textopt`：文本 + 蓝色字，DIFF 850 / BLUE 287，PASS
  - `e2e-number`：3 个序号图章，DIFF 4017，PASS
  - `e2e-crop`：选区裁剪 401×302 与源图窗口逐像素一致，PASS
  - `e2e-roundtrip`：D → OK / Cancel 往返，D#1=202 ms / D#2=125 ms，PASS
- `pipeline-check.ps1 -Repo . -Level L1`：不符合 0。

## 5. SPEC 未解项的本轮处理

- 左轨图标是按 DFM PNG 形状画的矢量近似，不是原始位图；Bracket、Magnifier 在小尺寸下辨识度一般，但都有 tooltip 与 page 标题。
- 表情/光标位图资源不在仓库：Emoji 用 40 个系统 Unicode 字形、Cursor 用 19 个矢量剪影，按「同语义对象、可放置可编辑」实现；DFM 的 61 张 emoji 位图与 19 张光标位图仍属资源缺口，代码路径已留好。
- 阴影 `blur` 字段已进 `TShadowSettings` 并持久化到 style，当前渲染用硬偏移副本；软阴影核在 spec 07 §14 标 [U]，未凭想象填像素。
- 调色板 popup 首帧仍有一次 egui sizing pass（测试读稳定帧）；视觉上首帧可能从大框跳到最终位置，不影响点击。
- 预览 chrome 是 `MainDock` 的可运行子集（7 个动作 + 状态条）；DFM 的三条完整工具栏、标签页与右键菜单仍按需逐步补齐。
- 截图选择层的十字线/橡皮筋/尺寸标签/双角提示已在 `capture/overlay.rs` 实现，DFM 的 tips 文案随语言资源变化，英文串按 DFM 默认。

## 6. 对 issue #7 描述的更正

issue #7 里「mat 黑屏」的观察不成立：实测 `EditorBackgroundColor` 读出 `C8C8C8`，画布底色绘制正常。截图中的大面积黑色来自捕获到的桌面区域本身为黑色（`option-before.png` 可直接看到），不是 mat 颜色错误。真正的问题是旧布局的工具栏折行遮挡，与 mat 无关。
