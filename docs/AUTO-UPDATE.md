# 自动发布与自动更新

对齐 `abdm-rs` 的发布/更新机制：每次推送 `master` 自动生成时间戳版本、构建安装包与便携包、签名更新清单并发布 GitHub Release；应用内按同一份签名清单自动检查、下载、校验并提示安装。

## 版本号

- 版本号使用中国标准时间（UTC+8）构建时间戳：`<yyyy>.<MMdd>.<HHmmss>`，例如 `2026.1225.181601`；tag 为 `v<version>`。
- Release workflow 在 CI 现算版本，通过 `FSC_RS_RELEASE_VERSION` 注入二进制、`build.rs` 的 PE `VERSIONINFO`、安装包/便携包文件名、release tag 与 `update.json`。
- `Cargo.toml` 的 `version` 只是本地开发构建基线；`src/updater/types.rs::current_version()` 优先读 `FSC_RS_RELEASE_VERSION`，缺失时回退到 `CARGO_PKG_VERSION`。

## 发布工作流（`.github/workflows/release.yml`）

触发：`push` 到 `master` 或手动 `workflow_dispatch`。步骤：

1. 计算唯一的 `v<UTC+8 时间戳>`（若 tag 已存在则逐秒递增），并生成 PE 四段版本号。
2. `cargo fmt --all -- --check`、`cargo clippy --all-targets --locked -- -D warnings`、`cargo test --all-targets --locked`。
3. 以 `FSC_RS_RELEASE_VERSION` 构建 `target\release\fsc-rs.exe`（`--locked`），运行 `scripts/check-release-subsystem.ps1` 校验 GUI 子系统。
4. 安装固定版本 Inno Setup（`choco install innosetup --version=6.7.1`），编译 `installer/fsc-rs.iss` → `dist/fsc-rs-<ver>-setup.exe`，并打包 `dist/fsc-rs-<ver>-portable-x64.zip`。
5. 通过 `python -m pip install --require-hashes --only-binary=:all: -r scripts/requirements-release.txt` 安装哈希锁定的签名依赖（`cryptography==51.0.1`、`cffi==2.1.1`、`pycparser==3.12`），再由 `scripts/generate_update_manifest.py` 读取仓库 secret `UPDATE_SIGNING_KEY`（Ed25519 PKCS#8 PEM）生成：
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
- UI 入口与非模态更新对话框（`src/update_dialog/`）：
  - 更新状态窗口采用运行在 shell 线程上的**非模态原生 Win32 对话框**（无嵌套模态循环），在检查或下载期间不阻塞全局热键与托盘捕获；支持 `Checking` / `Downloading` / `Ready` / `Available` / `UpToDate` / `Failed` 六种视图，遵循 Per-Monitor DPI（`src/dpi.rs`）与系统主题 / 高对比度（`src/theme.rs`）。
  - 对话框实时展示检查/下载进度条（百分比、已下载字节与速率）、发行说明、前往 Release 页面入口，以及失败时的可展开/一键复制错误详情与「重试」按钮。
  - 托盘右键菜单 → **检查更新...**（检查或下载中动态显示「正在检查更新...」或下载进度百分比/字节数）：
    - 若当前空闲或上次失败，立即打开更新对话框并启动手动检查/下载（也可在对话框内点击「重试」）；
    - 若后台或手动检查/下载正在进行，则直接聚焦已有更新对话框并同步实时进度。
  - 后台下载完成后弹出托盘气泡提示（点击气泡可直接打开更新对话框），同时菜单出现 **安装更新 vX**；点击菜单项打开更新对话框的就绪视图，由用户确认「安装并重启」或「稍后」。
  - **预览未保存编辑重启守护**：点击「安装并重启」时，先通过 `preview::try_close_for_exit()` 向已打开的预览窗发送 `WM_CLOSE`；若存在未保存标签且用户取消关闭，则中止安装并保留已就绪安装包；确认关闭后以 `/VERYSILENT /SP- /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /NORESTART` 静默运行 Inno Setup 并退出当前进程等待重启。
- 命令行辅助：
  - `fsc-rs --version` 打印当前编译版本。
  - `fsc-rs --check-update` 只检查（不下载），打印状态并以 0/2 退出，用于发布后冒烟验证。

## 本地验证

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo build --release --locked
pwsh -File scripts/check-release-subsystem.ps1
```

发布后可用 `cargo run -- --check-update` 确认真实 release 的签名清单可被应用校验。