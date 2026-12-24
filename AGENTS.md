# 项目协作说明

GitHub PR 与 CI 机器监控桌面软件：Mac 菜单栏应用 + Linux CI 机器上的 agent。

## 分工
- **Claude**：方案、任务规格、验收标准（`docs/`）和验收；Codex 额度用尽时接手代码实现和单元测试。
- **Codex**：代码实现和单元测试。

实现前先读 `docs/design.md` 和对应的 `docs/tasks/*.md`。
规格有歧义、有误或无法实现时，不要自行改变设计：在交付说明的「规格问题」中写明问题和建议。不要修改 `docs/`。

## 工作方式
- 一次只做被指派的一个任务（如 P1-01），不提前实现其他任务。
- 分支名 `codex/<任务号>-<简述>`，提交信息以任务号开头，如 `P1-02: add GitHub client`。
- 每个任务的代码与单元测试一起提交。
- 交付说明包含：改动摘要、验证命令及其真实结果、未完成或未验证的部分、规格问题。

## 目录
| 路径 | 内容 |
|---|---|
| `crates/core` | 业务逻辑：GitHub 客户端、模型、轮询、通知判定。**不得依赖 Tauri** |
| `src-tauri` | 桌面外壳：命令、托盘、通知、钥匙串。只做薄封装 |
| `ui` | React + TypeScript 前端 |
| `crates/protocol` | agent 与桌面端共用的消息格式（P2-01 创建） |
| `crates/agent` | CI 机器上的采样服务（P2-02 创建） |
| `packaging/agent` | agent 的 systemd 单元与安装脚本（P2-05 创建） |

## 必须通过的检查
Rust 和 Node.js 的版本只在 `mise.toml` 中设置，用 `mise install` 安装；没有激活 mise 时，在命令前加 `mise exec --`。

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm --prefix ui run typecheck
npm --prefix ui test
npm --prefix ui run build
```
`ui` 的 `test` 脚本须单次运行后退出，不能是 watch 模式。

## 编码与测试规则
- 使用 Tauri 2 稳定版，不使用 3.0 预发布版。提交 `Cargo.lock` 和 `package-lock.json`。
- 非测试代码不得使用 `unwrap`/`expect` 处理网络、文件、解析或用户输入的错误。
- 测试不得访问真实网络、真实 Token 或真实钥匙串；HTTP 用本地 mock server。
- 时间相关逻辑注入时钟，测试不得真实 sleep 等待轮询周期。
- 测试验证行为，每条验收标准至少对应一个测试；不得为通过检查而跳过、删除或弱化测试。

## 安全底线
- Token 只存系统钥匙串，不得写入日志、数据库、配置、错误信息或返回给前端。
- 对 GitHub 只发读请求，不实现重跑、取消、合并等写操作。
- PR 标题、日志等外部内容按纯文本渲染，禁止 `dangerouslySetInnerHTML`。
