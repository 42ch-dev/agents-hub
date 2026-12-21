# agents-hub

[English](README.md) | **中文**

`agents-hub` 是面向无头编码 agent harness 的能力类型化本地内核与 Native Shell 边界。
它通过声明式清单发现已安装的 harness、验证可执行文件、签发不透明运行时句柄、运行带
顺序流式帧的有界会话，并在关闭时证明进程树已被回收——不需要 PTY 或 TUI。

当前版本：`0.1.0-alpha.0`（GitHub 预发布 / 标签 `v0.1.0-alpha.0`）。Apache-2.0
许可。Workspace 使用 Rust 2024 edition，MSRV `1.97`。

## 功能

- 基于清单的登录 shell 发现，带可执行文件信任校验与不透明运行时句柄。
- 在打开任何会话前给出诚实的驱动能力声明与握手探测。
- 三种会话 profile：`agentic`、`pure_reasoning` 与 `structured_shot`。
- 顺序流式帧（`text`、`thought`、`tool_call`、`tool_call_update`、`status`）、协作
  式取消，以及带 `ReclaimProof` 的受监督进程树回收。
- 封闭的 `PermissionMode`（默认 `DenyAll`，`AllowAll` 受驱动 `permission_policy`
  门控）、确定性拒绝码、模型目录，以及自定义 ACP agent 注册。

## 非目标

- 不提供 PTY、终端 UI 或交互式 TUI 传输层。
- 不提供托管服务、凭据保险库或 provider 代理。
- Native Shell 边界不提供权限回调；权限策略是封闭的静态模式。
- 当前不支持 Windows，也不探测 PowerShell/`cmd`。
- 不是模型 provider；harness 自有凭据由 harness 管理。

## 双宿主：Rust 与 Native Shell

| 宿主 | Crate | 职责 |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | 内核契约、发现、监督、host traits 与按 feature 门控的驱动。 |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | 不透明 Native Shell 0.10 模块边界，只暴露 `AgentsHub` 与 `Session`。 |

Rust 服务、CLI 或嵌入式集成使用 `agents-hub`；需要不透明 JavaScript 边界的
Native Shell 0.10 应用使用 `agents-hub-nshm`。两者封装同一内核。

## Features

只有 `agents-hub` 拥有 `all-drivers`。`agents-hub-nshm` 逐个转发驱动 feature，并
增加仅测试使用的 `fixture` feature；它没有 `all-drivers` feature。

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default = []` | 是（不含内置驱动） | 是（不含内置驱动） |
| `acp`、`claude`、`codex`、`dsh`、`omp-rpc`、`omp-structured-shot`、`pi-rpc` | 有 | 转发给 `agents-hub` |
| `all-drivers` | 有（全部七个驱动） | 无 |
| `fixture` | 无 | 有（仅测试用的脚本化 fixture） |
| Native Shell 0.10（`nsh-core`） | 无 | 有 |

## 支持的 harness

内置清单声明了 **26 个 harness**、**28 个执行 profile binding**：22 个 `acp`、3 个
`native_sdk`（`claude`、`codex`、`dsh`）、2 个 `rpc`（`omp-rpc`、`pi-rpc`）和 1 个
`headless`（`omp-structured-shot`）。完整清单表、驱动能力矩阵、验证层级与自定义 ACP
注册见
[docs/supported-harnesses.md](docs/supported-harnesses.md)。

验证严格分层：26 个条目都是**清单声明（manifest-declared）**；确定性 fixture 测试
属于 **fixture-verified**；**real-binary verification** 仅在已安装二进制的宿主机上
通过一致性矩阵运行。缺失或 `unsupported` 结果从不计为通过，CI 不运行真实 harness
二进制，`claude` 的真实一致性当前报告 `unsupported`，`pig` 仅用于探测（不是内置
harness）。`omp-structured-shot` 的受限 JSON 输出能力基于确定性 fixture 证据标记为
**Supported**（支持 `--model` 选择、禁用回退 overlay、多 `agent_end` 重试恢复、
`result.details` 信封解包与 stderr 脱敏）。本机实机验证已通过 `omp`（`list_models`、
宿主认证 `pure_reasoning`、解包后的 `structured_shot` 与 `30s` 会话预算内的 `agentic`
ACP）以及 `dsh`（通过 `--profile sdk --dump-config` 解析的 `agentic` `Official`），
并均获得干净的 `ReclaimProof`。`codex` `list_models` 已通过（本机 `thread/start` 与
`turn/start` 成功后 turn 在 `60s` 后超时）；`opencode` `list_models` 已通过（`opencode acp`
需要 `AcpDriver` 在 `0.1.0` 中未转发的 provider 认证环境变量）；`kimi` `list_models`
已通过（上游 `kimi 2.7.2` ACP 返回 `end_turn` 但无消息块）；`claude` 与 `pi` 在本机
未安装（仅 fixture 验证）。

## 操作系统、shell 与 CI

- 代码支持 **Linux 和 macOS**（`cfg(unix)`）；CI 任务只运行在 `ubuntu-latest` 上。
- **Windows** 当前无法编译，不受支持：`crates/agents-hub/src/handles.rs` 无条件调用
  `rustix::process::geteuid()`，而 `rustix` 仅支持 Unix；Windows 回收路径使用
  `taskkill`，结果为 `TreeExit::Unverified`。
- Shell 发现探测 `zsh`、`bash`、`fish`，并以 `/bin/sh` 作为回退；不探测 PowerShell
  或 `cmd`。

版本/feature 表、平台矩阵与 workbench 细节见
[docs/hosts-and-platforms.md](docs/hosts-and-platforms.md)。

## 快速开始

- [Rust 快速开始](docs/quickstart-rust.md) — 依赖、features、发现/探测/会话流程、
  自定义 ACP agent、示例命令。
- [Native Shell 快速开始](docs/quickstart-nshm.md) — `nsh.json` 依赖、TypeScript
  发现/会话流程与拒绝处理。
- [概念与安全](docs/concepts-and-security.md) — 权限模式、会话 profile、失败关闭的
  PureReasoning、回环零成本模式、信任校验与不透明边界。

## 桌面 workbench

[`apps/workbench`](apps/workbench/README.md) 是 Native Shell 0.10 桌面应用
`dev.42ch.agents-hub.workbench`，用于交互式发现、能力查看、探测以及 Agentic、
PureReasoning 和 StructuredShot 会话。在**真实（默认）**模式下，它使用主机目录目的地，
并在绑定驱动支持模型选择（`codex`、`omp_structured_shot`、`dsh`、`claude`）时将所选目录
`model` 传递给 `StructuredShot` 会话。其零成本 Loopback/Mock 模式使用仅绑定 `127.0.0.1`
的 `apps/workbench/scripts/loopback-server.ts` 助手。

## 文档

- [宿主与平台](docs/hosts-and-platforms.md)
- [支持的 harness](docs/supported-harnesses.md)
- [Rust 快速开始](docs/quickstart-rust.md)
- [Native Shell 快速开始](docs/quickstart-nshm.md)
- [概念与安全](docs/concepts-and-security.md)
- [`agents-hub` crate README](crates/agents-hub/README.md)
- [`agents-hub-nshm` crate README](crates/agents-hub-nshm/README.md)

## 许可证与声明

Apache-2.0。见 [LICENSE](LICENSE) 和 [NOTICE](NOTICE)。
