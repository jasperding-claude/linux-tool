# PR Monitor

GitHub Pull Request 与 CI 机器监控桌面软件。

## 开发环境

需要 Rust stable、Node.js 18+、npm，以及 Tauri 2 在当前平台所需的系统依赖。Linux 环境请先安装 Tauri 官方文档列出的 WebKitGTK 与 GTK 开发库。

## 启动

```bash
npm --prefix ui install
npm --prefix ui run dev
cargo tauri dev --manifest-path src-tauri/Cargo.toml
```

## 检查

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build
```
