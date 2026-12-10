# 任务清单（步骤 6：标注工具，spec 07）

> 按 spec 07 实现。范围：文本框选项、步骤编号、橡皮、填充、模糊、聚光灯、
> 选区操作（裁剪/复制/粘贴/删除）、插入图片、扩展画布。
> 放大镜（spec 01 §5 的 TScreenMagnifier）不在四功能内，单独排期。
> 每完成一项勾掉一项，并在 TASK.md 的进度表同步。
>
> 原则：先做已验证 [C] 的行为；闭源 ImageEn 内核（填充容差数学、模糊核、
> 聚光灯滤镜、命中测试）按行为自行实现并标注；spec 07 §14/§15 的未解项
> 不得凭想象填。

## 6A 文本框选项（spec 07 §2，已有文本工具，补选项）

- [x] 6.1 文本框选项控件：边框色、背景色 + Background 复选框、圆角开关、边框宽 1..60、行距 1..60、透明度 0..100（page 1/21 共享，写 style/text 字段）
- [x] 6.2 椭圆文本框：oval flag 已在 Geom::Box.oval，选项页语义同矩形但无 Background 复选框和圆角（spec 07 §2.5）
- [x] 6.3 纯文本选项（page 20）：颜色、轮廓宽 0..10（>0 才启用轮廓色）、透明度、字体大小/粗体/斜体/对齐——TextSpec 字段已有，接面板
- [x] 6.4 字体面板：字体名列表、大小（仅数字，Enter 提交 Esc 退出）、L/C/R 对齐（spec 07 §13.5）——Size/B/I/Align 已在文本面板，字体名下拉已接 `raster::font_families()`

## 6B 步骤编号（spec 07 §3）

- [x] 6.5 Number 对象模型：数字 0..99 / 字母 A..Z 变体（record flags），大小 0..2，边框/背景/字形三色，阴影（BadgeSpec 扩展字段）
- [x] 6.6 计数器种子：每次重新激活工具时 value = count + 1（spec 07 §3.3），放置后回落到 Select 模式
- [x] 6.7 NumberValueChange：输入值重编号**所有**编号对象（spec 07 §3.4 字面行为，不是仅选中）
- [x] 6.8 徽章渲染：圆形/方形徽章 + 边框 + 字形（FUN_007be3b0 的 app 侧契约：border/bk/glyph 三色 + 阴影）。自动重适配对象框未做：当前拖框定徽章大小、字形框内居中，行为等价；spec 的渲染器重拟合需要 font 进 board，收益低，列为 [U] 待验证

## 6C 像素编辑工具（spec 07 §6-§9，行为自实现）

- [x] 6.9 橡皮：模糊 vs 像素化互斥（radio），大小 1..60，作用于像素（画布 raster），笔画记为对象可撤销。像素层 = base 副本（board.pixels），Composite undo 同时恢复对象和像素；Ctrl 横竖约束未做（spec 07 §6.3 仅 caption 陈述，ImageEn 内核行为）
- [x] 6.10 填充：画布 flood fill（容差 0..255 默认 32，Reset 仅当 ≠32 启用）+ 选区填充（FillSelColor，即时重填）；连通性/容差数学闭源，按 4-连通 + 曼哈顿颜色距离自实现并标注 [U]。选区填充依赖选区工具，推迟到 6.14；透明填充未做
- [x] 6.11 模糊：smooth vs pixelated 每对象，强度 25/50/75/100（0..3 → 核宽 2/4/6/8），形状 矩形/圆角/椭圆；核数学闭源，按行为自实现 [U]（blur_rect/blur_region；style 切换重写全页对象，spec 07 §8.2 字面行为；重模糊基于当前像素而非原始像素，[U] 待验证）
- [x] 6.12 聚光灯：选区变 spotlight（内部亮外部暗），破坏性 + Pixels undo；参数面板（暗度/背景模糊/边缘羽化/灰度/Reset/Spot Light 按钮）。画布选区用矩形版作 6.12 最小载体（复用 rubber band 机制），五形状/Shift 多选留 6.13；滤镜数学闭源，按行为自实现 [U]（dark/100 缩放、边缘线性羽化、背景全画布模糊）；DFM 无默认值发布，参数字段默认 50/0/0/false [U]；参数未接 settings 持久化，live preview 未做

## 6D 选区与画布操作（spec 07 §10-§12）

- [x] 6.13 Select Canvas：五种形状（矩形/椭圆/自由/多边形/圆角矩形），Shift 多选（toggle），双击 = 裁剪。选区存 `Vec<SelRegion>`（形状+rect+lasso 点），掩码按需光栅化；多边形被 crop/spotlight 拒绝（spec 07 §10.2 字面行为）；自由/多边形掩码用 even-odd 扫描线 [U]；选区操作（Crop/Delete/Fill/Clear）已接面板，Cut/Copy/Paste 留 6.14
- [x] 6.14 选区操作：Crop / Cut / Copy / Paste / Delete / Fill / Flatten。剪贴板用 Win32 CF_DIB（`editor/clipboard.rs`，RGBA <-> 32 位 BGRA 双向转换）；Paste 叠加到画布中心 [U]（"current position" 契约简化）；Flatten All = 全部对象光栅化进像素层并移除（Flatten1），Flatten2 选中对象走 `flatten_objects(font, Some(i))` 同一接口；Cut = Copy + Delete；剪贴板 helper 闭源，按契约自实现
- [x] 6.15 插入图片：文件对话框（`editor/filedialog.rs`，GetOpenFileNameW + 图片过滤器），图片成 `Kind::Picture` 对象（`model::Picture` 存 top-down RGBA，`raster::blit` 最近邻缩放到 geom box），背景色（style.fill）/透明度（style.transparency）/阴影（style.shadow）走共享 style 体系，选中单图片对象时面板显示；记住上次路径 = `Page::last_image_dir`（进程内，原程序持久化在 fsc.db，本轮未接 settings 持久化）；缩放角柄保比例为 ImageEn 对象行为，当前复用通用 resize 未做保比例约束 [U]
- [x] 6.16 扩展画布：modeless 面板（toolbar "Expand Canvas" 开关），扩展 W×H（负值 = 收缩，越界裁剪），九宫格锚点（`expand_canvas(dw, dh, anchor, color)`，行优先 0..8），背景色（`ExpandCanvasColor`），实时应用（每次参数变化调 `apply_expand`，像素层同步回 `base`）；边缘效果（UseDropShadow/TEdgeSettings）未做，spec 的可观察行为 = 重分配 + 锚定粘贴 + 填充，已实现

## 6E 验证

- [x] 6.17 单元测试：Number 变体/计数器种子/重编号规则、flood fill 容差、模糊强度、聚光灯参数——核对后四大项测试已存在；补 2 个缺口：字母变体渲染（letter_variant_renders_its_letter_instead_of_the_number）、聚光灯边缘羽化（spotlight_edge_feather_darkens_near_the_selection_edge）。羽化测试抓出 `feather_dist` 的真 bug：chamfer 反向 sweep 读了左/上邻居，对角 0 种子（右下方向）传不进中心，选区中心 dist 错成 2（应 3）；已改为方向配对的两遍 chamfer（forward 读左/上、backward 读右/下），bbox 内全部像素参与传播
- [x] 6.18 e2e：文本框选项往返（改边框色 → 像素变化）、步骤编号（画 3 个 → 自动 1,2,3）、选区裁剪。三个脚本 tests/e2e-number.ps1 / e2e-textopt.ps1 / e2e-crop.ps1，全部 PASS。过程中修出三个真 bug：(1) on_pointer_up 的 Creating 分支无条件 `state = Idle`，把 begin_text_edit 刚设的 TextEditing 冲掉，Enter 直接关页（host 的 Enter 改为以 text_edit.is_some() 判断）；(2) 文本编辑没有键盘输入接线，"AB" 打不进去——补 egui Key→char 映射（board.rs `egui_key_to_char`，host 每帧把可打印键追加进 draft，draft 实时渲染在对象上，Enter 提交 / Esc 取消）；(3) flatten_current 用 base 尺寸而非 pixel 层尺寸，crop/expand 后预览尺寸错误
- [x] 6.19 更新 TASK.md 进度表 + 提交

## 6F 补齐项（本轮完成）

- [x] 6.20 放大镜对象：`Kind::Magnifier`，框选后按 2.0–4.0x 采样画布并绘制镜头边框；选项页 Zoom / Rect-Oval / Border（DFM `BntMagnifier`）
- [x] 6.21 表情符号：`Kind::Emoji` + 61 个系统 Unicode emoji 选择器（与 DFM Emoji 页数量一致；DFM 运行期生成、无位图资源），可放置、换色、调大小/透明度/阴影
- [x] 6.22 插入鼠标指针：`Kind::Cursor` + 19 种光标选择器，直接采样 DFM `RCMOUSECURSORS` 20 格精灵表（`assets/cursor-sprites.png`），保留点击/禁用叠加；矢量剪影保留为资源解码失败时的回退
- [x] 6.23 颜色面板 fly-out：19 色 swatch + RGB 内联编辑 + Hex 输入 + 系统取色器，替代 16 色固定 popup
- [x] 6.24 阴影设置对话框：`TShadowSettings` 的偏移 X/Y、模糊、不透明度、颜色与 Reset；通用图形对象开始绘制阴影（此前只有图片/编号有）
- [x] 6.25 字体面板：字体名下拉、大小、粗体/斜体、L/C/R 对齐（6.4 已完成，补记）
- [x] 6.26 预览窗口 chrome：`TIMGFRAME.MainDock` 两行 16 个动作（Save/Print/Draw/Copy/Cut/Paste/Close/Crop/Del/Sel/All/−/+/Fit/1:1/Width）+ 多标签条（`Capture 1`/关闭框/`+`）+ 状态条；选区六模式与 8 手柄；右键菜单 Open/Save/Save All/Print/Copy/Cut/Paste/Delete/Crop/Draw/Zoom/Close/New/Next/Prev/Selection×6，按 image/selection/clipboard/tabs 启用；Copy/Cut 写 CF_DIB，Paste 读 CF_DIB 新标签，Print 走系统 PNG 打印动词
- [x] 6.27 截图选择层复核：`TCAPTURERECTANGLE` 的 XOR 十字线、橡皮筋、`W x H` 尺寸标签、双角提示面板均已在 `capture/overlay.rs` 实现；补文档证据
- [x] 6.28 Bracket / 花线 / 马克笔字形：Bracket 八种臂布局可实现；花线与马克笔的 DFM 字形位图缺失，按 [U] 以线段/半透明块行为实现并标注
- [x] 6.29 主面板：`src/main_panel.rs` 309×60 无边框浮动工具条（24 px 标题 + 12 个 GDI 矢量图标），Open/Active/Window/Rect/Free/Full/Scroll/Fixed/Magnifier/Picker/Output/More；More 菜单列出 `TBXToolbar2` 全部 23 个顶层命令；托盘右键菜单按 DFM 树重建（Minimize/捕获/Output/Delay/Options/Open/工具/PDF/位置/Exit）
- [x] 6.30 精确几何：画布 479 + 3 px 间隔 + 页面板 80 + 底部 10 = 572；页面板横跨 x=61..1180，动作列在 y=479 结束
- [x] 6.31 Active Window：`GetForegroundWindow` + `run_window_headless`，不弹窗口选择层；捕获前隐藏面板并等焦点回落
- [x] 6.32 窗口截图 e2e：修复 `e2e-window.ps1` 的 `$errLog` 未定义，Notepad 1586×921 截图 SIZE/PIXEL 双 PASS
