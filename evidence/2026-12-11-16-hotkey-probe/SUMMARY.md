# #30 热键探针占位 / 派发链路 — 单测与改坏看红证据

对应 issue #30、PR #44 落地的 `--hotkey-probe` 诊断探针；本 SUMMARY 补齐 PIPE-EVID-004 要求的八节结构，并登记本轮为探针三条纯逻辑单测补做的「改坏看红」记录。真机物理键盘投递与滚动拼接仍属人工复检（见文末清单），本会话不伪造实测。

## 1. 环境矩阵

| 项 | 值 |
| --- | --- |
| 主机 | VERENEDES14，Windows 本机，PowerShell 7.6.4，cargo / Rust stable |
| 仓库 worktree | `.worktrees/wt-50`，分支 `fix/50-ledger`，基于 `origin/master` = `c9c4540` |
| 构建 profile | 本机 `cargo test --offline`；独立 `CARGO_TARGET_DIR=.worktrees/target-50`，`RUSTC_WRAPPER=''`、`CARGO_INCREMENTAL=0` |
| 显示 | 系统 DPI 96（100%）；LCID 0x0804（zh-CN） |
| 冷启动 | 单测进程内纯逻辑分支，无 GUI 循环；本会话未驱动探针真实窗口 |

## 2. 被测对象

- `src/probe.rs` 三条不依赖 Win32 桌面的纯逻辑单测：
  - `parse_mode(Option<&str>) -> ProbeMode`：CLI 子命令解析；`None` / 未识别词归 `All`。
  - `classify_register(ok: i32, err: u32) -> OccState`：把 `RegisterHotKey` 返回拆成 `Free` / `Occupied` / `Error(u32)`。
  - `expected_class(mode: i32) -> Option<&'static str>`：已接线捕获模式 → 可枚举 overlay 类名；放大镜等无 overlay 模式返回 `None`。
- 探针入口 `run()`、占位段即注即销、派发段不注册真实热键、看门狗 `WM_CLOSE` 等行为见 `docs/HOTKEY-PROBE.md`。

## 3. 方法

1. 基线：在未改探针逻辑的 `c9c4540` 上跑 `cargo test --offline`，记录通过数。
2. 逐函数临时改坏对应生产分支，确认对应单测变红，抓取原始失败输出。
3. 还原改动，重跑全量 `cargo test --offline` 转绿。
4. 未做：真实物理键盘两组合键投递、真实滚动目标拼接 PNG、占用进程归因（Windows 不回传占用者进程名，属探针限制）。

## 4. 期望与实际

### 4.1 门禁原始输出

- 基线（base `c9c4540`，未打补丁）：

```
test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.49s
```

- 还原后最终绿：

```
test result: ok. 258 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.80s
```

### 4.2 探针三条单测

- `parse_mode_defaults_to_all`：`None` → `All`；`"occupancy"` → `Occupancy`；`"dispatch"` → `Dispatch`；`"garbage"` → `All`。
- `classify_register_maps_os_codes`：`(1, 0)` → `Free`；`(0, ERROR_HOTKEY_ALREADY_REGISTERED)` → `Occupied`；`(0, 5)` → `Error(5)`。
- `expected_class_maps_wired_modes`：窗口/对象 → `FSCaptureWindowOverlay`；矩形 → `FSCaptureRectOverlay`；滚动 → `FSCaptureScrollOverlay`；`0` 与放大镜 → `None`。

### 4.3 改坏看红记录

**改坏 1：`parse_mode` 把 `"dispatch"` 错归 `ProbeMode::All`。**

```
test probe::tests::parse_mode_defaults_to_all ... FAILED
thread 'probe::tests::parse_mode_defaults_to_all' (51524) panicked at src\probe.rs:405:9:
assertion failed: matches!(parse_mode(Some("dispatch")), ProbeMode::Dispatch)
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 257 filtered out; finished in 0.02s
```

**改坏 2：`classify_register` 把注册成功错判为 `Occupied`。**

```
test probe::tests::classify_register_maps_os_codes ... FAILED
thread 'probe::tests::classify_register_maps_os_codes' (58580) panicked at src\probe.rs:411:9:
assertion `left == right` failed
  left: Occupied
 right: Free
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 257 filtered out; finished in 0.01s
```

**改坏 3：`expected_class` 矩形 overlay 类名拼错为 `FSCaptureRectOverlayX`。**

```
test probe::tests::expected_class_maps_wired_modes ... FAILED
thread 'probe::tests::expected_class_maps_wired_modes' (58172) panicked at src\probe.rs:423:9:
assertion `left == right` failed
  left: Some("FSCaptureRectOverlayX")
 right: Some("FSCaptureRectOverlay")
test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 257 filtered out; finished in 0.01s
```

三处改坏均已还原，重跑全量为 258 passed / 0 failed（见 4.1 最终绿）。

### 4.4 探针已记录的 wired 行为（PR #44 台账行）

- 占位判定：5/5 slot `free`、0 occupied、0 error。
- 派发路由：slot 2/3/6 `handler=hit`，对应 `FSCaptureWindowOverlay` / `FSCaptureRectOverlay` / `FSCaptureScrollOverlay` present；slot 5/10 跳过；未产拼接 PNG。

## 5. 偏差

- 测量型偏差：**未取得真机样本**（n=1，无物理键盘投递 / 滚动拼接数据）；单测通过只证明纯逻辑分支，不等于桌面行为已验证（PIPE-IMPL-003）。
- 探针原始 stdout（probe-run1/2/rebase/rebase2/rebase3）出仓未入库；本轮红痕以 4.3 留存的测试原始输出为准。
- OS 占用方进程归因不可得：`RegisterHotKey` 失败只回错误码，不回传占用者进程名，探针不输出「某进程占用」结论。

## 6. 结论

**未通过（待真机物理交互回签）** — 自动可判部分（子命令解析、注册结果分类、overlay 类名映射）已由三条纯逻辑单测固定，并各自经一次「改坏 → 红 → 还原 → 绿」验证有效。物理键盘投递与真实滚动拼接仍按 `docs/HOTKEY-PROBE.md` 人工清单复检；回签前不关 #30。

## 7. 未覆盖与不确定

- 真实 `WM_HOTKEY` 从 OS 到本进程处理函数的投递链路，合成 `keybd_event` 下不闭环，需干净会话 / 物理键盘复检。
- 真实滚动目标一次自动下滚拼接并产出 PNG，本轮未验证。
- 后台占用全局热键的具体进程未定位。
- 探针跨消息循环不持有热键；未实现冲突自动换键（明确不在范围）。

## 8. 证据清单

外部目录（出仓，不入 git）：本轮测试原始输出留存于 agent 会话临时目录，SHA256 如下。

| 文件 | SHA256（前 16 / 后 4） | 用途 |
| --- | --- | --- |
| cargo-test-base-50.log | `E3B0CB4FBA4838C2…06DB` | 基线 258 passed / 0 failed |
| cargo-test-final-50.log | `6832EA5031E67DC7…1C56` | 还原后最终绿 258 passed / 0 failed |
| red-probe-parse.log | `C31E022D2FE39008…9E78` | 改坏 1：`parse_mode` 变红 |
| red-probe-classify.log | `7950369E7C62A7FE…E46F` | 改坏 2：`classify_register` 变红 |
| red-probe-class.log | `9B398C028A2A7B5A…F6D3` | 改坏 3：`expected_class` 变红 |
| 探针人工清单 | `docs/HOTKEY-PROBE.md` | 物理键盘 / 拼接复检步骤与限制说明 |
