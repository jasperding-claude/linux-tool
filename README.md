# PR Monitor

GitHub Pull Request 与 CI 机器监控桌面软件。

## 开发环境

需要 Rust stable、Node.js 22.22.2+、24.15.0+ 或 26+、npm，以及 Tauri 2 在当前平台所需的系统依赖。

## 启动

```bash
npm --prefix ui ci
npm --prefix ui run tauri dev
```

构建桌面应用（不打包安装程序）

```bash
npm --prefix ui run tauri -- build --no-bundle
```

开发版可用环境变量 `PR_MONITOR_API_URL` 指向本机的模拟 GitHub 服务（仅调试构建有效）。
