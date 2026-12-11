# 任务：用 Rust 重写 FastStone Capture 9.7 的四个功能

> 本文档是任务说明的权威版本，含当前进度。每次完成一个步骤后更新「进度」一节。

## 1. 目标与范围

只还原四个功能，**功能不能丢**：

1. 截图（矩形区域）— 默认快捷键 Alt+A
2. 长截图（滚动窗口）— 默认快捷键见 §6
3. 窗口截图（窗口/对象）— 默认快捷键见 §6
4. 编辑页（Draw）— 在预览窗口里按 `D` 启动

重写的动机是**性能**：原程序启动正常（360–540 ms），慢的是这三条路径——热键到选框出现 770–880 ms（含约 300 ms 硬编码 `Sleep`）、鼠标松开到预览窗 620–720 ms、按 `D` 到编辑页 2.6–3.2 s（其中 1.8–2.0 s 是主线程在 win32k 里重建 53 个窗口 / 15 个类）。重写的验收目标是：选框出现 < 100 ms，`D` 打开编辑页远低于 100 ms（编辑页窗口树只建一次并复用，不要模仿原程序每次关闭就销毁子窗口的行为）。

## 2. 硬约束

- `C:\Users\VerNe\Desktop\FSCapture`（原程序和它的 `fsc.db`）**只读**，只允许读取，不要写入。
- **不要启动 `FSCapture.exe`**。行为对照只依据逆向规格；需要真人验证的地方，列清单让用户去验。
- 这是个人学习项目。**逆向规格（`fsc-reverse/`）和 `fsc.db` 不要外传**；`fsc-rs` 源码可以推到 **private** GitHub repo（2026-12-10 用户确认：private 即可，不公开）。
- `fsc-rs` git 仓库：本地 master + 远端 `origin`（https://github.com/ID-VerNe/fsc-rs，private）。每完成一个小步骤 commit 一次，做好 commit 节点方便回滚。

## 3. 已锁定的技术决策（用户确认过，不要重新讨论）

- **UI 栈**：混合——原生 Win32（`windows-sys`）做热键、叠层、屏幕抓取；**egui/eframe** 做编辑页。
- **预览窗口范围**：最小宿主 + 常用操作，并且要还原出标注（框选、打字等常用标注操作）。
- **另存为格式**：只支持 PNG。
- 依赖已在 `Cargo.toml` 就位并验证可编译（`windows-sys 0.101`、`image 0.25` 仅 png、`eframe 0.38` glow、`egui 0.38`、`ab_glyph 0.2`、`winit 0.30`；`[profile.dev] opt-level = 1`）。
- **热键映射按 `fsc.db` 实际映射**（2026-12-10 用户确认，见 §6）。

## 4. 逆向产物地图（全部已落盘）

规格（每份都带「必须保留的行为」清单，用它当验收标准）：

| 文件 | 内容 | 行数 |
|---|---|---|
| `fsc-reverse/spec/01-region-capture.md` | 矩形区域截图：`TCaptureRectangle`(VMT `0x6b3830`) + `TScreenMagnifier`(`0x70e15c`) | 717 |
| `fsc-reverse/spec/02-scrolling-capture.md` | 滚动截图：`TCaptureWeb`(VMT `0x6c3604`)，主循环 `0x6d8648` | 1000 |
| `fsc-reverse/spec/03-window-capture.md` | 窗口/对象截图：`TCaptureWindows` | 534 |
| `fsc-reverse/spec/04-app-shell-and-preview.md` | `TMainPanel`(`0x760e80`) 热键注册与分发、抓取→预览管线、`TMainWin`(`0x89e5c4`)+`TImgFrame`(`0x834694`)、`D` 交接 | 633 |
| `fsc-reverse/spec/05-draw-core.md` | 编辑页核心：`TTextBoard`(VMT `0x78cb0c`) 生命周期、矢量对象模型、撤销/重做、文本编辑、缩放、输出 | 796 |
| `fsc-reverse/spec/06-draw-shape-tools.md` | 线条/形状工具 + 每工具选项系统 + 阴影系统 | 1078 |
| `fsc-reverse/spec/07-draw-annotation-tools.md` | 文本框、步骤编号、表情、放大镜、橡皮、填充、模糊、聚光灯、选区操作、插入图片/鼠标指针、扩展画布、颜色/字体面板 | 1118 |

支撑材料（`C:\Users\VerNe\Desktop\fsc-reverse\`）：

- `symbols\<Class>.md` + `symbols\_index.json` — 713 个 Delphi 类的 VMT、696 个 published 方法名→地址、published 字段偏移
- `decompiled\functions\<0xaddr>.c` — 12496 个 Ghidra 反编译文件（76 MB），已全部标注 `// delphi: Class.Method`
- `dfm\` — 52 个窗体的 DFM 文本/JSON
- `vmt.json`、`classes.json`
- `ghidra-proj\fscproj.gpr` — 已分析好的 Ghidra 工程，可 `analyzeHeadless ... -process -noanalysis` 复用

读规格时的引用约定：地址是 VA（image base `0x400000`）；函数体在 `decompiled/functions/<0xaddr>.c`；`param_1` 恒为 `Self`（Delphi `register` 约定：前三个参数走 EAX/EDX/ECX）。

各份规格的置信度标签不统一，读之前先看每份开头的图例：`01` 用 `[UNVERIFIED]`；`03` 用 A/B/C；`04` 用 `[V]`/`[I]`/`[?]`；`05` 用 (verified)/(inferred)/(unknown)；`06` 用 `[C]`/`[B]`/`[I]`/`[U]`。**标了非 verified 的条目不要当需求实现，要么补验证，要么显式列为待确认。**

## 5. 已完成并验证的部分（不要重做）

### 5.1 步骤 0：配置编解码（baseline 提交 `461cee0`）

- `src/config/tpf0.rs` — Delphi `TPF0`/DFM 二进制编解码（`Props`、`Value` 全类型、`parse`/`encode`、访问器），2 个单元测试
- `src/config/settings.rs` — 由脚本从 `fsc.db` 生成的 `ProgramSettings`：498 个 `Option<T>` 字段 + `extra: Props`，带 `from_props`/`to_props`。**不要手改**，重新生成用：
  `node C:/Users/VerNe/AppData/Local/Temp/gen-settings.mjs C:/Users/VerNe/Desktop/FSCapture/fsc.db C:/Users/VerNe/Desktop/fsc-rs/src/config/settings.rs`
- `src/config/mod.rs` — `load(path)` / `to_bytes(s)` / `save(path, s)`

### 5.2 步骤 1：主面板骨架（提交 `831562b`、`0e71222`）

- `src/shell.rs` — 主面板窗口（`WS_EX_NOACTIVATE`）+ 托盘图标 + 15 组热键槽从 settings 读取并 `RegisterHotKey`（id = 槽号）。已注册 5 个：Alt+A(矩形)、Alt+Shift+A(窗口)、Ctrl+Alt+Shift+A(滚动)、PrtSc、Ctrl+Alt+Shift+PrtSc。冲突处理遵循 spec 04 §1.6。
- `src/dpi.rs` — PerMonitorV2 DPI 感知，进程启动即声明（提交 `62d1c5a` 修复：无 manifest 时 Windows 会把坐标虚拟化，所有抓取/叠层/鼠标坐标都建立在缩小像素上）

### 5.3 步骤 2：矩形区域截图（提交 `30f9329`→`82e5bd1`）

- `src/capture/freeze.rs` — 冻结虚拟桌面：每显示器一线程 BitBlt（避开软件光栅化回退，130→45 ms）、矩形减法预填白（只填真实布局缺口）、可选光标合成（`GetCursorInfo`+`DrawIconEx`，spec 01 §11.14）
- `src/capture/overlay.rs` — 叠层窗口 + 状态机：S1 HOVER 全屏十字光标 / S2 DRAG 橡皮筋 / S3 CLICKWAIT 点击-移动-点击；键盘 Esc/Enter/Space/方向键/Tab/F1；dirty-rect 增量重绘（spec 01 §3.4）；尺寸标签（含 +1，spec 01 §8.4）；从干净 master 裁剪（spec 01 §11.8）
- `src/capture/tips.rs` — tips 面板：244x359、角落放置、光标避让可见性、5x 最近邻放大镜（喂光标位置）、DPI 缩放（spec 01 §6.1-6.3）
- `src/image.rs` — `RgbaImage` + `dib24_to_rgba` + PNG 保存
- 实测：热键→首帧 75–95 ms（目标 < 100 ms）

### 5.4 步骤 3：预览窗口宿主（提交 `41eeeb2`）

- `src/preview.rs` — Win32 预览窗口：DIB 绘制、灰色 mat（`EditorBackgroundColor`）、fit/zoom/scroll、键位 D/Ctrl+S/F/W/1-9/方向键/Esc；页面复用（D 第二次不重建，e2e-roundtrip 验证）

### 5.5 步骤 4：编辑页核心（提交 `1745783`→`2893c99`）

- `src/editor/model.rs` — 矢量对象模型（spec 05 §2）：`DrawObject`（id/kind/geom/style/text/number），ImageEn kind 枚举（1/2/3/5/0x0A）+ FSC 自定义（100 Text、200 Number）+ Arrow；Box/Points 几何；8 个缩放把手（原编号）；命中测试（ImageEn 闭源内核的行为重实现）
- `src/editor/raster.rs` — CPU 光栅化器：所有标注光栅化进一张 RGBA 缓冲（图像分辨率），上传为 egui 纹理——屏幕与 flatten() 同一路径，不可能不一致；ab_glyph 对真实 Tahoma 文件渲染字形
- `src/editor/board.rs` — board 状态机（spec 05 §3/§6）：3 px 拖拽阈值、8 缩放把手、Ctrl/Shift 选择、橡皮筋、文本编辑会话、撤销/重做（对象列表快照 + 像素快照 + 文本会话）、Esc 级联、缩放/fit/1:1
- `src/editor/host.rs` — eframe 页面宿主：**进程启动时建一次隐藏窗口**（首帧 205–260 ms 落在启动期），D 只翻转可见性（22–29 ms）；双纹理（base 一次 + annot 按需）；空矢量层快速路径；OK 把 flatten 结果烘为新 base 并清矢量层（spec 04 §6.4 in-place 契约）；`FSC_RS_TRACE` 追踪布局供 e2e 点击
- 架构依据（`examples/spike_eframe.rs` 实测）：eframe 窗口创建 205–260 ms，复用显示 22–29 ms —— 所以必须启动时建一次

### 5.6 测试基建

- 61 个单元测试（配置 2 + freeze/crop/rect 9 + model 10 + raster 8 + board 10 + preview 3 + 其它）
- `tests/run-tests.sh` — 自动化回归：unit + `--verify` + headless capture + PNG 校验 + pixel-consistency
- 9 个 PowerShell e2e 脚本：`e2e-rect`（真实热键+拖拽，断言 (W+1)x(H+1)）、`e2e-draw`（D 延迟 < 100 ms）、`e2e-roundtrip`（D#2 复用不重建）、`e2e-annot`（标注往返，前后像素差仅矩形处）、`e2e-option`（选项系统往返：调色板改色 → 边框像素变蓝）、`e2e-preview`、`shot-draw`、`diag-focus`、`winlist`
- 已知坑（已解决）：PostMessage 的 WM_MOUSE* 不进 winit 事件流（键可以），e2e 用真实光标注入（SetCursorPos+mouse_event）；eframe 首帧强制显示需 countered_show 抵消

### 5.7 步骤 5：形状工具选项系统（提交 `94d20d1` + 本次 e2e 修复）

- `src/editor/model.rs` — `Style` 扩展：`end_style`（spec 06 §3.1 的 10 项映射表 `END_STYLES` [C]）、`outline_width`/`outline_color`（+0x1a0/+0x1a4，默认白对齐模板 reset）、发丝模式（pen_width 0 ⇒ `effective_width()`=1，spec 06 §10.5）、透明度 0..100 ↔ 0..255 换算（`Round(pos/100*255)`，spec 06 §10.2）；`Dash` 枚举 + `DASH_ORDER`（spec 06 §3.2 显示序 0,1,3,4,2；code→pattern 是 [U] 假设，显式标注）
- `src/editor/board.rs` — 每工具模板 `templates: [Style; 23]`（spec 06 §1.2，创建形状时克隆）；`apply_option` 应用规则（spec 06 §10.1/§10.3：选中对象 + 模板一次写入，无差异不建 undo 检查点）；面板控件经 `apply_option`/`apply_badge_option`/`apply_text_option` 直接映射到记录字段，无中间解耦枚举
- `src/editor/host.rs` — 选项面板：线宽/笔色/填充/虚线/端点/透明度/轮廓宽高宽 + 16 色调色板 popup；`FSC_RS_TRACE` 追踪控件与色块矩形供 e2e 点击
- `src/editor/raster.rs` — 端点 cap 3 种占位形状（平/方/圆，[U] 标注）；轮廓线渲染（outline_width>0 先描外扩轮廓再描主线）
- 验证：61 单元测试全过；`tests/e2e-option.ps1` 通过（画矩形 → 调色板点蓝 → 断言边框 blue>=100 且 red=0）；e2e-annot 基线无回归（DIFF 1340）
- 两个 e2e 暴露的 egui 坑（已修）：popup 打开当帧色块无 hover 历史，`Response::clicked()` 丢首击——改用 `pointer.button_released` + `interact_pos` 判定；popup 内控件改动不反映在触发 swatch 的 Response 上——变更检测必须用值比较
- 真人验证清单（不得自行启动原程序）：虚线 code→pattern 假设、端点 cap 占位几何、阴影偏移副本、端点样式字形

### 5.8 步骤 6：标注工具（spec 07，提交 `7a42a13`→`31f24a0`）

- **6A 文本框选项**：边框色/背景色+Background 复选框/圆角/边框宽 1..60/行距 1..60/透明度 0..100（共享 style/text 字段）；椭圆文本框（`Geom::Box.oval`）；纯文本选项（颜色/轮廓宽 0..10/透明度/大小/粗斜体/对齐）。字体名下列表见 5.10（6.4 已完成）
- **6B 步骤编号**：Number 对象模型（数字 0..99 / 字母 A..Z 变体，record flags）；计数器种子 `value = count + 1`（spec 07 §3.3），放置后回落 Select；NumberValueChange 重编号所有编号对象；徽章渲染（圆/方徽章 + 边框/背景/字形三色 + 阴影，FUN_007be3b0 app 侧契约）
- **6C 像素编辑工具**（闭源 ImageEn 内核行为自实现并标 [U]）：橡皮（模糊/像素化互斥 radio，笔画记为对象可撤销，Composite undo）；填充（4-连通 + 曼哈顿颜色距离，容差 0..255 默认 32，Reset 仅当 ≠32 启用）；模糊（smooth/pixelated 每对象，强度 25/50/75/100 → 核宽 2/4/6/8，矩形/圆角/椭圆，style 切换重写全页对象）；聚光灯（选区变 spotlight，破坏性 + Pixels undo，暗度/背景模糊/边缘羽化/灰度/Reset/Spot Light 按钮，参数未接 settings 持久化）
- **6D 选区与画布操作**：Select Canvas 五形状（矩形/椭圆/自由/多边形/圆角矩形）+ Shift 多选 toggle + 双击裁剪；多边形被 crop/spotlight 拒绝（spec 07 §10.2）；选区操作 Crop/Cut/Copy/Paste/Delete/Fill/Flatten（剪贴板 Win32 CF_DIB，`editor/clipboard.rs`；Paste 叠加到画布中心 [U]）；插入图片（文件对话框 + `Kind::Picture` 对象，最近邻缩放，背景/透明度/阴影走共享 style；角柄保比例未做 [U]）；扩展画布（modeless 面板，九宫格锚点，背景色，实时应用，像素层同步回 base；边缘效果未做）
- **6E 验证**：124 单元测试；3 个 e2e（`e2e-number` 三次 stamp → 3 对象 → 4039 px 变化；`e2e-textopt` 文本框 + 调色板改蓝 → 变化区 474 蓝像素；`e2e-crop` 400x300 选区裁剪 → 预览与原图 (200,150)-(602,452) 窗口逐像素一致）
- e2e 过程修出的真 bug：on_pointer_up Creating 分支无条件置 Idle 冲掉 TextEditing；内联文本编辑无键盘输入路径（补 `egui_key_to_char` + draft 实时渲染）；flatten_current 用 base 尺寸而非像素层尺寸（crop/expand 后预览尺寸错）
- 真人验证清单（累积）：虚线 code→pattern、端点 cap 几何、阴影偏移副本、Number 计数器 count 语义、erase_disc/flood fill/blur 核、聚光灯参数默认值与映射、picture 最近邻缩放、picture 角柄保比例（未做）、文本编辑字符映射（仅 US 布局，IME 未接）

### 5.9 验收命令与已验证输出

```
cd C:/Users/VerNe/Desktop/fsc-rs
cargo test --quiet                          # 124 passed
cargo run --quiet -- --verify               # loaded 498 known keys, 0 unknown / round-trip OK (9079 bytes)
cargo run --quiet -- --capture-test <out>   # headless freeze+crop+PNG
cargo run --quiet -- --pixel-consistency    # 两次冻结像素一致
bash tests/run-tests.sh                     # 全部通过
powershell -NoProfile -File tests/e2e-number.ps1    # PASS: 3 placements, 3 objects, 4039 px
powershell -NoProfile -File tests/e2e-textopt.ps1   # PASS: DIFF 1024 BLUE 474
powershell -NoProfile -File tests/e2e-crop.ps1      # PASS: preview == (200,150)-(602,452) window
```

## 6. 热键映射（已确认：按 fsc.db 实际映射）

从 `fsc.db` 字节 + 工具栏映射验证出的实际映射（2026-12-10 用户确认按此执行，不采用口述映射）：

| slot | 设置键 | 值 | 实际指向 |
|---|---|---|---|
| 3 | `HotkeyCtrl3`/`HotkeyCode3` | 1 / 0x41 | 矩形区域截图 → **Alt+A** |
| 2 | `HotkeyCtrl2`/`HotkeyCode2` | 5 / 0x41 | **窗口/对象**截图 → Alt+Shift+A |
| 6 | `HotkeyCtrl6`/`HotkeyCode6` | 7 / 0x41 | **滚动窗口**截图 → Ctrl+Alt+Shift+A |

修饰键位约定（`0x88aa90` 验证）：bit0(1)=Alt，bit1(2)=Ctrl，bit2(4)=Shift，bit3(8)=Win。

实现要点：从 settings 读 15 组 (`HotkeyCtrlN`,`HotkeyCodeN`)，一个都不硬编码（`ProgramSettings` 里就是 `hotkey_ctrl1..15` / `hotkey_code1..15`）。slot→模式 id 表见 spec 04 §1.4。当前 `src/shell.rs` 的 `mode_for_slot` 已按此实现。

## 7. 已知的缺口与不确定项（不要猜）

- **WM_HOTKEY → slot → pending mode** 的入口函数没有反编译体（04 §1.5/§12.1）。只证明了接收端约定：`CaptureTimerTimer`(0x7740c8) 读 `TMainPanel+0x824` 的 pending mode，然后 `switch` 调对应 handler，且以 `Sender = CaptureTimer` 区分「非鼠标触发」。定时器间隔和 `NotShowHotkeyConflict` 的交互需要按行为重新推导。
- **区域选框叠层本身**在 04 范围内无函数体（04 §12.2），但 01 独立覆盖了它——以 01 为准。
- **滚动截图的「自动模式」在本 build 里没有启动路径**（02 §4.3/§18 D1）：`+0x3ae1e` 只由 CTRL 路径写，滚动主循环只在 `+0x3ae1e && +0x3ae1f` 都非零时调用。实现前必须显式决定：只做 CTRL 自定义模式，还是把自动模式按「点击高亮窗口 → 用该窗口矩形跑同一个循环」补上。
- **滚动截图循环结束后没有 Close/Show 路径**（02 §18 D2），关闭逻辑在未打印的 SEH 路径里。
- **图像编辑内核是闭源 `TImageEnVect`**（ImageEn 2.2.0）：填充连通性/容差、放大镜采样、模糊核、聚光灯滤镜 `func_0x005f4088`、对象命中测试数学都在 DLL/闭源侧，规格只给了 app 侧契约（07 §15 末尾）。这些要按行为自行实现。
- 06 §14 列了 11 个未解问题（端点样式字形、虚线模式表、花式线样式数、8 种括号几何、标记形状字形、阴影渲染数学、`TShadowSettings` 6 个缺失方法等）——实现时不要凭想象填。
- 05 §11.14：Flatten 的实现不在反编译里，混合规则未知。
- 01 §11.7/§11.8：标签重绘顺序和「接受时把橡皮筋画进 master 再裁剪」两点标了 `[UNVERIFIED]`，规格明确要求在真实程序上核对——列给用户去验。
- 03 附录列了 7 条 C 级未解项（含一个辅助 DLL 的名字与加载点未知）。
- spec 06 §1.4/§3.1/§3.2 中虚线 code→pattern 表、端点样式字形等标注 [U]/[C]，实现时不得凭想象填。

## 8. 进度与下一步

### 当前进度（2026-12-10）

| 步骤 | 状态 | 备注 |
|---|---|---|
| 0 配置编解码 | 完成 | 498 键往返一致 |
| 1 主面板骨架 | 完成 | 15 热键槽、托盘、PerMonitorV2 |
| 2 矩形区域截图 | 完成 | 75–95 ms 达标，e2e-rect 通过 |
| 3 预览窗口宿主 | 完成 | D 复用不重建 |
| 4 编辑页核心 | 完成 | 对象模型/光栅化/状态机/撤销/文本，e2e-annot 通过 |
| 5 形状工具选项系统 | 完成 | 见 §5.7，e2e-option 通过 |
| 6 标注工具（spec 07） | 完成 | 见 §5.8 / TASKLIST.md；124 单元测试 + 3 个 e2e（number/textopt/crop）通过；6.4 字体名下拉见 §5.10 |
| 7 窗口截图 + 滚动截图 | 完成 | 7.1 窗口截图完成（见下）；7.2 滚动截图完成（见下，待真人验证） |
| 放大镜（TScreenMagnifier，spec 01 §5） | 完成 | 见 §5.11；不在四功能内但属 01 范围，已实现待真人验证 |

### 步骤 5 的范围（已完成，2026-12-10）

按 spec 06 实现形状工具选项系统，让现有 8 种创建工具（线/矩形/椭圆/多边形/文本等）真正可配置：

1. **选项页模型**：spec 06 §1.4 的 26 页映射收敛到已实现的工具集（先做线/矩形/椭圆/多边形/文本这几类，Page1-8/15/16/19/20/21/25 中对应的页）
2. **每工具选项控件**：线宽/颜色/填充/虚线/透明度/端点样式（spec 06 §3.1 的 10 项映射已验证 [C]）、文本样式（字体/大小/对齐/轮廓/背景，spec 05 §2.1）
3. **应用规则**（spec 06 §0.4 三处应用）：选中对象 + 模板对象（下一个形状继承）+ 绘制中的 live 对象
4. **虚线模式表**：spec 06 §3.2 的 code→pattern 映射是 [U] 假设（Solid/Dash/Dot/DashDot/DashDotDot 的 Delphi TPenStyle 顺序），实现时显式标注为假设，列入真人验证清单
5. **不实现**：§14 的 11 个未解问题（端点字形、括号几何、标记字形、阴影渲染数学等）不得凭想象填；阴影按当前 model.rs 的偏移副本实现并标注待确认

### 步骤 7.1 窗口截图（已完成，2026-12-10）

按 spec 03 实现窗口/对象截图（热键槽 2 = Alt+Shift+A）：

1. **拾取原语**（`capture/hit.rs`）：`WindowFromPoint` 唯一拾取（无 EnumChildWindows，spec 03 §3.5）；DWM `DWMWA_EXTENDED_FRAME_BOUNDS` 仅用于 `WS_DLGFRAME && !WS_EX_TOOLWINDOW`（§3.2）；最大化窗口 DWM 边界 clamp 到显示器矩形；`GetWindowRgn` 失败合成 RectRgn；Win7 Aero 圆角在本目标死代码（保留记录）
2. **叠层**（`capture/window_overlay.rs`）：覆盖整个虚拟桌面、TOPMOST、无调暗无 alpha、1:1 重贴冻结快照；红 FrameRgn 4px（≥144dpi 为 5px）；Ctrl+click 多选标记 + photo-negative(0x330008)；Shift 白底真像素预览并抑制全部输入；Enter/Space 接受、Esc/右键取消；F1 切 tips 面板（252×103 钢蓝 0x9B6733，五行 DFM 原文）；多选 10fps 自 rearm 定时器；单选右/下 -1（inclusive）；多选合成一张图（union rect、backdrop 白或 RGB(0x11,0x4D,0xB1)、上限 50 窗口）
3. **shell 接线**：MODE_WINDOW_OBJECT → `capture::run_window` → open_preview
4. **验证**：126 单元测试通过；e2e-window.ps1（headless `--window-test` 模式：冻结 → pick/item_for → accept_single → PNG，尺寸对账 DWM bounds）PASS

未决点（[U]，真人验证）：F1 不写回持久 settings；backdrop effect 开关用 use_drop_shadow 代理；info 面板内容占位。

环境事实（本轮实测）：这台机器的输入栈阻止绝对光标注入（SetCursorPos / SendInput ABSOLUTE 返回成功但光标钉死），真实光标 e2e 不可用，故 e2e 走 headless 路径；overlay 交互路径（Alt+Shift+A → hover → click → accept）需真人验证。

### 步骤 7.2 滚动截图（已完成，2026-12-10，待真人验证）

按 spec 02 实现滚动截图（热键槽 6 = Ctrl+Alt+Shift+A），分两层：

1. **引擎层**（`capture/scroll_engine.rs`，纯几何/数学，17 个单测）：
   - `delay_ms`：DelayBeforeScroll Int8 0..12 → 25/50/.../5000ms，默认 50（§7.1/§16）
   - `click_batch`：前两次成功步单点击 mode 0；第 3 次成功步从当时 maxD 锁存 k（maxD*60<H → 15 递减表 → 2，否则 1；H<=50 或 maxD<=0 保持 1）（§6.1）
   - `margin_and_bonus` / `margin2`：sticky-header margin 表（§9.1）与 ESC 尾部补丁表（§10.2，<150 折入 <300）
   - `clip_rect` / `clamp_arrow`：3x3 指针钉扎矩形、箭头点 clamp 到 [l+1,r-1]x[t+1,b-1]（§5.3）
   - `micro_stall`：第二条 stall 规则 `stepCnt>3 && delta<=dpi(1) && maxD>dpi(2)`（§9.2）
   - `stitch_block` / `tail_block` / `copy_block`：文档坐标拼接，dest y = d8+margin 使每块写到真实文档行，顶部 margin 行永不重写；copy_block 双端裁剪
   - delta 检测 [S] 简化：原版 12+10 扫描线 + 5+5 profile 四族探针多数投票；这里 4 band 结构门控（>=0.125）+ 失配预算 20% + 投票（>=2 票多数；无多数取最接近上次 delta，平票取大）。形状相同（1px 分辨率、噪声容忍、最接近上次回退），探针数不同
2. **叠层 + 循环**（`capture/scroll.rs`）：
   - 冻结桌面 → 叠层 1:1 贴图；自动模式 hover 红框（FrameRgn 4px）；CTRL 进自定义模式（rubber-band，20px slop 区分 click-click 与 drag，anchor 跨 within-slop 点击保留——§5.2）；第二次点击 >=300ms debounce 后启动，点击点 clamp 后即回放箭头点（§5.3）
   - **窗口网格**（§3.4/§4.1）：叠层显示前用 WindowFromPoint 在 32px 网格上预计算窗口分布（叠层一旦显示，WindowFromPoint 处处返回它自己，hover 将永远无法高亮——7.1 window_overlay 有同样的潜在 bug，本轮一并修复：window_overlay 也改用网格拾取，并排除 prev_foreground  shell 面板）
   - D1 拍板：自动模式点击高亮窗口 → 用该窗口矩形启动；回放箭头点取窗口右下角内缩 10px（原版无自动启动路径，无 spec 点；无滚动条时循环自然 stall 返回单帧）
   - D2 拍板：循环结束（自然停止或 ESC/SPACE）→ 叠层销毁 → 结果直接进预览
   - 启动序列（§5.3）：Hide 叠层 → Sleep(300) → ClipCursor 3x3 → RegisterHotKey(hwnd, GlobalAddAtomA id, 0, VK_ESCAPE/VK_SPACE) 无修饰键（失败回滚，销毁反注册）→ tip window → ShowCursor(FALSE) 隐藏系统光标 → 循环 → ClipCursor(nil) + ShowCursor 恢复 + 反注册 + 销毁 tip
   - 点击批量（§6）：SetCursorPos(arrow) + ClipCursor(3x3) + mouse_event（无 ABSOLUTE flag）；delay = mode>=2?10:(count<6?50:25)；settle mode 0 → 100/200ms、mode 1 → 50ms
   - 主循环（§7.2）：帧在点击前抓取；首迭代 ClickBatch+Sleep(delay+150)；每迭代 Sleep(50) → grab → ClickBatch → Sleep(delay) → DetectDelta → stitch → 50ms 帧间隔门 → stall/stop 检查；PeekMessage 泵送保持全局热键响应
   - stall：delta<1 或 micro_stall 计 stall，>=5 停止 [S] 简化：空白页放宽到 20 的规则未实现（简化检测器无「全部 profile 失败」信号）
   - ESC/SPACE 尾部补丁（§10.2）：tail_block 把最后一帧 margin2 以下整段贴到文档尾
   - settings：`delay_before_scroll`（settings.rs 已有字段）接 `eng::delay_ms`
3. **接线**：`capture/mod.rs` run_scrolling → scroll::run；`shell.rs` MODE_SCROLLING → run_scrolling + open_preview
4. **验证**：143 单元测试通过（含 scroll_engine 17 个）；滚动全流程需真实点击注入（本机被阻止），**整体留真人验证**

顺带修复（window_overlay.rs）：(1) destroy_resources 对 marked 项的 region 先 DeleteObject 再 clear，与 WindowItem::Drop 双重释放——改为只 clear 让 Drop 释放；(2) hover 拾取改用窗口网格（同 scroll 的 build_grid），修复叠层显示后 WindowFromPoint 处处返回叠层自身导致 hover 永不高亮的潜在 bug。

未决点（[U]/真人验证）：滚动全流程（自动模式、自定义模式、ESC/SPACE 停止、拼接质量、sticky header 只出现一次、尾部补丁）；空白页 stall limit 5 vs 20；delta 检测简化版对噪声页面（视频、动画）的稳定性。

### 5.10 步骤 6.4：字体名下拉（已完成，2026-12-10，提交 `26ac34b`）

按 spec 07 §13.5 实现 `FontNameList` 等价物（文本样式面板「Font」下拉）：

1. **面板控件**（`editor/host.rs`）：不可编辑 ComboBox（原版 KeyPress 吞字符 = 下拉列表非可编辑）；选择即应用，走与其他文本选项相同的路径（`apply_text_option(TextSpec)` → 选中对象 + 模板，对应原版 kind 1 语义）；字体族列表缓存在 egui memory（每进程枚举一次，等价于原版 DropDown 前刷新——安装集静态时不可区分）
2. **族枚举**（`raster::font_families`）：屏幕 DC 上 `EnumFontFamiliesExA`（零 LOGFONT + DEFAULT_CHARSET）；过滤 GDI 位图字体（tmHeight<=0：System/Terminal 等）与 `@` 开头的竖排变体；排序去重。**坑**：`CreateDCA` 全空参数在当前 Windows 返回 NULL（gle 6），必须用 `GetDC(null)`——独立探针实测确认
3. **族名解析**（`raster::font_by_name`）：`%SystemRoot%\Fonts` 下按文件名形式尝试（小写/去空格 stem/.ttf/.ttc/.otf），再目录扫描兜底（文件名与族名不一致的字体，如 Microsoft YaHei → msyh.ttc）；解析失败回退默认 Tahoma face
4. **渲染接线**：`Board::paint` 与 `flatten_objects` 按对象自己的 `TextSpec::font` 解析 face（thread_local 缓存，字体文件进程生命周期内不变），未安装则回退默认 face；Number 徽章仍用默认 face（徽章字形不随文本字体变化）
5. **验证**：147 单元测试通过（字体相关：族枚举排序+Tahoma 在列、Tahoma 可解析/垃圾名拒绝、未知族回退；原 `TextOption::Font` 往返测试已随 #9 死代码清理删除，不再计入）

未决点（真人验证）：下拉列表实际观感（宽度 160、选中项高亮）；解析失败的族回退 Tahoma 是否符合预期（原版 FontNameList 允许任意已安装族名，这里只加载能拿到文件的）。

### 5.11 放大镜 TScreenMagnifier（已完成，2026-12-10，提交 `714254f`，待真人验证）

按 spec 01 §5 实现独立 Screen Magnifier 工具（`capture/magnifier.rs`，热键槽 1 = shell mode 1）：

1. **窗口**：全虚拟桌面 TOPMOST、`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`（真点击穿透），自身消息泵；面板几何按 §5.3：源 = Ceil(面板/zoom)、光标居中、源 rect clamp 到显示器后面板反向平移保持光标像素居中；形状 0..3（矩形/圆角/椭圆/竖条），竖条贴显示器右缘全高；半高与 1px $808080 边框标志
2. **渲染**：实时桌面 1:1 BitBlt 打底 + StretchBlt 放大面板（默认 COLORONCOLOR = 原版 blocky 效果，§5.5）；十字准星 XOR 画在面板内（§5.4，hair type 1 横/2 竖/其余双，thin 标志定 pen 宽）
3. **输入**：低级鼠标+键盘钩子（窗口真穿透，无需原版 ClickTimer 合成点击）：左键开/关面板、右键开着时关闭、方向键/PageUp/PageDown/Home/End 移动光标（50px 或 MagnifierPixelMove 1px）、Esc 关闭、开着时任意其他键关闭、tap-Alt 退出（§5.6）
4. **settings 默认值**（fsc.db 字节实读，只读）：MagnifierSize=9（超出 0..4 → spec「default/other = 3.0」）、MagnifierShape=2（椭圆）、MagnifierHairThin=True、其余 False/0；`settings_for` 的 unwrap_or 回退与之一致
5. **验证**：153 单元测试通过（新增 6 个：settings-vs-fscdb 默认、zoom 越界回退、三个 layout 不变量——源=面板/zoom、竖条贴边、半高翻倍）

[S] 简化（模块头已记录）：实时桌面而非冻结快照（放大镜本质是实时工具，且本机输入栈阻止绝对光标注入）；无展开动画；MagnifierRatio 不消费（spec 标 low-med 置信度、无验证公式）；形状应用于面板边框绘制而非窗口 region（窗口是点击穿透面）。

未决点（真人验证）：槽 1 的放大镜热键映射（原版从主面板启动 `FUN_00778ad8`，非捕获热键槽；槽位分配 [S] 未对 fsc.db 验证）；点击穿透钩子与全局热键的交互；各形状/十字准星/边框观感；tap-Alt 退出时机。

### 5.12 Draw 页布局重做（issue #2，实施完成 2026-12-10，PR #5 评审中）

issue #2 的 UX audit（2/10）在最新 master 上重核，12 项全部仍存在。本步修复其中布局/标签类 9 项：

- 工具栏拆双区：动作区钉右（OK/Cancel 上排，Undo/Redo + 缩放下排），工具区按家族分组 wrap；band 120px（3 行工具 + 2 行动作，80px 会裁掉 Insert Image/Expand Canvas）。
- canvas 与状态栏改视口钉扎子矩形（new_child + max_rect），修复 `allocate_at_least(available_size())` 把后续面板推出视口的根因。
- 滚动钳制/居中、mat 0xC8C8C8（spec 04 §5.2）+ 1px 边界、Fit 用 canvas 尺寸。
- 23 工具 label 唯一化 + tooltip，新测试锚定唯一性；e2e 的 `Rectangle ` 前缀匹配保留。

教训（记入 §9）：冒烟脚本坐标映射必须用 ClientToScreen（e2e-annot.ps1:158 同法），GetWindowRect 含非客户区偏移（本机 9,38 @1.25）导致点击系统性落偏。

剩余项（放大镜语义、字体下拉、虚线 code、端点 cap 等）属行为对照，列入真人验证清单。

### 之后

- issue #2 收尾：PR #5 评审/合并/回签/关单

## 9. 环境与坑

- Rust：`cargo 1.97.0` / `rustc 1.97.0`；首次冷编译约 3 分 25 秒。
- Ghidra 12.2 在 `C:/tools/ghidra_12.2_PUBLIC`；**shell 默认 `JAVA_HOME` 指向 jdk-21，Ghidra 12.2 需要 JDK 25**，跑 headless 必须在同一条命令里 `export JAVA_HOME="C:/tools/jdk-25.0.5.1+2"`，否则报「JDK 25+ could not be found」。
- 复用脚本在 `C:\Users\VerNe\AppData\Local\Temp\`：`fsc-vmt.mjs`（VMT/字段/方法表提取）、`fsc-symbols.mjs`、`fsc-annotate.mjs`、`fsc-nav.mjs`（`node fsc-nav.mjs <decompiledDir> <symbolsDir> <methods|fields|show|callees|callers> <arg>`）、`gen-settings.mjs`，以及 `ghidra-scripts\{DecompileAll,DecompileAddrs,ProbeAddr,ForceAddr}.java`。
- Ghidra 坑：地址未被识别为函数时，先 `clearCodeUnits(a, a.add(0x400), false)` 再反汇编 + `createFunction(a, null)`，否则 `createFunction` 静默失败。
- `vmtParent`(−36) 在这个 build 里不是可用的 VMT 指针，父类链已放弃（不影响：published 方法表已经给出全部 DFM 事件处理器）。
- 遍历 12496 个文件的目录时 `ls | wc -l` 会超时，用 `find . -maxdepth 1 -name '*.c' | wc -l`。
- Windows 长路径：构建中间产物目录名尽量短，避免 MAX_PATH。
- e2e 测试注入鼠标必须用真实光标（SetCursorPos + mouse_event），PostMessage 的 WM_MOUSE* 不进 winit 事件流。
- 冒烟/e2e 脚本把 egui trace 坐标映射到屏幕必须用 ClientToScreen（客户区原点），GetWindowRect 含非客户区（本机标题栏/边框偏移 9,38 @1.25），会让点击系统性落偏命中相邻控件——issue #2 调试期间曾误判为 app bug。
- egui 0.38：`Ui::new_child(UiBuilder::new().max_rect(r))` 返回的子 Ui 不占父 Ui 空间、用 r 绝对定位；但子 Ui 的 max_rect **不限制父 cursor**——在父流里「先量 wrap 再 reserve」会把流推爆（canvas 钉扎子矩形随之出屏）。要么父流自己 allocate 固定 band，要么全部钉扎。

## 10. 协作方式

- 一次只做一个功能，先读对应的规格再动手；规格里的「checklist — must not lose」直接当验收清单。
- 遇到 `[UNVERIFIED]` / `[?]` / `[C]` / `[U]` 标记的条目：不要猜。要么去 `decompiled/functions/` 读原始反编译体，要么列成问题给用户。
- 需要真人验证行为（尤其是 §7 里点名的那几条），整理成一份可执行的验证清单交给用户，不要自行启动原程序。
- 每个功能做完先自测，再向用户汇报能验证的结论。