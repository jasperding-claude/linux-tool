# PR Monitor

GitHub Pull Request 与 CI 机器监控桌面软件。

## 开发环境

需要 Rust stable、Node.js 22.12+、npm，以及 Tauri 2 在当前平台所需的系统依赖。

## 启动

```bash
npm --prefix ui ci
npx tauri dev --config src-tauri/tauri.conf.json
```

## 检查

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build
npx tauri build --no-bundle --config src-tauri/tauri.conf.json
```
