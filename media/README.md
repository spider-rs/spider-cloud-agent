# Spider Agent demos

[Watch the five-part walkthrough](https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.gif) · [Download MP4 (45 seconds)](https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.mp4)

For setup instructions and runnable examples, see the [quickstart](../README.md#quickstart).

## Scenes

| Recording | What to look for |
| --- | --- |
| [Install and scrape](out/first-run.gif) | Read a page without an API key |
| [Crawl a bookstore](out/store-to-rows.gif) | Extract 1,000 titles and prices using CSS selectors |
| [Set up MCP](out/setup.gif) | Preview the changes and register the server |
| [Search with Claude Code](out/mcp-in-claude.gif) | Find a release announcement and cite the source |
| [Sign in remotely](out/device-login.gif) | Start a device login from a terminal |
| [Read NDJSON in Python](out/agent-calls-agent.gif) | Process page records and stop at the run report |
| [Preview routing and cost](out/route-and-cost.gif) | Compare a local routing decision with the credits spent on a scrape |
| [Stream a crawl](out/streaming-crawl.gif) | Watch a consumer index pages as they arrive |
| [Claude Code in the shell](out/claude-calls-agent.gif) | Discover the CLI schema and extract book data |
| [Codex in the shell](out/codex-calls-agent.gif) | Run the same extraction task with Codex |
| [Compare response sizes](out/payload-savings.gif) | Measure the difference between fields, Markdown, and HTML |

## Rebuild the walkthrough

Run this from the repository root to rebuild the [inline GIF](out/walkthrough.gif),
[MP4](https://github.com/spider-rs/spider-cloud-agent/raw/refs/heads/main/media/out/walkthrough.mp4), and [still image](out/walkthrough.png) from the five
committed recordings. This step runs offline and needs Python 3, ffmpeg with
libx264, ffprobe, and `rsvg-convert` from librsvg. The header uses Menlo with
a monospace fallback.

```sh
python3 media/demo/cut.py
```

[The editor](demo/cut.py) plays the first four scenes in the table, then
Claude Code in the shell. It reads each GIF once at double speed and holds the
result for two seconds. The chapter number and progress bar stay visible.
The timings printed in the terminal are the original measurements.

The script reports any missing scenes. Check for `"missing": []` before publishing.
The README uses the still for readers who prefer reduced motion.

## Re-record

```sh
bash media/render.sh                              # three takes per standard scene
TAKES=5 bash media/render.sh                      # five takes per scene
SCENES="agent-calls-agent" bash media/render.sh   # one scene
AGENT_TAKES=2 bash media/render.sh                # two takes of each coding agent scene
```

The three scenes that drive a coding agent CLI run once per pass instead of three
times, because every take of those spends model tokens as well as credits.
`AGENT_TAKES` raises that on its own, and `TAKES` sets every scene at once. If
`claude` or `codex` is missing from PATH or signed out, render.sh prints why it
passed the scene over and leaves the standing recording alone.

Recording also needs vhs, jq, Cargo, the Menlo font, and a release binary
at `target/release/spider-agent` reporting the version in `Cargo.toml`. It puts that directory
first on PATH, so the older binary in `~/.local/bin` is never used. The five
live scenes use whatever key the CLI already has stored. No tape, argument or
environment dump carries a key, and no scene reads the account balance.

## Takes

The live scenes call the real service, so a single run says little. The first
call pays for DNS, a new TLS session and a cold path on the other side, and any
run can land behind a slow one. render.sh throws one warmup call away, then
records each scene several times and keeps the quickest take that did what the
scene claims.

A take is discarded when the scene exits nonzero, or when it served fewer pages
than the scene shows. A crawl that returned two pages instead of three is a
different scene, not a faster one. The scenes that time themselves are scored on
their own elapsed milliseconds, written to `out/<scene>.summary.json`. The local
payload table has nothing to time, so it is scored on how long its video runs.
Every take of this run stays under `out/takes/<scene>/<n>/` for comparison.

The run's best take only replaces what is already in `out/` if it beat it.
`out/<scene>.take.json` records the standing time, so an hour when the service
is slow cannot overwrite a good recording, and running render.sh again is always
worth it. That defence lasts only while the tape and the script behind it are
unchanged: edit either and the next run replaces the recording whatever the
clock says.

Each scene also records its own exit status into `out/<scene>.exit`, so no tape
types a check on screen.

## Encoding

vhs writes PNG frames here rather than video. Its own encoder calls ffmpeg with
flags that ffmpeg 9 rejects, and it fails without printing anything, so
`demo/encode.py` does the work: 12 fps and a 64 colour palette for the GIF,
libx264 and yuv420p for the MP4, and the last frame copied out as a still.

It also cuts the dead air. A tape sleeps a fixed stretch after Enter so a slow
run still fits, which leaves a frozen tail on a fast one, and that tail goes.
Any wait longer than 1.5 seconds is shortened to 1.5 seconds, and the two
coding agent scenes cut that to 0.6. Those two wait on a model, twenty seconds
and up with nothing landing on screen, so their gap holds no output to read.
The rest keep the 1.5 seconds they were recorded under.
Nothing between the first and last visible change is dropped, and the
millisecond stamps on screen are whatever that run measured.

vhs stops capturing at the `Hide` that closes a scene, but one frame is already
in flight when it does, and the hidden teardown types its first key a
millisecond later. Around one take in twenty ends on that frame, with a stray
`$ s` under the report. So the encoder drops a trailing stretch that stood for
less than half a second, since a scene ends on a screen that sat still. On 60
captures that leaked nothing it picked the same last frame as before. The Codex
tape also waits a second inside `Hide` before it types. A bare test tape leaked
once in 28 takes without that wait, and not once in 24 with it.

The tapes share Menlo at 20, a dark theme, 24 fps capture and 70 ms typing, and
each one is only as tall as its output. The two coding agent scenes type faster,
40 ms for Claude Code and 35 ms for Codex, whose invocation runs to three lines.
The invocation is still the longest thing typed in any scene, so that speed
decides the length of the video more than the run does. Their width is set by
what the agent chooses rather than by what the tape types, 124 columns for Claude
Code and 144 for Codex, because nothing here knows in advance how long the fetch
the agent settles on will be, and a line that wraps mid word is worse than a wide
frame. GIFs must stay under 2,000,000 bytes.

## Recording notes

### First run

`tapes/first-run.tape` types the two lines a newcomer types:

```sh
curl -fsSL https://spider.cloud/install/spider-agent.sh | sh
spider-agent scrape https://example.com
```

`demo/entry-scene.sh`, hidden with vhs `Hide`, first moves the shell into an
empty home at `/tmp/spider-demo` with no key in the environment and none on
disk. The installer therefore downloads the latest release into that home, and
the scrape runs with no account. Every path on screen is a path in that home.
`demo/entry-scene.py` keeps the take only when both commands exited 0, the
installed binary reports the version in `Cargo.toml`, and no key existed when
the scrape ran. Needs no key. Each take fetches the install script and a release
archive.

### Setup

`tapes/setup.tape` types `spider-agent setup --dry-run` and then
`spider-agent setup`, in the same scratch home, with the checkout's release
binary copied into it. Cursor, Windsurf and Claude Desktop are found by the
directory each keeps its settings in, so the hidden setup creates those three
directories empty. Claude Code and Codex are found on PATH and asked through
their own commands, and with the home moved they write there too. Nothing on the
recording machine's own clients changes. The take is kept when both runs exited
0 and all three JSON files name the server. Needs no key. Needs `claude` and
`codex` on PATH for their two lines to appear.

### Store to rows

`tapes/store-to-rows.tape` is the signed-in scene. It uses the key the CLI
already has stored, in a scratch directory where the hidden setup has left one
file, `fields.json`, which the first command on screen prints:

```sh
cat fields.json
spider-agent crawl https://books.toscrape.com --selectors fields.json --budget 1500 --ndjson -q > books.ndjson
jq -r 'select(.fields.title[0]) | .fields | "\(.price[0])  \(.title[0])"' books.ndjson | awk 'NR<6'
jq -c 'select(.fields.title[0])' books.ndjson | wc -l
tail -n 1 books.ndjson | jq -c '{served, refused, elapsed_ms}'
```

books.toscrape.com is a public practice store of 1,000 products. The crawl
follows its links with no page limit, and the budget is the only cap on it.
`-q` keeps the closing line off stderr, and the last command prints three
fields of the same report, so the page count and the time on screen are the
run's own. `demo/entry-scene.py` reads `books.ndjson` back and keeps the take
only when every command exited 0, nothing was refused, and exactly 1,000 lines
carry both a title and a price. The take is scored on the crawl's own
`elapsed_ms`, which moved between 8 and 65 seconds across the takes recorded
here. Needs a live key and the credits a crawl of about 1,200 pages costs.

### MCP in Claude Code

`tapes/mcp-in-claude.tape` shares the hidden plumbing of the two coding agent
scenes below. The scratch directory holds `mcp.json`, the entry `setup` writes,
and a `CLAUDE.md` that asks for plain lines and says nothing about the task:

```json
{"mcpServers":{"spider":{"command":"spider-agent","args":["mcp"]}}}
```

The tape asks Claude Code, headless, to use spider to search the web for a
release announcement, read it, and say in three lines what it promised. It
passes `--mcp-config mcp.json --strict-mcp-config`, so that server is the only
one loaded, and `--allowed-tools mcp__spider`. The task names spider because a
model left to choose reached for its built-in web tools on every take.

Under `-p` Claude Code prints its answer and nothing about how it got there, so
the `[recorder]` line under the answer says which tools the model called and how
many pages the reads served. Both come out of the transcript Claude Code writes
for the scratch directory. A take is thrown away when that transcript has no
search call or no page read, and when the answer says the page it read was cut
short.

This scene needs 0.8.1 or later, and was recorded on a build carrying the token
budget fix that 0.8.1 shipped. On 0.8.0 a model that passes `max_tokens` gets a
page that fits its budget cut to a line, and every take ended with the model
saying so.
Needs a signed-in `claude`, a live key, and the tokens the run costs.

### Device login

`tapes/device-login.tape` types `spider-agent login --device --no-wait` in the
scratch home. The command prints a code and an address and leaves.

The code on screen is a real one. Nobody approves it, the scratch home that held
its pending file is deleted when the scene closes, and the code expires on its
own. `out/device-login.summary.json` keeps the expiry time. Do not
commit or publish this recording before that time has passed. Needs no key.

### Agent calls agent

`tapes/agent-calls-agent.tape` runs `python3 -u media/demo/consume.py`, a
stdlib program that launches:

```sh
./target/release/spider-agent scrape https://example.com https://example.org \
  --ndjson --budget 2 --wall 10 --no-update --no-router --quiet
```

It reads stdout one line at a time. A nonempty page with a 2xx status goes
straight into its in-memory index, anything else is marked for review, and each
decision is flushed with the milliseconds since launch. It stops reading at the
`report` record, waits for the child and exits with the CLI's exit code. It
rounds `cost_credits` to six decimals for display. Needs a live key.

### Route and cost

`tapes/route-and-cost.tape` runs `bash media/demo/route-and-cost.sh`:

```sh
env -u SPIDER_API_KEY -u SPIDER_CLOUD_API_KEY \
  spider-agent route https://docs.python.org/3/_sources/tutorial/index.rst.txt \
  https://app.notion.so --ndjson --quiet | jq -c '{url,mode,source}'

spider-agent scrape https://example.com --json --budget 2 --wall 10 \
  --no-router --quiet | jq -c '...'
```

`route` reads no key, sends no request and spends nothing, and the invocation
unsets both key variables to prove it. The text source under docs.python.org
routes to `http` and the app URL routes to `smart`. That is the local heuristic
reading the shape of the address, not recognition of either site. The scrape
needs a live key, and its report carries the served and refused counts and what
the run cost. The jq filter rounds the credits to six decimals.

### Streaming crawl

`tapes/streaming-crawl.tape` runs `bash media/demo/streaming-crawl.sh`:

```sh
spider-agent crawl https://example.com https://httpbin.org/links/3/0 --limit 2 \
  --budget 2 --wall 10 --ndjson --no-router --quiet | python3 -u media/demo/consume.py --stdin
```

The limit applies per seed. The consumer prints real arrival times and adds no
delay of its own, so the gap between the first page and the rest is the crawl's
own timing. Pages that share one API response arrive together. `pipefail`
carries a failed CLI status through the pipe. Needs a live key.

### Claude Code calls agent

The visible line of `tapes/claude-calls-agent.tape` is the invocation itself,
typed at a bare prompt with no wrapper around it:

```sh
claude -p 'Run spider-agent schema, then pull the title, price and stock of each book on the
books.toscrape.com front page, without the page body crossing the wire' --allowed-tools Bash --model sonnet
```

The task hands over no flag, no subcommand and no scheme on the address. It sends
Claude to `spider-agent schema`, 274 KB of JSON holding the command tree and
every record shape, and Claude works the rest out from there: `extract`, a
selectors file it writes itself, `--json`. The last clause is what rules out
downloading the page and grepping it locally. books.toscrape.com is a site built
to be scraped, so a public recording can point at it and the front page holds
twenty books, which is a job someone would pay for rather than a one-field
errand. The task runs past one line, so the tape presses Enter inside the quotes
and bash continues it at `>`. Nothing filters what comes back.

An earlier cut of this scene carried three more sentences inside those quotes,
ordering the model to print plain lines and no markdown. Nobody types that. It
now lives in the `CLAUDE.md` the hidden setup leaves in the working directory,
which is where Claude Code already looks for directions about where it is
working, and the line on screen is the request on its own. The same file asks
for the selectors to go in a file rather than inline, because a command with a
JSON document inside it runs past the width of the frame.

Everything else the scene needs is hidden with vhs `Hide`. `demo/agent-scene.sh`
puts the agent in an empty scratch directory, makes that directory a git
repository, writes the notes file, starts a copy of whatever is printed there,
and clears the screen. It hands the copy to `demo/agent-scene.py` afterwards.
That script parses the lines back rather than trusting them, so a take is kept
only when `spider-agent schema` is one of the commands on screen, the fetch under
it carries `--selectors`, and the report says one page served and none refused.
The `--selectors` check is also what keeps the frames publishable, since
`--goal metadata` answers with an account id in every record. The take is timed
by `PS0` and `PROMPT_COMMAND`, from the keystroke that submits the invocation to
the moment it returns, which leaves out both the typing and the fixed sleep the
tape spends waiting.

The last line on screen is the one line the agent did not write. The shell's
prompt hook prints it when the invocation returns, marked `[recorder]` so nobody
reads it as the model's answer, and a take with no such line is thrown away. Its
seconds come off that same pair of stamps. Its token count is summed out of the
transcript Claude Code writes for the scratch directory, every input, cache and
output token the run recorded, and the fetch milliseconds are read back off the
report already on screen. Nothing in it is estimated.

Needs a signed-in `claude`, a live key, and the tokens the run costs.

### Codex calls agent

`tapes/codex-calls-agent.tape` types the same task at Codex, under the same
hidden plumbing, with the same notes written to the name Codex reads,
`AGENTS.md`:

```sh
codex exec -p spider --json '<same task>' | tee turn.jsonl | jq -rs 'map(.item.text? // empty)[-1]'
```

The recorded run used a Codex profile at `$CODEX_HOME/spider.config.toml`
to allow network requests from the scratch repository.

```toml
notify = []
sandbox_mode = "workspace-write"

[sandbox_workspace_write]
network_access = true
```

This is the one scene with a filter on screen. Codex has no quiet mode. It
narrates every step, prints a session id in its header, and ends on a usage
banner, so `--json` turns the run into an event per line and one jq takes the
last agent message. The `tee` keeps the stream, because the `turn.completed`
event at the end of it carries the usage block the recorder line quotes. There is
no `< /dev/null` on the line. Codex reads stdin only when it is a pipe or a file,
and under vhs it is a terminal.

Needs a signed-in `codex`, a live key, and the tokens the run costs.

### Payload savings

`tapes/payload-savings.tape` runs `python3 media/demo/payload-savings.py`,
which formats the numbers in `out/measured-numbers.txt`. render.sh regenerates
that file with:

```sh
cargo test -p spider-cloud-agent --test thrift_budget measured_numbers -- --ignored --nocapture
```

These are response bytes over a recorded product page fixture, not live
requests and not a credit comparison. Needs no key.

| Requested | Bytes | Saved |
| --- | ---: | ---: |
| Default | 9,021 | |
| Fields | 187 | 97.9% |
| Metadata | 350 | 96.1% |
| Links | 505 | 94.4% |
| Text | 2,156 | 76.1% |
| Markdown | 2,249 | 75.1% |
| HTML | 4,342 | 51.9% |

The six-page crawl fixture goes from 5,261 to 2,269 bytes and from
1,333 to 509 approximate tokens after removing repeated navigation and footers.

## What is committed

`out/*.gif`, `out/*.mp4` and `out/*.png` are in the repository: the standing take
of each scene, with `out/*.take.json` saying how fast it was and what recipe it
came from. The captured frames, the losing takes and the small text byproducts
are not.

As of 19 November 2026 seven scenes stand on takes recorded that day. The
install and first page took 1,941 ms across its two commands, `setup` 1,724 ms
across its two, and the device login 443 ms. The store crawl took 11,139 ms for
1,195 pages. The three CLI scenes are timed on the caller: 16,955 ms for Claude
Code searching and reading through the tools, and 25,878 ms for Claude Code and
76,334 ms for Codex driving the command from a shell, against the 906 and
2,045 ms the fetch itself took inside those two. Reading the schema is most of
that gap. Little of it reaches the video. The encoder cuts the wait down, so
what is left is mostly the task being typed.

The other four scenes kept their takes of 17 September 2026, recorded with
0.7.0. Their tapes and scripts have not changed, and the takes of 19 November
were slower: 1,163 ms for the flagship, 266 ms for route and cost, 2,632 ms for
the crawl, and a 4.6 second video for the local table.

The individual recordings run 4.5 to 26.2 seconds. The five-scene walkthrough
runs about 45 seconds.
