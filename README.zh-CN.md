# agents-hub

[English](README.md) | **中文**

`agents-hub` 是能力类型化的本地内核与 Native Shell 边界，用于发现经过信任校验的无头编码 agent harness、运行有界的流式会话，并在关闭时证明进程树已完成回收。

## 快速开始

### Rust

运行 `cargo add agents-hub` 即可添加默认启用 `all-drivers` 的内核，或在 `Cargo.toml` 中写入 `agents-hub = "<version>"`，版本号以 crates.io 为准。使用 `#[tokio::main]` 的二进制程序还需要为 `tokio` 启用 `macros` 与 `rt-multi-thread` feature。

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

下面的示例用纯 Rust 扫描 `PATH`，打开第一个支持 `agentic` profile 的已验证运行时，将一条提示词的输出写入 `Vec<TurnFrame>` sink，并在关闭时获取回收证明。`SessionOptions::new` 默认使用 `SessionProfile::Agentic` 与 `PermissionMode::DenyAll`。

```rust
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

在 `nsh.json` 中声明 `agents-hub-nshm`。它的默认 feature 集为 `[]`，因此需要启用 `all-drivers` 或指定的驱动 feature。TypeScript 从已注册的模块名 `"agents-hub"` 导入，`"version": "<version>"` 中的版本号以 crates.io 上的 crate 版本为准。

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

该边界只暴露 `AgentsHub` 与 `Session` 两个类，宿主命令、路径和进程 ID 始终留在内核内部。将示例中的 `cwd` 替换为项目目录。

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

- **内核不处理凭据。** 内核从不读取、映射、注入或记录 provider API key 和凭据环境变量值。harness 使用自身的已存储登录信息或继承的环境变量完成认证。识别出的认证失败返回经过脱敏的 `HOST_AUTH_UNAVAILABLE` 拒绝，`Refused.message` 不复制子进程输出。
- **继承调用方进程环境。** 生产驱动子进程原样继承调用方进程环境，不调用 `env_clear()`，也不按白名单清洗变量。在 Native Shell 应用中，这种继承不受 `nsh.json` 中 JavaScript `process.env` 白名单过滤。调用方需要在启动前控制进程持有的环境变量。
- **封闭的权限模式。** 默认的 `DenyAll` 拒绝驱动转发的每个权限请求。ACP 在 `Default` 下选择拒绝选项（没有拒绝选项时取消请求），默认拒绝（fail-closed）。`Interactive` 将每个权限请求路由到会话的 `ApprovalHandler`（Rust）或 `onApproval` 回调（Native Shell），并保持 fail-closed：缺少处理器、处理器报错、超时或返回 `Cancel` 都会拒绝或取消请求。Codex 在 `DenyAll` 下设置 `AskForApproval::Never`，在 `Default`、`AllowAll` 和 `Interactive` 下设置 `AskForApproval::OnRequest`，并在 thread start、resume 与 structured-shot turn 上设置 `ApprovalsReviewer::User`，避免宿主 auto-review 放宽客户端策略；未显式指定 `SandboxPolicy` 的 `DenyAll` 还会固定只读沙箱。只有 `AllowAll` 会批准 Codex 审批请求，`Interactive` 询问审批处理器，`Default` 会拒绝审批。Claude 路由工具权限请求，并在 `DenyAll` 和 `Default` 下拒绝；只有 `AllowAll` 允许。`acp`、`claude` 和 `codex` 声明了 `permission_policy` 并路由权限决策；不路由权限策略的驱动（`dsh`、`omp-rpc`、`omp-structured-shot` 和 `pi-rpc`）保留宿主或 SDK 默认行为，并拒绝 `AllowAll` 和 `Interactive`。

完整规则见[凭据与进程环境策略](docs/concepts-and-security.md#credentials-and-process-environment)和[权限模式说明](docs/concepts-and-security.md#permission-modes)。

## 功能概览

- 降低接入成本：纯 Rust 扫描 `PATH`、签发不透明运行时句柄，并默认启用 `all-drivers`。在真实 `HOME` 下运行用户 shell 的登录 shell 探测仅在使用者显式选择时运行。
- 如实声明驱动能力与支持级别，在发送模型提示词前完成握手探测，并通过有序多绑定宿主定义路由会话（`SessionOptions.binding` / `ContractView.binding`），配合 `host_auth_status_for_binding` 按绑定跟踪主机认证状态。
- 支持三种会话 profile：`agentic`、`pure_reasoning` 与 `structured_shot`，其中 `claude` 支持 `permission_policy`、`structured_shot`、`StreamEvent` 增量流式输出与结构化认证拒绝。
- 按顺序流式输出 `text`、`thought`、`tool_call`、`tool_call_update`、`status` 与 `plan` 帧；`tool_call_update` 在输出之外还携带可选的结构化 `status`、`isError`、`exitCode` 与 `diff`。模型和工具载荷原样传递，Native Shell 边界只校验不透明元数据；显式的每 turn 64 MiB 帧内存上限会返回 `PROTOCOL_ERROR`，而不是静默截断帧。
- 支持单一整体 turn 超时限制（`SessionOptions.timeout` 或 `timeoutMs`）、协作式取消、带 `ReclaimProof` 的进程树监督回收，以及未回收进程树的同步 `Drop` 强制清理保护。
- `pure_reasoning` 会话要求调用方授权目标，并在提示词写入前执行 8 步前置检查；任何不匹配都会拒绝执行且不写入提示词（fail-closed）。
- 使用单一失败通道：Rust 返回 `Result::Err(Refused)`，Native Shell 拒绝 Promise。另提供 `inspect_profile` / `inspect_profile_binding`、`probe_for` / `probe_for_binding`、一次性 `run_once` / `runOnce`、分层模型目录发现（分级目录 `catalog`、`default_only`、`session_advertised` 与 `unavailable`，其中 `default_only` 仍列出默认模型；区分真实 provider（`kind: "real"`）与 `host_managed` provider）、模型与 provider 选择以及可选的 `reasoning_effort` / `service_tier`（`supports_model_selection` / `supportsModelSelection`、`supports_model_provider` / `supportsModelProvider`、`supports_reasoning_effort` / `supportsReasoningEffort`、`supports_service_tier` / `supportsServiceTier`）、会话内 `advertised_models` / `current_model` / `set_model`（NSHM `advertisedModels` / `currentModel` / `setModel`）、`Refused.prompt_dispatched`（NSHM `promptDispatched`）、`Cleanup::NotNeeded`（NSHM `"not_needed"`）、`DiscoveryOptions` / `discover_with_options`（NSHM `discover(options?)`）、`omp-structured-shot` / `claude` / `codex` 的 structured-shot 可选 `instructions`、resume、MCP 注入和自定义 ACP agent 注册。NSHM 将闭合枚举暴露为 `PropEnum` 字符串字面量联合，使用带 tag 的 `McpServerView` 联合，暴露 `Session.id()` / `capabilities()`，新增 `FrameView` `"plan"`，并对已销毁 hub/session 的调用统一抛出 `HANDLE_CLOSED`。v0.5.0 接口新增交互式 HITL 审批（`PermissionMode::Interactive`、`ApprovalHandler` / `onApproval`、`ApprovalRequestView`、`ApprovalOptionView`、`ApprovalDecisionView`）、多模态 `ContentBlock` / `TurnRequestView.attachments`（`text`、`image_base64`、`image_path`、`file_ref`）、闭环 `resumeToken()` / `resume`、回合中 `steer()`、`SandboxPolicy`（`SandboxPolicyView`）、agentic `instructions` / `maxTurns` 与 `env`、富 `UsageView` 字段（`cacheReadTokens`、`cacheWriteTokens`、`reasoningTokens`、`costUsd`、`contextWindowUsed`、`contextWindowSize`）、可操作的拒绝码（`RATE_LIMITED`、`QUOTA_EXCEEDED`、`MODEL_NOT_FOUND`、`CONTEXT_OVERFLOW`）以及脱敏的 discovery 失败原因（`probeFailedReasons`、`untrustedReasons`）。
- `FrameSink` 已为闭包、`()`、`Vec<TurnFrame>` 以及 `Mutex` 或 `Arc<Mutex<Vec<TurnFrame>>>` 实现，不要求 `Sync`。

## 非目标

- 不提供 PTY、终端 UI 或交互式 TUI 传输层。
- 不提供托管服务、凭据保管库或 provider 代理；harness 自行持有和保存凭据。
- Native Shell 边界不提供任意权限回调钩子，权限策略是封闭的模式枚举；`Interactive` 通过单个 fail-closed 的 `onApproval` 回调按请求路由审批。

## 双宿主：Rust 与 Native Shell

| 宿主 | Crate | 职责 |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | 内核契约、清单与发现运行时、监督与回收证明、host traits 与按 feature 门控的驱动。 |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | 不透明的 Native Shell 0.11 模块边界，只暴露 `AgentsHub` 与 `Session`。 |

两个 crate 封装同一个内核。采用 Apache-2.0 许可，使用 Rust 2024 edition。`agents-hub` 的 MSRV 为 `1.89`；`agents-hub-nshm` 受 `nsh-core` 0.11.0 下限约束，MSRV 为 `1.97`。

## 功能特性

`agents-hub` 默认启用 `all-drivers`，首次会话无需额外配置 feature。使用 `default-features = false` 可构建仅含内核的精简版本。`agents-hub-nshm` 显式转发各驱动 feature，默认值为 `[]`。

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]`（无） |
| `acp`、`claude`、`codex`、`dsh`、`omp-rpc`、`omp-structured-shot`、`pi-rpc` | 支持 | 转发给 `agents-hub` |
| `all-drivers` | 支持（全部 7 个驱动） | 支持（全部 7 个驱动） |
| `omp-structured-shot` 层级标签 | **Experimental** | **Experimental** |

如果运行时对应的驱动 feature 未启用，打开会话会返回 `UNSUPPORTED`，拒绝消息会指出提供该驱动的 Cargo feature。已发布的 crate 不包含测试专用 Cargo feature 或 mock 产物。

## 支持的 harness

内置清单（`crates/agents-hub/harnesses.json`，schema 版本 2）声明了 26 个宿主和 29 个执行 profile 绑定：23 个 `acp`、3 个 `native_sdk`（`claude`、`codex` 和 `dsh`）、2 个 `rpc`（`omp-rpc` 和 `pi-rpc`），以及 1 个 `headless`（`omp-structured-shot`，**Experimental**）。`dsh` 声明了有序多绑定路由，优先使用 `native_sdk` 绑定，并以 `acp`（`--profile acp`）作为回退。

完整清单表和能力矩阵见[支持的 harness](docs/supported-harnesses.md)。验证层级只使用三个标签：

- **Supported**：绑定驱动已实现该 profile，并由确定性 fixture 测试覆盖。如有真实二进制验证证据，会记录在发布验证日志中。
- **Experimental**：已实现且可用，但尚未承诺稳定性。即使 `omp-structured-shot` 的 `output_schema` 代码级能力为 `CapabilitySupport::Supported`，其层级标签仍为 **Experimental**。
- **Detection-only**：发现流程可以定位并校验可执行文件信任，但不断言会话协议行为。`pig` 属于 Detection-only，不是内置 harness。

CI 不执行真实 harness 二进制。带日期的实机验证结果记录在发布验证日志中。

## 操作系统、shell 与 CI

- Linux、macOS 和 Windows 支持运行时会话。PR CI 在 Ubuntu Linux（`ubuntu-latest`）上运行；macOS、Windows 与 Nix 通过独立的非 PR 工作流（`macos.yml`、`windows.yml` 和 `nix.yml`）覆盖，触发条件为向 `main` 推送、每日定时任务和手动触发。当前 CI 触发条件见[宿主与平台](docs/hosts-and-platforms.md)。
- `.github/workflows/windows.yml` 在 `windows-latest` 上验证 clippy、`agents-hub-nshm` 检查以及 Windows 库测试与集成测试，覆盖 NTFS DACL/SID 可执行文件信任、带安全批处理调用的 `PATHEXT`/`.cmd` 发现，以及带 PID 列表回收观测的 Win32 Job Object 监督。
- 默认发现流程用纯 Rust 扫描调用方 `PATH`。在 Windows 上按 `PATHEXT` 扩展名解析（`.exe` 优先）并校验 `.cmd`/`.bat` 参数。可选的登录 shell 探测在真实 `HOME` 下运行用户 shell，覆盖 `zsh`、`bash` 和 `fish`，并以 `/bin/sh` 作为回退。

## 桌面 workbench

[`apps/workbench`](apps/workbench/README.md) 是 Native Shell 0.11 桌面应用 `dev.42ch.agents-hub.workbench`，支持交互式发现、profile 查看、握手探测和三种会话 profile。界面展示按绑定的 `hostAuth` 标记、`PermissionMode` 选择器（`none` / 默认 `denyAll` / `default` / `allowAll` / `interactive`）、HITL 审批提示、多模态附件、resume token 与 Resume、`SandboxPolicy`/`instructions`/`maxTurns`、回合中 `steer()`、`Plan`/结构化 `tool_call_update`/富 `UsageView` 渲染、脱敏 discovery 失败原因、`agentic` 与 `structured_shot` 模型选择、turn `usage` 摘要，并在多个绑定归属同一 profile 时提供绑定选择器。它的 **Loopback / Mock** 模式使用未发布的 `crates/agents-hub-dev` crate 和仅监听 `127.0.0.1` 的本地脚本，仅供开发使用。生产驱动不包含回环 URL 推断或合成 `models.yml` 的分支。[`examples/mstar-factory-desktop`](examples/mstar-factory-desktop/README.md) 演示了在 `agentic` 会话上接入 `mcpServers`。

## 已知限制

- Windows 运行时支持由非 PR 的 `windows.yml` 工作流在 `windows-latest` 上验证（NTFS DACL/SID 可执行文件信任、带安全批处理调用的 `PATHEXT`/`.cmd` 发现、带 PID 列表回收观测的 Win32 Job Object 监督）。不提供 PTY 或 TUI 传输，也不提供 PowerShell 或 `cmd` 登录 shell 探测。
- 在 Unix 上，进程回收以进程组为范围：调用 `setsid()` 的后代会脱离受监督进程组，不会被按进程组的回收阶梯观测或发信号。
- Native Shell 测试辅助代码仅存在于未发布的工作区 crate `crates/agents-hub-dev`（`publish = false`）中，不向 crates.io 发布独立的测试 crate。其 `supervise` 模块通过 `#[path]` 属性复用 `crates/agents-hub/src/supervise/{reclaim,request,spawn,tree}.rs`（Windows 上还包括 `win32_job.rs`）。
- `flake.nix` 固定了 fenix Rust `1.97.0` 工具链源并提交了 `flake.lock`；其 devShell 提供固定的 Rust/Node 与基础构建工具（不预装 26 个 harness CLI），独立的非 PR `nix.yml` 工作流在 Ubuntu Linux 上校验锁定元数据、flake 检查和开发 shell。`nix develop` 仍是 PR CI 之外的可选工具。

## 文档

- [Rust 快速开始](docs/quickstart-rust.md)
- [Native Shell 快速开始](docs/quickstart-nshm.md)
- [概念与安全](docs/concepts-and-security.md)
- [宿主与平台](docs/hosts-and-platforms.md)
- [支持的 harness](docs/supported-harnesses.md)
- [`agents-hub` crate README](crates/agents-hub/README.md)
- [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md)

## 许可证与声明

Apache-2.0。见 [LICENSE](LICENSE) 和 [NOTICE](NOTICE)。
