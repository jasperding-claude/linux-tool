# 在 CI 机器上安装 agent

agent 是一个只读的小程序：采集整机资源和 runner 状态，保留最近 24 小时历史，供 Mac 应用通过 SSH 读取。它不监听网络端口，不能改变机器状态，也不读取 runner 的凭据文件。

## 要求
- 带 systemd 的 Linux，内核 4.18 及以上，x86_64 或 arm64。
- 你的 Mac 能用密钥 SSH 登录这台机器。
- 安装时需要 root 权限；运行时使用专用的低权限用户。

## 安装
在 GitHub 的 Releases 页面下载与机器架构一致的压缩包（`uname -m` 显示 `aarch64` 时选 `arm64`）和 `SHA256SUMS`，放到 CI 机器的同一目录，核对后解压。以 x86_64 为例：

```bash
sha256sum --ignore-missing -c SHA256SUMS
```
```bash
tar xzf pr-monitor-agent-*-x86_64.tar.gz
```

进入解压出的目录安装，把 `alice` 换成 Mac 登录这台机器所用的用户：

```bash
sudo ./install.sh ./pr-monitor-agent --user alice
```

还没有 Release 时，可以在 Linux 上自己构建同样的压缩包（需要 [mise](https://mise.jdx.dev)、`musl-tools` 和 `binutils`），结果在 `dist` 目录中：

```bash
mise install
```
```bash
mise exec -- rustup target add x86_64-unknown-linux-musl
```
```bash
mise exec -- packaging/agent/package.sh x86_64-unknown-linux-musl
```

脚本会创建用户 `pr-monitor-agent` 和组 `pr-monitor`，把 `alice` 加入该组，登记正在运行的 runner，启动服务并打印当前状态。脚本不下载任何内容，也不修改 SSH 配置。

`alice` 需要**重新登录 SSH** 才能获得组权限。如果用了 SSH 连接复用（`ControlMaster`），先在 Mac 上断开旧连接：

```bash
ssh -O exit <SSH 目标>
```

在 Mac 上确认能连上（看到以 `PR-MONITOR-AGENT/1` 开头的输出即为正常，按 Ctrl+C 退出）：

```bash
ssh <SSH 目标> pr-monitor-agent connect
```

之后在应用的「机器」页添加这个 SSH 目标。端口、密钥和跳板机写在 Mac 的 `~/.ssh/config` 中。

## 登记 runner
安装时会自动登记正在运行的 runner。之后新增了 runner，或安装时它没有运行：

```bash
sudo pr-monitor-agent runner scan
```
```bash
sudo pr-monitor-agent runner add /home/runner/actions-runner
```

`runner list` 查看，`runner remove <目录>` 移除。修改在 10 秒内生效。未登记但正在运行的 runner 也会显示，只是没有名称。

## 升级
下载并解压新版本，在新目录中重新执行安装命令。登记信息会保留；最近 24 小时的历史只在内存中，会清空。

## 卸载
```bash
sudo ./uninstall.sh
```

移除服务、程序、登记信息、专用用户和组，不影响你的 SSH 账号和 runner。

## 排错
| 现象 | 处理 |
|---|---|
| 应用提示「未安装 agent」 | SSH 非交互登录的 `PATH` 中没有 `/usr/local/bin`。用 `ssh <目标> 'echo $PATH'` 检查 |
| 服务未运行（退出码 10） | `systemctl status pr-monitor-agent`，日志见 `journalctl -u pr-monitor-agent -n 100` |
| 没有权限（退出码 11） | 用 `id` 确认当前用户在 `pr-monitor` 组；加入后须重新登录 |
| runner 状态未知 | `/proc` 以 `hidepid` 挂载，agent 看不到其他用户的进程 |
| job 占用偏低 | 容器中的进程不计入 job，见机器页的「机器上的容器」 |
| 不支持容器统计 | 机器使用 cgroup v1，较新的发行版默认使用 v2 |

在 CI 机器上查看 agent 当前看到的内容：

```bash
pr-monitor-agent status
```
