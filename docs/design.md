# 总体设计

## 目标
在 Mac 上看到所关注仓库的 PR 及其 CI 执行过程，并远程看到自托管 runner 机器的状态与资源占用，最终将两者关联：某个 PR 的 job 正在哪台机器上跑、占了多少资源。

## 当前假设（待用户确认）
1. CI 机器为 Linux，1 至数台，runner 直接安装在机器上，不是 K8s。
2. Mac 能 SSH 到 CI 机器。
3. 使用 github.com。
4. 软件只读，不提供重跑、重启等操作。

假设 1、2 只影响第二阶段及以后；假设 3 通过可配置的 API base URL 预留余地。

## 架构
```
Mac 桌面应用 (Tauri 2)
 ├─ ui            React 界面，仅通过 Tauri command/event 取数
 ├─ src-tauri     托盘、系统通知、钥匙串、SSH 子进程
 └─ crates/core   GitHub 客户端、轮询、状态汇总、通知判定
       │ HTTPS → GitHub REST API
       │ SSH 本地端口转发
       ▼
CI 机器: crates/agent (systemd 服务，只监听 127.0.0.1)
 ├─ 整机 CPU / 内存 / 磁盘 / 网络 / 负载
 ├─ runner 状态及 job 进程树占用
 └─ 24 小时环形历史
```

## 关键决定
| 决定 | 理由 |
|---|---|
| 轮询而非 webhook | Mac 通常没有公网地址 |
| 条件请求（ETag） | 已认证请求返回 304 时不消耗主速率限额 |
| 第一阶段以 Actions API 为主 | 官方文档对细粒度 Token 能否访问 Checks API 说法不一，不能作为硬依赖 |
| 调用系统 `ssh` 做转发 | 复用用户的 `~/.ssh/config`、密钥和跳板机 |
| agent 保存历史 | Mac 休眠或离线时数据不中断 |
| 核心逻辑独立于 Tauri | 可在 Linux 上完整测试 |

## 阶段
### 第一阶段：PR 监控
见 [tasks/phase-1.md](tasks/phase-1.md)。

### 第二阶段：远程机器监控（概要，开工前另出详细规格）
- agent 每 2 秒采样，历史按 10 秒聚合，保留 24 小时。
- 接口草案：`GET /v1/health`、`/v1/snapshot`、`/v1/history?from=&to=`、`/v1/stream`（SSE）。
- 从 runner 安装目录的 `.runner` 读取名称；通过 `Runner.Listener`、`Runner.Worker` 进程判断离线、空闲、执行中。
- job 占用为 `Runner.Worker` 及其所有子孙进程之和。
- 即使只监听本机也要求随机 token，避免机器上其他用户读取。
- 桌面端管理 SSH 子进程：断线退避重连、退出时清理，不关闭主机密钥校验。

### 第三阶段：关联与历史
- 以 GitHub job 的 `runner_name` 关联 agent 的 runner 名称；重名时结合仓库/组织地址区分，仍有歧义则显示「无法确定」。
- 按 job 起止时间切出资源曲线；容器 job 通过 cgroup 单独统计。
- 告警：磁盘、内存、runner 掉线，需持续一段时间才触发，避免抖动。

### 第四阶段：打包发布
- macOS arm64/x64 安装包；Linux x64/arm64 agent 与 systemd 安装脚本。

## 已知限制
- 公开 REST API 不提供运行中 job 的实时日志，只显示 step 进度；日志在 job 完成后获取。
- 部分事件（如 `pull_request_target`）的 run 可能不以 PR head SHA 记录，第一阶段不保证覆盖。
- 第三方 CI 的 check run 不在第一阶段范围内。
- 自用版本未签名，macOS 首次打开需手动放行。
