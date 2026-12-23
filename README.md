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

关闭窗口后软件会留在菜单栏继续监控，从菜单栏图标选择“退出 PR Monitor”才会结束。

macOS 上用 `tauri dev` 启动时，系统通知显示在“终端”名下，需要允许“终端”发送通知。
