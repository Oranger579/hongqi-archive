# 红旗档案 (hongqi-archive)

在 Windows 和 Linux 上离线检索《红旗》1958–1976 年的文章。预构建数据库收录 **3,005 条文章记录、288 个卷期资源**。常见索引查询以毫秒计，短词全文扫描和深页查询耗时随筛选范围变化。

同一个 `redflag` 程序提供交互终端（TUI）、命令行（CLI）和只读 MCP。支持连续短语、结构化多词查询、题名／作者／正文限定及合刊过滤。MCP 可从证据窗口直接读到全文中的对应段落。

## 一键安装

预构建版面向 **Windows x64** 和 **Linux x86_64（glibc）**。默认下载程序和数据库，装好即可离线查全文。加 `-WithScans` 或 `--with-scans` 一并安装原刊 PDF。每个资产各有一个 `.sha256` 校验文件。

安装器默认从 `Oranger579/hongqi-archive` 获取最新正式 Release。可用 `-Version v0.2.0` 或 `--version v0.2.0` 固定版本。使用镜像仓库时，可通过 `HONGQI_ARCHIVE_REPO` 指定 `OWNER/REPO`。

### Windows PowerShell 5.1 或 PowerShell 7+

```powershell
Invoke-WebRequest -UseBasicParsing 'https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.ps1' -OutFile install.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1
# 带扫描件
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 -WithScans
```

也可从 [Releases](https://github.com/Oranger579/hongqi-archive/releases) 下载 Windows ZIP，解压并双击 `install.cmd`。默认安装到 `%LOCALAPPDATA%\hongqi-archive`。用 `-InstallDir` 自选目录，或用 `-Repo OWNER/REPO` 指定仓库。

### Linux

```bash
curl -fsSLO https://raw.githubusercontent.com/Oranger579/hongqi-archive/main/install.sh
bash install.sh
# 带扫描件
bash install.sh --with-scans
```

默认安装到 `~/.local/share/hongqi-archive`，并在目录可写、同名路径空闲时创建 `~/.local/bin/redflag` 软链。使用 `--dir` 自选目录，使用 `--repo OWNER/REPO` 指定仓库。程序需要与构建所用 Ubuntu runner 兼容的 glibc。旧发行版或其他架构可从源码构建。

### 从本地 Release 包离线安装

将对应平台包、数据库包及其同名 `.sha256` 放在同一目录。安装 PDF 时再加入扫描包及其 `.sha256`。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\install.ps1 -LocalReleaseDir .\release -WithScans -SkipMcpConfig
```

```bash
bash install.sh --local-dir ./release --with-scans --skip-mcp-config
```

安装脚本先逐包校验，再解压和自检。可用 `-NoSelfTest`／`--no-self-test` 跳过查询自检。只运行便携版时，可将程序和 `redflag.sqlite3` 解压到同一目录。PDF 放在数据库旁的 `scans/`。`REDFLAG_DATABASE` 可指向其他本地库。

## 终端使用

```powershell
& "$env:LOCALAPPDATA\hongqi-archive\redflag.exe"
& "$env:LOCALAPPDATA\hongqi-archive\redflag.exe" search '全民国家' --json
```

```bash
~/.local/share/hongqi-archive/redflag
~/.local/share/hongqi-archive/redflag search '苏联' --start-date 1964-01-01 --end-date 1964-12-31 --json
```

TUI 中按 Enter 搜索或阅读，按 `o` 查看来源和本地 PDF，按 Tab 切换链接，按 `p` 显示可选取的地址，按 `y` 显示引用。日期参数只按卷期年份筛选。正文来自上游识别或整理，引用时可核对原刊。

## MCP 客户端配置

安装器会探测已有的客户端配置。写入前备份到 `.bak`，已有备份时使用新的文件名。JSON 中只更新 `redflag` 的程序路径与启动参数。对已自定义或无法安全自动合并的 Codex 配置，安装器会打印手动配置片段。用 `-SkipMcpConfig`／`--skip-mcp-config` 跳过客户端配置。

在 **Antigravity**、**Claude Desktop**、**Cursor** 的 JSON 配置中，将以下 `redflag` 项合并到已有的 `mcpServers`。Windows 将 `command` 改为 `C:\\path\\to\\redflag.exe` 一类的绝对路径。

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

| 客户端 | Windows | Linux |
|---|---|---|
| Antigravity | `%USERPROFILE%\.gemini\config\mcp_config.json` | `~/.gemini/config/mcp_config.json` |
| Claude Desktop | `%APPDATA%\Claude\claude_desktop_config.json` | 若客户端创建了配置，探测 `~/.config/Claude/claude_desktop_config.json` 或小写目录，支持 `XDG_CONFIG_HOME` |
| Cursor | `%USERPROFILE%\.cursor\mcp.json` | `~/.cursor/mcp.json` |

**Codex** 的配置在 Windows 的 `%USERPROFILE%\.codex\config.toml` 或 Linux 的 `~/.codex/config.toml`。Linux 安装器也会读取 `CODEX_HOME`。合并以下 TOML 表。

```toml
[mcp_servers.redflag]
command = "/home/you/.local/share/hongqi-archive/redflag"
args = ["mcp"]
```

### MCP 工具和查询参数

- `search_periodicals` 返回题名、摘要、命中字段、卷期、出处和文章 ID。正文命中提供最多三个 `matches`，将其中的 `read_offset` 和 `max_chars` 传给 `get_article` 可读到相同片段。
- `get_article` 接受 `article_id`、`offset`、`max_chars`。偏移为清洗后正文的 Unicode 标量值，从零开始。默认读取 6,000 个字符，单次最多 12,000 个字符。用 `next_offset` 续读。`range_start`、`range_end` 给出半开区间，`total_chars` 给出全文长度。最后一段返回 `end_of_article`。正文非空时，`offset >= total_chars` 返回 `offset_out_of_range`，空白正文返回 `missing_content`。同一语料的文章 ID 可跨会话使用。

| 检索参数 | 用法 |
|---|---|
| `query` | 单个连续字面短语，去除首尾空白后最多 512 字符。和 `terms` 同传时也须命中。 |
| `terms`、`operator`、`exclude` | 词条可为字符串或 `{"text":"关键词","field":"body"}`，字段可限定为 `title`、`authors`、`body`。`operator` 默认为 `all`，也支持 `any`。`exclude` 排除命中任一所列词条的文章。 |
| `year_from`、`year_to` | 可分开使用。旧的 `start_date`、`end_date` 须成对传入 `YYYY-MM-DD`，仅取年份。两种范围取交集。 |
| `issue_number`、`issue_order`、`issue_label`、`resource_id` | `issue_number` 匹配正刊或合刊任一成员。`issue_order` 是库内期序，增刊从 101 起。`issue_label` 精确匹配库内标签，例如 `第十七、十八期`。`resource_id` 指定扫描资源 UUID。 |
| `page`、`sort`、`include_total` | 每页 10 条。`sort` 支持 `match`（默认）、`timeAsc`、`timeDesc`。默认返回精确总数。设 `include_total=false` 时 `total=null`，使用 `has_more` 翻页。 |

```json
{"terms":["全民国家",{"text":"赫鲁晓夫","field":"body"}],"year_from":1964,"include_total":false}
```

```json
{"year_from":1964,"year_to":1964,"issue_number":18,"sort":"timeAsc"}
```

`pdf_url` 优先返回本地文件，`pdf_start_page` 和 `pdf_end_page` 是文章所覆盖的扫描页范围。证据窗口记录正文偏移。

## 从源码构建和重建数据库

需要 Rust stable、C 编译器与链接器。Windows 可用 MSVC Build Tools，Linux 可使用系统构建工具。

```sh
cargo fmt --check
cargo test --locked
cargo build --release --locked
```

程序生成在 `target/release/`。使用带 SQLite FTS5 trigram 的 Python 3.14，从 archives2 的 `parsed` ZIP 重建全文库。原刊 ZIP 使用上游资源 UUID 匹配。

```sh
python import_redflag.py redflag.sqlite3 --parsed archives2-parsed.zip
python import_redflag.py redflag.sqlite3 --raw-scans archives2-main.zip
```

本地 PDF 命名示例为 `1964年第01期.pdf`、`1964年第17-18期.pdf`、`1964年增刊第01号.pdf`。同卷期多份资源按 UUID 升序分配基础名、`_2`、`_3`。新版优先读取 `issue.scan_filename`，旧库或命名文件缺失时回退到 `scans/<资源 UUID>.pdf`。

已有 UUID 扫描目录可生成 SHA-256 清单后迁移。两个命令均可用 `--scans-directory` 指定目录。

```sh
python import_redflag.py redflag.sqlite3 --plan-scans scan-migration.json
python import_redflag.py redflag.sqlite3 --migrate-scans scan-migration.json
```

### 发版资产

发版工作流在 Windows 和 Linux 构建两个程序包及各自的 `.sha256`，并上传到 Draft Release。生成并上传数据库包、可选扫描包及对应的校验文件后，再点击 **Publish Release**。

```sh
python scripts/package_release.py --tag v0.2.0 --output dist/v0.2.0 --data
```

默认在线安装需要 Release 同时具备对应平台包和数据库包。

## 数据来源与许可

仓库中的项目代码采用 [MIT License](LICENSE)。史料正文、扫描 PDF 和从中生成的数据库保留其来源与适用权利声明，MIT 不授予这些史料的权利。

正文取自[和谐历史档案馆 banned-historical-archives2 的 parsed 分支](https://github.com/banned-historical-archives/banned-historical-archives2/tree/parsed)，版本为 `2aa871f63f5a39e2597f59f3bbafdd5a9c9d4a08`。扫描取自[同一档案馆的 main 分支](https://github.com/banned-historical-archives/banned-historical-archives2/tree/main)。卷期覆盖以档案馆实际录入篇目为准。扫描页序和印刷页码分别记录。
