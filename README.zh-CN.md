# agents-hub

[English](README.md) | **中文**

`agents-hub` 是面向无头编码 agent harness 的能力类型化本地内核与 Native Shell 边界。
它通过声明式清单发现已安装的 harness、校验可执行文件信任、签发不透明运行时句柄、运行
带顺序流式帧的有界会话，并在关闭时证明进程树已被回收——不需要 PTY 或 TUI。

当前版本：`0.1.0-alpha.0`（GitHub 预发布 / 标签 `v0.1.0-alpha.0`）。
Apache-2.0 许可。Rust 2024 edition。`agents-hub` MSRV `1.89`；`agents-hub-nshm`
MSRV `1.97`（其 `nsh-core` 0.10.1 下限）。

## 设计原则：采用者摩擦优先

永久设计原则是最小化第三方库采用者摩擦——绝不为内部仪式或臆测性防御规则给集成者增加
负担。每一条保留的公共契约都必须由真实故障或真正的硬不变量所迫。因此生产驱动子进程默认
继承调用方进程环境，发现流程使用纯 Rust 扫描调用方 `PATH`（登录 shell 探测仅限显式主动
选择），并且 `agents-hub` 默认启用开箱即用的 `all-drivers` feature 集，让第一次调用无需
逐个点名驱动 feature 即可工作。

## 凭据与进程环境

- **内核零秘密处理。** 内核从不读取、解析、映射、选择、注入、转发、通过 DTO 或 Native
  Shell 视图接受、或记录 provider API key 或凭据环境变量值。不存在硬编码的
  provider 到环境变量键的映射，也不存在凭据保险库或代理。
- **调用方进程环境继承。** 生产驱动子进程默认继承调用方进程环境——没有 `env_clear()`
  或 allowlist 秘密隔离。被启动的 harness 及其工具能看到调用方持有的全部变量，包括秘密。
  调用方负责环境清洁，并通过启动 `agents-hub` 时的环境控制隔离。在 Native Shell 应用中，
  这种原生驱动子进程继承**不会**被 `nsh.json` 的 JavaScript `process.env` allowlist 过滤。
- **宿主负责认证。** harness 使用自己的已存储登录或继承的调用方环境完成认证。仅依赖环境
  变量的 provider（如 `pi` 与 `dsh deepseek-official`）在调用方环境提供认证时即可工作。
  被识别为认证失败的请求返回经过脱敏的 `HOST_AUTH_UNAVAILABLE` 拒绝，使用每宿主固定的
  消息，并且不会把子进程输出复制到 `Refused.message`。分类分为两层：`acp` 与 `codex`
  只使用结构化错误码——ACP 的 `-32000 AuthRequired`，以及 Codex 在终止性 turn 错误、
  不重试的错误通知或 JSON-RPC 错误 `data` 中携带的 `codexErrorInfo: unauthorized`；
  `pi-rpc`、`dsh` 与 `omp-rpc` 对显式认证拒绝 RPC 错误帧分类，`dsh`、`omp-rpc` 与
  `omp-structured-shot` 还会对有界读取并排空的 stderr 认证失败诊断分类。`claude` 尚未
  提供认证专用分类器，可能返回 `PROTOCOL_ERROR` 或 `TIMEOUT`。已安装的 `omp` ACP 仍可能
  返回通用 `PROTOCOL_ERROR`（约 2 ms，无 `-32000`），已安装的 `codex` 仍可能返回
  `TIMEOUT`（80–90 s，无 `unauthorized` 事件）；这些是宿主限制，不算通过。所有驱动都
  不会为猜测认证状态读取凭据文件或宿主配置文件，不会把 `TIMEOUT` 重新分类为
  `HOST_AUTH_UNAVAILABLE`，也不会把子进程 stderr、对端文本、argv、环境变量值或宿主路径
  回显到 `Refused.message`。Rust 与 Native Shell 按运行时绑定报告
  `HostAuthStatus::{Unobserved, Ready, Unavailable}`；Rust 公开
  `AgentsHub::host_auth_status_for`。认证不可用绝不等于
  `CapabilitySupport::ProtocolUnsupported`。
- **alpha 行为变更。** 这与 `0.1.0-alpha.0` 不同：旧版使用 `env_clear()` 加非秘密
  allowlist 清洗驱动子进程。MCP stdio 的 `env_keys` 仍是面向调用方自有 MCP 服务器的独立
  具名契约。

完整契约见 [概念与安全](docs/concepts-and-security.md)。

## 功能

- 纯 Rust 合并调用方 `PATH` 发现（或显式 `ProbeEnv`）、跨平台 `PathEnrichment` 与文件级
  可执行文件信任校验，签发不透明运行时句柄。隔离登录 shell 探测仅作为显式主动选择提供。
- 打开任何会话前给出诚实的驱动能力声明、支持级别与握手探测，并按已验证宿主 profile
  binding 路由。
- 三种会话 profile：`agentic`、`pure_reasoning` 与 `structured_shot`。
- 顺序流式帧（`text`、`thought`、`tool_call`、`tool_call_update`、`status`）；模型/工具
  载荷内容原样通过，只有不透明元数据在 Native Shell 边界校验。
- 唯一的整体 turn 截止时间（`SessionOptions.timeout` / Native Shell `timeoutMs`）、
  协作式取消、带 `ReclaimProof` 的受监督进程树回收，以及针对未回收进程树的同步 `Drop`
  安全网。
- 封闭的 `PermissionMode`（默认 `DenyAll`；驱动路由权限策略时可用 `AllowAll`；`Default`
  保留宿主/SDK 默认行为，ACP 通过拒绝或取消失败关闭）、确定性拒绝码、单一失败通道（`Result::Err(Refused)` / Promise 拒绝）、
  只读模型目录、显式模型选择、resume 与 MCP 注入，以及自定义 ACP agent 注册。
- 低样板 Rust 入口：`ProbeEnv::current()`、`hub.discover_default()`、可构造请求 builder，
  以及为闭包、`()`、`Vec<TurnFrame>` 和 `Mutex`/`Arc<Mutex<Vec<TurnFrame>>>` 实现的
  `FrameSink`，不要求 `Sync`。

## 非目标

- 不提供 PTY、终端 UI 或交互式 TUI 传输层。
- 不提供托管服务、凭据保险库或 provider 代理；内核不是模型 provider，也从不处理 provider
  秘密。harness 自行认证并保管凭据。
- Native Shell 边界不提供权限回调；权限策略是封闭的静态模式。
- 当前不支持 Windows，也不探测 PowerShell/`cmd`。

## 双宿主：Rust 与 Native Shell

| 宿主 | Crate | 职责 |
|---|---|---|
| Rust | [`agents-hub`](crates/agents-hub/README.md) | 内核契约、清单与发现运行时、监督与回收证明、host traits 与按 feature 门控的驱动。 |
| Native Shell (NSHM) | [`agents-hub-nshm`](crates/agents-hub-nshm/README.md) | 不透明 Native Shell 0.10 模块边界，只暴露 `AgentsHub` 与 `Session`。 |

Rust 服务、CLI 或嵌入式集成使用 `agents-hub`；需要不透明 JavaScript 边界的 Native Shell
0.10 应用使用 `agents-hub-nshm`。两者封装同一内核。

## Features

`agents-hub` 默认启用 `all-drivers` 以获得开箱即用的工作配置；使用
`default-features = false` 可获得精简的仅内核构建。`agents-hub-nshm` 显式转发每个驱动
feature，同时提供 `all-drivers`；其默认保持 `[]` 以支持精简构建。已发布 crate 不随附测试
专用 Cargo feature 或 mock 产物。

| Feature | `agents-hub` | `agents-hub-nshm` |
|---|---|---|
| `default` | `all-drivers` | `[]`（无） |
| `acp`、`claude`、`codex`、`dsh`、`omp-rpc`、`omp-structured-shot`、`pi-rpc` | 有 | 转发给 `agents-hub` |
| `all-drivers` | 有（全部七个驱动） | 有（全部七个驱动） |
| `omp-structured-shot` 层级标签 | **Experimental** | **Experimental** |

为某个运行时打开会话而对应驱动 feature 未启用时返回 `UNSUPPORTED`，拒绝消息会点名提供该
驱动的 Cargo feature。

## 支持的 harness

内置清单（`crates/agents-hub/harnesses.json`，schema 版本 2）声明 **26 个宿主**、
**28 个执行 profile binding**：22 个 `acp`、3 个 `native_sdk`（`claude`、`codex`、
`dsh`）、2 个 `rpc`（`omp-rpc`、`pi-rpc`）和 1 个 `headless`
（`omp-structured-shot`，**Experimental**）。完整清单表、驱动能力矩阵、支持级别表、
验证层级与自定义 ACP 注册见
[docs/supported-harnesses.md](docs/supported-harnesses.md)。

验证层级只使用三个标签：

- **Supported**——该 profile 的绑定驱动已实现，并由确定性 fixture 测试覆盖（有真实二进制
  证据时记录在发布验证日志中，而非在这些页面断言）。
- **Experimental**——已实现且可用，但尚未承诺稳定。`omp-structured-shot` 在所有层级语境
  中都是 **Experimental**；其代码级 `output_schema` 的 `CapabilitySupport::Supported` 语义
  不变。
- **Detection-only**——发现流程能定位并信任校验可执行文件，但此处不断言其会话线协议行为。
  缺失或 `unsupported` 结果从不计为通过。`pig` 仅为 Detection-only，不是内置 harness。

CI 不运行真实 harness 二进制。带日期的实机验证结果属于发布验证日志，不属于这些契约页面。

## 操作系统、shell 与 CI

- 代码支持 **Linux 和 macOS**（`cfg(unix)`）。CI 在 Linux runner 上运行，并包含一个
  `macos-latest` 任务以覆盖 macOS 进程组/回收路径。
- **Windows** 当前无法编译且不受支持：无条件使用 Unix 专用进程身份与回收路径。
- Shell 发现使用纯 Rust 扫描调用方 `PATH`。可选登录 shell 探测仅在显式主动选择时覆盖
  `zsh`、`bash`、`fish`，并以 `/bin/sh` 作为回退；不探测 PowerShell 或 `cmd`。
- **可选 Nix 容器模式工具已推迟。** `flake.nix` 固定了 fenix Rust `1.97.0` 工具链源，
  但没有提交 `flake.lock`，且 `nix develop` 未经验证。这是仅影响可选容器模式工具、
  不影响 crate 发布的显式 post-0.1.0 延期；不要依赖已锁定或已验证的 Nix shell。

每 crate 版本/feature 事实、平台支持、可选 Nix 限制与 workbench 细节见
[docs/hosts-and-platforms.md](docs/hosts-and-platforms.md)。

## 快速开始

- [Rust 快速开始](docs/quickstart-rust.md)——依赖、features、`ProbeEnv::current()` /
  `discover_default()`、闭包与 `Vec` 帧 sink、发现/探测/会话流程、自定义 ACP agent、示例
  命令。
- [Native Shell 快速开始](docs/quickstart-nshm.md)——`nsh.json` 依赖、TypeScript 发现、
  `inspectProfile`、探测/会话/结果流程与宽容拒绝解析。
- [概念与安全](docs/concepts-and-security.md)——采用者摩擦优先、凭据与调用方环境继承、
  权限模式、会话 profile、唯一截止时间、失败关闭的 PureReasoning、载荷保真、信任校验与
  不透明边界。

## 桌面 workbench

[`apps/workbench`](apps/workbench/README.md) 是 Native Shell 0.10 桌面应用
`dev.42ch.agents-hub.workbench`，用于交互式发现、profile 与能力查看、探测，以及 Agentic、
PureReasoning 和 StructuredShot 会话。在**真实（默认）**模式下，它使用宿主目录目的地，并
在绑定驱动支持模型选择时将所选目录 `model` 传给 `StructuredShot` 会话。其
**Loopback / Mock** 模式是开发专用机制，由未发布的 `crates/agents-hub-dev` crate 与
`apps/workbench/scripts/loopback-server.ts` 独立 `127.0.0.1` helper 提供；生产驱动不含
回环 URL 推断、隔离 `HOME` 重写、合成 `models.yml` 或 debug-only 分支。

## 已知限制与路线图

- 面向没有 Rust 入口的 Native Shell 应用的独立已发布 `agents-hub-nshm-testing` crate
  计划在 `0.2.0` 提供；它不属于 `0.1.0`，本版本不发布任何 testing crate。
- 可选 Nix 容器模式的 `flake.lock` 生成与 `nix develop` 验证按上文推迟到 post-0.1.0。
- 不支持 Windows，也不提供 PTY/TUI 传输。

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
