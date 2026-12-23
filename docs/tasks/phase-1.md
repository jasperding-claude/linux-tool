# 第一阶段：PR 监控

完成标准：在 Mac 上填写 Token、添加仓库后，能看到开放的 PR 及其 workflow → job → step 状态，并在 CI 开始、失败、通过时收到系统通知。

顺序：P1-01 → 02 → 03 → 04 → 05 → 06 → 07

---

## P1-01 工程骨架
建立 Cargo workspace（`crates/core`、`src-tauri`）和 `ui`（React + TypeScript + Vite + Vitest），以及 GitHub Actions 检查流程。

**验收**
- `AGENTS.md` 中的检查命令全部通过。
- CI 在 Ubuntu 运行全部检查（安装 Tauri 所需系统库），在 macOS 执行 `cargo check --workspace`；workflow 权限仅 `contents: read`。
- 应用能打开一个窗口；README 写明开发环境与启动命令。

## P1-02 GitHub 客户端（`core`）
| 用途 | 请求 |
|---|---|
| 验证 Token、取得登录名 | `GET /user` |
| 开放的 PR | `GET /repos/{o}/{r}/pulls?state=open&sort=updated&direction=desc&per_page=100` |
| PR 对应的 run | `GET /repos/{o}/{r}/actions/runs?head_sha={sha}&per_page=100` |
| run 的 job 和 step | `GET /repos/{o}/{r}/actions/runs/{id}/jobs?filter=latest&per_page=100` |
| 已完成 job 的日志 | `GET /repos/{o}/{r}/actions/jobs/{id}/logs` |

- base URL 可配置；发送 `Accept: application/vnd.github+json`、`X-GitHub-Api-Version`（固定为一个常量）和通用 User-Agent（不含用户信息）。
- 列表按 `Link` 头的 `rel="next"` 翻页；只跟随与 base URL 同源的链接。
- 以「认证身份 + 完整 URL」为键在内存缓存 ETag、响应体和 `Link` 头，304 时使用缓存。更换 Token 时清空。
- 日志接口返回 302，跳转目标请求**不得携带 Authorization**。日志最多保留末尾 1 MiB，并标明已截断。
- PR 列表的响应是顶层数组；run、job 列表分别在 `workflow_runs`、`jobs` 字段中。结构不符时返回 `Decode`，不得当作空列表。
- 除日志外，301/302/307/308 仅在目标与 base URL 同源时跟随，最多 3 次（仓库改名会返回 301）；跨源则报错。
- 日志跳转目标无论是否同源都不携带 Authorization；目标须为 `https`（base URL 为 `http` 的测试环境除外）。第一次响应的错误按统一规则分类；跳转目标不是 GitHub API，其错误状态一律为 `Server`，不得影响限流或认证状态。
- owner/repo 为空、`.`、`..` 或含 GitHub 不允许的字符时，在发出请求前拒绝。
- 模型字段：run 包含 `name`、`workflow_id`、`run_number`、`run_attempt`、`event`、`status`、`conclusion`、`head_sha`、`html_url`、`created_at`、`run_started_at`、`updated_at`（API 没有 run 的 `started_at`/`completed_at`）；PR 包含 `draft`、`created_at`、`updated_at`、`html_url`、作者、head 的 ref 与 sha；job 包含 `run_id`、`html_url`、`runner_name`、起止时间和 steps。时间解析为 UTC 时间类型。
- 对外提供最近一次响应的限额（limit、remaining、reset），供 P1-04 使用。
- 更换 Token 对客户端的所有克隆生效；更换前发出的在途请求不得写入新身份的缓存。
- 错误类型：`Unauthorized`、`Forbidden`、`NotFound`、`RateLimited{retry_at}`、`Network`、`Server`、`Decode`。
- 限流判定：429，或 403 且（带 `retry-after`，或 `x-ratelimit-remaining: 0`，或正文表明 secondary rate limit）。`retry_at` 依次取 `retry-after`、`x-ratelimit-reset`，都没有则为当前时间加 60 秒。

**必测**
- 多页合并；跨源 `next` 链接被拒绝。
- 304 使用缓存且仍能继续翻页；换 Token 后不复用缓存。
- 普通 403 与限流 403 的区分；每种错误类型。
- 日志跳转不泄露 Token；超长日志截断不破坏 UTF-8。
- 错误的 Display/Debug 输出不含 Token。
- 未知的 `status`/`conclusion` 值不会导致解析失败。
- 顶层数组与包装对象两种列表；结构不符返回 `Decode`。
- 同源重定向跟随，跨源重定向被拒绝且目标未收到请求。
- `.`、`..` 等非法 owner/repo 不发出请求。
- 日志恰好 1 MiB 时不标记截断，多 1 字节时标记。
- 换 Token 时在途请求的旧响应不进入新缓存。

## P1-03 状态模型与汇总（`core`）
每个 workflow 只取最新的 run（同一 `workflow_id` + `event` 取 `run_number` 最大者，再取 `run_attempt` 最大者）。PR 状态按下表自上而下匹配：

| 条件 | 状态 |
|---|---|
| 无 run | `NoChecks` |
| 任一 run 结论为 `failure`、`timed_out`、`startup_failure` | `Failed` |
| 任一 run 结论为 `action_required`，或状态为 `waiting` | `NeedsAttention` |
| 任一 run 状态为 `in_progress` | `Running` |
| 任一 run 未完成（`queued`、`pending`、`requested` 等） | `Queued` |
| 任一 run 结论为 `cancelled`、`stale` | `Cancelled` |
| 全部为 `success`、`neutral`、`skipped` | `Passed` |
| 其他 | `Unknown` |

判定细则：
- 第 5 行只包含已知的排队状态 `queued`、`pending`、`requested`；未知的 `status`、`completed` 但结论为空或未知，均按「其他」处理。
- 状态为 `completed` 时只看结论；未完成时只看状态，忽略残留的结论。
- 缺少 `workflow_id` 的 run 不与其他 run 合并去重；缺少 `run_number`/`run_attempt` 视为最小，仍相同则取 `id` 较大者。结果不依赖输入顺序。
- job 和 step 用同一状态枚举逐个判定；`failure` 的 step 不影响 PR 汇总，汇总只看 run。

菜单栏总体状态取所有可见 PR 中优先级最高者：`Failed > NeedsAttention > Running > Queued > Unknown > Cancelled > Passed > NoChecks`；无可见 PR 时为 `NoChecks`。

耗时：未开始为空（状态为 `queued`、`pending`、`requested`、`waiting` 时一律视为未开始，即使 API 已给出开始时间）；进行中为当前时间减开始时间；完成为结束减开始；结果为负时按 0。run 的开始取 `run_started_at`，结束取 `updated_at`。

**必测**：表中每一行；失败与运行中并存；重跑后旧失败被覆盖；未知值归为 `Unknown`；总体优先级；耗时各情形。

## P1-04 轮询与通知判定（`core`）
**轮询**（每个仓库独立）
- PR 列表每 60 秒刷新一次；存在 `Running`、`Queued`、`NeedsAttention` 的 PR 时，这些 PR 的 run/job 每 10 秒刷新。
- 每次列表刷新时，同时刷新所有可见 PR 的 run，以发现新启动的 CI。job 仅对未完成的 run，或用户打开详情时获取。
- 全局最多 4 个并发请求；同一仓库的刷新不重叠；支持手动立即刷新。
- `RateLimited`：全局暂停至 `retry_at`，手动刷新也不得绕过。
- `x-ratelimit-remaining` 低于 `x-ratelimit-limit` 的 10% 时，所有间隔放大为 5 倍。
- `Network`/`Server`：从 10 秒起指数退避，上限 5 分钟，成功后复位。
- `Unauthorized`：停止所有轮询，直到更换 Token。`Forbidden`/`NotFound`：仅标记该仓库出错，每 5 分钟重试。
- 单个仓库出错不影响其他仓库；失败时保留上次数据，并标记为过期及显示原因。
- head SHA 变化后丢弃旧 SHA 的在途结果。

**通知**
- 事件：新 PR、CI 开始、CI 失败、CI 通过、需要处理。
- 应用启动或新增仓库后的首次成功获取只建立基线，不通知。
- 「周期」：一个 PR 的某个 head SHA 从首次离开 `NoChecks` 起，到进入终态（`Failed`、`Passed`、`Cancelled`）为止。终态后又回到 `Queued`、`Running` 或 `NeedsAttention` 时开始新周期。
- CI 开始：周期内首次进入 `Running` 时通知（无论之前是 `NoChecks`、`Queued`、`NeedsAttention` 还是 `Unknown`），每周期最多一次；新增 run 不重复通知。
- 需要处理：由其他状态进入 `NeedsAttention` 时通知，每周期最多一次。
- 失败/通过：由非该终态进入 `Failed`/`Passed` 时通知，并以 `PR 号 + head SHA + 各 run 的 id 与 attempt 集合 + 事件类型` 去重，状态短暂变为 `Unknown` 再恢复不会重复。两次轮询间直接从无 run 变为终态时，只发终态通知，不补发「开始」。
- 重跑允许再次通知；从 API 错误中恢复本身不触发通知。

**结构**
- 轮询器依赖抽象接口（GitHub 数据源、时钟、事件输出），不直接依赖具体客户端；通知判定为纯状态机，输入前后快照，输出事件。
- 对外命令：设置/清除 Token、增删仓库、更新「仅看我的」、立即刷新、打开/关闭 PR 详情、停止。命令在等待网络或计时期间也能及时处理。
- 对外提供带递增 `revision` 的完整状态快照：仓库、PR、去重后的 run、已获取的 job、汇总状态、是否过期及原因、限流恢复时间、认证状态。快照不含 Token。
- 停止、删除仓库或更换 Token 后，旧的在途结果一律丢弃，旧 Token 的 `Unauthorized` 不影响新 Token。

**补充规则**
- 间隔从上一次刷新完成时算起；系统休眠导致时钟大幅跳跃后立即刷新一次，不补发错过的多次。
- 单个 PR 的 run 获取失败时，保留该 PR 的旧数据并标记过期，不据此产生状态转换。
- 终态确认：PR 由非终态进入 `Passed` 后，继续按 10 秒间隔再刷新一次，仍为 `Passed` 才通知，避免后续 workflow 尚未创建时误报。`Failed` 立即通知。
- 新 PR 首次出现时若 CI 已是终态，发「新 PR」和对应终态两个通知。head SHA 变化后该 PR 的前一状态视为 `NoChecks`。
- PR 关闭或合并后移除其状态，不通知；重新打开不再算新 PR，其当时的 CI 状态静默接受，之后的变化才通知。
- 开启「仅看我的」时，被隐藏的 PR 不获取 run，也不产生通知，但仍记为已见过；重新可见后，首次有效观察静默接受。因此切换该选项不会触发通知。
- 设置 Token 后先请求 `GET /user` 验证并取得登录名，成功后才开始轮询。
- 已获取过 job 的 run 完成后，再获取一次 job，以得到最终状态。
- 5 倍放大只作用于 60 秒和 10 秒间隔，不作用于退避。限流恢复时间已过去或过近时，至少暂停 10 秒，避免本机时钟偏差导致连续请求。
- 限流时取消所有进行中的刷新，恢复后重新完整刷新。
- 获取 job 日志的错误（除 GitHub API 自身返回的限流外）不影响轮询状态。

**实施拆分**（三步依次交付，各自验收）

*P1-04a 通知判定* `core/src/notification.rs`
- 每个仓库一个 `Notifier`，内部保存上次观察，不要求调用者传入旧快照。
- `observe(&mut self, prs: &[PrObservation]) -> Vec<NotificationEvent>`。`PrObservation` 含 PR 号、标题、作者、head SHA、汇总状态、run 的 id/attempt 集合、`fresh`（本次是否成功获取 run）、`visible`。`fresh = false` 时不产生 CI 状态转换。
- `needs_confirmation(number) -> bool`：是否有等待二次确认的 `Passed`。
- 首次 `observe` 建立基线。事件按 PR 号、事件类型排序，保证输出稳定。已关闭 PR 的 CI 状态须清理，只保留已见过的 PR 号。

*P1-04b 监控引擎* `core/src/engine/`
- 不含异步、IO 和系统时间的状态机，当前时间作为参数传入：
  - `handle_command(now, Command) -> Vec<Effect>`
  - `handle_response(now, RequestId, Response) -> Vec<Effect>`
  - `tick(now) -> Vec<Effect>`
  - `next_wakeup() -> Option<DateTime<Utc>>`
- `Effect` 为：发起请求（带唯一 `RequestId`）、取消请求、更换数据源 Token、发送通知、发布快照、交付日志。
- 间隔、退避、限流、并发上限 4、请求排队、刷新合并、在途结果丢弃、过期标记、「仅看我的」过滤、快照与 `revision` 全部在引擎内决定。

*P1-04c 异步驱动* `core/src/monitor.rs`
- 薄封装：执行 `Effect`，把响应、命令和定时唤醒送回引擎；不含任何业务规则。
- 数据源为 trait，`GitHubClient` 实现它。提供句柄用于发送命令、订阅快照与通知、停止。停止后取消并等待所有任务结束。
- 单次睡眠不超过 15 秒：系统休眠期间单调时钟可能暂停，须定期以真实时间重新检查。

**必测**：上述每条规则；用假时钟验证间隔、退避和限流；`Failed` 后其他 run 继续完成不重复通知；新 push 的竞态。

## P1-05 配置与持久化（`core` + `src-tauri`）
- Token 存系统钥匙串，通过 trait 抽象，测试用内存实现。
- 其他配置以带 `version` 字段的 JSON 存在应用数据目录：仓库列表、仅看我的 PR（默认关闭）、各通知类型开关（默认开启）。
- 原子写入（临时文件 + rename）；文件损坏时备份原文件并使用默认值，向用户提示。
- 仓库输入接受 `owner/repo` 和 `https://github.com/owner/repo(.git)`，忽略大小写去重，拒绝其他主机和多余路径。
- 不持久化 PR 数据；重启后重新获取。

**必测**：读写往返、损坏恢复、版本过新时不覆盖原文件、输入解析与去重、配置文件中不含 Token。

## P1-06 界面（`ui` + Tauri command/event）
**接口**：`get_state`、`set_token`、`clear_token`、`add_repo`、`remove_repo`、`update_settings`、`refresh`、`open_pr_detail`、`get_job_log`；状态变化通过 `state_changed` 事件推送完整快照，快照带递增 `revision`，前端忽略旧版本。不得有任何返回 Token 的接口。

**页面**
- 首次使用：Token 输入与验证。提示使用细粒度 Token，仓库权限为 Pull requests: read、Actions: read（Metadata: read 自动包含）。
- 主页面：左侧仓库与筛选，右侧 PR 列表（标题、编号、作者、分支、状态、耗时、更新时间）。
- PR 详情：workflow → job → step 逐级展开，显示 `runner_name`；完成的 job 可看日志；运行中的 job 说明日志在完成后可用。
- 设置：Token、仓库、通知。
- 需处理：加载中、无仓库、无 PR、无 CI、数据过期、无权限、限流（显示恢复时间）。
- 界面为中文，跟随系统深浅色；状态同时用图标和文字，不能只靠颜色；可用键盘操作。

**必测**：各状态的渲染；筛选；展开与日志；忽略旧 `revision`；含 HTML 的 PR 标题按文本显示。

## P1-07 桌面集成（`src-tauri`）
- 托盘图标反映总体状态；菜单包含进行中/失败数量、打开主窗口、立即刷新、退出。
- 关闭窗口时隐藏到托盘，轮询继续；从菜单退出才结束进程。
- 单实例运行；系统从休眠恢复后，到期的刷新在约 15 秒内执行一次（仍遵守限流）。
- 发送系统通知并遵守设置。通知插件在桌面端无法得知系统是否拒绝了通知权限（始终返回已允许），因此设置页提供「发送测试通知」，并提示没有看到时如何检查系统设置。
- 点击「在 GitHub 打开」用系统浏览器，仅允许 `https://github.com/` 链接。
- Tauri capabilities 只开放实际用到的权限，启用 CSP。

**自动测试**：托盘文案与图标映射、URL 白名单、通知内容生成。

**Mac 人工验收**（由用户执行，交付说明中须标为未验证）
- [ ] Token 重启后仍有效，且钥匙串中可见
- [ ] 提交测试 PR 后 70 秒内出现在列表中
- [ ] CI 开始、失败、通过各收到一次通知
- [ ] 关闭窗口后仍能收到通知；合盖唤醒后会刷新
- [ ] 深色与浅色菜单栏下图标清晰
