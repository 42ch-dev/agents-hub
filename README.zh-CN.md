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

把本地编码 Agent CLI 接进自己的应用，通常意味着要维护一堆脆弱的子进程脚本、各不相同的流式协议和杀不干净的残留进程。`agents-hub` 为 Rust、Native Shell 与 stdio 客户端提供统一的本地内核：自动发现可用工具、托管会话、流式输出，并在关闭时证明进程树已彻底回收。

## 核心特性

- **一套接口接入 26 个本地 Agent** — 自动扫描并验证本机已安装的 CLI，覆盖 7 个驱动，告别各写一套协议胶水。
- **内置品牌素材** — 为全部 26 个 harness 提供打包的展示元数据与官方 SVG 图标，自定义条目回退为确定性字首字母徽标；在 Rust 与 Native Shell 边界以静态目录读取，无需发现或会话。
- **聚焦的会话模式** — 用同一个句柄跑多轮编码协作或严格 JSON 结构化输出任务；密封单回合的 `PureReasoning` 模式属于高级模式，目前仅由 `omp` 提供，并非默认的首次运行模式。
- **实时流式与人工审批** — 实时接收文本、工具调用和执行计划，支持回合中插话纠偏、图片/文件附件，高危操作可暂停交由人工审批。
- **内核不碰 API 密钥** — 直接复用工具自身的登录态与调用方环境，认证失败只返回脱敏错误，不泄露子进程敏感输出。
- **有界执行与回收证明** — 单一超时、干净取消，每次关闭会话都给出进程树回收证明，防止孤儿进程在后台空跑。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg">
    <img alt="WITHOUT agents-hub 与 WITH agents-hub 对比图：将杂乱的多 CLI 协议胶水、脆弱的 PATH 与登录态、盲目权限和孤儿进程，收束为覆盖 26 个宿主的统一类型化会话、内核零密钥、默认拒绝与人工审批以及进程树回收证明" src="docs/assets/concept-light.jpg" width="100%">
  </picture>
</p>

## 快速开始

### 独立 CLI（30 秒）

安装已发布的 `agents-hub` crate 并运行无提示诊断：

```sh
cargo install agents-hub
agents-hub doctor
```

在仓库检出中可用 `cargo build -p agents-hub --bin agents-hub` 构建同一二进制，并将下文的 `agents-hub` 替换为 `./target/debug/agents-hub`。

按 id 或别名对已安装 harness 跑一个有界回合，也可以直接跑任意 ACP stdio 程序。没有安装 harness？使用仓库自带的 mock ACP 测试替身：

```sh
agents-hub run --agent codex "Reply with OK"
agents-hub run --acp "$PWD/examples/stdio-clients/mock-acp" "Reply with OK"
```

`run` 实时流式输出文本，支持 `--permission interactive`（stderr 上的 `[y/N]` 审批），在 `Ctrl-C` 时协作取消，并始终打印 `ReclaimProof`。`agents-hub harnesses [--json] [--agent <id>] [--include-icons]` 无需发现运行时即可打印静态 harness 展示目录。完整参数、JSON NDJSON 事件、退出码与脱敏规则见 [CLI 参考](docs/cli.md)。

### Rust

添加 `agents-hub`（默认 feature 为 `all-drivers`、`cli` 与 `brand-assets`）以及启用 `macros` 和 `rt-multi-thread` 的 `tokio`。将 `<version>` 替换为 crates.io 上的版本，或直接运行 `cargo add agents-hub`。仅使用库的精简构建可设置 `default-features = false`。

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`hub.stream_once` 会打开会话、流式接收帧、在每条路径上关闭会话，并在返回前校验回收证明：

```rust,no_run
use agents_hub::{AgentsHub, SessionOptions, TurnFrame, TurnRequest};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let hub = AgentsHub::new().with_cwd(std::env::current_dir()?);
    let runtime = hub.find_runtime("codex").await?.ok_or("codex is not verified on PATH")?;
    let options = SessionOptions::new(hub.cwd())
        .with_timeout(Some(std::time::Duration::from_secs(60)));
    let (outcome, proof) = hub.stream_once(&runtime, options, TurnRequest::agentic("Reply with OK".to_owned()), |frame| {
        if let TurnFrame::Text { delta } = frame { print!("{delta}"); }
        Ok(())
    }).await?;
    println!("\nstop={:?} reclaim={:?}", outcome.stop, proof.class());
    Ok(())
}
```

`SessionOptions::new` 默认使用 `SessionProfile::Agentic` 与 `PermissionMode::DenyAll`。可将 `"codex"` 替换为任意清单 id/别名或 ACP mock。发现、profile、审批、模型与自定义驱动的完整说明见 [Rust 快速开始](docs/quickstart-rust.md) 与 [`stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs)。

### Node.js、Python 与 Native Shell

`agents-hub serve` 通过 stdio 以 NDJSON JSON-RPC 2.0 暴露同一内核。零依赖客户端与 smoke 测试位于 [examples/stdio-clients/](examples/stdio-clients/README.md)；逐方法契约（运行时/会话方法、`session/frame`、双向 `session/approval_request`、错误与关闭回收）见 [CLI 参考](docs/cli.md#serve)。

```sh
bash examples/stdio-clients/smoke.sh
```

Native Shell 应用使用 `agents-hub-nshm` 边界；见 [Native Shell 快速开始](docs/quickstart-nshm.md) 与 [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md)。

## 安全与权限

- **内核不处理凭据。** 内核从不读取、映射、注入或记录 provider API key 及凭据环境变量值。harness 通过自身的已存储登录信息或继承的环境变量完成认证。识别出的认证失败返回脱敏的 `HOST_AUTH_UNAVAILABLE` 拒绝，`Refused.message` 不复制子进程输出。
- **继承调用方进程环境。** 生产驱动子进程原样继承调用方进程环境，不调用 `env_clear()`，也不按白名单清洗变量。调用方需要在启动前控制进程持有的环境变量。
- **封闭的权限模式。** 默认的 `DenyAll` 拒绝转发的权限请求；`Default` 保持 fail-closed；`AllowAll` 与 `Interactive` 要求声明 `permission_policy`。`Interactive` 将每个请求路由到 `ApprovalHandler`（Rust）、`onApproval`（Native Shell）或 `session/approval_request`（`serve`），缺少处理器、报错、超时或返回 `Cancel` 时均 fail-closed。

> [!IMPORTANT]
> 在 Native Shell 应用中，驱动子进程继承的环境变量**不受** `nsh.json` 中 JavaScript `process.env` 白名单的过滤。

独立 CLI 在写入 stdio 前还会对宿主路径、密钥模式与敏感环境变量值做脱敏。见[凭据与进程环境策略](docs/concepts-and-security.md#credentials-and-process-environment)、[权限模式说明](docs/concepts-and-security.md#permission-modes)与 [CLI 安全说明](docs/cli.md#security-and-sanitization)。

## 支持的 harness 与验证分层

内置清单（`crates/agents-hub/harnesses.json`，schema 版本 2）声明 **26 个宿主**与 **29 个执行 profile 绑定**：23 个 `acp`、3 个 `native_sdk`（`claude`、`codex`、`dsh`）、2 个 `rpc`（`omp-rpc`、`pi-rpc`）与 1 个 `headless`（`omp-structured-shot`）。`dsh` 声明有序多绑定回退：优先 `native_sdk`，回退 `acp`（`--profile acp`）。

每个内置条目还提供静态展示元数据（显示名、简称、厂商、主页、登录与安装提示、传输、profile、明暗主题强调色以及官方或字首字母图标），可通过 `agents_hub::brand` 与 Native Shell 静态方法读取；见[图标与展示信息](docs/supported-harnesses.md#logos-and-presentation)。

验证证据与代码级能力支持分开记录，详见[支持的 harness](docs/supported-harnesses.md) 与[验证分层](docs/supported-harnesses.md#verification-tiers)：

| 层级 | 宿主 | 状态 |
|---|---|---|
| 实机验证完整回合（单一本地宿主，2026-12-30） | 7 个宿主：`agy 1.6.5`、`qodercli 1.1.103`、`kimi 2.7.2`、`pi 1.10.0`、`dsh 0.4.0-rc.1`（两个绑定）、`cursor-agent 2026.11.22-e9042b2`、`omp 19.8.16`（`acp`） | 发现/信任、Tier-1、`list_models`、实时流式回合、协作取消与干净回收均通过；`omp` `acp` 的 Tier-2 loopback 通过，取消延迟 `2.603 ms`；`agy` 与 `omp` 版本高于固定版本。 |
| Tier-2 loopback 基线（单一本地宿主，2026-12-30） | 2 个宿主：`codex 0.180.0`、`opencode 2.6.6` | Tier-1 与 Tier-2 loopback 通过（`codex` `host_auth=ready`）；真实模型 live 回合在 45s/60s 内 0 帧超时（`prompt_dispatched=true`），取消与回收干净。 |
| SDK 支持（`claude-codes`） | 1 个宿主：`claude` | 通过 `claude-codes` SDK（`native_sdk`）支持（`permission_policy`、`structured_shot`、`StreamEvent` 增量流式输出、结构化认证拒绝），并由 CI 中的确定性 fixture 测试覆盖。 |
| 未实机验证的社区 ACP 声明 | 16 个宿主：`hermes`、`devin`、`grok`、`qwen`、`copilot`、`amp`、`kiro-cli`、`kilo`、`vibe-acp`、`codebuddy`、`goose`、`gemini`、`mastracode`、`muse`、`command-code`、`prime-agent` | 未经真实二进制验证；`qwen --experimental-skills` 等风险提示见[社区 ACP 说明](docs/supported-harnesses.md#unverified-community-acp-claims-16-hosts)。 |

`omp` `pure_reasoning` 的 Tier-2 loopback 通过，但带有咨询性取消延迟提示（`25.141 ms` 对比 `20 ms` 上限）；`omp` `structured_shot` 通过 Tier-1，但通用 loopback fixture 缺少 `yield` 工具调用。完整带日期明细见[验证分层](docs/supported-harnesses.md#verification-tiers)。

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

`listModels` 读取已验证的宿主目录绑定，而非当前 profile：`acp` 宿主可声明 hub CLI 目录（如 `opencode`、`kimi`、`cursor-agent`、`qodercli`、`agy`），`omp` 宿主的目录可跨其绑定使用。`PureReasoning` 是高级模式，目前仅由 `omp-rpc`（`omp`）提供，并非默认的首次运行模式。

## 双宿主与 feature

两个 crate 共用同一内核，使用 Rust 2024 edition，采用 Apache-2.0 许可。`crates/agents-hub` 还在默认 `cli` feature 下提供 `agents-hub` 二进制（`doctor`、`run` 与 `serve`）。

| 宿主 | Crate | 默认 feature | MSRV | 依赖下限 |
|---|---|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | `all-drivers`、`cli` | `1.89` | — |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | `[]` | `1.97` | `nsh-core` `0.12.0` |

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers`、`cli`、`brand-assets` | `[]`（无） |
| `brand-assets` | 支持（打包 harness 图标/元数据与 `brand` 模块） | 通过 `agents-hub` 始终启用 |
| `acp`、`claude`、`codex`、`dsh`、`omp-rpc`、`omp-structured-shot`、`pi-rpc` | 支持 | 转发给 `agents-hub` |
| `all-drivers` | 支持（7 个驱动） | 支持（7 个驱动） |
| `cli` | 支持（`agents-hub` 二进制） | 否 |

使用 `default-features = false` 可构建不含驱动、CLI 二进制与 `brand` 模块的仅内核精简版 `agents-hub`。若运行时对应的驱动 feature 未启用，打开会话会返回 `UNSUPPORTED` 并指出所需 Cargo feature。已发布的 crate 不包含测试专用 Cargo feature 或 mock 产物。

## 平台与范围

- **运行时支持：** Linux、macOS 与 Windows。PR CI 在 `ubuntu-latest` 上运行；`macos.yml`、`windows.yml` 与 `nix.yml` 在向 `main` 推送、每日定时任务与手动触发时运行。触发规则见[宿主与平台](docs/hosts-and-platforms.md)。
- **Windows 覆盖：** NTFS DACL/SID 可执行文件信任、带安全批处理调用的 `PATHEXT`/`.cmd` 发现，以及带 PID 列表回收观测的 Win32 Job Object 监督。
- **发现 shell：** 默认发现用纯 Rust 扫描 `PATH`；显式开启的登录 shell 探测在真实 `HOME` 下运行用户 shell（`zsh`、`bash`、`fish`，回退 `/bin/sh`）。
- **桌面 workbench：** [`apps/workbench`](apps/workbench/README.md) 是用于发现、探测、会话、审批与回收证明的 Native Shell 桌面界面。
- **已知限制：** 见[已知限制与路线图](docs/hosts-and-platforms.md#known-limitations-and-roadmap)。

## 非目标

- 不提供 PTY、终端 UI 或交互式 TUI 传输层。
- 不提供托管服务、凭据保管库或 provider 代理；harness 自行持有凭据。
- 不提供任意权限回调钩子；`PermissionMode` 为封闭枚举，`Interactive` 通过单个 fail-closed 的 `onApproval` / `ApprovalHandler` / `session/approval_request` 边界路由审批。

## 文档

| 文档 | 用途 |
|---|---|
| [CLI 参考](docs/cli.md) | `agents-hub` 的 `doctor`、`run` 与 `serve` JSON-RPC 2.0 契约、安全说明与 stdio 客户端。 |
| [Stdio 客户端](examples/stdio-clients/README.md) | 零依赖 Node.js 与 Python 客户端，以及 `mock-acp` 与 `smoke.sh`。 |
| [Rust 快速开始](docs/quickstart-rust.md) | Rust 下的首个回合、feature 选择、模型目录、审批与 steering。 |
| [Native Shell 快速开始](docs/quickstart-nshm.md) | 模块配置、`AgentsHub` / `Session` 生命周期与 TypeScript 示例。 |
| [概念与安全](docs/concepts-and-security.md) | 凭据、环境继承、权限模式、profile 与回收证明。 |
| [宿主与平台](docs/hosts-and-platforms.md) | 版本与 MSRV 事实、CI 工作流、workbench 与已知限制。 |
| [支持的 harness](docs/supported-harnesses.md) | 清单表、能力矩阵、模型目录配方与验证分层。 |
| [`agents-hub` crate README](crates/agents-hub/README.md) | Rust crate API 概览与 feature 说明。 |
| [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md) | Native Shell crate 契约与 feature 说明。 |

## 许可证

Apache-2.0 — 见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
