# 红旗档案 (`hongqi-archive`)

> 离线检索和阅读《红旗》杂志（1958–1976 年）｜单程序集成 **TUI / CLI / MCP**，支持 Windows 与 Linux 一键部署。
>
> *Offline full-text archive, terminal reader (TUI/CLI), and read-only MCP server for Hongqi (Red Flag, 1958–1976).*

[![CI](https://github.com/Oranger579/hongqi-archive/actions/workflows/ci.yml/badge.svg)](https://github.com/Oranger579/hongqi-archive/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/Oranger579/hongqi-archive)](https://github.com/Oranger579/hongqi-archive/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](LICENSE)
[![Platforms](https://img.shields.io/badge/Platform-Windows%20x64%20%7C%20Linux%20x86__64-informational)](#一键安装)

[核心特性](#核心特性) · [一键安装](#一键安装) · [接入 AI 助手（MCP）](#接入-ai-助手mcp) · [终端使用（TUI / CLI）](#终端使用tui--cli) · [常见问题](#常见问题) · [开发者文档](#开发者文档) · [数据来源与许可](#数据来源与许可)

---

## 核心特性

- **完整离线语料**：预构建 SQLite（FTS5）全文库收录和谐历史档案馆 `archives2` 已录入的 **3,005 篇文章、288 个卷期资源**（1958–1976 年），常见索引查询毫秒级响应。
- **按需挂载原刊扫描 PDF**：默认安装（约 **100 MB**）即可离线检索与读全文，原刊链接自动指向线上地址；加装扫描包（额外约 **662 MB**）即可获得全部 288 份中文卷期名本地 PDF（如 `1964年第01期.pdf`），精准定位扫描页序与印刷页码。
- **三合一单二进制 (`redflag`)**：同一个程序同时提供交互终端界面（TUI）、脚本友好的命令行（CLI）与标准输入输出只读 **MCP Server**。
- **面向文献查证的高级检索**：支持连续短语、多词布尔组合（`all` / `any` / `exclude`）、题名／作者／正文限定、年份区间、正刊与合刊期号过滤；MCP 命中附带证据窗口 `read_offset`，可直达原文段落续读。
- **安全可回滚的一键部署**：每个发布资产均附独立 `.sha256` 校验文件；安装器写入客户端配置前自动生成 `.bak` 备份，仅增量更新 `redflag` 项，不覆盖其他 MCP 配置。

---

## 一键安装

预构建发布包支持 **Windows x64** 与 **Linux x86_64（glibc）**。

程序和语料独立版本化。`v0.2.1` 程序复用 `v0.2.0` 的全文库和可选扫描包，在线安装会从各自的 Release 下载。`latest` 优先读取 GitHub Release 网页的重定向，无需占用 REST API 限额。网页未返回有效版本时才查询 API。

| 安装模式 | 包含内容 | 下载体积 | 适用场景 |
|---|---|---:|---|
| **默认极速版** | `redflag` 程序 + 3,005 篇离线全文库 | ~100 MB | 绝大多数用户：离线检索、读全文、AI MCP 查证（原刊链接自动走线上） |
| **完整扫描版**（`-WithScans` / `--with-scans`） | 默认版 + 全部 288 份中文名原刊 PDF | ~762 MB | 需要完全断网核对原刊扫描页 |

### Windows（PowerShell 5.1 / 7+）

打开 PowerShell 直接运行：

```powershell
# 默认极速版（约 100 MB）
irm https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.ps1 | iex

# 完整扫描版（额外下载 288 份原刊 PDF，约 662 MB）
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.ps1))) -WithScans
```

> **不想敲命令？** 直接前往 [Releases](https://github.com/Oranger579/hongqi-archive/releases/latest) 下载 `hongqi-archive-v*-windows-x64.zip`，解压后双击 **`install.cmd`** 即可完成安装。

<details>
<summary>先下载脚本审阅再运行 / 常用参数（Windows）</summary>

```powershell
Invoke-WebRequest -UseBasicParsing 'https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.ps1' -OutFile install.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1
# 带扫描件、固定版本或自定义目录
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 -WithScans -Version v0.2.1 -DataVersion v0.2.0 -InstallDir 'D:\Tools\hongqi-archive'
```

- 默认安装路径：`%LOCALAPPDATA%\hongqi-archive`
- `-Version TAG` 选择程序版本，`-DataVersion TAG` 选择数据库和扫描包版本。数据版本参数优先于环境变量 `HONGQI_ARCHIVE_DATA_VERSION`，在线默认使用 `v0.2.0`。
- 其他参数包括 `-InstallDir PATH`、`-Repo OWNER/REPO`（也支持环境变量 `HONGQI_ARCHIVE_REPO`）、`-SkipMcpConfig`、`-NoSelfTest`。

</details>

### Linux（`x86_64`）

```bash
# 默认极速版（约 100 MB）
curl -fsSL https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.sh | bash

# 完整扫描版（额外下载 288 份原刊 PDF，约 662 MB）
curl -fsSL https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.sh | bash -s -- --with-scans
```

<details>
<summary>先下载脚本审阅再运行 / 常用参数（Linux）</summary>

```bash
curl -fsSLO https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.sh
bash install.sh
# 带扫描件、固定版本或自定义目录
bash install.sh --with-scans --version v0.2.1 --data-version v0.2.0 --dir "$HOME/tools/hongqi-archive"
```

- 默认安装路径：`~/.local/share/hongqi-archive`，且在目录可写、路径空闲时自动创建软链 `~/.local/bin/redflag`。
- `--version TAG` 选择程序版本，`--data-version TAG` 选择数据库和扫描包版本。数据版本参数优先于环境变量 `HONGQI_ARCHIVE_DATA_VERSION`，在线默认使用 `v0.2.0`。
- 其他参数包括 `--dir PATH`、`--repo OWNER/REPO`（也支持 `HONGQI_ARCHIVE_REPO`）、`--skip-mcp-config`、`--no-self-test`。
- 二进制依赖与 GitHub Actions Ubuntu runner 兼容的 glibc；旧发行版或 ARM 等其他架构请参考下方[从源码构建](#开发者文档)。

</details>

### 本地离线包安装

如果目标机器断网或希望手动从浏览器下载资产，将对应平台包、`db` 包及其同名 `.sha256` 放入同一目录（需要 PDF 时再加入 `scans` 包及其 `.sha256`），然后执行：

```powershell
# Windows
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 -LocalReleaseDir .\release -WithScans -SkipMcpConfig
```

```bash
# Linux
bash install.sh --local-dir ./release --with-scans --skip-mcp-config
```

离线模式支持混放不同版本的包。未通过参数或环境变量指定数据版本时，安装器依次查找与程序同版本的数据库、`v0.2.0` 数据库和目录中最新稳定版数据库。扫描包使用选中的数据库版本。

> 便携用法：也可以直接将程序和 `redflag.sqlite3` 解压到同一目录运行，PDF 放在数据库同级的 `scans/` 目录，或通过环境变量 `REDFLAG_DATABASE` 指定数据库路径。

### 升级与卸载

- **升级**：先关闭正在运行的 `redflag`（及占用 MCP 进程的客户端），重新运行上述安装命令即可原位覆盖升级；若已装过默认版想补装 PDF，带 `-WithScans` / `--with-scans` 再跑一次即可。
- **卸载**：
  - Windows：删除 `%LOCALAPPDATA%\hongqi-archive` 目录，并从已配置的 MCP 客户端中移除 `redflag` 项。
  - Linux：删除 `~/.local/share/hongqi-archive` 和软链 `~/.local/bin/redflag`，并从 MCP 客户端配置中移除 `redflag` 项。

---

## 接入 AI 助手（MCP）

### 装好后可以直接这样问 AI

接入 MCP 并重启/刷新客户端后，可以直接向 AI 提问，例如：

- 「帮我查 1964 年《红旗》里同时提到『全民国家』和『赫鲁晓夫』的文章，列出题名、作者、卷期和页码。」
- 「检索《红旗》1958–1960 年标题含『人民公社』的文章，按时间升序排列并读取第一篇的开头段落。」
- 「核对 1964 年第 18 期《红旗》中关于某段引文的上下文，给出原文摘录和对应的原刊扫描页码。」

### 自动配置与手动配置

一键安装器会自动探测本机已存在的 **Antigravity**、**Claude Desktop**、**Cursor** 与 **Codex** 配置文件：写入前先备份为 `.bak`，仅更新 `redflag` 对应的程序路径与参数；若 Codex 配置存在复杂自定义结构，会安全跳过并打印手动片段。使用 `-SkipMcpConfig` / `--skip-mcp-config` 可跳过自动写入。

#### Antigravity / Claude Desktop / Cursor（JSON）

将以下 `redflag` 项合并到配置文件的 `mcpServers` 中（Windows 请将 `command` 改为类似 `C:\\Users\\<用户名>\\AppData\\Local\\hongqi-archive\\redflag.exe` 的绝对路径）：

```json
{
  "mcpServers": {
    "redflag": {
      "command": "/home/you/.local/share/hongqi-archive/redflag",
      "args": ["mcp"]
    }
  }
}
```

| 客户端 | Windows 配置文件路径 | Linux 配置文件路径 |
|---|---|---|
| **Antigravity** | `%USERPROFILE%\.gemini\config\mcp_config.json` | `~/.gemini/config/mcp_config.json` |
| **Claude Desktop** | `%APPDATA%\Claude\claude_desktop_config.json` | `~/.config/Claude/claude_desktop_config.json`（亦探测小写目录及 `XDG_CONFIG_HOME`） |
| **Cursor** | `%USERPROFILE%\.cursor\mcp.json` | `~/.cursor/mcp.json` |

#### Codex（TOML）

合并到 Windows `%USERPROFILE%\.codex\config.toml` 或 Linux `~/.codex/config.toml`（Linux 安装器亦支持 `CODEX_HOME`）：

```toml
[mcp_servers.redflag]
command = "/home/you/.local/share/hongqi-archive/redflag"
args = ["mcp"]
```

#### Claude Code（CLI 一行添加）

```bash
# Linux
claude mcp add redflag -- "$HOME/.local/share/hongqi-archive/redflag" mcp
```

```powershell
# Windows PowerShell
claude mcp add redflag -- "$env:LOCALAPPDATA\hongqi-archive\redflag.exe" mcp
```

### MCP 工具与查询参数

`redflag mcp` 暴露两个只读工具：

1. **`search_periodicals`**：检索题名、摘要、命中字段、卷期、出处、原刊链接与 `article_id`。正文命中提供最多 3 个 `matches` 证据窗口，将其中的 `read_offset` 和 `max_chars` 传给 `get_article` 可直达对应段落。
2. **`get_article`**：按 `article_id`、`offset`、`max_chars` 分段读取清洗后的正文与引用（偏移按 Unicode 标量值从 `0` 计；默认 6,000 字符、单次上限 12,000 字符）。返回 `range_start`、`range_end`、`total_chars` 与续读位置 `next_offset`；末尾返回 `end_of_article`，越界返回 `offset_out_of_range`，无正文返回 `missing_content`。同一语料库的 `article_id` 可跨会话复用。

| 检索参数 | 说明 |
|---|---|
| `query` | 单个连续字面短语（去首尾空白后最多 512 字符）；与 `terms` 同传时两者均须命中。 |
| `terms`、`operator`、`exclude` | 词条可为字符串或 `{"text":"关键词","field":"body"}`（字段可选 `title`、`authors`、`body`）。`operator` 默认 `all`，可选 `any`；`exclude` 排除命中任一词条的文章。 |
| `year_from`、`year_to` | 按卷期年份筛选，可单独传入；兼容成对传入的 `start_date` / `end_date`（`YYYY-MM-DD`，仅取年份），两种条件取交集。 |
| `issue_number`、`issue_order`、`issue_label`、`resource_id` | `issue_number` 同时匹配正刊与合刊成员；`issue_order` 为库内期序（增刊自 101 起）；`issue_label` 精确匹配标签（如 `第十七、十八期`）；`resource_id` 限定扫描资源 UUID。 |
| `page`、`sort`、`include_total` | 每页 10 条；`sort` 支持 `match`（默认）、`timeAsc`、`timeDesc`。设 `include_total: false` 时 `total` 返回 `null`，结合 `has_more` 翻页更快。 |

**结构化调用示例：**

```json
{
  "terms": ["全民国家", {"text": "赫鲁晓夫", "field": "body"}],
  "year_from": 1964,
  "include_total": false
}
```

```json
{
  "year_from": 1964,
  "year_to": 1964,
  "issue_number": 18,
  "sort": "timeAsc"
}
```

> `pdf_url` 在本地 `scans/` 命中时优先返回 `file://` 地址并附 `#page=<页序>`，缺失时回退线上来源链接；`pdf_start_page` 与 `pdf_end_page` 标明文章覆盖的扫描页范围。

---

## 终端使用（TUI / CLI）

### 交互终端（TUI）

不带子命令直接运行即可进入终端检索阅读界面：

```powershell
# Windows
& "$env:LOCALAPPDATA\hongqi-archive\redflag.exe"
```

```bash
# Linux（若 ~/.local/bin 已在 PATH 中可直接运行 redflag）
~/.local/share/hongqi-archive/redflag
```

| 按键 | 功能 |
|---|---|
| `/` | 聚焦关键词输入框 |
| `Tab` / `Shift+Tab` | 在检索框、年份／排序、结果列表与正文区之间切换焦点 |
| `Enter` | 在输入区提交检索；在结果列表进入正文阅读 |
| `↑` `↓` / `PageUp` `PageDown` | 上下移动选中条目或滚动正文 |
| `[` / `]` | 上一页 / 下一页 |
| `o` | 打开来源链接与本地 PDF 弹窗（弹窗内 `Tab`/`←`/`→` 切换链接，`p` 输出地址便于选中；启动时带 `--osc52` 可按 `c` 复制） |
| `y` | 打开规范引用格式弹窗 |
| `Esc` / `q` / `Ctrl+C` | 关闭弹窗、返回列表或退出 |

### 命令行检索（CLI）

```powershell
# Windows：输出 Markdown 引用列表或 JSON
& "$env:LOCALAPPDATA\hongqi-archive\redflag.exe" search '全民国家'
& "$env:LOCALAPPDATA\hongqi-archive\redflag.exe" search '苏联' --start-date 1964-01-01 --end-date 1964-12-31 --sort timeAsc --page 1 --json
```

```bash
# Linux
redflag search '苏联' --start-date 1964-01-01 --end-date 1964-12-31 --json
```

> 日期参数沿用 `YYYY-MM-DD` 格式，检索按卷期年份筛选。正文来自档案馆 OCR 识别与整理结果，正式引用前建议核对原刊扫描件。

---

## 常见问题

<details>
<summary><strong>1. 安装时提示 GitHub API rate limit exceeded（403 限流）怎么办？</strong></summary>

若 GitHub 网页重定向失败且 REST API 提示限流，可显式指定程序版本以跳过 `latest` 解析，也可以改用本地离线包。

```powershell
# Windows
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.ps1))) -Version v0.2.1
```

```bash
# Linux
curl -fsSL https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.sh | bash -s -- --version v0.2.1
```

</details>

<details>
<summary><strong>2. Windows 双击或运行 install.ps1 时提示执行策略受限怎么办？</strong></summary>

使用带 `-ExecutionPolicy Bypass` 的命令运行，或直接下载 Windows ZIP 后双击 `install.cmd`（内部已自带 `-NoProfile -ExecutionPolicy Bypass`）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1
```

</details>

<details>
<summary><strong>3. Linux 装完后直接敲 redflag 提示 command not found？</strong></summary>

安装器会把软链建在 `~/.local/bin/redflag`。如果终端里找不到该命令，把 `~/.local/bin` 加入 `PATH` 即可：

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc
```

</details>

<details>
<summary><strong>4. 升级或覆盖安装时提示文件被占用 / 数据库有活跃日志？</strong></summary>

请先退出正在运行的 `redflag` 终端窗口，并重启或暂时关闭已挂载 `redflag` MCP 的客户端（Antigravity / Codex / Claude Desktop / Cursor），再重新运行安装脚本。

</details>

<details>
<summary><strong>5. 如何让多个程序或自定义路径共用同一份数据库和扫描件？</strong></summary>

将 `redflag.sqlite3` 与同级 `scans/` 放到固定目录，再设置环境变量 `REDFLAG_DATABASE=/path/to/redflag.sqlite3`（程序会自动查找数据库同级的 `scans/` 目录）。

</details>

---

## 开发者文档

<details>
<summary>从源码构建、重建数据库、迁移旧扫描目录与发版流程</summary>

### 从源码构建

需要 Rust stable、C 编译器与链接器（Windows 可用 MSVC Build Tools，Linux 可用系统构建工具）：

```sh
cargo fmt --check
cargo test --locked
cargo build --release --locked
```

构建产物位于 `target/release/`。

### 重建 SQLite 全文库与解包原刊 PDF

需要带 SQLite FTS5 trigram 支持的 Python 3.14，从 `banned-historical-archives2` 的 `parsed` ZIP 重建数据库；原刊 ZIP 按上游资源 UUID 匹配解包为中文卷期名：

```sh
python import_redflag.py redflag.sqlite3 --parsed archives2-parsed.zip
python import_redflag.py redflag.sqlite3 --raw-scans archives2-main.zip
```

本地 PDF 命名示例：`1964年第01期.pdf`、`1964年第17-18期.pdf`、`1964年增刊第01号.pdf`。同卷期含多份资源时按 UUID 升序分配基础名、`_2`、`_3`。程序优先读取 `issue.scan_filename`，缺失或旧库时自动回退 `scans/<资源 UUID>.pdf`。

### 迁移已有 UUID 扫描目录

可先生成 SHA-256 核对清单再执行迁移（均支持 `--scans-directory` 指定目录）：

```sh
python import_redflag.py redflag.sqlite3 --plan-scans scan-migration.json
python import_redflag.py redflag.sqlite3 --migrate-scans scan-migration.json
```

### 发版资产与工作流

推送 `v*` 标签后，[release.yml](.github/workflows/release.yml) 会编译并打包 Windows 和 Linux 程序及其 `.sha256`。数据基准版本由 [data-manifest.json](data-manifest.json) 指定。程序标签与数据基准一致时，工作流创建 Draft Release，待人工上传并核验数据库、扫描包及各自的 `.sha256` 后发布。下例打包 `v0.2.0` 的数据资产。

```sh
python scripts/package_release.py --tag v0.2.0 --output dist/v0.2.0 --data
```

程序标签与数据基准不同时，工作流核实数据 Release 已正式发布，且有两份 ZIP 和各自的 `.sha256`，随后直接发布程序包。

</details>

---

## 数据来源与许可

- **代码许可**：本仓库中的项目代码采用 [MIT License](LICENSE)。
- **史料声明**：史料正文、扫描 PDF 及从中生成的数据库均保留其原始来源与适用权利声明，MIT 许可不授予这些史料的权利。
- **上游来源**：
  - 全文取自 [和谐历史档案馆 `banned-historical-archives2` 的 `parsed` 分支](https://github.com/banned-historical-archives/banned-historical-archives2/tree/parsed)（版本 `2aa871f63f5a39e2597f59f3bbafdd5a9c9d4a08`）。
  - 原刊扫描件取自 [同一档案馆的 `main` 分支](https://github.com/banned-historical-archives/banned-historical-archives2/tree/main)。
  - 卷期篇目覆盖以该档案馆实际录入为准，扫描页序与印刷页码分别记录。
