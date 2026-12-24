# 在 Mac 上安装

需要 macOS 11 或更新的版本。

## 从 Release 安装
1. 在 GitHub 的 Releases 页面下载安装包：Apple 芯片选 `PR-Monitor-<版本>-arm64.dmg`，Intel 芯片选 `PR-Monitor-<版本>-x64.dmg`。在「关于本机」中可以看到芯片类型。
2. 同时下载 `SHA256SUMS`，在下载目录核对安装包。显示 `OK` 才继续：

   ```bash
   shasum -a 256 --ignore-missing -c SHA256SUMS
   ```
3. 打开 `.dmg`，把 PR Monitor 拖入「应用程序」。

### 首次打开
安装包没有经过 Apple 公证，所以第一次打开会被 macOS 拦下：

1. 双击打开，在提示中选择「完成」，不要选「移到废纸篓」。
2. 打开「系统设置 → 隐私与安全性」，在页面下方找到 PR Monitor，点击「仍要打开」，然后确认。

只需要做一次。这只放行这一个应用，**不要**为此全局关闭 Gatekeeper。

macOS 14 及更早的版本，也可以按住 Control 点击应用，再选择「打开」。

## 自己构建
在自己的 Mac 上构建的应用不会被拦下。需要 Xcode 命令行工具和 [mise](https://mise.jdx.dev)，在仓库目录依次执行：

```bash
mise install
```
```bash
mise exec -- packaging/mac/build.sh
```

首次构建需要几分钟，结束时打印 `.dmg` 的路径，在 `dist` 目录中。

## 允许通知
首次发送通知时，macOS 会询问是否允许。可以在应用的「设置」中点击「发送测试通知」确认。没有看到时，检查「系统设置 → 通知 → PR Monitor」，以及是否开启了专注模式。

## 升级
退出应用，用新版本覆盖「应用程序」中的旧版本。设置和 Token 会保留。由于没有正式签名，升级后 macOS 可能再次询问是否允许访问钥匙串，选择「始终允许」。

## 卸载
1. 在应用的「设置」中选择「移除 Token」，然后退出应用。
2. 把 PR Monitor 移到废纸篓。
3. 设置保存在这个目录，可以一并删除：

   ```text
   ~/Library/Application Support/dev.prmonitor.desktop
   ```
