# agents-hub

[English](README.md) | **中文**

agents harness runtime 的聚合 SDK。

## 状态

早期阶段。workspace 组织为两个可发布 crate（`agents-hub` 与 `agents-hub-nshm`），驱动按 feature 门控；尚未发布任何 crate。
本项目以 Apache-2.0 许可证发布。当前 kernel 契约与不变量见
[kernel 规格](.agents/specs/architecture/agents-hub-kernel.md)，许可决策见
[许可对齐 ADR](.agents/adr/implemented/architecture/2026-12-16-license-alignment.md)。

## 工作区

- `crates/agents-hub` — 可发布的 kernel：核心契约、manifest/discovery 运行时、supervision，以及按 feature 门控的 ACP（`acp`）与 native（`claude`、`codex`、`dsh`、`omp-rpc`、`pi-rpc`）驱动；`all-drivers` 启用全部驱动
- `crates/agents-hub-nshm` — 可发布的不透明 Native Shell 模块边界，提供 streaming、cancel 与 reclaim，并向 `agents-hub` 转发驱动 feature
- `crates/agents-hub-fixtures` — 内部确定性 fixture 二进制与 fixture 驱动的驱动测试
- `crates/agents-hub-conformance` — 内部八项黑盒一致性测试套件
- `crates/agents-hub-loopback` — 内部回环真实二进制测试 harness

内部 crate 均标记 `publish = false`。

消费者示例与 fixture：

- `examples/mind-viewer-pure-reasoning` — PureReasoning 轮次原型
- `examples/mstar-factory-desktop` — probe、AgenticSession 与 reclaim 原型
- `fixtures/agents-hub-consumer` — NSHM 边界与延迟测试

在仓库根目录运行：

```sh
cargo check --locked --workspace
bash scripts/killing-experiment-loc-report.sh
```

在对应目录下用 `nsh check` 与 `nsh test --release` 运行原型或 fixture。

## 仓库结构

- `.mstarc` — Morning Star harness 布局声明
- `.agents/` — harness 规则（`AGENTS.md`）、ADR 语料、specs、knowledge 与 skills
- `NOTICE` — 项目归属与抽取记录；同样随每个可发布 crate 打包
- `LICENSE` — Apache-2.0；同样随每个可发布 crate 打包

## 许可证

[Apache-2.0](LICENSE) © 2026 42ch.dev
