# Draw 页 UI/UX 对齐报告（issue #7）

本报告记录 Draw 页从「横向工具栏 + 内联选项行」重做为 DFM 布局的过程与验收证据。
权威来源：`dfm/TTEXTBOARD.json`（控件树）、spec 04 §5.2 / 05 §1.3 / 06 §1.4–§1.5 / 07。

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
3. **死按钮显式禁用**：`Tool::Bracket`、`Magnifier`、`LMarker`、`Marker` 的 `implemented()` 为 false，按钮置灰、tooltip 标 `not implemented yet`，不再出现「点了没反应」。
4. **快捷键**：从 DFM `Hint` 表恢复 F1 Select、F2 Select Canvas、F3/Ctrl+F3 文本框、F4 Text、F5 Step、F6/Ctrl+F6 线、F7/Ctrl+F7 铅笔/橡皮、F8/Ctrl+F8 折线/多边形、F9/Ctrl+F9 矩形、F10/Ctrl+F10 椭圆、F11/F12 荧光笔；tooltip 同步显示。
5. **打开即 100% 居中**：不再自动 Fit，图像按 1:1 放在画布中心；`Fit`/`1:1`/`±25%` 与 Ctrl+滚轮仍可用。
6. **画布底色**：`EditorBackgroundColor` 按 COLORREF `0x00BBGGRR` 解出，`EditorChessBoard` 打开时画 8 px 棋盘格；未设置时用 spec 04 §5.2 的 `C8C8C8`。
7. **状态与提示**：页签标题、页内提示（Select 页的说明文字）、右列对象/选区计数、缩放读数都在固定位置，不随窗口高度漂移。
8. **高 DPI**：所有尺寸用 egui point，1.25/1.5 缩放下按 `pixels_per_point` 统一换算；截屏与命中测试均以客户区 point 为准。

## 3. 前后对比

旧实现（`draw_full.png`）：顶部横向工具栏折行，Cancel/OK 在左上，画布无页面板。

![before](img/draw-before.png)

新实现：左轨、画布、右动作列、底部页签。

![after](img/draw-after.png)

## 4. 测试证据

- `cargo test`：**159 passed, 0 failed**（含新增的 2 个页选择用例：22 个工具 + 选中对象切页）。
- `tests/e2e-*.ps1` 串行实机（Windows 真机、FSC_RS_TRACE）：
  - `e2e-draw`：D → 首帧 56.4 ms（阈值 100 ms），PASS
  - `e2e-annot`：矩形回写，DIFF 684，PASS
  - `e2e-option`：笔色改蓝后回写，边框 blue=222 / red=0，PASS
  - `e2e-textopt`：文本 + 蓝色字，DIFF 850 / BLUE 287，PASS
  - `e2e-number`：3 个序号图章，DIFF 3139，PASS
  - `e2e-crop`：选区裁剪 401×302 与源图窗口逐像素一致，PASS
  - `e2e-roundtrip`：D → OK / Cancel 往返，PASS
- `pipeline-check.ps1 -Repo . -Level L1`：不符合 0。

## 5. 已知差距

- 左轨图标是按 DFM PNG 形状画的矢量近似，不是原始位图；小尺寸下个别图标（Bracket、Magnifier）辨识度一般。
- Highlighter / Line Highlighter / Bracket / Magnifier 仍未实现绘制逻辑，按上面的方式禁用；对应页面只有标题与提示。
- 右列目前是静态信息区，没有 DFM 之外的缩略图或历史记录。
- 调色板仍是 popup；首帧有一次性 sizing pass，视觉上会从大框跳到最终位置（测试已改为读取稳定帧的 trace）。

## 6. 对 issue #7 描述的更正

issue #7 里「mat 黑屏」的观察不成立：实测 `EditorBackgroundColor` 读出 `C8C8C8`，画布底色绘制正常。截图中的大面积黑色来自捕获到的桌面区域本身为黑色（`option-before.png` 可直接看到），不是 mat 颜色错误。真正的问题是旧布局的工具栏折行遮挡，与 mat 无关。
