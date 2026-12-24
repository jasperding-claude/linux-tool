# 第四阶段：打包发布

完成标准：推送一个版本标签后，GitHub Actions 自动构建 Mac 安装包和 Linux agent，放入一个**草稿** Release；用户检查后手动发布，并能按文档在 Mac 与 CI 机器上完成安装和升级。

顺序：P4-01 → 02 → 03

本阶段**不含**：Apple 签名与公证（需要付费开发者账号，没有账号则无法完成）、应用内自动更新、Homebrew、apt 源、Windows 版本。工作流中预留签名所需的可选 secret，缺少时照常产出未签名的包。

## P4-01 版本与构建脚本
- 版本号只有一处来源：根 `Cargo.toml` 的 `workspace.package.version`。`tauri.conf.json` 不写版本（Tauri 默认取 `Cargo.toml`），`ui/package.json` 固定为 `0.0.0` 且为 private。应用「设置」页与 `pr-monitor-agent --version` 显示该版本。
- `packaging/agent/package.sh <目标三元组>`：把静态 musl 二进制、systemd 单元、`install.sh`、`uninstall.sh`、说明、许可声明打成 `pr-monitor-agent-<版本>-<arch>.tar.gz`。内容与顺序固定，文件属主为 root。
- 应用包名、标识符、图标、最低 macOS 版本在 `tauri.conf.json` 中写全；目标为 `.dmg`，arm64 与 x64 各一个。没有证书时使用临时签名（`signingIdentity: "-"`），否则 Apple 芯片的 Mac 会提示应用已损坏。
- 收集第三方依赖的许可证，生成随包分发的 `THIRD-PARTY-LICENSES`，并在 CI 中检查没有不允许静态分发的许可证。

**必测**：版本一致性检查；agent 包可解开并通过 P2-05 的安装测试；二进制确为静态链接。

## P4-02 发布工作流（`.github/workflows/release.yml`）
- 由 `v*` 标签触发，也可手动触发（手动触发只构建、上传 artifact，不建 Release）。
- 标签与版本号不一致时立即失败。先运行全部检查，再构建。
- 产物：macOS arm64/x64 `.dmg`、agent x86_64/arm64 压缩包、`SHA256SUMS`。
- 只创建**草稿** Release，不自动发布。不覆盖已发布的 Release。
- 权限最小化：默认只读，仅创建 Release 的 job 有 `contents: write`。第三方 action 用完整提交 SHA 固定。标签名等外部输入经环境变量传递，不直接拼进脚本。
- GitHub 至今没有为本仓库分配到任何 macOS 机器（`The job was not acquired by Runner of type hosted`）。因此 macOS 构建须能在用户自己的 Mac 上完成：`packaging/mac/build.sh` 检查所需工具、安装 npm 依赖、构建当前架构的 `.dmg` 并打印路径与校验和；工作流调用同一个脚本。
- macOS 任务所用的 runner 标签可由仓库变量 `MACOS_RUNNER` 指定，便于改用自建 Mac runner。
- macOS 机器排不到时，agent 产物仍可完成并保存为 artifact；缺少任一产物时不建 Release。

**必测**：`actionlint`；手动触发一次，确认 Linux 产物；用脚本测试版本校验和「缺少产物则失败」。

## P4-03 文档
- 根 `README.md`：功能、截图、安装、首次使用、Token 所需权限、隐私说明（数据只在 Mac、GitHub 和自己的 CI 机器之间传输）、已知限制。
- `docs/install-mac.md`：未签名应用首次打开的步骤（系统设置 → 隐私与安全性 → 仍要打开），校验 `SHA256SUMS`；不建议用户全局关闭 Gatekeeper。
- `docs/agent.md` 补充从 Release 安装与升级；`docs/release.md`：发布步骤与回退方法。
- 本项目使用 MIT 许可证（用户决定），`LICENSE` 随两种安装包分发。

---

## 人工验收（由用户执行）
- [ ] 推送标签，草稿 Release 中产物齐全，校验和一致
- [ ] 在 Mac 上从 `.dmg` 安装并首次打开；通知显示在本应用名下
- [ ] 升级后设置与 Token 保留
- [ ] CI 机器按文档升级 agent，历史中断后自动恢复
