# #13 中文界面 + 运行时语言切换 — 独立 Verifier 回签（PR #28）

对应 issue #13、PR #28。本 SUMMARY 为独立 Verifier 会话（未参与实现）的回签取证；实现侧证据见 `evidence/2026-12-11-13-i18n/`。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4 |
| 仓库 | `C:\Users\VerNe\Desktop\fsc-rs`，master = `851c408` |
| 构建 profile | 实机 `release`；门禁 `cargo test` |
| 显示/系统 | 三屏虚拟桌面；系统 DPI 96；用户 UI LCID 0x0804（zh-CN）、系统 LCID 0x0804 |
| 冷启动 | 每组实测前结束残留 `fsc-rs` 进程，单实例；结束关进程不留窗口 |
| 配置 | `C:\Users\VerNe\Desktop\FSCapture\fsc.db`，取证前 `LanguageNo=2`，未改动 |

## 2. 被测对象

- `src/i18n.rs`：`Lang{ZhCn, EnUs}`；zh-CN / en-US 双静态资源表；`set_current/current/t/tr/resolve`；`Lang::from_i8/as_i8` 对齐原版编码（1=English、2/3=简体、0/非法=跟随系统）；`resolve` 优先显式持久化选择，缺省/非法回退系统检测。
- `src/config/settings.rs`：`LanguageNo` Int8 字段解码/写回；`IconSize` Int8（#14）。
- 调用面：主面板 23 命令、托盘菜单、预览工具栏/右键菜单/状态栏、Draw 左轨与选项字段、错误消息框。

## 3. 方法

1. 门禁：`cargo test`、`cargo build --release`，原始 stdout 出仓留存。
2. 实机：`--preview-demo 60000` 拉起预览窗口，离屏抓取工具栏文本；读 `GetUserDefaultUILanguage`/`GetSystemDefaultUILanguage` LCID。
3. 源码走读：核对资源键覆盖、持久化语言优先于系统、`LanguageNo` 编码往返。
4. 复现路径按 issue：中文系统首启默认中文；托盘/主面板/预览/Draw/错误提示无英文残留；Settings 切 English 后核心界面切换并写回 `fsc.db`，重启保持；切回中文。

## 4. 期望与实际

### 4.1 门禁

`cargo test`：`220 passed; 0 failed`。相关单测：双表键集一致、无空值/键泄漏、两语言每键可解析、`LanguageNo` 往返、旧库 2→简体、LCID 中文分支、显式选择优先系统。
`cargo build --release`：退出码 0，59.79s，36 条基线风格告警。

### 4.2 实机已验证项

- 系统语言：用户/系统 UI LCID 均为 0x0804（zh-CN）；`lang_from_lcid` 主语言 0x04 → 中文。
- 预览窗口（`FscRsPreview`，标题 `FastStone Editor`）离屏截图：工具栏可见「绘制 / 保存 / 复制 / 剪切 / 粘贴 / 裁剪 / 适应 / 宽度」等中文标签，无 GBK 乱码、无截断（preview-demo.png）。
- 冷启动 Draw 页窗口标题为 `绘制`（`tb.draw` 译文），非英文硬编码。

### 4.3 实机未覆盖项（本会话受限）

- 托盘右键菜单、主面板 More 菜单、Draw 27 个选项页标题/字段、错误消息框的中文文案未在本会话逐项目视（Draw 页未到达可交互状态）。
- **语言切换链路未实测**：托盘 `Language` 切 English 的核心界面即时切换、写回 `fsc.db` 的 `LanguageNo`、重启后保持、再切回中文，未在本会话端到端跑通（菜单为原生交互弹窗，合成输入在本会话不可投递）。
- 源码核对：`resolve(language_no)` 持久化值优先；`LanguageNo` 1↔EnUs、2↔ZhCn 编码往返有单测；运行时 `set_current` 刷新当前语言。

### 4.4 残留英文（例外/转单）

- 窗口标题 `FastStone Capture`（主面板）、`FastStone Editor`（预览/消息框）为产品名品牌串，未入 i18n 表。
- 其余 Draw 子面/预览标签残留英文（`CURSOR_NAMES`、Shadow Options hover、Reset、调色板色名/dash/cap、`Tab {n}`/`Clipboard {n}` 前缀等）已由 issue #29 跟踪，本轮不在本 issue 闭环内。

## 5. 偏差

- 测量型偏差：**未取得**（n=1 实机会话；语言切换/重启持久化未执行，无样本）。
- 译文覆盖度以源码键表 + 单测为准；目视核对需真机逐界面复测。

## 6. 结论

**未通过** — 部分项 live 已验，语言切换/写库/重启持久化与 Draw 文案待真机回签。

- 门禁：220 passed / 0 failed；release 构建成功。
- 已验：zh-CN 系统默认中文、预览工具栏中文渲染正确、`LanguageNo` 编码与持久化优先逻辑源码落地并有单测。
- 未验：English 切换后核心界面即时/重启切换、`fsc.db` 写回与重启保持、托盘/More/Draw/错误框逐界面无英文残留、两套语言布局不溢出不截断。
- 建议：保留 `st/verify-pending` + `needs-live-verify`；在可交互环境补测语言切换往返与重启持久化，并复核 #29 清单外是否还有漏译英文。

## 7. 未覆盖与不确定

- 未实测 English 界面渲染与布局是否溢出/截断。
- 未实测繁体（编码 3）并入简体的表现（本轮无 zh-TW 词表，属已知范围外）。
- Draw 27 页选项标题/字段、托盘完整菜单文案未目视。

## 8. 证据清单

外部目录：
`C:\Users\VerNe\AppData\Local\DoubaoWork\User Data\Default\.doubaowork\agent_mode\workspace\.sessions\38459684665625346\agents\s_000ZDdLIgQ6\out\`

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| preview-demo.png | `F8E8AF909014F5DE…3ED6` | 预览工具栏中文渲染 |
| release-build.log | `90412EB0E9E66542…5C31` | release 构建结论 |
| cargo-test.log | `E83FB325F66680D3…0FDF` | 门禁 220 passed / 0 failed |
| verify-out.txt | `AFD81B2C5094745F…8175` | 冷启动窗口/槽位日志 |
