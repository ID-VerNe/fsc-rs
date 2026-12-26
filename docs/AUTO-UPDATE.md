# 自动发布与自动更新

对齐 `abdm-rs` 的发布/更新机制：每次推送 `master` 自动生成时间戳版本、构建安装包与便携包、签名更新清单并发布 GitHub Release；应用内按同一份签名清单自动检查、下载、校验并提示安装。

## 版本号

- 版本号使用中国标准时间（UTC+8）构建时间戳：`<yyyy>.<MMdd>.<HHmmss>`，例如 `2026.1225.181601`；tag 为 `v<version>`。
- Release workflow 在 CI 现算版本，通过 `FSC_RS_RELEASE_VERSION` 注入二进制、`build.rs` 的 PE `VERSIONINFO`、安装包/便携包文件名、release tag 与 `update.json`。
- `Cargo.toml` 的 `version` 只是本地开发构建基线；`src/updater/types.rs::current_version()` 优先读 `FSC_RS_RELEASE_VERSION`，缺失时回退到 `CARGO_PKG_VERSION`。

## 发布工作流（`.github/workflows/release.yml`）

触发：`push` 到 `master` 或手动 `workflow_dispatch`。步骤：

1. 计算唯一的 `v<UTC+8 时间戳>`（若 tag 已存在则逐秒递增），并生成 PE 四段版本号。
2. `cargo fmt --all -- --check`、`cargo clippy --all-targets --locked`、`cargo test --all-targets --locked`。
3. 以 `FSC_RS_RELEASE_VERSION` 构建 `target\release\fsc-rs.exe`，运行 `scripts/check-release-subsystem.ps1` 校验 GUI 子系统。
4. 用 Inno Setup 编译 `installer/fsc-rs.iss` → `dist/fsc-rs-<ver>-setup.exe`，并打包 `dist/fsc-rs-<ver>-portable-x64.zip`。
5. `scripts/generate_update_manifest.py` 读取仓库 secret `UPDATE_SIGNING_KEY`（Ed25519 PKCS#8 PEM）生成：
   - `SHA256SUMS`（安装包 + 便携包）
   - `SHA256SUMS.sig`（对 `fsc-rs release <version>\n<sums>` 的 Ed25519 签名，Base64）
   - `update.json`（schema=1，含版本、release 页面、notes、installer 元数据与 signed 块）
6. 发布 GitHub Release，资产包括安装包、便携包、`SHA256SUMS`、`SHA256SUMS.sig`、`update.json`，并对二进制做 build provenance attestation。

仓库 secret 已配置 `UPDATE_SIGNING_KEY`；对应公钥嵌入 `src/updater/feed.rs::EMBEDDED_PUBLIC_KEY_B64`。轮换密钥时必须同时更新仓库 secret 与嵌入公钥。

## 应用内自动更新（`src/updater/`）

- 启动 8 秒后自动检查一次，之后每 6 小时检查；自动下载默认开启，24 小时内最多自动下载一次；下载失败后 30 分钟自动重试一次。
- 更新发现与校验（`feed.rs`）：
  1. 优先请求 `https://github.com/ID-VerNe/fsc-rs/releases/latest/download/update.json`。
  2. 仅当 manifest 不可用（网络错误/非 2xx）才回退 GitHub latest release API；回退仍强制下载并验证 `SHA256SUMS` + `SHA256SUMS.sig`，再取安装包 SHA-256。
  3. 签名或清单完整性校验失败直接报错，绝不回退到未签名数据。
- 下载（`download.rs` + `http.rs`）：通过 Windows WinHTTP 发出请求，遵循系统代理/PAC 与系统证书；先写 `.part`，校验大小与 SHA-256 后原子重命名到 `%LOCALAPPDATA%\fsc-rs\updates`；已校验的同版本安装包直接复用；清理旧安装包和残留 `.part`。
- 调度状态保存在 `%LOCALAPPDATA%\fsc-rs\update-state.json`（上次检查/下载时间、重试状态）。
- UI 入口：
  - 托盘右键菜单 → **检查更新...**（手动检查并下载；已就绪时弹窗询问是否立即安装）。
  - 后台下载完成后弹出托盘气泡提示，菜单出现 **安装更新 vX**；点击后以 `/VERYSILENT /SP- /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /NORESTART` 静默运行 Inno Setup，并退出当前进程等待安装器重启新版本。
- 命令行辅助：
  - `fsc-rs --version` 打印当前编译版本。
  - `fsc-rs --check-update` 只检查（不下载），打印状态并以 0/2 退出，用于发布后冒烟验证。

## 本地验证

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets
cargo test --all-targets
cargo build --release --locked
pwsh -File scripts/check-release-subsystem.ps1
```

发布后可用 `cargo run -- --check-update` 确认真实 release 的签名清单可被应用校验。