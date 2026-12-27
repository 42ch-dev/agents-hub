<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg">
    <img alt="agents-hub：面向无头编码 agent harness 的能力类型化本地内核与 Native Shell 边界" src="docs/assets/hero-light.svg" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://crates.io/crates/agents-hub"><img alt="crates.io agents-hub" src="https://img.shields.io/crates/v/agents-hub?label=agents-hub&amp;color=c2410c"></a>
  <a href="https://crates.io/crates/agents-hub-nshm"><img alt="crates.io agents-hub-nshm" src="https://img.shields.io/crates/v/agents-hub-nshm?label=agents-hub-nshm&amp;color=2563eb"></a>
  <a href="https://docs.rs/agents-hub"><img alt="docs.rs" src="https://img.shields.io/docsrs/agents-hub?label=docs.rs"></a>
  <a href="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/42ch-dev/agents-hub/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-047857"></a>
  <a href="docs/hosts-and-platforms.md#version-and-feature-facts"><img alt="MSRV" src="https://img.shields.io/crates/msrv/agents-hub?label=MSRV&amp;color=475569"></a>
</p>

<p align="center"><a href="README.md">English</a> &middot; <strong>中文</strong></p>

直接接入无头编码 agent CLI 通常需要自行处理进程拉起、不一致的流式协议和残留子进程树。`agents-hub` 为 Rust 与 Native Shell 应用提供统一的能力类型化本地内核：发现经过信任校验的 harness，按类型化 profile 运行有界的流式会话，并在关闭时证明进程树已完成回收。

## 核心能力

| 领域 | 契约说明 |
|---|---|
| 发现与能力 | 纯 Rust 扫描 `PATH` 并签发不透明运行时句柄，支持显式开启的登录 shell 探测（真实 `HOME`）、自定义 ACP agent 注册，以及脱敏失败原因（`probeFailedReasons`、`untrustedReasons`）。无需发送模型提示词即可完成握手探测，并通过 `host_auth_status_for_binding` 按绑定跟踪主机认证状态。 |
| Profile 与模型 | 支持有序多绑定宿主路由（`SessionOptions.binding` / `ContractView.binding`），覆盖 `agentic`、`pure_reasoning`（授权目标 + 8 步 fail-closed 前置检查）和 `structured_shot`（`omp-structured-shot`、`claude` 与 `codex` 支持可选 `instructions`）。提供 `inspect_profile*`、`probe_for*`、一次性 `run_once` / `runOnce`、分级模型目录（`catalog`、`default_only`、`session_advertised`、`unavailable`）、真实（`kind: "real"`）与 `host_managed` provider 区分、模型选择及可选 `reasoning_effort` / `service_tier`，以及会话内 `advertised_models` / `current_model` / `set_model`。 |
| 流式输出与审批 | 按顺序输出 `text`、`thought`、`tool_call`、`tool_call_update`（可选 `status`、`isError`、`exitCode`、`diff`）、`status` 与 `plan` 帧，载荷原样透传，每 turn 显式 64 MiB 帧内存上限超限时返回 `PROTOCOL_ERROR`。支持交互式 HITL 审批（`PermissionMode::Interactive`、`ApprovalHandler` / `onApproval`）、多模态 `ContentBlock` / `attachments`（`text`、`image_base64`、`image_path`、`file_ref`）、回合中 `steer()`、`resumeToken()` / `resume`、`SandboxPolicy`、agentic `instructions` / `maxTurns` / `env`、MCP 注入（带 tag 的 `McpServerView` 联合）、富 `UsageView` 字段；`FrameSink` 覆盖闭包、`()`、`Vec<TurnFrame>` 与 `Mutex` / `Arc<Mutex<Vec<TurnFrame>>>`（不要求 `Sync`）。 |
| 监督与回收 | 单一整体 turn 超时限制（`SessionOptions.timeout` / `timeoutMs`）、协作式取消、带 `ReclaimProof` 的进程树监督回收（含 `Cleanup::NotNeeded` / `"not_needed"`），以及针对未回收进程树的同步 `Drop` 强制清理。 |
| 错误与生命周期 | 单一失败通道（Rust 返回 `Result::Err(Refused)`，Native Shell 拒绝 Promise），携带 `prompt_dispatched` / `promptDispatched` 与可操作拒绝码（`RATE_LIMITED`、`QUOTA_EXCEEDED`、`MODEL_NOT_FOUND`、`CONTEXT_OVERFLOW`、`HOST_AUTH_UNAVAILABLE`、`UNSUPPORTED`、`PROTOCOL_ERROR`、`HANDLE_CLOSED`）。NSHM 将闭合枚举导出为 `PropEnum` 联合，暴露 `Session.id()` / `capabilities()`，并在边界只校验不透明元数据。 |

## 快速开始

### Rust

添加 `agents-hub`（默认 feature 为 `all-drivers`）以及启用 `macros` 和 `rt-multi-thread` 的 `tokio`。将 `<version>` 替换为 crates.io 上的版本，或直接运行 `cargo add agents-hub`。

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

以下示例用纯 Rust 扫描 `PATH`，打开第一个支持 `agentic` 的已验证运行时，将一条提示词的输出写入 `Vec<TurnFrame>` sink，并在关闭时输出回收证明。`SessionOptions::new` 默认使用 `SessionProfile::Agentic` 与 `PermissionMode::DenyAll`。

```rust,no_run
use std::time::Duration;

use agents_hub::{AgentsHub, Discovered, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cwd = std::env::current_dir()?;
    let hub = AgentsHub::new();
    let report = hub.discover_default().await?;

    for (_, verdict) in report.candidates {
        let Discovered::Verified(runtime) = verdict else {
            continue;
        };
        if !hub.supported_profiles(&runtime)?.contains(&SessionProfile::Agentic) {
            continue;
        }
        let options = SessionOptions::new(cwd.clone()).with_timeout(Some(Duration::from_secs(60)));
        let session = match hub.open_session(&runtime, options).await {
            Ok(session) => session,
            Err(error) => {
                eprintln!("open refused: {} ({})", error.code.as_str(), error.message);
                continue;
            }
        };
        let mut frames = Vec::<TurnFrame>::new();
        match session
            .turn(TurnRequest::Agentic { prompt: "Reply with OK".to_owned() }, &mut frames)
            .await
        {
            Ok(outcome) => println!("stop={:?} frames={}", outcome.stop, frames.len()),
            Err(error) => eprintln!("turn refused: {}", error.code.as_str()),
        }
        let proof = session.close().await?;
        println!("reclaim={:?}", proof.class());
        break;
    }
    Ok(())
}
```

### Native Shell

在 `nsh.json` 中声明 `agents-hub-nshm` 并启用所需驱动 feature（默认值为 `[]`）。将 `<version>` 替换为 crates.io 上的版本，在 TypeScript 中导入已注册的模块名 `"agents-hub"`。

```json
{
  "dependencies": {
    "agents-hub-nshm": {
      "version": "<version>",
      "features": ["all-drivers"]
    }
  }
}
```

该边界只暴露 `AgentsHub` 与 `Session`，宿主命令、路径和进程 ID 始终留在内核内部。将示例中的 `cwd` 替换为项目目录。

```ts
import { AgentsHub } from "agents-hub";

const hub = await AgentsHub.open({ cwd: "/path/to/project" });
try {
  const discovery = await hub.discover();
  const runtime = discovery.runtimes.find((candidate) =>
    discovery.adaptations.some(
      (row) => row.entry === candidate.entry && row.supportedProfiles.includes("agentic"),
    ),
  );
  if (!runtime) throw new Error("No trusted runtime with an agentic binding was found");

  const session = await hub.openSession(runtime, {
    profile: "agentic",
    timeoutMs: 60_000,
  });
  try {
    const deltas: string[] = [];
    const outcome = await session.turn({ prompt: "Reply with OK" }, (frame) => {
      if (frame.kind === "text") deltas.push(frame.delta);
    });
    console.log(deltas.join(""), outcome.stop.reason);
  } finally {
    const proof = await session.close();
    console.log("reclaim:", proof.class);
  }
} finally {
  await hub.close();
}
```

## 安全与权限

- **内核不处理凭据。** 内核从不读取、映射、注入或记录 provider API key 及凭据环境变量值。harness 通过自身的已存储登录信息或继承的环境变量完成认证。识别出的认证失败返回脱敏的 `HOST_AUTH_UNAVAILABLE` 拒绝，`Refused.message` 不复制子进程输出。
- **继承调用方进程环境。** 生产驱动子进程原样继承调用方进程环境，不调用 `env_clear()`，也不按白名单清洗变量。调用方需要在启动前控制进程持有的环境变量。
- **封闭的权限模式。** 默认的 `DenyAll` 拒绝转发的权限请求；`Default` 保持 fail-closed；`AllowAll` 与 `Interactive` 要求声明 `permission_policy`。`Interactive` 将每个请求路由到 `ApprovalHandler`（Rust）或 `onApproval`（Native Shell），缺少处理器、报错、超时或返回 `Cancel` 时均 fail-closed。

> [!IMPORTANT]
> 在 Native Shell 应用中，驱动子进程继承的环境变量**不受** `nsh.json` 中 JavaScript `process.env` 白名单的过滤。

完整规则与各驱动映射（Codex 沙箱固定、Claude 权限路由、无权限路由驱动）见[凭据与进程环境策略](docs/concepts-and-security.md#credentials-and-process-environment)与[权限模式说明](docs/concepts-and-security.md#permission-modes)。

## 支持的 harness 与验证分层

内置清单（`crates/agents-hub/harnesses.json`，schema 版本 2）声明 **26 个宿主**与 **29 个执行 profile 绑定**：23 个 `acp`、3 个 `native_sdk`（`claude`、`codex`、`dsh`）、2 个 `rpc`（`omp-rpc`、`pi-rpc`）与 1 个 `headless`（`omp-structured-shot`）。`dsh` 声明有序多绑定回退：优先 `native_sdk`，回退 `acp`（`--profile acp`）。

验证证据与代码级能力支持分开记录，详见[支持的 harness](docs/supported-harnesses.md) 与[验证分层](docs/supported-harnesses.md#verification-tiers)：

| 层级 | 宿主 | 状态 |
|---|---|---|
| 实机验证（单宿主、单版本） | `omp 19.8.14`（`acp`、`omp-rpc`、`omp-structured-shot`） | `omp-structured-shot` 通过多回合、retry、取消、超时与 10 轮干净回收 soak（`Supported`）；`omp-rpc` 取消耗时为 `26–41 ms`（高于 `20 ms` 宿主阈值）；`acp` 在空私有 `HOME` 下返回 `-32603`。 |
| 历史实测待复核 | `codex`、`dsh`、`opencode`、`kimi`、`pi` | 已有历史验证记录，待基于当前版本复核。 |
| 仅 fixture 验证 | `claude` | 仅由确定性 fixture 覆盖（`permission_policy`、`structured_shot`、`StreamEvent` 增量流式输出、结构化认证拒绝）。 |
| 未实机验证的社区 ACP 声明 | 19 个宿主 | 未经真实二进制验证；`qwen --experimental-skills` 等风险提示见[社区 ACP 说明](docs/supported-harnesses.md#unverified-community-acp-claims-19-hosts)。 |

> [!NOTE]
> CI 仅执行确定性 fixture 测试，不运行真实 harness 二进制。

## 双宿主与 feature

两个 crate 共用同一内核，使用 Rust 2024 edition，采用 Apache-2.0 许可。

| 宿主 | Crate | 默认 feature | MSRV | 依赖下限 |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.11.0` |

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]`（无） |
| `acp`、`claude`、`codex`、`dsh`、`omp-rpc`、`omp-structured-shot`、`pi-rpc` | 支持 | 转发给 `agents-hub` |
| `all-drivers` | 支持（7 个驱动） | 支持（7 个驱动） |

使用 `default-features = false` 可构建仅含内核的精简 `agents-hub`。若运行时对应的驱动 feature 未启用，打开会话会返回 `UNSUPPORTED` 并指出所需 Cargo feature。已发布的 crate 不包含测试专用 Cargo feature 或 mock 产物。

## 平台与 CI

- **运行时支持：** Linux、macOS 与 Windows。PR CI 在 `ubuntu-latest` 上运行；`macos.yml`、`windows.yml` 与 `nix.yml` 在向 `main` 推送、每日定时任务与手动触发时运行。触发规则见[宿主与平台](docs/hosts-and-platforms.md)。
- **Windows 覆盖：** `windows.yml` 在 `windows-latest` 上验证 clippy、`agents-hub-nshm` 检查以及 Windows 库与集成测试，覆盖 NTFS DACL/SID 可执行文件信任、带安全批处理调用的 `PATHEXT`/`.cmd` 发现，以及带 PID 列表回收观测的 Win32 Job Object 监督。
- **发现 shell：** 默认发现用纯 Rust 扫描 `PATH`（Windows 按 `PATHEXT` 解析，`.exe` 优先，并校验 `.cmd`/`.bat` 参数）。显式开启的登录 shell 探测在真实 `HOME` 下运行用户 shell，覆盖 `zsh`、`bash` 与 `fish`，回退 `/bin/sh`。

## 桌面 workbench

[`apps/workbench`](apps/workbench/README.md) 是 Native Shell 0.11 桌面应用（`dev.42ch.agents-hub.workbench`），支持交互式发现、profile 查看、握手探测和三种会话 profile。界面展示按绑定的 `hostAuth` 标记、`PermissionMode` 选择器（`none` / 默认 `denyAll` / `default` / `allowAll` / `interactive`）、HITL 审批提示、多模态附件、resume token 与 Resume、`SandboxPolicy` / `instructions` / `maxTurns`、回合中 `steer()`、`Plan` / 结构化 `tool_call_update` / 富 `UsageView` 渲染、脱敏 discovery 失败原因、`agentic` 与 `structured_shot` 模型选择、turn `usage` 摘要以及绑定选择器。它的 **Loopback / Mock** 模式使用未发布的 `crates/agents-hub-dev` crate 和仅监听 `127.0.0.1` 的脚本，生产驱动不包含回环 URL 推断或合成 `models.yml` 分支。[`examples/mstar-factory-desktop`](examples/mstar-factory-desktop/README.md) 演示了在 `agentic` 会话中接入 `mcpServers`。

## 非目标

- 不提供 PTY、终端 UI 或交互式 TUI 传输层。
- 不提供托管服务、凭据保管库或 provider 代理；harness 自行持有凭据。
- 不提供任意权限回调钩子；`PermissionMode` 为封闭枚举，`Interactive` 通过单个 fail-closed 的 `onApproval` / `ApprovalHandler` 回调路由审批。

## 已知限制

权威列表见[已知限制与路线图](docs/hosts-and-platforms.md#known-limitations-and-roadmap)：非 PR `windows.yml` 验证、Unix 进程组回收边界、未发布的 `crates/agents-hub-dev` 测试 crate、可选 Nix 工具、无 PTY/TUI 传输，以及不提供 PowerShell 或 `cmd` 登录 shell 探测。

## 文档

| 文档 | 用途 |
|---|---|
| [Rust 快速开始](docs/quickstart-rust.md) | Rust 下的首个回合、feature 选择、模型目录、审批与 steering。 |
| [Native Shell 快速开始](docs/quickstart-nshm.md) | 模块配置、`AgentsHub` / `Session` 生命周期与 TypeScript 示例。 |
| [概念与安全](docs/concepts-and-security.md) | 凭据、环境继承、权限模式、profile 与回收证明。 |
| [宿主与平台](docs/hosts-and-platforms.md) | 版本与 MSRV 事实、CI 工作流、workbench 与已知限制。 |
| [支持的 harness](docs/supported-harnesses.md) | 清单表、能力矩阵、模型目录配方与验证分层。 |
| [`agents-hub` crate README](crates/agents-hub/README.md) | Rust crate API 概览与 feature 说明。 |
| [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md) | Native Shell crate 契约与 feature 说明。 |

## 许可证

Apache-2.0 — 见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
