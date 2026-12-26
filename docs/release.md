# 发布

## 步骤
1. 修改根目录 `Cargo.toml` 中 `[workspace.package]` 的 `version`，执行一次 `cargo check` 更新 `Cargo.lock`，提交并推送。这是版本号的唯一来源。
2. 确认该提交的 Checks 已通过。
3. 推送同名标签，例如版本 `0.2.0`：

   ```bash
   git tag v0.2.0
   ```
   ```bash
   git push origin v0.2.0
   ```
4. Release 工作流运行全部检查并构建，然后创建**草稿** Release，包含两个 `.dmg`、两个 agent 压缩包和 `SHA256SUMS`。标签与版本号不一致，或缺少任何一个文件时，不会创建。
5. 在 GitHub 的 Releases 页面检查草稿，下载并试用后手动发布。

只想试构建时，在 Actions 页面手动运行 Release 工作流，可以指定 macOS 机器的标签（例如 `macos-26`）。它不会创建 Release，产物在该次运行的 Artifacts 中。

## 没有 macOS 机器时
GitHub 可能一直分配不到 macOS 机器，任务会在排队约 15 分钟后被取消，Release 也就不会创建。可选的办法：

- **自建 runner**：把一台 Mac 注册为本仓库的 runner，再把仓库变量 `MACOS_RUNNER` 设为它的标签。也可以在手动运行工作流时填写标签。机器上已装有 mise 时会直接使用，不再下载。公开仓库使用自建 runner 有风险，请先阅读 GitHub 的说明，并禁止外部 PR 触发。
- **本机构建**：在 Mac 上分别构建两种芯片的安装包，再与工作流 Artifacts 中的 agent 压缩包放进同一个空目录：

  ```bash
  mise exec -- packaging/mac/build.sh arm64
  ```
  ```bash
  mise exec -- packaging/mac/build.sh x86_64
  ```

  在 Linux 上检查文件是否齐全并生成 `SHA256SUMS`（也可以在 Mac 上，需要先安装 `coreutils`），然后手动创建 Release：

  ```bash
  packaging/release/collect.sh <目录> 0.2.0
  ```

## 签名与公证
需要付费的 Apple 开发者账号。在仓库的 Actions secrets 中设置以下各项后，工作流会自动签名和公证，不需要改代码：`APPLE_CERTIFICATE`、`APPLE_CERTIFICATE_PASSWORD`、`APPLE_SIGNING_IDENTITY`、`APPLE_ID`、`APPLE_PASSWORD`、`APPLE_TEAM_ID`。含义见 [Tauri 文档](https://v2.tauri.app/distribute/sign/macos/)。

## 回退
- 草稿有问题：删除草稿和标签，修正后重新打标签。重新运行工作流只会替换草稿中的文件。
- 已发布的版本有问题：不要替换文件，工作流也会拒绝这样做。把它标为 Pre-release，然后发布修正后的新版本。
- 用户回退：安装旧版本的 `.dmg`，或用旧的 agent 压缩包重新执行安装。旧版本能读取同一配置格式的设置文件，不认识的字段会被忽略，并在下次保存时丢失。
