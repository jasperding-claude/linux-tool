# PR Monitor

在 Mac 菜单栏监控 GitHub Pull Request 的 CI 执行情况，以及运行这些 CI 的 Linux 机器。

![PR 列表](docs/images/pull-requests.png)
![job 所在的机器与资源曲线](docs/images/job.png)

## 功能
- **PR**：自动发现所关注仓库的新 PR，显示 workflow、job、step 的状态与耗时，job 结束后可查看日志。
- **Actions**：显示所监控仓库最近的全部运行，包括推送、手动触发、定时任务和发布，每个仓库最多 30 条。
- **CI 机器**：通过 SSH 查看 CPU、内存、磁盘、网络、容器占用和最近 24 小时曲线，以及每个 runner 是空闲还是正在执行。
- **关联**：PR 中的 job 显示它在哪台机器上运行、占用了多少资源。
- **通知**：新 PR、CI 开始、需要处理、失败、通过；不属于 PR 的 Action 失败或通过；磁盘将满、内存不足、runner 停止、机器失联。每一类都可以关闭。

PR 监控和机器监控可以只用其中一项。

## 安装
1. 在 Mac 上安装应用：[docs/install-mac.md](docs/install-mac.md)
2. 需要监控机器时，在每台 CI 机器上安装 agent：[docs/agent.md](docs/agent.md)

## 首次使用
1. 打开应用，输入 GitHub Token，然后从列表中勾选要监控的仓库，也可以手动输入（`owner/repo` 或 GitHub 链接）。之后你在 GitHub 上新建的仓库会自动加入监控，可以在设置中关闭。
2. 切换到「机器」页，添加 CI 机器的 SSH 目标。先在终端用 `ssh <目标>` 登录一次，确认主机指纹并且不需要输入密码。

关闭窗口后应用留在菜单栏继续监控，从菜单栏图标选择「退出 PR Monitor」才会结束。退出后不会收到任何通知。

### Token 权限
建议使用细粒度 Token，并且只授予只读权限。想自动监控新建的仓库，Repository access 需选 All repositories；否则可以只选要监控的仓库。

| 权限 | 级别 |
|---|---|
| Pull requests | Read-only |
| Actions | Read-only |
| Metadata | Read-only（自动包含） |

## 隐私与安全
- 数据只在你的 Mac、GitHub 和你自己的 CI 机器之间传输，没有任何中转服务器或统计上报。
- Token 只保存在 macOS 钥匙串中，不会发送到 CI 机器。
- 对 GitHub 只读，不会重跑、取消或合并。
- agent 以专用的低权限用户运行，不监听网络端口，没有能改变机器状态的指令，也不读取 runner 的凭据文件。

## 已知限制
- 只支持 github.com 和 GitHub Actions，不含第三方 CI。
- 运行中的 job 只能看到 step 进度，日志要等 job 结束（GitHub API 的限制）。
- 容器占用按机器统计，无法确定属于哪个 job；只支持 cgroup v2 的机器。
- 历史只保存在 agent 的内存中，最多 24 小时，重启 agent 后清空。
- 安装包没有经过 Apple 公证，首次打开需要手动放行。

## 开发
Rust 和 Node.js 的版本由 [mise](https://mise.jdx.dev) 管理，写在 `mise.toml` 中，CI 也使用同样的版本。另外需要 [Tauri 2 的系统依赖](https://v2.tauri.app/start/prerequisites/)。

```bash
mise install
```

以下命令假定已在 shell 中[激活 mise](https://mise.jdx.dev/getting-started.html)；没有激活时，在命令前加 `mise exec --`。

```bash
npm --prefix ui ci
```
```bash
npm --prefix ui run tauri dev
```

- 用 `tauri dev` 启动时，macOS 把通知显示在「终端」名下。
- 调试构建可用环境变量 `PR_MONITOR_API_URL` 指向本机的模拟 GitHub 服务。
- 升级 Rust 或 Node.js：修改 `mise.toml` 并提交，CI 会用新版本运行全部检查。
- 架构见 [docs/design.md](docs/design.md)，协作约定与必须通过的检查见 [AGENTS.md](AGENTS.md)，发布步骤见 [docs/release.md](docs/release.md)。

## 许可证
[MIT](LICENSE)。安装包中的第三方组件及其许可证见包内的 `THIRD-PARTY-LICENSES`。
