# 第二阶段：远程机器监控

完成标准：在 Mac 上添加一台能 SSH 登录的 Linux CI 机器后，能看到它的实时资源、最近 24 小时曲线，以及每个 runner 是未运行、空闲还是执行中、当前 job 占用多少 CPU 和内存。断网或合盖后自动恢复，断开期间的历史不丢失。

顺序：P2-01 → 02 → 03 → 04 → 05 → 06 → 07

本阶段**不含**：PR 与机器的关联、按 job 起止时间切出的曲线、容器 job 统计、资源告警（第三阶段）；发布安装包（第四阶段）。

---

## 总体方式

```
Mac 桌面应用                             CI 机器
core::machines ── 启动系统 ssh 子进程 ──▶ pr-monitor-agent connect
      ▲                                        │ 转发标准输入输出
      └──────── 每行一条 JSON ◀────────────────┤
                                               ▼
                               /run/pr-monitor-agent/agent.sock
                               pr-monitor-agent serve（systemd 常驻，采样并保存历史）
```

**不使用 HTTP 和端口转发**（替代 `design.md` 早期草案）。桌面端通过 `ssh <主机> pr-monitor-agent connect` 直接读写标准输入输出。理由：
- 两端都不监听网络端口，没有端口冲突，Mac 上的其他程序也无法借用转发端口。
- 身份由 SSH 登录和 socket 的用户组权限决定，不需要另外生成、传递和保存 token。

agent 只读：协议中没有任何能改变机器状态的请求。

## runner 的事实依据
公开文档没有正式说明，以下在 GitHub 托管 runner（运行同一套 runner 程序）上实测确认：
1. 监听进程命令行首项是 `<安装目录>/bin/Runner.Listener` 的绝对路径，`comm` 为 `Runner.Listener`；普通用户可从 `/proc/<pid>/cmdline` 读到。
2. 执行 job 时，`<安装目录>/bin/Runner.Worker` 是 Listener 的子进程，job 的步骤是 Worker 的子孙进程。
3. 安装目录中的 `.runner` 是 JSON，权限 644。

仍属推断，实现须兼容，并由用户在自建 runner 上验收：
- 托管 runner 的字段首字母大写（`AgentName`），自建 runner 据了解为小写（`agentName`、`gitHubUrl`、`workFolder`）：字段名不区分大小写；缺少 `gitHubUrl` 时为 `null`；文件开头可能有 UTF-8 BOM。
- runner 自动更新后，程序可能位于 `bin.<版本>` 目录：首项的上级目录名为 `bin` 或以 `bin.` 开头都算，其上一级是安装目录。

同目录的 `.credentials`、`.credentials_rsaparams` 含有凭据，**任何情况下都不得读取**。

---

## P2-01 协议（`crates/protocol`）
只含数据结构和编解码，供 agent 与 `core` 共用；不依赖 Tauri、tokio。

**帧格式**：UTF-8，每行一条 JSON，以 `\n` 结尾。单行上限 4 MiB，超出即断开连接。读取方忽略未知字段；未知消息类型忽略但不断开。

**agent → 桌面**
| 类型 | 内容 |
|---|---|
| `hello` | `protocol`（当前为 1）、agent 版本、主机名、启动 ID（agent 每次启动随机生成）、agent 当前时间、CPU 核数、内存总量、采样间隔 |
| `sample` | 一次采样，见 P2-02、P2-03 |
| `history` | 对应 `request_id` 的历史结果 |
| `error` | 对应 `request_id` 的错误码：`invalid_request`、`busy` |

**桌面 → agent**
| 类型 | 内容 |
|---|---|
| `get_history` | `request_id`、`from`、`to`、`max_points`（1–2000） |

- `connect` 首先输出固定的前导行 `PR-MONITOR-AGENT/1`，随后才是 `hello`。桌面端跳过前导行之前的内容（登录脚本可能输出文字），但最多 64 KiB，超出则报「不是 agent 的输出」。
- 主协议版本不同：不解析后续消息，状态为「版本不兼容」，并指出应升级哪一端。
- 时间一律为 UTC 毫秒整数；字节数为整数；CPU 用量以「核」为单位的小数表示（1.0 = 占满一个核）；无法取得的值为 `null`，**不得用 0 代替**。

**必测**：每种消息往返；未知字段与未知类型；超长行；前导行前有杂讯、始终没有前导行；非 UTF-8 与半行输入。

## P2-02 整机采样（`crates/agent`）
- 数据直接读自 `/proc` 与 `statvfs`。根路径可注入，测试使用夹具目录，不依赖运行测试的机器。
- 每 2 秒采样一次，用单调时钟计算间隔。

| 指标 | 来源与定义 |
|---|---|
| CPU | `/proc/stat`，忙 = 总量 − idle − iowait；`guest` 已含在 `user` 中，不重复计算。另给出 iowait、steal |
| 内存 | `/proc/meminfo`，已用 = `MemTotal − MemAvailable`；另给出 swap 已用与总量 |
| 负载 | `/proc/loadavg` 的 1、5、15 分钟值 |
| 网络 | `/proc/net/dev`，每秒收发字节。排除 `lo` 及虚拟接口（在 `/sys/devices/virtual/net` 下），避免容器流量重复计算；从属于另一块物理网卡的接口（部分云主机的 VF）同样排除 |
| 磁盘空间 | `/proc/self/mountinfo` 中由块设备支持的挂载及 ZFS、btrfs；同一文件系统只列一次。每 30 秒更新。可用量取非特权用户可用的 `f_bavail`，使用率按 `已用 /（已用 + 可用）` 计算，与 `df` 一致 |
| 磁盘 IO | `/proc/diskstats`，每秒读写字节，只计整盘，不计分区、loop、dm、md |

- 首次采样没有基准，速率类指标为 `null`。计数器变小（回绕、重置、网卡重建）时该项本次为 `null`。
- 网络文件系统（NFS、CIFS、FUSE 等）不统计，因为 `statvfs` 可能长时间阻塞。`statvfs` 在独立线程执行，超过 5 秒则该挂载为 `null`，不影响其他指标；上一次未返回时不再为它新开线程。
- 只读映像（squashfs、erofs、iso9660、udf）不列出，因为它们总是满的。
- 任一数据源读取或解析失败只影响对应指标，不得使 agent 退出。

**必测**：每个指标的计算；首次采样；计数器变小；字段缺失与格式异常；虚拟网卡与重复挂载的排除；`statvfs` 卡住。

## P2-03 runner 与 job 占用（`crates/agent`）

**登记**：agent 以专用的低权限用户运行，通常无权进入 runner 的主目录。因此由 root 执行一次登记，把名称和路径写入 agent 配置，常驻进程只需读取 `/proc`。
- `pr-monitor-agent runner add <目录>`：读取 `.runner`，保存名称、GitHub 地址、目录。同一目录再次添加则更新。
- `pr-monitor-agent runner list`、`runner remove <目录>`。
- `pr-monitor-agent runner scan`：从 `/proc` 中正在运行的 `Runner.Listener` 找出目录，逐一登记并打印结果。没有找到 runner 时返回 0，读写出错返回非零；个别 `.runner` 读不到时登记目录、名称留空，并给出警告。
- 配置为 `/etc/pr-monitor-agent/config.json`，权限 0644，原子写入；`--config <路径>` 可改。
- 登记变更后，常驻进程在 10 秒内生效，无需重启。
- 发现正在运行但未登记的 `Runner.Listener` 时，仍以「未登记」列出其目录并照常统计。

**状态**
| 状态 | 条件 |
|---|---|
| `not_running` | 找不到该目录的 `Runner.Listener` |
| `idle` | 有 Listener，没有 Worker |
| `busy` | 有 Listener 或残留的 Worker，且 Worker 在运行 |

「空闲」只表示本机进程在运行，不代表它已连上 GitHub；界面须据此措辞。

**归属**：以 `/proc/<pid>/stat` 的父进程关系建树，`Runner.Worker` 及其所有子孙属于该 job。进程以 `(pid, starttime)` 识别，防止 pid 复用。曾属于该 job、后来被收养到其他父进程的进程继续计入，直到它退出或 job 结束。`comm` 可能含空格和括号，须从最后一个 `)` 之后解析。

**指标**
- CPU：对 job 内所有进程累加 `utime + stime + cutime + cstime`，取两次采样之差。包含 `cutime/cstime` 是为了不漏掉两次采样之间已结束的短命进程（如编译器）；差值为负时按 0 计。新加入的进程只计算首次看到之后的增量，若其启动时间晚于上次采样则从 0 计。
- 内存：各进程 RSS 之和。共享内存会重复计算，界面标为「约」。
- 进程数；job 开始时间取 Worker 的启动时间。
- job 在 Docker 容器中的进程不在此进程树内，本阶段不计入。界面须注明。

若 `/proc` 以 `hidepid` 挂载，导致看不到其他用户的进程，`sample` 中标出 `processes_restricted`，界面说明原因，不得显示成「未运行」。

**必测**：三种状态；多个 runner 同时执行；子孙进程、被收养进程、pid 复用；短命进程的 CPU；`comm` 含 `) (`；采样过程中进程消失；带 BOM 的 `.runner`；登记、更新、移除；未登记的 runner；`hidepid`；确认从不打开 `.credentials*`；`bin.<版本>` 目录；字段名大小写。CI 中另对真实 runner 执行 `runner scan` 和 `status`，须识别为 `busy`。

## P2-04 agent 服务（`crates/agent`）
命令：`serve`、`connect`、`status`（在本机打印一次可读的当前状态，便于排错）、`runner …`、`--version`。

**历史**
- 每 10 秒聚合为一点，保留 24 小时（8640 点），仅存内存；agent 重启后丢失。重启、停机期间留空，不插值。
- 整机：CPU、内存、网络、磁盘 IO 各存平均值与最大值，磁盘使用率存最后一个值。
- 每个 runner：状态、CPU 平均值与最大值、内存最大值。
- 聚合边界按系统时间对齐。系统时间被调整时不得崩溃，也不得产生重复或倒序的点：时间后退则丢弃晚于当前时间的旧点。
- 查询结果超过 `max_points` 时合并相邻点：平均值按样本数加权，最大值取最大，缺口仍为缺口。
- 连续数据段的数量超过 `max_points` 时，保留最近的段。单个点仍放不进一行时回复 `busy`。
- 每个点的 runner 状态取该时间段内最后一次的状态。
- 结果编码后超过协议的单行上限时，把点数减半重新合并，直到放得下。
- 发送的数值必须是有限数；NaN、无穷大按无法取得处理。
- 目标：4 个 runner 时常驻内存低于 50 MiB，平均 CPU 低于单核的 2%。

**socket**
- `/run/pr-monitor-agent/agent.sock`，权限 `0660`，所属组 `pr-monitor`。
- 最多 8 个连接。每连接的发送队列有上限；客户端读取过慢时丢弃旧的 `sample`，不丢 `history`，不影响采样和其他连接。
- 残留的旧 socket 文件须清理，但若仍有 agent 在监听则报错退出。
- `connect` 不做采样，只转发。标准输入关闭或 socket 断开即退出。连不上 socket 时，向标准错误输出稳定的错误码并以约定的退出码结束：`10` 服务未运行，`11` 没有权限（提示加入 `pr-monitor` 组）。

**必测**：聚合与合并；24 小时后淘汰；缺口；系统时间前跳与后跳；慢客户端；超过连接上限；残留 socket；`connect` 的退出码；完整的 `serve` + `connect` 流程（用夹具目录和临时 socket）。

## P2-05 安装（`packaging/agent`）
- systemd 单元：专用系统用户 `pr-monitor-agent`，`Restart=on-failure`，`RuntimeDirectory=`，无任何 capability，`NoNewPrivileges`、`ProtectSystem=strict`、`ProtectHome=read-only`、`RestrictAddressFamilies=AF_UNIX`。不得使用 `PrivateNetwork`（会读不到真实网卡）、`ProtectProc=invisible` 和 `ProcSubset=pid`（会读不到进程和系统数据）。
- `install.sh <二进制文件> [--user <SSH 用户>]`：须以 root 运行，可重复执行（即升级）。依次创建用户与组、安装二进制和单元、把 SSH 用户加入 `pr-monitor` 组、执行 `runner scan`、启动服务、打印 `status`。每步先说明要做什么。脚本不下载任何内容，不修改 sshd 配置。
- `uninstall.sh`：停止并移除单元、二进制、配置、用户和组。
- 新的组成员身份只对新的 SSH 登录生效；脚本须提示，若使用了 SSH 连接复用需先断开旧连接。
- 支持 x86_64、arm64 的静态 musl 二进制；CI 中构建并作为 artifact 保存。支持带 systemd 的 Linux，内核 4.18 及以上。
- 文档 `docs/agent.md`：安装、升级、卸载、排错。

**必测**：`shellcheck`；`systemd-analyze verify`；在带 systemd 的环境中实际安装、重复安装、卸载。无法在开发环境完成的部分在交付说明中标为未验证。

## P2-06 桌面端连接（`core` + `src-tauri`）
**配置**：增加 `machines`：`{id, name, target}`。`id` 随机生成，改名不变。旧配置没有该字段时视为空。
- `target` 是 `~/.ssh/config` 中的别名、主机名或 `用户@主机`。拒绝空值、以 `-` 开头、含空白或控制字符的输入。端口、密钥、跳板机由用户在 `~/.ssh/config` 中配置。

**启动 ssh**：直接以参数数组启动 `/usr/bin/ssh`（路径可注入以便测试），不经过 shell：

```
ssh -T -o BatchMode=yes -o ConnectTimeout=10 -o ServerAliveInterval=15 -o ServerAliveCountMax=2
    -o ControlMaster=no -o ClearAllForwardings=yes -o ForwardAgent=no -o RemoteCommand=none
    -- <target> pr-monitor-agent connect
```

- 不设置 `StrictHostKeyChecking`，沿用用户配置；绝不自动接受未知主机密钥。
- 不收集、不保存 SSH 密码或密钥口令。需要口令的密钥由用户加入 ssh-agent 或 macOS 钥匙串。
- 标准错误最多保留末尾 4 KiB，只用于判断原因和在界面中按纯文本显示。

**状态**：`connecting`、`connected`、`waiting{原因, 下次重试}`。

| 原因 | 判断 | 处理 |
|---|---|---|
| 网络不通、主机名无法解析、连接中断 | ssh 退出码 255 的其余情况 | 1 秒起翻倍，上限 60 秒；稳定连接 60 秒后重置 |
| 登录被拒绝 | 标准错误含 `Permission denied` | 5 分钟，提示先在终端执行一次 `ssh <target>` |
| 主机密钥未知或已改变 | 标准错误含 `Host key verification failed` | 5 分钟。**已改变**时给出安全提示，不建议直接删除旧密钥 |
| 未安装 agent | 退出码 127 | 5 分钟，指向安装说明 |
| 服务未运行、没有权限 | 退出码 10、11 | 60 秒 |
| 版本不兼容、输出无法识别 | P2-01 | 5 分钟 |

- 判断错误文字时设置 `LC_ALL=C`；认不出的一律按「连接中断」处理并展示原文。
- 每次等待加入 ±20% 随机抖动。用户可手动立即重试；从休眠恢复（系统时间比单调时钟多走 30 秒以上）时，断开现有连接并立即重连。
- 10 秒没有新 `sample` 标为「数据已过期」；30 秒没有则主动断开重连。
- 移除机器、修改目标或退出应用时，必须结束并回收 ssh 子进程。
- 各台机器相互独立，最多 20 台。连接成功后请求最近 24 小时历史；重连后若启动 ID 未变，只补缺口。
- agent 与 Mac 的时钟差由 `hello` 估算；超过 30 秒时提示，图表时间按差值换算。
- 状态机与 I/O 分离，沿用第一阶段 `Engine`/`Monitor` 的做法；机器状态通过独立的 `machine_changed` 事件推送，带各自递增的 `revision`，不随每次采样重发 PR 数据。

**历史接口**：`get_machine_history(id, from, to, max_points)` 返回一份 `History`：
- 时间已换算到 Mac 时钟，范围左闭右开。所有点使用同一个 `interval`，边界按 `interval` 对齐，缺失的时段没有点。
- 内存中按 10 秒点连续存放，不按请求分段保存；来自不同请求的相同时间点只保留一份。
- 超过 `max_points` 时按对齐的区间合并：平均值取平均、最大值取最大、磁盘与状态取最后一个，不跨缺口。

**接口**：`get_machines`、`add_machine`、`update_machine`、`remove_machine`、`retry_machine`、`get_machine_history`。

**必测**：每种原因的判断和重试间隔；抖动范围；参数数组逐项一致；恶意 `target`；杂讯输出；休眠恢复；过期与超时；移除后无残留子进程；一台故障不影响其他；重连只补缺口。用假 `ssh` 可执行文件测试，不访问真实网络。

## P2-07 界面（`ui`）
- 顶部增加「PR」与「机器」切换。
- **机器列表**：名称、连接状态、CPU、内存、最满的磁盘、runner 概况（如「2 个执行中，1 个空闲」）。
- **机器详情**：当前数值；1 小时、6 小时、24 小时曲线（CPU、内存、网络、磁盘 IO）；各磁盘使用率；各 runner 的状态、job 占用和已运行时长。
- **曲线**：平均值为线、最大值为浅色区域；缺口断开，不连线；悬停和键盘均可读数；另提供文字摘要（当前、平均、最高），不只靠图形和颜色传达。不引入大型图表库。
- **添加机器**：填写名称和 SSH 目标，页面给出安装命令；保存后显示连接过程，失败时给出对应原因和下一步。
- 须处理：没有机器、连接中、各失败原因、数据过期（保留旧数据并标明时间）、历史不足、没有 runner、有未登记的 runner、`hidepid`、时钟偏差。
- 中文界面、跟随深浅色、可用键盘操作，与第一阶段一致。
- 托盘菜单增加一行机器概况，仅在有机器时显示。机器断线不改变托盘图标，告警留到第三阶段。

**必测**：各状态的渲染；`null` 显示为「—」而不是 0；曲线缺口；忽略旧 `revision`；主机名、错误原文按纯文本显示。

---

## 第二阶段人工验收（由用户执行，交付说明中须标为未验证）
- [ ] 按 `docs/agent.md` 在 CI 机器上安装，Mac 上 10 秒内看到数据
- [ ] CPU、内存、磁盘与 `top`、`free`、`df` 基本一致
- [ ] 触发一个 CI job，5 秒内 runner 变为「执行中」，并显示占用；结束后恢复「空闲」
- [ ] 停止 runner 服务后显示「未运行」
- [ ] 断网、合盖后恢复，能自动重连，且断开期间的曲线完整
- [ ] 退出应用后，Mac 上没有残留的 `ssh` 进程
