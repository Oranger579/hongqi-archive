# Changelog

All notable changes to `hongqi-archive` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed
- 全面重写 `README.md`，新增徽章、目录导航、AI 提问示例、TUI 快捷键速查表、Claude Code 接入方式、升级/卸载指南与常见问题（FAQ）。
- 新增 `CHANGELOG.md` 与 GitHub Issue 模板（Bug 反馈、功能建议、史料校勘反馈）。
- 完善 `Cargo.toml` 包元数据（`readme`、`keywords`、`categories`）。

## [0.2.0] - 2026-12-08

### Added
- **结构化 MCP 检索**：`search_periodicals` 新增 `terms`、`operator`（`all`/`any`）、`exclude`、字段限定（`title`/`authors`/`body`）、`year_from`/`year_to`、`issue_number`/`issue_order`/`issue_label`/`resource_id` 与 `include_total` 参数，正文命中附带 `read_offset` 证据窗口。
- **中文卷期名扫描件映射**：数据库新增 `issue.scan_filename`，支持将 288 份原刊 PDF 规范命名为中文卷期名（如 `1964年第01期.pdf`、`1964年第17-18期.pdf`），同时向后兼容 `scans/<UUID>.pdf`；`import_redflag.py` 新增 `--plan-scans` 与 `--migrate-scans` SHA-256 核对迁移命令。
- **Windows & Linux 一键部署套件**：新增 `install.ps1`、`install.cmd`、`install.sh` 与 `scripts/package_release.py`，支持 SHA-256 逐包校验、自动备份增量配置 Antigravity / Claude Desktop / Cursor / Codex，以及本地离线包安装与自检。
- **CI / Release 自动化与开源发布**：新增 `.github/workflows/ci.yml`、`.github/workflows/release.yml` 与 `LICENSE`（MIT），正式公开 `Oranger579/hongqi-archive` 仓库并发布双端二进制 + 离线数据库 + 可选原刊扫描件完整资产。

### Improved
- 优化查询执行路径与分页性能，支持跳过精确总数统计以加速翻页浏览。
- 强化 `import_redflag.py` 扫描件迁移事务与回滚保护。

## [0.1.0] - 2026-12-02

### Added
- 初始版本：基于 Rust + SQLite FTS5 的《红旗》（1958–1976 年）离线全文检索程序，集成 TUI、CLI 与只读 MCP Server。
