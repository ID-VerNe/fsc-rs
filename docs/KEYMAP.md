# Draw 编辑键位表（issue #27）

本表登记 Draw 画布内的键盘绑定。步长口径：方向键平移按 **image px**（几何坐标），不经 zoom 换算；缩放手柄的 delta 才在 `resize_selection` 内做 100/zoom 校正。

## 方向键三档（有选中对象时）

| 绑定 | 行为 | 步长 / 口径 | undo 检查点 |
| --- | --- | --- | --- |
| `←` `→` `↑` `↓`（Plain） | 微移选中对象 | 1 image px | 每次按键一个检查点 |
| `Shift+←/→/↑/↓` | 经右下角手柄（handle 4）缩放选中对象 | 与既有契约一致，不改语义 | 每次按键一个检查点 |
| `Ctrl+←/→/↑/↓` | 大步长平移选中对象 | 10 image px，与 zoom 无关 | 每次按键一个检查点（长按连发逐次记账） |

无选中对象时，方向键与下列导航键一律滚动视图，不触发平移 / 缩放。

## 导航与视图

打开 Draw 页默认 **适应窗口（Fit）**：整张图缩到画布内完整可见、居中，最多 100 % 不放大；Fit 状态在窗口缩放 / 裁剪 / 扩边时持续跟随，任意手动缩放后退出 Fit。手动缩放档位为 `10 25 33 50 67 75 100 125 150 200 300 400 600 800 1600 %`。

| 绑定 | 行为 |
| --- | --- |
| `PageUp` / `PageDown` | 向上 / 向下翻页（一页 = 视口高度，image px） |
| `Home` / `End` | 滚动到左上 / 右下角 |
| `滚轮` | 纵向滚动视图；`Shift+滚轮`（或横向触摸板）横向滚动 |
| `Space` + 左键拖动 / 鼠标中键拖动 | 平移视图（光标变手型），不触发绘制 / 选择 |
| `Ctrl+0` | 适应窗口（Fit）：整图完整可见、居中，不放大超过 100 % |
| `Ctrl+1` | 视图回到 100 %（实际大小），保持视口中心不变 |
| `Ctrl++` / `Ctrl+=` | 放大一档（标准档位，保持视口中心不变） |
| `Ctrl+-` | 缩小一档（标准档位，保持视口中心不变） |
| `Ctrl+滚轮` / 触控板捏合 | 连续放大 / 缩小，以鼠标指针下的图像点为锚点 |

左栏缩放按钮：放大 `[+]`、缩小 `[-]`、实际大小 `[1]`、适应窗口 `[0]`；右列「缩放」实时显示当前百分比，Fit 状态显示为 `xx%（适应）`。

## 确认 / 取消 / 删除 / 剪贴板 / 撤销

| 绑定 | 行为（非文本编辑态） | 文本编辑态 |
| --- | --- | --- |
| `Enter` | 确认（accepted）：应用并关闭，回到 preview | 插入换行（`\n`） |
| `Ctrl+Enter` | — | 提交草稿 |
| `Escape` | 取消（cancel）；先依次关闭弹层 / 在途选择 / 拖拽 | 取消草稿 |
| `Delete` / `Backspace` | 删除当前选中对象 | 删除光标前/后字符（支持 `←`/`→`/`Home`/`End` 移动 UTF-8 光标） |
| `Ctrl+Z` | 撤销一步 | — |
| `Ctrl+Shift+Z` | 重做一步 | — |
| `Ctrl+C` | 复制选中对象 / 画布选区 / 整张画布到剪贴板 | — |
| `Ctrl+X` | 剪切选中对象 / 画布选区 | — |
| `Ctrl+V` | 粘贴已复制对象或剪贴板位图 | — |
| `Ctrl+S` | 确认（accepted）：与 `Enter` 同义，应用并关闭回到 preview；不弹另存为对话框 | 不触发 |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | 选中下一个 / 上一个画布对象（循环；无选中时分别选首 / 尾对象） | — |
| `Ctrl+Shift+D` | 复制（克隆）当前选中对象 | — |
| `Ctrl+PageUp` / `Ctrl+PageDown` | 将当前选中对象置于顶层 / 置于底层 | — |
| `Shift+F10` | 打开画布对象右键菜单（置于顶层 / 置于底层 / 复制对象 / 复制 / 剪切 / 粘贴 / 删除） | — |

写文件不走快捷键：用右列「另存为…」按钮（仍会弹系统保存对话框）。

## 工具快捷键（`shortcut_tool`）

23 个工具（22 个持久化 id + Select）全部至少可达一个槽位；下表 Plain / `Ctrl+键` 两档各占一个物理键。
**全部为左手单手即可按到的字母区 / 数字区键**（`V C T W S A X 2 R Q D G F B E 3 Z` 及 6 个 `Ctrl+` 变体），不再使用 F1–F12 或符号键。`Ctrl+` 是同一工具族的第二样式。

| 键 | 工具（Plain） | `Ctrl+键` |
| --- | --- | --- |
| `V` | Select（选择） | — |
| `C` | Select image（选择画布） | — |
| `T` | 文本（文字） | — |
| `W` | 文本矩形框 | 文本椭圆框 |
| `S` | 编号（序号） | — |
| `A` | 线条（箭头线） | 花式线（第二样式） |
| `X` | L 形线（两点直线） | — |
| `2` | 箭头（两点） | — |
| `R` | 矩形 | 实心矩形 |
| `Q` | 椭圆 | 实心椭圆 |
| `D` | 实心多边形 | 多边形轮廓（两点） |
| `G` | 荧光笔 | 直线荧光笔 |
| `F` | 颜色填充 | — |
| `B` | 模糊（Blur） | — |
| `E` | 橡皮擦 | — |
| `3` | 括号（Bracket） | — |
| `Z` | 放大镜（Magnifier） | — |

**冲突规则与单键快捷键模式（`SingleKeyShortcutMode`，WCAG 2.2 SC 2.1.4）**：

- 同一 `(键, Ctrl)` 组合只能绑定一个工具，重复组合由单测 `shortcut_combinations_are_unique` 守卫；`Tool::ALL` 每个成员（含 Select 单独校验）必须在表中可达，由单测 `every_tool_is_reachable_from_a_shortcut` 守卫；键位必须落在左手可达的字母/数字区且不与页面级编辑键（`Ctrl+Z/X/C/V/S`、`Ctrl+0` 适应、`Ctrl+1` 实际大小、`Ctrl++`/`Ctrl+-` 缩放）冲突，由单测 `tool_shortcuts_fit_one_left_hand_on_letters_and_digits` 与 `zoom_shortcuts_require_ctrl_modifier` 守卫。
- **未带 `Ctrl` 的单字符工具快捷键**遵循全局 `SingleKeyShortcutMode` 设置（可在预览窗「查看」菜单或设置对话框的「常规」页切换）：
  - `Enabled`（默认）：直接按单键（如 `V`、`R`、`2`）；
  - `RequireAlt`：需加 `Alt+` 修饰键（如 `Alt+V`、`Alt+R`、`Alt+2`），工具轨 tooltip 同步显示 `[Alt+键]`；
  - `Disabled`：禁用全部单字符工具快捷键，工具轨 tooltip 不再显示单键提示。
- **`Ctrl+键` 工具快捷键**（`Ctrl+W` / `Ctrl+A` / `Ctrl+R` / `Ctrl+Q` / `Ctrl+D` / `Ctrl+G`）在所有 `SingleKeyShortcutMode` 模式下始终可用（不含 `Alt`）。
- tooltip 的 `[键]` 后缀由 `shortcut_label(tool, mode)` 从同一张 `SHORTCUT_BINDINGS` 动态派生，不再手写第二份。焦点在页内输入框（如颜色 Hex、数值输入框或已聚焦控件）时快捷键让位给输入，不抢字。这批键位是 egui 内部按键映射，不注册 Win32 全局热键。

## 捕获叠层与置顶贴图键位

除预览窗口与 Draw 编辑器外，以下捕获叠层的单字符快捷键同样遵循 `SingleKeyShortcutMode`（`Enabled` 直接按单键 / `RequireAlt` 需加 `Alt+` / `Disabled` 禁用）：

- **矩形捕获叠层（`src/capture/overlay.rs`）**：`Ctrl+C` 直出剪贴板、`Ctrl+S` 直出 PNG、`Ctrl+P` 钉在屏幕、`Tab` 交换角点、`F1` 切换提示面板、`Enter`/`Space` 确认、`Esc` 取消、方向键微移光标。
- **窗口 / 对象捕获叠层（`src/capture/window_overlay.rs`）**：`Tab`/`Shift+Tab` 循环切换候选窗口、`PageUp`/`PageDown`（及受 `SingleKeyShortcutMode` 控制的 `[`/`]`）切换父子层级、`M`（受 `SingleKeyShortcutMode` 控制）多选标记、`Enter`/`Space` 接受、`Esc` 取消。
- **滚动捕获叠层（`src/capture/scroll.rs`）**：`C`（受 `SingleKeyShortcutMode` 控制）切换自定义区域模式、方向键/`Home`/`End` 移动、`Enter`/`Space` 开始、`Esc` 取消。
- **屏幕标尺（`src/capture/ruler.rs`）**：`R`（受 `SingleKeyShortcutMode` 控制）或双击切换横竖方向、方向键（`Shift+` 10 px）微移、`Esc` 关闭。
- **置顶贴图窗口（`src/pin/mod.rs`）**：左键拖动移动、滚轮比例缩放（10%–800%）、`Ctrl+0` 还原 1:1、数字键 `1`–`9`/`0`（含小键盘）设置透明度（10%–100%）、`Esc` 或双击关闭。

## 登记说明

键位是固定映射、不是运行时行为开关，因此**不登记** `docs/FLAGS.md`（开关表只收录可切换、带 owner / 到期日的行为开关）。若后续把某档步长或绑定改成可配置开关，再按 PIPE-FLAG-007 六列规则补登。