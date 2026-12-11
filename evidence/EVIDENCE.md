# 实测台账（PIPE-EVID-003）

每条实测一行；原始日志 / 截图不入库（PIPE-EVID-005），证据定位到 SUMMARY 与原始文件 SHA256。

| date | issue | pr | commit | profile | device | samples | metric | expected | actual | deviation | scene | conclusion | evidence | agent |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 2026-12-11 | #16 | #24 | f4d955e | release | Windows 本机多显示器 7680×1600@(-2560,0) | 3 | 热键 slot 注册结果 | 5 个 assigned slot 注册成功、mods/vk 与 fsc.db 解码一致 | 5/5 `registered=true`；slot2 mods=0x05 vk=0x41，slot6 mods=0x07 vk=0x41 | 无 | 冷启动 slot 表 + WM_HOTKEY 到达打点 | 注册链路正常，注册不是失败点 | evidence/2026-12-11-16-hotkey-chain/SUMMARY.md；e2e-app-stdout.txt SHA256 `25FE3F13…B34`；e2e-app-stderr.txt `2588735F…C0` | impl-16 / s_000ZxNbK1a2 / subagent(parent=38459684665625346) |
| 2026-12-11 | #16 | #24 | f4d955e | release | 同上 | 3 | 面板路由窗口/对象捕获 | 弹出窗口/对象选择层并出预览图 | 层弹出，`accepted 1584x787`，PNG 26295 B / 6569 非黑像素 | 无 | 面板 cmd=2 经 WM_USER_FSC_PANEL 直投 | 窗口/对象 overlay 创建、前台、出图链路打通 | SUMMARY.md；e2e-case3a.png SHA256 `FCB42F87…B37`（1584×787） | impl-16 / s_000ZxNbK1a2 / subagent(parent=38459684665625346) |
| 2026-12-11 | #16 | #24 | f4d955e | release | 同上 | 3 | 面板路由滚动捕获 | 弹出滚动选择层 | 滚动层 `FSCaptureScrollOverlay` 出现；合成输入下拼接 PNG 未产出 | 合成输入无真实滚动手势，目标点击被判定 `capture cancelled`，拼接未闭环 | 面板 cmd=6 经 WM_USER_FSC_PANEL 直投 | 滚动 overlay 可弹出；拼接交互待真实键盘/干净会话复检 | SUMMARY.md；e2e-app-stdout.txt `25FE3F13…B34` | impl-16 / s_000ZxNbK1a2 / subagent(parent=38459684665625346) |
| 2026-12-11 | #16 | #24 | f4d955e | release | 同上 | 3 | 全局热键 WM_HOTKEY 投递 | 两组合键到达进程并分发对应 mode | 未收到 `WM_HOTKEY`（stderr 无到达打点）；两 overlay 均未弹出 | 合成 SendInput 下热键未投递；后台占用方进程未逐一排查，卡点在 OS 投递/占用方层 | Case1 Alt+Shift+A / Case2 Ctrl+Alt+Shift+A | 热键投递未闭环；非本 PR overlay 创建/前台缺陷，需干净会话/物理键盘复检 | SUMMARY.md 第 5、7 节；e2e-app-stderr.txt `2588735F…C0` | impl-16 / s_000ZxNbK1a2 / subagent(parent=38459684665625346) |
