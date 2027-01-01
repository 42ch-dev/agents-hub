<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/hero-dark.svg"><source media="(prefers-color-scheme: light)" srcset="docs/assets/hero-light.svg"><img alt="agents-hub：面向无头编码 agent harness 的能力类型化本地内核与 Native Shell 边界" src="docs/assets/hero-light.svg" width="100%"></picture>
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
- **内置品牌素材** — 为全部 26 个 harness 提供打包的展示元数据与官方 SVG 图标，自定义条目回退为确定性字首字母徽标。
- **聚焦的会话模式** — 用同一个句柄跑多轮编码协作或严格 JSON 结构化输出任务。
- **实时流式与人工审批** — 实时接收文本、工具调用和执行计划，支持回合中插话纠偏、图片/文件附件，高危操作可暂停交由人工审批。
- **内核不碰 API 密钥** — 直接复用工具自身的登录态与调用方环境，认证失败只返回脱敏错误。
- **有界执行与回收证明** — 单一超时、干净取消，每次关闭会话都给出进程树回收证明，防止孤儿进程在后台空跑。

<p align="center">
  <picture><source media="(prefers-color-scheme: dark)" srcset="docs/assets/concept-dark.jpg"><source media="(prefers-color-scheme: light)" srcset="docs/assets/concept-light.jpg"><img alt="WITHOUT agents-hub 与 WITH agents-hub 对比图：将杂乱的多 CLI 协议胶水、脆弱的 PATH 与登录态、盲目权限和孤儿进程，收束为覆盖 26 个宿主的统一类型化会话、内核零密钥、默认拒绝与人工审批以及进程树回收证明" src="docs/assets/concept-light.jpg" width="100%"></picture>
</p>

## 快速开始

### 独立 CLI（30 秒）

安装已发布的 `agents-hub` crate 并运行无提示诊断：

```sh
cargo install agents-hub
agents-hub doctor
```

在仓库检出中可用 `cargo build -p agents-hub --bin agents-hub` 构建同一二进制，并将下文的 `agents-hub` 替换为 `./target/debug/agents-hub`。对已安装 harness 或 mock ACP 测试替身跑一个有界回合——`examples/stdio-clients/mock-acp` 需要仓库检出，发布版 crate 不含该示例：

```sh
agents-hub run --agent codex "Reply with OK"
agents-hub run --acp "$PWD/examples/stdio-clients/mock-acp" "Reply with OK"
```

完整参数、NDJSON 事件、`--permission interactive`、退出码与脱敏规则见 [CLI 参考](docs/cli.md)。

### Rust

添加 `agents-hub` 与 `tokio`（将 `<version>` 替换为 crates.io 上的版本，或运行 `cargo add agents-hub`；仅使用库的精简构建可设置 `default-features = false`）：

```toml
[dependencies]
agents-hub = "<version>"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

`hub.stream_once` 会打开会话、流式接收帧、在每条路径上关闭会话，并在返回前校验回收证明；发现、profile、审批、模型与自定义驱动的完整说明见 [Rust 快速开始](docs/quickstart-rust.md) 与 [`stream_and_approve.rs`](https://github.com/42ch-dev/agents-hub/blob/main/crates/agents-hub/examples/stream_and_approve.rs)：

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

### 其他语言与 Native Shell

Node.js 与 Python 客户端通过 `agents-hub serve` 以 NDJSON JSON-RPC 2.0 stdio 守护进程接入同一内核；零依赖客户端与 `mock-acp` 位于 [examples/stdio-clients/](examples/stdio-clients/README.md)。Native Shell 应用使用 `agents-hub-nshm` 边界，见 [Native Shell 快速开始](docs/quickstart-nshm.md)。

## 安全与权限

- **内核不处理凭据。** 内核从不读取、映射、注入或记录 provider API key 及凭据环境变量值；harness 通过自身的已存储登录信息或继承的环境变量认证，识别出的认证失败返回脱敏拒绝。
- **继承调用方进程环境。** 驱动子进程原样继承调用方进程环境，不调用 `env_clear()`，也不按白名单清洗变量。
- **封闭的权限模式。** 默认的 `DenyAll` 拒绝转发的权限请求；`Default` 保持 fail-closed；`AllowAll` 与 `Interactive` 要求声明 `permission_policy`，缺少处理器、报错、超时或返回 `Cancel` 时均 fail-closed。凭据、权限模式、profile 与回收证明的完整说明见[概念与安全](docs/concepts-and-security.md)。

> [!IMPORTANT]
> 在 Native Shell 应用中，驱动子进程继承的环境变量**不受** `nsh.json` 中 JavaScript `process.env` 白名单的过滤。

## 支持的 harness 与平台

- **7 个驱动、26 个内置 harness** — `claude`、`codex`、`dsh`、`omp`、`pi` 与 21 个 ACP 宿主，内置图标与展示元数据；见[支持的 harness](docs/supported-harnesses.md)。
- **Linux、macOS 与 Windows** — Rust 与 Native Shell 两个 crate，另有 [`apps/workbench`](apps/workbench/README.md) 桌面界面；见[宿主与平台](docs/hosts-and-platforms.md)。
- **无头设计** — 不提供 PTY/TUI、不提供托管代理，也不提供凭据保管库。

## For Agents（面向编码 Agent）

编码 Agent 应阅读 `docs/` 下的详细规范与契约，而不是从这份面向人类的 README 推断规则。

- [docs/cli.md](docs/cli.md) — CLI 参数、NDJSON 事件、`serve` JSON-RPC 2.0 协议、退出码与脱敏规则。
- [docs/quickstart-rust.md](docs/quickstart-rust.md) — Rust SDK 生命周期、feature 标志、审批、模型目录、steering 与自定义驱动。
- [docs/quickstart-nshm.md](docs/quickstart-nshm.md) — Native Shell（`agents-hub-nshm`）配置、TypeScript 边界与静态 brand API。
- [docs/supported-harnesses.md](docs/supported-harnesses.md) — 26 个宿主的清单表、7 个驱动的能力矩阵、目录配方、验证分层、图标与展示信息。
- [docs/concepts-and-security.md](docs/concepts-and-security.md) — 凭据、环境继承、权限模式、profile 与回收证明。
- [docs/hosts-and-platforms.md](docs/hosts-and-platforms.md) — MSRV、Cargo feature 矩阵、CI 工作流、平台行为与已知限制。
- [examples/stdio-clients/README.md](examples/stdio-clients/README.md) — 零依赖 Node.js/Python 客户端与 `mock-acp`。
- [crates/agents-hub/README.md](crates/agents-hub/README.md) 与 [crates/agents-hub-nshm/README.md](crates/agents-hub-nshm/README.md) — crate 级 API 与 feature 参考。

## 许可证

Apache-2.0 — 见 [LICENSE](LICENSE) 与 [NOTICE](NOTICE)。
