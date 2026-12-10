# 任务清单（步骤 5：形状工具选项系统）

> 按 spec 06 实现。范围收敛到已实现的工具集（线/矩形/椭圆/多边形/文本/箭头）。
> 每完成一项勾掉一项，并在 TASK.md 的进度表同步。

## 数据模型

- [x] 5.1 `Style` 扩展：pen_width（0=发丝 +0x30=5）、end_style（10 项 combo 索引 → +0x18/+0x19/+0x194）、outline_width（+0x1a0）、outline_color（+0x1a4，默认白）；transparency255 换算（+0x14）
- [x] 5.2 模板对象（template `-1`）：每工具一份模板（`templates: [Style; 23]`），创建形状时克隆（spec 06 §1.2）

## 选项面板（egui 侧）

- [x] 5.3 面板骨架：board 增加 `templates`，host.rs 增加选项面板（选中单对象时显示其样式，否则显示当前工具模板）
- [x] 5.4 线宽控件（0..60，0 ⇒ 发丝模式，spec 06 §10.5）
- [x] 5.5 笔色控件（swatch + 调色板 popup；写 +0x2c）
- [x] 5.6 填充色控件（solid 复选框 + swatch；写 +0x3c；hollow = brush style 1）
- [x] 5.7 透明度滑条（0..100 ⇒ +0x14 = round(pos/100*255)，spec 06 §10.2）
- [x] 5.8 虚线选择（5 项，spec 06 §3.2 顺序 0,1,3,4,2；code→pattern 映射是 [U] 假设，显式标注）
- [x] 5.9 端点样式选择（10 项 → (+0x18,+0x19) 映射表，spec 06 §3.1 已验证 [C]；字形几何用占位并标注）
- [x] 5.10 轮廓宽度/颜色（0..10；宽度>0 时显示颜色 swatch，spec 06 §10.5）
- [x] 5.11 应用规则：选项变更写选中对象 + 模板，无差异时不建 undo 检查点（spec 06 §10.1/§10.3）

## 渲染

- [x] 5.12 发丝模式：width 0 ⇒ 1px 描边（effective_width）
- [x] 5.13 端点样式渲染：3 种 cap 形状（0 平头 / 1 方 / 2 圆）占位几何，[U] 标注；仅线族（Line/Arrow）应用
- [x] 5.14 轮廓线渲染：outline_width>0 时先描外层轮廓再描主线（Box 与 Points 两条路径）
- [x] 5.15 圆角矩形：round_corner 渲染路径确认（fill_rect/stroke_rect 已支持 round，无需改动）

## 验证

- [x] 5.16 单元测试：端点样式表（§3.1 逐值）、虚线 code 往返、模板克隆、apply_option 规则（61 测试全过）
- [x] 5.17 e2e：`tests/e2e-option.ps1` — 画矩形 → 笔色调成蓝色 → 断言边框像素变蓝（blue>=100 且 red=0）。修复两个 bug：popup 色块首帧无 hover 历史导致 `clicked()` 丢失（改用 `button_released`+`interact_pos` 判定）；swatch 变更检测改用值比较（popup 内改动不反映在 swatch 的 Response 上）
- [x] 5.18 更新 TASK.md 进度表 + 提交

## 明确不做（spec 06 §14 未解问题，不得凭想象填）

- 端点样式字形几何（[U]，只存值 + 占位 cap，已标注待真人验证）
- 括号 8 种几何、马克笔字形（[U]）
- 阴影渲染数学（[U]，保持现有偏移副本并标注）
- 花式线样式数（[U]）
- 模糊/像素化合成器（spec 06 §5，闭源侧）