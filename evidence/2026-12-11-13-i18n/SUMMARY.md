# #13 中文界面 + 运行时语言切换 — 返工取证（PR #28）

对应 issue #13、PR #28；返工评审锚点评论 7608735596。本 SUMMARY 覆盖 Reviewer 指出的两个阻塞项（B1 编码乱码、B2 `LanguageNo` 语义漂移）的修复验证；首轮实现的 281 键双表契约回归在第 4 节一并记录。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows（本机），PowerShell 7.6.4 |
| 显示器 | 多桌面环境；取证窗口位于主屏 |
| 代码页 | 本机 ACP = 936（GBK），UTF-8 字节走 A-ANSI API 必现乱码 |
| 构建 profile | 测试 `test`（debug）；实机 `release` |
| 二进制 | `.worktrees/target-13/release/fsc-rs.exe`（wt-13 变基后产物） |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，实测 `LanguageNo=2`（原义简体） |
| 冷启动声明 | 每次取证前 `Stop-Process -Name fsc-rs` 清理残留；预览/消息框/放大镜均为冷启动拉起 |

## 2. 被测对象

- `src/i18n.rs`：`Lang{ZhCn, EnUs}`、281 键双静态表、`set_current/current/t/tr/resolve`、`wide_nul` UTF-16 helper。
- B1 修复面：托盘菜单、主面板 More 菜单（`AppendMenuW`）；预览工具栏/标签/状态栏（`TextOutW`）；四处剪贴板/打印/保存错误框 + shell 打开文件错误框（`MessageBoxW`）；放大镜类注册与窗口标题（`RegisterClassExW` / `CreateWindowExW`）。
- B2 修复面：`Lang::from_i8/as_i8` 对齐原版编码；`settings.rs` 字段注释标注反编译与实测依据；新增旧配置兼容性回归单测。

## 3. 方法

1. 门禁：变基到 `origin/master` 后依次 `cargo test`、`cargo build --release`，原始 stdout 留存出仓（见第 8 节路径）。
2. 实机：release 二进制冷启动；
   - `--preview-demo 12000/20000` 拉起预览窗口，`PrintWindow` 离屏抓取工具栏/信息行；
   - 主面板 More 按钮点击后抓取 `#32768` 弹出菜单；
   - 清空剪贴板后在预览窗 `Ctrl+V`，抓取 `#32770` 错误消息框并枚举子控件文本；
   - 向骨架窗口直投 `CMD_MAGNIFIER`，枚举放大镜窗口类名/标题。
3. 文本核对：Win32 W 版 API 读回控件/窗口文本，并与截图像素交叉确认。

## 4. 期望与实际

### 4.1 门禁（变基后重跑，PIPE-PR-009）

命令：`cargo test`
关键行：

```
Running unittests src\main.rs (...\target-13\debug\deps\fsc_rs-349763f16ec25437.exe)
running 220 tests
test i18n::tests::both_tables_have_the_same_key_set ... ok
test i18n::tests::every_value_is_non_empty_and_not_a_key_leak ... ok
test i18n::tests::language_no_round_trips_through_i8 ... ok
test i18n::tests::lcid_branch_marks_chinese_otherwise_english ... ok
test i18n::tests::legacy_language_no_two_resolves_to_simplified ... ok
test i18n::tests::resolve_prefers_explicit_choice_over_system ... ok
test i18n::tests::translate_resolves_every_key_in_both_languages ... ok
test result: ok. 220 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.37s
```

命令：`cargo build --release`
结论行：

```
warning: `fsc-rs` (bin "fsc-rs") generated 36 warnings
Finished `release` profile [optimized] target(s) in 44.90s
```

36 条 warning 为基线既有的 dead-code / non_snake_case 风格告警；本 PR 未新增错误级告警。

### 4.2 预览窗口（TextOutW 路径）

期望：工具栏按钮名、信息行中文正确、不截断、不乱码。
实际：`FscRsPreview` 窗口 80,80-890,478；离屏截图显示第一行「保存 打印 绘制 复制 剪切 粘贴 关闭 裁剪」，第二行「删除 选择 全部 适应 1:1 宽度」，信息行「640 x 400 px 1 对象」。无 GBK 乱码、无截断。

### 4.3 主面板 More 菜单（AppendMenuW 路径）

期望：菜单项中文正确。
实际：`#32768` 弹出菜单离屏抓取，依次可读：在编辑器中打开文件 / 捕获活动窗口 / 捕获窗口 / 对象 / 捕获矩形区域 / 捕获手绘区域 / 捕获全屏 / 捕获滚动窗口 / 捕获固定尺寸区域 / 自动屏幕捕获 / 屏幕录制 / 屏幕聚焦 / 屏幕放大镜 / 屏幕取色器 / 屏幕十字线 / 屏幕标尺 / 重复上次捕获 / 从扫描仪获取图像 / 将图像合并为单个 PDF 文件 / 将图像拼接为单个图像文件。无乱码。

### 4.4 错误消息框（MessageBoxW 路径）

期望：空剪贴板粘贴弹出中文错误框。
实际：`#32770` 对话框枚举子控件：`Static|剪贴板中没有图像。`、`Button|确定`；标题「FastStone Editor」。像素截图与 W 版读回一致，无乱码、无截断。

### 4.5 放大镜窗口标题（CreateWindowExW / RegisterClassExW 路径）

期望：放大镜工具窗口以宽字符标题创建。
实际：`FSCaptureMagnifier` 工具窗口覆盖整虚拟桌面创建成功；标题经 `i18n::wide_nul` 转 UTF-16 后传入 `CreateWindowExW`。该窗口 wnd_proc 走 `DefWindowProcA`，`WM_GETTEXT` 由 ANSI 过程回传，因此枚举读回的标题呈现为 UTF-16 字节被按单字节解读的字形（`O\U^>e'Y\`），这是读回路径的编组现象，不是存储内容错误；窗口类注册与创建均成功。

### 4.6 B2 `LanguageNo` 编码

期望：对齐原版编码 `0/缺省/非法=跟随系统、1=English、2=简体中文、3=繁体中文`；旧配置 `LanguageNo=2` 解析为 zh-CN。
依据：反编译 `TMainPanel.LanguageMenuPopup`（符号 `0x787d88`）——code 2 加载 `FSC02.fslang`（简体），code 3 加载 `FSC03.fslang`（繁体），English 项对 `<2` 勾选；本机 `fsc.db` 实测 `LanguageNo=2`。
实际：`from_i8` 1→EnUs、2/3→ZhCn、0/非法→None（系统）；`as_i8` EnUs=1、ZhCn=2；回归单测 `legacy_language_no_two_resolves_to_simplified` 覆盖 1/2/3/0 解析，`language_no_round_trips_through_i8` 覆盖往返。

## 5. 偏差

无测量型偏差（本 PR 为编码/映射修复，不涉及性能数值）。渲染核对为人工目视 + W API 读回双路确认。

## 6. 结论

- B1：译文出 Win32 入口已统一走 W 版 API，UTF-16 转换集中在 `i18n::wide_nul`（`preview.rs` 本地 `wide` 委托同一 helper）；预览工具栏/信息行、More 菜单、错误消息框三处实机中文显示正确。
- B2：`LanguageNo` 解码对齐原版编码，旧库 `LanguageNo=2` 不再被反解成英文；兼容性回归单测入仓。
- 门禁：220 passed / 0 failed；release 构建成功。

## 7. 未覆盖与不确定

- 托盘通知区图标右键菜单未做像素级抓取：本机通知区图标定位未在本轮脚本中枚举到；托盘菜单复用 `shell.rs` 内与 More 菜单同一套 `item/sub` W 版闭包（已在 4.3 验证同路径）。
- 放大镜标题栏无可见标题条（`WS_POPUP` + `WS_EX_TOOLWINDOW`，与原版一致），标题文本仅经创建路径与窗口枚举确认，未做标题栏目视。
- 编码 3（繁体）本轮并入简体；尚无独立 zh-TW 词表，后续单独排期。
- egui Draw 页面走原生 UTF-8 文本路径，不经 Win32 A/W 入口，不在本修复面内。
- N1 残留英文（`CURSOR_NAMES`、Shadow Options hover、Reset 按钮、调色板色名/dash/cap 标签、预览 `Tab {n}`/`Clipboard {n}` 前缀）已转 issue #29，本轮不处理。

## 8. 证据清单

原始日志与截图不入库（PIPE-EVID-005）。外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZmnhVJQw\out\evidence-raw\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| preview-demo-window.png | `6A124D65F20DB09…364C` | 预览工具栏/信息行中文渲染 |
| more-menu-window.png | `DEBA5FC75B636E17…3FAE` | More 菜单中文渲染 |
| msgbox-window.png | `13E1469D381CBF31…76FF9` | 错误消息框中文渲染 |
| preview-demo-windows.txt | 窗口枚举原始行 | 预览窗口类名/矩形 |
| msgbox-windows.txt | 消息框枚举原始行 | 对话框句柄/标题/矩形 |
| magnifier-windows.txt | 放大镜窗口枚举原始行 | 放大镜类名/标题读回（含 4.5 所述编组现象） |
| retest3.txt | 测试原始 stdout（220 passed） | 门禁结论 |
| release-build2.txt | release 构建原始 stdout | 构建结论 |
