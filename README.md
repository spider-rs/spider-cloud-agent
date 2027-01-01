# Spider Agent

Spider Agent is a **web scraping CLI and MCP server** for Claude Code, Codex, Cursor,
and other coding agents. Use [Spider Cloud](https://spider.cloud) to read a page as
Markdown, search the web, or crawl a site and return selected fields as JSON.

[![CLI on crates.io](https://img.shields.io/crates/v/spider-agent-cli.svg?label=CLI)](https://crates.io/crates/spider-agent-cli)
[![Rust API documentation](https://img.shields.io/docsrs/spider-cloud-agent)](https://docs.rs/spider-cloud-agent)
[![MIT license](https://img.shields.io/crates/l/spider-agent-cli.svg)](LICENSE)

[Quickstart](#quickstart) · [MCP setup](#mcp-setup) · [Extract data](#extract-data-with-css-selectors) · [CLI reference](spider-agent-cli/README.md) · [Rust](#rust-client)

## Quickstart

Install `spider-agent` on macOS or Linux and read your first page.

```bash
curl -fsSL https://spider.cloud/install/spider-agent.sh | sh
export PATH="$HOME/.local/bin:$PATH"
spider-agent scrape https://example.com
```

`scrape` can run without an API key, subject to rate limits. If the service asks for a key,
or you want to crawl, search, or extract fields, run **`spider-agent login`**.
For CI, set `SPIDER_API_KEY` in your environment.

<a href="https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.gif">
  <picture>
    <source media="(prefers-reduced-motion: reduce)" srcset="media/out/walkthrough.png">
    <img src="media/out/walkthrough.gif" width="100%" alt="Spider Agent walkthrough showing a first scrape, a bookstore crawl, MCP setup, and Claude Code using both MCP and the CLI">
  </picture>
</a>

[Full-size animation](https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.gif) · [Download MP4 (45 seconds)](https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.mp4) · [Browse all 11 demos](media/README.md#scenes)

<details>
<summary>Install with Cargo, verify a release, or sign in over SSH</summary>

With [Rust 1.88 or later](Cargo.toml), run `cargo install spider-agent-cli`.
The [installer](scripts/install.sh) supports arm64 and x86_64. Set `SPIDER_AGENT_VERSION`
to pin a release or `SPIDER_AGENT_INSTALL_DIR` to change the destination.

The installer checks the archive against `SHA256SUMS.txt`. If `minisign` is installed,
it also verifies the signature. Set `SPIDER_AGENT_REQUIRE_SIGNATURE=1` to require that check.

On a machine without a browser, run `spider-agent login --device` and enter the code
on another device. To split sign-in across two commands, start with
`spider-agent login --device --no-wait` and finish with `spider-agent login --device --resume`
after approval. Set `SPIDER_AGENT_NO_KEYLESS=1` to require credentials for every scrape.

</details>

## MCP setup

Connect Spider Agent to **Claude Code, Codex, Cursor, Windsurf, Claude Desktop, or VS Code**
through the Model Context Protocol (MCP). Preview which clients will change, then register
the server with the clients found on your machine.

```bash
spider-agent setup --dry-run
spider-agent setup
```

For Codex alone, run `spider-agent setup --client codex` instead. Setup preserves
other MCP servers. It also adds a skill, one text file that tells your agent which
command to run. A skill that is already there stays as it is.

Once connected, try asking your agent to find a source.

> Use Spider to find the Tokio 1.0 release announcement. Read the original post,
> summarize its stability guarantees in three lines, and include the source URL.

<details>
<summary>Manual MCP configuration and available tools</summary>

For clients that use `mcpServers`, add this entry. The client starts `spider-agent mcp`
and communicates over standard input and output.

```json
{
  "mcpServers": {
    "spider": { "command": "spider-agent", "args": ["mcp"] }
  }
}
```

| Tool | What it does |
| --- | --- |
| `spider_scrape` | Read a page or extract selected fields |
| `spider_crawl` | Follow links from a starting URL, up to 10 pages by default |
| `spider_search` | Search the web for a query |
| `spider_reach` | Read a known site by link, or by channel and action |
| `spider_links` | List the links on a page |
| `spider_transform` | Convert supplied markup |
| `spider_get_credits` | Check the account balance |
| `spider_login` | Start and complete device sign-in |

Fetch tools accept a `budget` in credits per call and return the same JSON as the CLI.
If your agent already has shell access, it can call `spider-agent` directly.
See [Claude Code](media/out/claude-calls-agent.gif) and [Codex](media/out/codex-calls-agent.gif)
using `spider-agent schema` to choose a command.

</details>

## Extract data with CSS selectors

In the [bookstore demo](media/out/store-to-rows.gif), Spider visits 1,195 pages and finds
1,000 books. To try a smaller crawl, run `spider-agent login` and save these selectors
as `fields.json`.

```json
{
  "title": ".product_main h1",
  "price": ".product_main .price_color"
}
```

Crawl up to 50 pages and save the results as newline-delimited JSON (NDJSON).
Spider returns the matching fields without the full page body. On a
[recorded product page](media/README.md#payload-savings), asking for just the fields
reduced the response from 9,021 bytes to 187 bytes.

```bash
spider-agent crawl https://books.toscrape.com \
  --selectors fields.json --limit 50 --ndjson -o books.ndjson
```

Use `jq` to print one row per book. The filter skips category pages and the final run report.

```bash
jq -r 'select(.fields.title[0]) | .fields | "\(.price[0])  \(.title[0])"' books.ndjson
```

The demo produced these first three rows.

```text
£50.10  Soumission
£20.66  Shakespeare's Sonnets
£22.65  The Requiem Red
```

Already have the product URLs? Put one per line in `urls.txt` and skip link discovery.

```bash
spider-agent extract --selectors fields.json --ndjson < urls.txt
```

## CLI output and limits

| Goal | Command |
| --- | --- |
| Read a page as JSON | `spider-agent scrape https://example.com --json` |
| Search the web | `spider-agent search "Tokio 1.0 release" --json` |
| Read what is said in a video | `spider-agent reach youtube transcript https://youtu.be/arj7oStGLkU` |
| List the sites `reach` knows | `spider-agent reach channels` |
| Preview the request mode locally | `spider-agent route https://example.com` |
| Inspect commands and output schemas | `spider-agent schema` |

Results go to stdout and diagnostics go to stderr. `--json` returns one document
with `items` and `report`. `--ndjson` streams one object per line, ending with a
report that includes `served`, `refused`, `cost_credits`, and `elapsed_ms`.
[Exit codes](spider-agent-cli/README.md#it-is-built-to-be-called-by-another-program)
distinguish authentication, budget, site refusal, transport, and output errors.

A CLI crawl follows the whole site unless you set `--limit`. Use `--wall` to limit
elapsed seconds and `--budget` to stop further requests once the reported cost
reaches your credit budget. A request already in progress can take the total over budget.

[`spider-route`](spider-route/) chooses a request mode locally without an LLM call.
You can also configure a [fallback provider](spider-agent-cli/README.md#provider-fallback)
or enable the [parameter optimizer](docs/optimizer/architecture.md).

## Rust client

Add the [`spider-cloud-agent` crate](https://docs.rs/spider-cloud-agent) to your project.
The client reads `SPIDER_API_KEY` or the credentials saved by `spider-agent login`.

```toml
[dependencies]
spider-cloud-agent = "0.10"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

```rust
use spider_cloud_agent::{Need, Spider};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let spider = Spider::new()?;
    let page = spider.scrape("https://example.com")
        .need(Need::Markdown)
        .max_tokens(4000)
        .send()
        .await?;

    println!("{}", page.text().unwrap_or_default());
    Ok(())
}
```

See [field extraction](spider-cloud-agent/examples/fields_only.rs) and
[request routing](spider-cloud-agent/examples/routing.rs) for more examples.

[Contributing](CONTRIBUTING.md) · [Changelog](CHANGELOG.md) · [MIT license](LICENSE)
