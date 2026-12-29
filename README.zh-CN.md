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

把本地编码 Agent CLI 接进自己的应用，通常意味着要维护一堆脆弱的子进程脚本、各不相同的流式协议和杀不干净的残留进程。`agents-hub` 为 Rust 和 Native Shell 应用提供统一的本地内核：自动发现可用工具、托管会话、流式输出，并在关闭时证明进程树已彻底回收。

## 核心特性

- **一套接口接入 26 个本地 Agent** — 自动扫描并验证本机已安装的 CLI，覆盖 7 个驱动，告别各写一套协议胶水。
- **聚焦的会话模式** — 用同一个句柄跑多轮编码协作或严格 JSON 结构化输出任务；密封单回合的 `PureReasoning` 模式属于高级模式，目前仅由 `omp` 提供，并非默认的首次运行模式。
- **实时流式与人工审批** — 实时接收文本、工具调用和执行计划，支持回合中插话纠偏、图片/文件附件，高危操作可暂停交由人工审批。
- **内核不碰 API 密钥** — 直接复用工具自身的登录态与调用方环境，认证失败只返回脱敏错误，不泄露子进程敏感输出。
- **有界执行与回收证明** — 单一超时、干净取消，每次关闭会话都给出进程树回收证明，防止孤儿进程在后台空跑。

需要查阅完整类型、能力矩阵与权限映射？见[概念与安全](docs/concepts-and-security.md)与[支持的 harness](docs/supported-harnesses.md)。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg">
    <img alt="WITHOUT agents-hub 与 WITH agents-hub 对比图：将杂乱的多 CLI 协议胶水、脆弱的 PATH 与登录态、盲目权限和孤儿进程，收束为覆盖 26 个宿主的统一类型化会话、内核零密钥、默认拒绝与人工审批以及进程树回收证明" src="docs/assets/concept-light.jpg" width="100%">
  </picture>
</p>

## 快速开始

### Rust

添加 `agents-hub`（默认 feature 为 `all-drivers`）以及启用 `macros` 和 `rt-multi-thread` 的 `tokio`。将 `<version>` 替换为 crates.io 上的版本，或直接运行 `cargo add agents-hub`。

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

以下示例自动发现首个支持 `SessionProfile::Agentic` 的已验证运行时，通过 `TurnStream` 实时接收并打印文本帧，无论成功还是失败都会显式关闭会话，并在传播回合或关闭错误前检查回收证明。如需按 id 或别名指定已安装的 Agent，可改用 `hub.find_runtime("codex")`；零 CLI 快速试跑可使用 30 行的 `mock-acp` 测试替身（见[最小 ACP 测试替身](docs/quickstart-rust.md#minimal-acp-test-double-mock-acp)）。`SessionOptions::new` 默认使用 `SessionProfile::Agentic` 与 `PermissionMode::DenyAll`。包含人工审批的完整交互示例见 [`crates/agents-hub/examples/stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs)。

```rust,no_run
use std::sync::Arc;
use std::time::Duration;
use agents_hub::{AgentsHub, Discovered, Session, SessionOptions, SessionProfile, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let report = hub.discover_default().await?;
    let mut runtime = None;
    for (_, verdict) in report.candidates {
        if let Discovered::Verified(handle) = verdict {
            if hub.supported_profiles(&handle)?.contains(&SessionProfile::Agentic) {
                runtime = Some(handle);
                break;
            }
        }
    }
    let Some(runtime) = runtime else {
        eprintln!("No verified agentic runtime found. Install a supported CLI or try the mock-acp test double: docs/quickstart-rust.md#minimal-acp-test-double-mock-acp");
        return Ok(());
    };
    let options = SessionOptions::new(hub.cwd()).with_timeout(Some(Duration::from_secs(60)));
    let session: Arc<dyn Session> = Arc::from(hub.open_session(&runtime, options).await?);
    let mut stream = Arc::clone(&session).turn_stream(TurnRequest::agentic("Reply with OK".to_owned()));
    let outcome = async move {
        while let Some(frame) = stream.next_frame().await? {
            if let TurnFrame::Text { delta } = frame { print!("{delta}"); }
        }
        stream.finish().await
    }.await;
    let proof = match session.close().await {
        Ok(proof) => proof,
        Err(close_error) => {
            return Err(std::io::Error::other(match outcome {
                Ok(_) => format!("close failed: {close_error}"),
                Err(turn_error) => format!("turn failed: {turn_error}; close failed: {close_error}"),
            }).into());
        }
    };
    println!(
        "\nreclaim={:?} reason={:?} leader={:?} tree={:?} abort={:?} cleanup={:?}",
        proof.class(), proof.reason, proof.leader_exit, proof.tree_exit, proof.abort, proof.cleanup
    );
    let outcome = outcome?;
    println!("stop={:?}", outcome.stop);
    Ok(())
}
```

### Native Shell

[Native Shell](https://github.com/longbridge/nsh) 是一个原生桌面/应用外壳，内嵌 JavaScript/TypeScript 界面与 Rust 模块。`agents-hub-nshm` 将内核封装为 Rust 模块，通过不透明的 `AgentsHub` / `Session` 边界暴露给 TypeScript 调用方。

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
| 实机验证 Tier-2（单一本地宿主，2026-12-29） | 3 个宿主：`codex 0.180.0`、`opencode 2.6.6`、`omp 19.8.15`（全部绑定） | `codex`、`opencode` 与 `omp`（`acp`）的发现/信任、Tier-1、`list_models`、干净回收与一致性 Tier-2 均通过。 |
| 实机验证 Tier-1 + `list_models`（单一本地宿主，2026-12-29） | 6 个宿主：`kimi 2.7.2`、`pi 1.10.0`、`dsh 0.4.0-rc.1`（两个绑定）、`cursor-agent 2026.11.22-e9042b2`、`qodercli 1.1.103`、`agy 1.6.5` | 发现/信任、Tier-1、`list_models` 与干净回收均通过；Tier-2 在一致性套件中为 N/A。 |
| SDK 支持（`claude-codes`） | 1 个宿主：`claude` | 通过 `claude-codes` SDK（`native_sdk`）支持（`permission_policy`、`structured_shot`、`StreamEvent` 增量流式输出、结构化认证拒绝），并由 CI 中的确定性 fixture 测试覆盖。 |
| 未实机验证的社区 ACP 声明 | 16 个宿主：`hermes`、`devin`、`grok`、`qwen`、`copilot`、`amp`、`kiro-cli`、`kilo`、`vibe-acp`、`codebuddy`、`goose`、`gemini`、`mastracode`、`muse`、`command-code`、`prime-agent` | 未经真实二进制验证；`qwen --experimental-skills` 等风险提示见[社区 ACP 说明](docs/supported-harnesses.md#unverified-community-acp-claims-16-hosts)。 |

> [!NOTE]
> CI 仅执行确定性 fixture 测试，不运行真实 harness 二进制。

### 驱动 × 核心能力

每个宿主绑定到 7 个驱动之一，并非所有驱动都支持全部能力，请勿假设 26 个宿主都具备所有特性：

| 驱动 | streaming（流式输出） | cancel（取消） | HITL 审批（`permission_policy`） | steer（回合中纠偏） | resume（恢复） | multimodal（多模态） | structured_shot（结构化输出） | 模型目录（`listModels`，宿主级） |
|---|---|---|---|---|---|---|---|---|
| `acp` | 是 | 是 | 是 | 否 | 是 | 是 | 否 | 取决于宿主 |
| `claude` | 是 | 是 | 是 | 否 | 是 | 是 | 是 | 否 |
| `codex` | 是 | 是 | 是 | 是 | 是 | 是 | 是 | 是 |
| `dsh` | 是 | 是 | 否 | 是 | 是 | 是 | 否 | 是 |
| `omp-rpc` | 是 | 是 | 否 | 否 | 否 | 否 | 否 | 是 |
| `omp-structured-shot` | 是 | 是 | 否 | 否 | 否 | 否 | 是 | 取决于宿主 |
| `pi-rpc` | 是 | 是 | 否 | 是 | 是 | 否 | 否 | 是 |

`listModels` 读取已验证的宿主目录绑定，而非当前 profile：`acp` 宿主可声明 hub CLI 目录（如 `opencode`、`kimi`、`cursor-agent`、`qodercli`、`agy`），`omp` 宿主的目录可跨其绑定使用。

`PureReasoning` 是高级模式，目前仅由 `omp-rpc`（`omp`）提供，并非默认的首次运行模式。

## 双宿主与 feature

两个 crate 共用同一内核，使用 Rust 2024 edition，采用 Apache-2.0 许可。

| 宿主 | Crate | 默认 feature | MSRV | 依赖下限 |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.11.1` |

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
