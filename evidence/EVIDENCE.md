# 实测台账（PIPE-EVID-003）

> 本文件由 `scripts/update-evidence-index.ps1` 生成，请勿手改；新增证据请写入 `evidence/EVIDENCE.d/<issue>.md`。
> 原始日志 / 截图不入库（PIPE-EVID-005），逐单台账行与证据定位见各 per-issue 文件。

| issue | 标题 | 类型 | 状态 | commit | run | 测试计数 | 台账文件 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 6 | 对齐 Polyline/PLine 工具文案与实际产出对象 | fix | st/verify-pending · needs-live-verify | 0a43d4c | 48868337518 | 269 passed / 0 failed（本地 `cargo test --all-targets --offline`，含 master 其他已合入 PR 携带用例；rebase 到 master `ec37034`）；CI head 269 passed / 0 failed | evidence/EVIDENCE.d/6.md |
| 9 | fix(editor): Draw 页收尾：DFM 按钮几何、就绪流 stderr 与死代码清理 | fix | st/verify-pending · needs-live-verify | f5a2ebd（代码提交；文档/台账随 PR 分支提交） | 48884966887 | 本地 `cargo test --offline` 271 passed / 0 failed（master 270 + 本 PR 净 +1）；CI PR merge-ref 271 passed / 0 failed | evidence/EVIDENCE.d/9.md |
| 10 | bug(editor): 全屏/最大化后 Draw 画布坐标偏移，鼠标位置与绘制落点不一致 | bug | st/verify-pending · needs-live-verify | 335aab1 | 48806000322 | 253 → 255 passed / 0 failed | evidence/EVIDENCE.d/10.md |
| 11 | bug(editor): Draw 图标 tooltip 出现在图标下方并被鼠标遮挡 | bug | st/verify-pending · needs-live-verify | 851c408 | — | 220 passed / 0 failed | evidence/EVIDENCE.d/11.md |
| 12 | bug(editor): 无法重新选中已有图形，9 点缩放手柄无实际作用 | bug | st/verify-pending · needs-live-verify | 5bd4fb9 | — | 246 → 249 passed / 0 failed | evidence/EVIDENCE.d/12.md |
| 13 | feature(i18n): 增加中文界面与运行时语言切换 | feature | st/verify-pending · needs-live-verify | 89d531a | — | 253 passed / 0 failed | evidence/EVIDENCE.d/13.md |
| 14 | feature(ui): 图标偏小，增加图标尺寸/缩放设置 | feature | st/verify-pending · needs-live-verify | 851c408 | — | 220 passed / 0 failed | evidence/EVIDENCE.d/14.md |
| 15 | bug(ui): 捕获、预览、Draw 的显隐与置顶联动不符合预期 | bug | st/verify-pending · needs-live-verify | 851c408 | — | — | evidence/EVIDENCE.d/15.md |
| 16 | bug(capture): 仅 Alt+A 可用，窗口捕获与滚动长截图热键路径不可用 | bug | st/verify-pending · needs-live-verify | 851c408 | — | — | evidence/EVIDENCE.d/16.md |
| 21 | chore(winvis): PR #20 评审遗留非阻塞项（阶段一致性 / 文档漂移 / Saved 遗留路径） | chore | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/21.md |
| 22 | feature(ui): icon size 档位的即时生效 / 预览跟随 / 左轨宽度回灌布局（PR #19 遗留） | feature | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/22.md |
| 26 | chore(editor): PR #23 tooltip 定位遗留观察项（估算偏差 / 未覆盖提示 / 桩红取证） | chore | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/26.md |
| 27 | gap(editor): Shift+箭头 10px 平移未实现，修饰键绑定待拍板（#12 / PR #25 遗留） | feature | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/27.md |
| 29 | refactor(i18n): 残留 Draw 子面与预览标签英文硬编码待补 (#13 follow-up) | refactor | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/29.md |
| 30 | bug(capture): 物理键盘下窗口/滚动热键弹出与滚动拼接复检（#16 / PR #24 遗留） | bug | st/verify-pending · needs-live-verify | bd3e93c | — | 239 passed / 0 failed | evidence/EVIDENCE.d/30.md |
| 31 | refactor(i18n): shell 捕获失败/热键冲突错误框未走资源表且仍为 MessageBoxA (#13 follow-up) | refactor | st/verify-pending · needs-live-verify | 待回签 | — | 待回签 | evidence/EVIDENCE.d/31.md |
| 38 | chore(fmt): 全仓 rustfmt 基线并清零测试模块 erasing_op | chore | st/verify-pending | 21d4a2a | 48892927094 | 271 passed / 0 failed | evidence/EVIDENCE.d/38.md |
| 43 | test(ci): 本机↔CI 测试计数一致性诊断 + parity 守护脚本 | test | st/verify-pending | 87e18b1be29999b8d3902dd4a6fd98e5376dc7a7 | 48994172789 | 278 passed / 0 failed | evidence/EVIDENCE.d/43.md |
| 47 | feat(ui): 预览工具栏跟随 icon_size 档位 + 分档托盘图标（#22 现象 2/4） | feat | st/verify-pending · needs-live-verify | 9823213 | 48855062460 | 268 passed / 0 failed（263 基线 + 新增 5） | evidence/EVIDENCE.d/47.md |
| 48 | chore(editor): 保存路径可见性（FSC_RS_OUT 缺省静默回退临时目录） | chore | st/review · needs-live-verify | 90a5a038040a5ef1dfb021ae3778fbbe48ed804b | — | 278 passed / 0 failed（275 基线 + 新增 3） | evidence/EVIDENCE.d/48.md |
| 49 | chore(i18n): Draw 窗口标题/预览 px 残留硬编码 + 色板提示放置统一 | chore | st/verify-pending · needs-live-verify | 63cb5f0 | 48845186862 | 263 passed / 0 failed（262 基线 + 新增 1） | evidence/EVIDENCE.d/49.md |
| 51 | fix(draw): Ctrl+S 只保存不退出（期望保存成功后关闭 Draw 页） | fix | st/verify-pending · needs-live-verify | 8b46bc9 | — | 243 passed / 0 failed | evidence/EVIDENCE.d/51.md |
| 53 | fix(preview): 预览窗口闲置闪退 0xc0000409（BEX64 subcode 7，abort 类终止） | fix | st/verify-pending · needs-live-verify | 83c3c99 | 48812309196 | 258 passed / 0 failed | evidence/EVIDENCE.d/53.md |
| 71 | fix(preview): 预览信息条去除无依据的对象计数（恒显示「1 个对象」） | fix | st/verify-pending · needs-live-verify | 84cd225 | 48871831812 | 269 passed / 0 failed（268 基线 + 新增 1） | evidence/EVIDENCE.d/71.md |
| 77 | infra(win32): release 链接 Windows GUI 子系统，移除控制台兜底 | infra | st/review · needs-live-verify | 149e69d470d080f5b76ed37fa7c06cd303b76711 | 48974049232 | 278 passed / 0 failed | evidence/EVIDENCE.d/77.md |
| 78 | fix(shell): Draw/预览关闭路径终止整个进程，Ctrl+S 不落盘、Ctrl+C 不复制（P0） | fix | st/review | 3614dfb06d53b01488f0ed143efb32c91f5ad399 | head CI run `48955482802`（build success，rustfmt/clippy/test/assets-privacy gate 全 success） | 275 passed / 0 failed（271 基线 + 新增 4） | evidence/EVIDENCE.d/78.md |
| 83 | test(e2e): Copy 场景选区注入未落在 fitted 位图内 | test | st/review · needs-live-verify | d5077155a73752ac3fd197e7fe91b88d013cc633 | — | 278 passed / 0 failed | evidence/EVIDENCE.d/83.md |
