> 开关登记表（PIPE-FLAG-007）：每个开关一行，六列固定，列名不得改写。
> `status` 只取 `active`（在用）、`graduated`（已转正）、`removed`（已删除）。
> 到期前 7 天由周度巡检开 `type/chore` issue 提醒 owner；到期当天仍为 `active` 判不符合（PIPE-FLAG-008）。

| flag | owner | issue | due | default | status |
|---|---|---|---|---|---|
| `icon_size` | `VerNe` | `#14` | `2027-02-09` | `Small (16)` | `active` |
| `--hotkey-probe` | `VerNe` | `#30` | `2027-03-11` | `off` | `active` |

> 行为说明（issue #22）：`icon_size` 选档后**即时生效**——主面板、Draw 左轨按钮与画布可用宽、托盘图标当帧跟随，无需重启；档位仍持久化到 fsc.db，下次启动回填。默认 `Small (16)` 与基线观感等价。

## 环境变量

### `FSC_RS_DEBUG_DUMP`（默认关闭）

- **作用**：控制捕获完成后是否额外落盘一份调试 PNG（实现见 `src/shell/output.rs`）。
- **默认值**：关闭。仅当显式设为真值（`1`、`true`、`yes`、`on`，忽略首尾空白与大小写）时启用；未设置、空值或其它值均不写盘。
- **落盘路径**：启用后优先写入非空 `FSC_RS_OUT` 指定路径，未设置或为空白时回退到 `%TEMP%\fsc-rs-capture.png`。

### `FSC_RS_OUT`（issue #48）

- **是否仍支持**：是。仅作为显式覆盖（自动化 harness / e2e 直存钩子）保留，不作为日常保存路径。
- **优先级**：非空 `FSC_RS_OUT` > 上次保存目录（仅作为下次对话框初始目录）> 对话框默认目录；环境变量未设置、为空字符串或纯空白时一律视为未设置（不产生空路径）。
- **缺省行为**：编辑器（Draw 页）与预览窗保存均默认弹出 Win32 另存为对话框；对话框取消则不落盘、保持窗口打开。此前缺省静默回退进程临时目录 PNG 的行为已移除，不再有「存进 temp」的无声落点。保存成功后回写所选路径父目录，下次对话框初始目录取该目录。
- **可见回显**：直存或对话框选定后，动作列状态条显示实际写入路径（`status.saved_to`，中英双语）；对话框取消显示「保存已取消」（`status.save_cancelled`）。
- **与 `FSC_RS_DEBUG_DUMP` 的关系**：捕获后仅在 `FSC_RS_DEBUG_DUMP` 启用时才会使用 `FSC_RS_OUT` 写调试 PNG；默认情况下即使设置了 `FSC_RS_OUT` 也不会在捕获阶段自动写调试 PNG。

### 其它诊断与构建环境变量

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `FSC_RS_TRACE` | 未设置 | 设为任意值即开启 shell、preview、overlay、Draw 的 stderr 追踪日志 |
| `FSC_RS_PROBE_OPEN` | `1`（开启） | 设为 `0` 时在 `--hotkey-probe` 中跳过 overlay 打开检查（等价于 `--no-open-overlay`） |
| `FSC_RS_FREEZE_DIAG` | 未设置 | 设为任意值即输出桌面冻结抓帧（`src/capture/mod.rs`）诊断日志 |
| `FSC_RS_RELEASE_VERSION` | 编译期可选 | CI 发布构建注入 `<yyyy>.<MMdd>.<HHmmss>` 版本号；未设置时回退 `Cargo.toml` 的 `CARGO_PKG_VERSION` |
