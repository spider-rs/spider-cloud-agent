# Changelog

Every release gets an entry here. Anything that changes what a request sends, what a
response gives back, or what an escalation costs gets one whether or not it breaks a
signature, because those are the changes that show up on a bill rather than in a compiler
error.

## 0.12.0 (2027-01-02)

- A page that comes back as it is before its scripts have run is asked for once more, in a
  browser. Such a page has its title with next to nothing under it, or a line that asks for
  JavaScript or says that it is loading. Before, `scrape`, `reach read`, the MCP tools and the
  library's `scrape` handed it over as the answer. The second call is charged as well. On the
  pages we tried it cost 3 to 164 credits, where the first one cost about one. Under a cap on
  credits it needs 100 of them left. It runs when the call names no mode, so `--mode smart` turns
  it off. `fetch` and `crawl` do not do this.
- The better of the two pages is the answer. When the browser has nothing more, the page is
  handed over as it came and the exit code stays 0. Its `note` says that it came back with little
  text, and the library sets `Page::undrawn`. After two pages in a row that a browser had no more
  of, later pages of that site are asked for once in the same run.
- An address that ends like a file, such as `.zip` or `.png`, is asked for with its headers. They
  say whether it is a file or a page about one.
- `reach googledocs` reads a document, a sheet or the text of a presentation in Google Docs when
  anyone with the link can open it. A document comes as Markdown with all its tabs and without
  its pictures, which its `note` counts. A sheet comes as CSV, and a link that names a range or a
  sheet gives that. Before, a link to one gave its title and the buttons around it.
- A link to a file in Google Drive gives its text, whether that is a PDF, an Office file, a
  notebook or plain text. It takes two calls, because the first one finds out what kind of file
  it is. A picture, an archive or a video has no text, so it is refused after that one. A link to
  a folder gives the name, the day and the link of each thing in it. Before, a link to a file gave
  its name.
- `reach github` reads a file, a commit, and the changes of a pull request or between two
  versions. They come as the site keeps them, with every space. A link to a file that ends in
  `#L10-L20` gives those lines. A link to a comment on a change gives the page with the comments.
- `reach gitlab file` does the same for a file on gitlab.com and on the GitLab sites of GNOME,
  freedesktop.org and KDE, where those lines are `#L10-20`. Before, a link to one gave its name
  and the word Loading.
- A link into a GitLab project that is not open to everyone is refused after one call, and the
  error says why. Before, it was asked for up to five times.
- `reach github gist` gives each file of a gist. GitHub's page of one leaves out what is in a
  notebook or a table and draws a document without its marks, so up to four of those files are
  asked for as well, with one call each. A link to lines of one file gives those. Before, a link
  to a gist gave that page. `reach web read` still does, with the comments.
- A notebook comes as Markdown, with its text, its code and what the code printed. Its `note`
  says how many pictures are left out. `reach read` takes a link to one on GitHub, one in a
  gist, one that opens either in Colab or nbviewer, and a notebook in Colab that anyone with the
  link can open. The `note` has the link that gives the file itself. Notebooks in the format from
  before 2015 are read too.
- `reach npm`, `reach pypi` and `reach crates` read a package: its version, its license, whether
  that version was yanked, and its readme. npm and PyPI say what it needs as well. npm and
  crates.io can be searched too. A link to the versions or the dependents of a package on npm
  gives that page, as before.
- A page that a site sends in place of a file, such as one that says it is busy, is refused with
  exit code 5.
- `reach apple docs` reads Apple's documentation for developers in Markdown.
- A link that ends on the sign-in page of a site that `reach` knows is refused with exit code 5,
  and so is one that ends on a check of its visitor by Anubis or by Debian. Before, `reach web
  read` could hand over the text of such a page.
- A file that gives no text, such as a picture or an archive, is refused with exit code 5 after
  one call. Before, the bytes of a picture were handed over as if they were text, and an archive
  was asked for up to five times and charged each time. The library stops with
  `StopReason::NoText`.
- A page that its site says is gone, with status 410, counts as not found. Before, the error said
  that there was no rule for it.
- `reach tiktok transcript` says when a video has no captions. In 0.11.0 it said that the page
  came back empty, which sounds like a read that failed.
- Every command takes an address without its scheme, as in `spider-agent scrape example.com` or
  `example.com:8080/a`, and uses https. Before, that was refused. A version such as `0.12.0` and
  the name of a file, such as `report.pdf`, are still refused, and the error names `--urls-from`.
- `reach bluesky profile bsky.app` reads Bluesky's own account, and `posts` lists what it posts.
  Before, that name was taken for a link to the site and refused.
- `--output-dir` leaves no file for a page that failed without any text. Before, it left an empty
  one, and with `--force` it emptied the file that an earlier run wrote.
- With `--max-tokens`, a record that is cut ends in `left_out`, which names the facts that did not
  fit. A fact with a line break in it is written on one line.

## 0.11.0 (2027-01-02)

- `reach tiktok transcript` reads what is said in a TikTok video, with times. It takes the
  captions that TikTok makes from the speech. They are in a file that the video's page
  names, so a read is two calls. A video without captions is refused after the first one.
- `reach bluesky` reads a profile, what an account posted, a post with its replies, a search
  and a hashtag. People can ask Bluesky to show their posts only to people who are signed
  in, and those posts are left out.
- `reach stackoverflow` reads a question with its answers, one answer, a search and the
  questions with a tag. It takes links to the other Stack Exchange sites as well, such as
  Super User and Ask Ubuntu.
- `reach appstore` reads an app's price, rating, version and description, its newest reviews,
  and a search. A link picks the store of its country. An id or a search uses the US one.
- `reach xueqiu hot` lists the posts, topics and stocks that people follow on Xueqiu now. A
  browser draws that page each time, so it costs more than a plain one.
- A Bilibili search or a podcast page on Xiaoyuzhou that comes back without its entries is
  asked for once more, without a stored copy. Before, the run ended there.
- `reach read` gives links to these pages as records. Before, they were read as plain web
  pages. Xueqiu's front page stays Markdown, but a browser draws it now.
- A link that a site sends its visitors out through is read as the page it goes to, and
  `leads_to` names that page. Facebook, Instagram, Threads, YouTube, Google, LinkedIn,
  Reddit, TikTok and DuckDuckGo make such links. Before, the site in between was asked, and
  its own page could be the answer.
- A list of links in the text format names each one that failed on stderr, with the reason,
  as soon as it fails. `scrape`, `links`, `extract` and `crawl` do the same. Before, the run
  named one of them at the end.

## 0.10.2 (2027-01-01)

- `reach tiktok video` reads a video or a post of pictures: its text, sound, length and
  counts. Before, the link was refused and nothing was sent.
- `reach instagram tag` lists up to 12 popular reels with a hashtag.
- `reach facebook group` reads a public group with its newest post and the posts it
  features. A link to one post in a group gives that post with its first comments.
- `reach read` takes the links that apps make when a person shares something: from TikTok,
  Instagram, Facebook, Reddit, Bilibili and Xiaohongshu, and the `t.co` and `lnkd.in` links
  in posts on X and LinkedIn. It opens one with a plain request to see where it leads. Then
  it reads that page, unless the first answer brought it. `leads_to` names the page. A link
  can lead to another one, and three in a row are followed. Before, most of these links were
  refused, some were read as a plain web page, and a shared Instagram reel was asked for
  under a wrong address.
- When a cap is reached before the page behind such a link is read, the run leaves with exit
  code 4 and names the page. When the site refuses that first plain request, or answers it
  with a sign-in page whose address says which page comes next, the page behind the link is
  still asked for.
- With `--ip mine` or `--signed-in`, such a link stays in `url` and `leads_to` names the page
  that opened. Before, the record had only the address of the page. A link that opens the
  site's front page is refused, because the page it was for is gone. A session that a person
  shares is for one host, so `--signed-in` refuses a short link on another one, such as
  `redd.it`. Read its page by the page's own address there.
- With `--ip mine` or `--signed-in`, a read that ends at a sign-in page of a site that `reach`
  knows leaves with exit code 5 and says how to sign in. Before, the text of that page was
  the answer.
- `watch` says under the picture when a page is still loading. It said "view only". A key
  also stops an agent while a page is loading.
- A shared link to a Reddit thread gives the post with the comments that Reddit shows
  first, when the thread itself loads. When it does not, it gives the post alone. That takes
  the subreddit, so a `redd.it` link and a post on a person's profile are refused then. Each
  try can take a minute, so a second one follows only when the first answer came within 40
  seconds.
- Facebook and TikTok sometimes answer with a sign-in page. `reach` then asks once more,
  and says so when the answer is the same. The link can work a minute later.
- A run without an account stops at once when the day's free reads are used up. It says
  when the next one is and how to sign in, and leaves with exit code 3. Before, it said
  "budget exceeded: time" and left with 4. Near the end of a day it waited in silence, for
  up to 15 minutes.
- An empty balance comes with the link to add credits. Before, the message had no next step.
- Without an account, the first page that a site turns away says that an account gives
  Spider more ways to load it.
- A call without an account that the service refuses from a shared proxy asks for an
  account. Before, the message said that the account had no credits left.
- An account that the service asks to wait for more than 15 minutes is told how long. The
  run ends there with exit code 6. Before, it ended with 4 and "budget exceeded: time".
- One line on stderr says that a page, a search or a crawl is still on its way when the
  answer takes over 10 seconds. `--quiet` turns it off.
- The MCP tools name `spider_login` wherever they ask for a sign in, and so does each step
  of the sign in itself. Before, some answers named a shell command there.
- In the library, a wait that is longer than the default wall ends an operation with the
  service's answer and not with `Error::BudgetExceeded`. A 429 for a client without a key
  is `AuthCause::SignInRequired` when the wait is over a minute. `RateLimit`, which
  `Spider::rate_limit` returns, can be named. `Spider::with_policy` gives the same client
  with another policy.

## 0.10.1 (2027-01-01)

- `setup` also adds a skill, one text file that tells an agent which command to run. It
  goes where Claude Code, Codex, Cursor, Windsurf and VS Code read skills. A skill that
  is there stays as it is. Claude Code and Codex get no copy when they have the
  `spider-reach` plugin. Each copy has a `skill` record. When it added something, it says
  that an open client needs a restart.
- `setup` keeps what you wrote in its entry in a client's file, such as `env` or more
  options. It leaves a server named `spider` that is hosted, turned off or another
  program, and says so. Before, it wrote over all of these in a client's file.
- `setup` asks Claude Code and Codex what they have in every folder. Before, a server that
  only the folder you were in had counted as set up, and so did a `spider` server that was
  hosted or another program.
- `setup` opens `--output` before it changes anything, and names on stderr what it could
  not set up. It leaves a link to a missing file alone. Before, it put a file in its
  place. VS Code is reported as set up when its `mcp.json` has the server. Before, every
  run added it again. A file with comments, an extra comma or a list in place of the
  servers stays as it is, and `setup` says what to do about it.
- `--country` sets where a search is made from, with `search` and with a `reach` search.
  Before, it set only where the pages load from under `--fetch-pages`. Without that
  option it did nothing, and a code that is not two letters was not refused.
- `reach reddit subreddit` takes a link that ends in `/best`, `/hot`, `/new`, `/rising`
  or `/top`. The posts come in the order of the subreddit's front page, and `note` says
  so.
- `--max-age` also limits how old the results of a `search` may be. Before, a `search`
  without `--fetch-pages` ignored it.
- `spider_reach` and `spider_scrape` take `max_age` in seconds, and 0 loads the page now.
  Before, no MCP tool could ask for a fresh page.
- The report after a `search` gives the size of the answer in bytes, and of the results in
  bytes and tokens. Before, all of these were 0. `Outcome::thrift` has the size of the
  answer for `Search::send`.
- When the service gives no answer, the message says to check the network, which is off in
  some agents' sandboxes. Before, `scrape` and `reach` said only "no usable page after 5
  attempts".

## 0.10.0 (2026-12-31)

- `reach` reads more of each site. New are posts, comments and communities on Reddit,
  posts on X, Instagram, Facebook and LinkedIn, pages on Facebook, profiles on TikTok,
  LinkedIn and Xiaohongshu, single jobs on LinkedIn, hashtags on TikTok, notes on
  Xiaohongshu, YouTube playlists, Bilibili's popular videos, and V2EX nodes and members.
  Every site but V2EX and Xiaoyuzhou can be searched. `reach channels` lists every
  action and says which do not work yet.
- `reach` returns what a page states as named facts. Under `--json` they are in
  `records`, with names such as `title`, `author`, `posted`, `text` and `url`, and
  `body` is null. Before, YouTube, LinkedIn, Instagram, Hacker News and V2EX pages
  came back as text in `body`. A page that `reach` has no reader for still does.
- `reach read`, and every action that answers with the text of a page, asks for all of
  that text. Before, the service kept only what it took for the article, so a GitHub
  issue came back without its description and comments. Pages are longer now, and
  `--max-tokens` caps them. The MCP tool `spider_reach` cuts at 50,000 tokens when the
  call sets no `max_tokens`. A repository still comes back as its README. The other
  commands still ask for the article when they return markdown or text.
- A line that is only a link stays in a page, with every command. Before, those lines
  were dropped, which took the entries off index pages and the titles off lists.
  `TrimSettings::drop_link_lines` turns the cut back on in a `Trimmer` you run
  yourself.
- Code keeps its spacing and nested lists keep their indent, with every command. Before,
  every line lost the spaces it starts with. HTML still does outside `<pre>`.
  `TrimSettings::keep_indent` sets it in a `Trimmer` you run yourself.
- Text after a word such as `metadata:` is no longer taken for an inline file and left
  out.
- `--max-tokens` cuts at the end of a line as well as of a sentence, and at a word when
  neither is near. Before, a list or a table could come back as its first few lines with
  most of the cap unused.
- `ThriftReport::trimmed` names every cut. Before, it named only the cut to a token cap.
- When the content comes from another address of the site, `url` is the link you gave
  and `read_from` is that address.
- `reach youtube transcript` returns what is said in a video, with times. Before, most
  videos returned none. It runs a short script in the remote browser, on a page of
  YouTube's own.
- `reach linkedin jobs "rust engineer, berlin"` looks in the place after the comma.
- `reach` lists the videos under a YouTube hashtag, and a channel's shorts, streams,
  playlists, podcasts, shows, courses and releases. It can also search in a channel. A
  list the channel does not have is an error that names the ones it has, except in a
  browser session. A stream or a premiere that is still to come has `starts`, which is a
  time in UTC when YouTube gives one.
- `reach` takes a stored copy of a page only when it is at most 10 minutes old. Before,
  the service could answer with one of up to two days, so a front page could be
  yesterday's. `--max-age SECONDS` sets the limit on any command that loads a page, and
  0 always loads it.
- `CacheControl` goes out with the names the service reads, such as `maxAge`. Before, the
  service refused every call that set one.
- `reach` asks for some pages with a plain request first, on YouTube, X, TikTok,
  Facebook, Hacker News and Bilibili. When the site refuses that, the next attempt uses
  a browser, which costs more. `--mode` makes every attempt the same way, except for a
  transcript, which always takes a browser.
- `reach` asks once more for a page that comes back blank, as a sign-in page or a check,
  or as a YouTube list with nothing in it. It then takes no stored copy. That counts
  toward `--attempts`, `--max-per-page` and `--budget`.
- `reach` sends YouTube the cookie that declines its optional cookies, except when it
  reads a transcript. A list sends one more, which asks for times in UTC.
- `reach read` reads up to 8 links at a time and answers in their order. Under
  `--budget`, or without a key, it reads them one by one. When an answer cannot be
  written, it waits for the links on their way and says on stderr what they cost. When
  the reader of a pipe goes away, as `head` does, it stops at once.
- `--limit` caps a list as well as a search, in whole entries, and 0 is refused. It cannot
  go with `--ip mine` or `--signed-in`, which read a page as text. `--max-tokens` drops
  whole records from the end of a list, and `left_out` says how many.
- `reach` refuses a link that the action you name does not read before it sends anything,
  and says which links the action does read.
- A `reach` search keeps only results on its site. When there are none it is an error. A
  Hacker News search that matches nothing is an answer, with `records` empty and the
  reason in `note`, and so is a V2EX topic without replies.
- One page that is refused on every attempt, or that costs more than `--max-per-page`,
  no longer ends a list of addresses. `scrape`, `crawl`, `extract`, `links`,
  `screenshot`, `run` and `reach read` go on to the next one.
- A page that is out of attempts leaves with code 5 when the site refused it, and 6 when
  the call failed. Before, both left with 4, which now always means a cap: one you set,
  or the 15 minutes a page may take. The report counts a refused page in `refused`, and
  `stopped` is null unless a cap ended the run.
- A site that refuses with status 412 or 999 counts as a block, so the call is tried
  again another way, as it is after a 403. That can cost more attempts, up to
  `--attempts`.
- Control characters in a page no longer reach the terminal that shows it.
- `spider-agent --json reach read URL` works. Before, a setting typed ahead of the
  command made `reach` an address to scrape.
- The MCP tool `spider_reach` takes an action together with a link. A call with an
  argument its tool does not take, or with two that do not go together, gets back what
  the tool does take.
- `schema` describes the records, and the rows that `reach channels` writes.

## 0.9.3 (2026-12-30)

- `reach` lists are shorter. Video and repository searches leave out picture
  addresses, and a Xiaoyuzhou podcast lists its episodes by title and link.

## 0.9.2 (2026-12-30)

- `reach` reads V2EX topics and replies, Bilibili videos and search, Xueqiu quotes,
  and Xiaoyuzhou podcasts and episode notes.
- When a site shows its pages to members only, the error says how a person can
  sign in and share that session.

## 0.9.1 (2026-12-30)

- `reach` no longer returns Instagram's sign-in page, YouTube's cookie page or a
  YouTube list with no videos in it as an answer. Each is now an error with the
  reason.
- The `x86_64-unknown-linux-gnu` download starts on systems with glibc 2.34 or
  later, such as Ubuntu 22.04 and Debian 12. Before, it needed 2.39.

## 0.9.0 (2026-12-30)

- `spider-agent reach` reads a known site from a link. `reach channels` lists the
  sites and says which ones do not work yet. A login wall or a human check comes
  back as an error with the reason. The MCP server gains one tool for the same
  thing, `spider_reach`.
- `spider-agent watch URL` draws a remote browser in the terminal. You can click,
  scroll, type and paste. Piped, or with `--output`, it writes the page's text.
  Typing stays off until the service confirms that the session is private.
- `--ip mine`, on both commands, sends that one session's traffic out through
  this computer's connection. The browser stays remote. Addresses on your own
  network are refused, and the session ends if the path fails.
- A browser session that ends because no browser could be started is tried once
  more. Nothing has loaded or been typed at that point.
- `watch --share` lets an agent on this computer read pages of the site you opened,
  in the session you signed in to, once you press Ctrl-G. The agent asks with
  `reach read URL --signed-in`.
- The daily update check no longer gives up without a word when it starts faster
  than the command that launched it. Before, that skipped the check for a day.
- Dependencies: `tokio-tungstenite` and `futures-util` are new. serde, serde_json,
  url and pin-project-lite are updated, which clears four advisories.

## 0.8.1 (2026-11-19)

- `--max-tokens`, and `max_tokens` on an MCP tool call, no longer cut a page that
  fits the budget. The budget was shared out in one token estimate and enforced in
  another that reads three to four times higher, so a short page under a budget of
  2,000 came back as its first line and a truncation marker. A page is now costed
  in the estimate it is cut in. A budget the pages do not fit cuts them as before.

## 0.8.0 (2026-11-18)

- Dependencies: rustls, rustls-webpki, tokio, webpki-root-certs and yoke-derive are
  updated in the lockfile for advisories published since 0.7.0.
- The install script checks the release signature when minisign is installed. It
  refuses a SHA256SUMS.txt that no pinned release key signed, or one signed for
  another version, as `spider-agent update` already does. Without minisign it
  checks the checksum only and says so. `SPIDER_AGENT_REQUIRE_SIGNATURE=1` stops
  the install when the signature cannot be checked.
- `spider-agent scrape` runs with no key on the machine. The service answers it
  without an account: scrape only, and rate limited. A call that needs an account
  fails with exit code 3 and says how to sign in. `SPIDER_AGENT_NO_KEYLESS` set
  to any value restores the old refusal. Every other command still needs a key.
- `spider-agent login --device` signs in with a code a person types on any device
  (RFC 8628), for a machine with no browser. `--no-wait` prints the code and
  leaves, and `--resume` collects the key, so an agent that runs one command at
  a time can sign in. The MCP server has the same thing as `spider_login`.
- `spider-agent setup` adds the MCP server to Claude Code, Codex, Cursor,
  Windsurf, Claude Desktop and VS Code, whichever it finds. `--dry-run` shows what
  it would change. It keeps every other server a client has.
- `SpiderBuilder::keyless(true)` builds a client with no key. `Transport::has_key`
  says which kind it is. `AuthCause::SignInRequired` is the error for a call the
  service wants an account for. `auth::device` holds the device sign in.
- `spider-agent mcp` serves scrape, crawl, search, links, transform and credits as
  tools over the Model Context Protocol, on stdin and stdout. The process stays up,
  so a call pays for no process start and calls share one connection pool. Each
  tool runs its command under `--json` and answers with that document.
  `spider_crawl` reads 10 pages unless the call names a limit.
- `Transport::default_client()` returns the HTTP client a transport builds when it
  is not handed one, for a process that wants several clients on one pool.
- `RequestParams` no longer has `storageless`, `preserve_host`, `text` or
  `skip_config_checks`. The agent never read them; they sat on the request shape as
  a copy of the service's fields, and `skip_config_checks` only ever skipped the
  service's own per-site config lookup. Code that sets one stops compiling, and a
  stored body that still carries one deserializes with that field dropped, as any
  unknown field is. The key table is 76 entries with no gaps and `SCHEMA_VERSION`
  is 2, so the reader refuses an artifact stamped with version 1 and the trainer
  refuses a corpus whose manifest says 1. `training/fixtures/schema-v1.json` is now
  `schema-v2.json`, and the synthetic fixtures and their sidecars carry version 2.

- `spider-agent` can reach the parameter optimizer. `--optimize off|shadow|apply`
  and `--optimize-model FILE` set it for one run, `spider-agent optimize
  set|show|clear` keeps a mode and a weights path in `~/.spider/optimize.json`
  owner only, and `--no-optimize` or `SPIDER_AGENT_NO_OPTIMIZE` leaves it out.
  Nothing changes for a run that asks for none of these: with no flag and no
  stored settings the optimizer is off, as it was. Without weights the scorer
  abstains, so `apply` edits nothing and the run says so on stderr. A weights
  file or a settings file that cannot be used stops the run with code 2 before
  any call. The new `optimize` feature of `spider-agent-cli` is on by default;
  `--no-default-features` builds a binary that loads no weights and refuses
  `shadow` and `apply`. `schema` names the command, the `optimize` record and
  the environment variable.

## 0.7.0 (2026-09-17)

- The live release gate now requires all nine live tests to pass. The selector-name
  test no longer fails against the service, so its tracked exception is gone.
- The `optimize` feature is now on by default, and in `full`. The optimizer code is
  compiled in, but nothing runs until a caller passes one to `SpiderBuilder::optimizer`,
  so a client built without that call sends the same requests as before. Turn the
  code off with `default-features = false`. No model ships: `NoModel` keeps every request.
- Fix: `EventTracker` always sends all three switches, an unset one as
  `false`. Reading back still accepts a partial object.
- New `spider_optimize::Monitor`, a lock free ring of the last `window` settled
  outcomes that trips when the edited requests succeed less often than the kept ones
  by more than `max_drop`, with `z` standard errors of the unpaired difference taken
  off. `Optimizer::with_monitor` feeds it every settled outcome; once it trips, every
  `Apply` decision is shadowed, `DecisionLog.fallback` is set, the row carries
  `"fallback":true`, one warning is logged, and nothing is applied again until
  `Monitor::reset`. Detection costs up to `min_applied` degraded outcomes plus what
  the window hides; the tests print the measured delay and losses.
- Trainer: the residential reversal is an explicit regression fixture. `synth
  --scenario reversal` flips the effect inside the chronological test window only and
  the gate must reject the artifact; `--scenario stable` is the control that must pass
  with edits applied, so passing cannot mean abstaining. `gates` and `eval` report the
  policy against the heuristic baseline (`compare.py`: coverage, correctness, credits
  per correct result, harmful and helpful overrides), floors files may bound coverage
  and the harmful rate, a `tradeoff` subcommand reads the floors at several `r_max`,
  and `train` now chooses tau outside the test window. All of it fixture-only.

- Trainer: the cost gate is paired (policy minus baseline credits per correct result,
  resampled by pair, upper bound at or under zero) and a policy that applied no edit is
  `insufficient` rather than a cost failure; new `eval` subcommand checks a run against a
  JSON floors file, with planted effect recovery on a synthetic corpus;
  `training/evals/run.sh` reruns the seed 7 pipeline and compares the export with the
  committed fixtures byte for byte. All of it fixture-only.

- New offline evaluation `spider-optimize/tests/eval.rs`, behind `embedded-model`: a
  seeded sweep of 2,000 contexts through `generate`, `featurize_edit` and `choose`
  that holds both fixture artifacts to keep on every request, a confident scorer to
  edits that pass `validate` and touch no field the caller set, decisions to the same
  answer twice and a time bound, and the trainer's golden cases to the gate's abstain
  handling.
- Document optimizer boundaries, parameter coverage, paired datasets, evidence gates
  and staged rollout; add principle 20 for gated edits and caller precedence.

- New `auth::router` module: a `StoredRouter` (the `router` parameter and
  `provider_options`) kept in `~/.spider/router.json`, written owner only through
  the same path as the credentials file, read under a 64 KiB cap, and checked by
  `StoredRouter::validate`. `Debug` prints no token, credential value or option
  value, and no error names a value.
- `SpiderBuilder::stored_router(true)` reads that file at build, and
  `SpiderBuilder::provider_router` sets one directly. The method is not called
  `router`, because that name already takes the local router. Off by default.
  Every page operation then sends the stored `router` when the caller set none,
  and the stored `provider_options` when the caller set none. A caller's own
  `router` always wins, `mode: off` included. Nothing changes for a client built
  without it.
- `spider-agent router set`, `show` and `clear` store, print and delete that
  file. `set` merges into what is stored and removes a field with `--no-token`,
  `--no-credential` and `--no-option`. Keys come from stdin (`--token-stdin`,
  `--credential NAME-stdin`) or `SPIDER_ROUTER_TOKEN`, and `--token VALUE` is
  refused because it lands in shell history. `show` prints every key as
  `<redacted>` and writes a `router` record under `--json`.
- Every command that fetches pages (scrape, fetch, crawl, extract, links,
  screenshot, run, and search with `--fetch-pages`) now sends the stored router
  by default and says so once on stderr, naming provider, mode and funding.
  `--no-router` or `SPIDER_AGENT_NO_ROUTER` skips it for one run. A router file
  that cannot be used stops those commands with code 2 before a call.
- The global `--mode` and `router set --mode` share one value type inside the
  parser. The accepted values and the help for the global flag are unchanged.
- New unpublished workspace member `optimize-collect`, the paired comparison
  collector. For every url it runs a baseline arm and one arm per candidate edit
  set applied through the optimizer, labels each candidate row against its
  baseline, and writes `rows.jsonl` and `manifest.json` in the shape the
  training validator reads. It refuses to start without `--dry-run` against a
  loopback stub or `--spend` with `--max-credits`, and exits 3 at the cap.

- Add version one optimizer artifacts, bounded FP32 MLP and GBDT inference,
  calibration, support cells, and synthetic parity fixtures.
- The optimizer's bundled artifact and both parity fixtures now come from the
  Python trainer (`training/fixtures/golden/`), trained on a synthetic corpus.
  They are still FIXTURE-ONLY: they prove the two readers agree, not that a
  model helps. The embedded MLP artifact grows from 24,126 to 153,229 bytes,
  well under its 2,097,152 byte baseline. The trainer's exporter now writes
  what the Rust reader accepts: Platt calibrations with zero knots, finite
  sentinel thresholds for folded splits, `null` for non-finite golden inputs,
  and no identity calibration on the success head.

- New crate `spider-optimize`, the core of a second decision layer that runs
  after the router and the plan. It lists valid edits to the learnable request
  fields (`request`, `proxy`, an idle network wait, `disable_intercept`,
  `full_resources`, the three blocking switches and `network_blacklist`
  appends), scores them through a `Scorer`, and applies at most one set that
  clears validation and a `Gate`. With `NoModel`, the only scorer shipped, every
  request is kept. Nothing uses it yet: the client does not call it, so no
  request changes. A field the caller set is never edited, nothing heavier is
  proposed under a rate limit, and a blacklist edit needs `disable_hints`.
- `spider-optimize` also writes comparison rows by hand, with no url, host or
  body in them, and ships the label helpers `shingle_jaccard`, `byte_ratio`
  and `fields_ok`. `training/fixtures/schema-v1.json` mirrors its key table
  and feature layout for the trainer, and a test fails when the two differ.
- `scripts/verify.sh` gains the optimize boundary gate, its allocation
  baselines and its packaging dry run.
- New `optimize` feature on `spider-cloud-agent`, on by default and in `full`.
  `SpiderBuilder::optimizer` runs an `Optimizer` on the first attempt
  of every operation, after the router and the plan. `ApplyMode::Shadow` sends
  the request unchanged; `ApplyMode::Apply` writes the pick onto the fields the
  caller left unset. A request that fixes the mode, the pool or the country is
  never passed to it, the escalation ladder is untouched, and `event_tracker`
  is never set on the caller's behalf. A blacklist edit reads its resource
  summary from a `ResourceSource` the caller supplies.
- `SpiderBuilder::comparison_recorder` writes one comparison row per optimized
  operation when its walk settles, with the credits and attempts of the whole
  walk, the requested and returned field counts, and a site key salted by
  `JsonlComparisonRecorder::with_salt`. A row carries no url, host or body.
  Without the feature, the client builds and exports exactly what it did.
- New `training/` uv project, `spider-optimize-train`, which ships in no crate.
  It validates a corpus of comparison rows, trains a LightGBM and a numpy MLP
  scorer on the same split, calibrates success, sweeps a per-edit success floor
  with a pair bootstrap risk bound, runs paired regression gates, and exports
  the artifact the crate will read, with a Python reference reader and golden
  cases. Only a synthetic corpus with planted effects exists, so every number it
  prints is labelled FIXTURE-ONLY. It sends no request.

## 0.6.0 (2026-09-16)

- `RequestParams` gains the documented fields it was missing:
  `service_worker_enabled`, `preserve_host`, `delay`, `concurrency_limit`,
  `wayback`, `sitemap_only`, `sitemap_path`, `block_ads`, `block_analytics`,
  `block_stylesheets`, the three `disable_first_party_*` switches,
  `network_whitelist`, `network_blacklist`, `exclude_selector`,
  `filter_output_images`, `filter_output_svg`, `filter_output_main_only`,
  `max_size`, `data_connectors`, `router` and `provider_options`. Unset, each
  sends nothing, so an existing request body is unchanged. `Debug` redacts
  the router token and credentials, the connector settings, and the free-form
  lists and selectors.
- Retired fields stay off the struct: `gpt_config`, `proxy_enabled`,
  `smart_mode`, `custom_prompt`, `model`, `custom_function`, and the top-level
  `provider` and `vendor_credentials`, which `router` replaces.
- New `ScreenshotParams` for the fields only `/screenshot` reads: `full_page`,
  `binary`, `block_images`, `omit_background`, `fast` and `cdp_params`. Reach
  it with `Screenshot::screenshot_mut`.
- Fix: `SearchEngine` went out as `"Google"`, `"Brave"` and `"All"`, names the
  service does not accept. It now sends `google`, `brave` and `generic`, and
  still reads `all`. `SearchEngine` is also re-exported from `params`.

## 0.5.0 (2026-09-16)

- `spider-agent` updates itself. Once a day a run starts a background check
  against the GitHub releases, downloads the archive for its platform, and
  stages the binary only after the archive matches the release's
  `SHA256SUMS.txt` and the binary answers `--version` with the tagged version.
  The next run renames it into place and runs the command on it. The check
  never changes a command's output or exit code. A `cargo install` binary, a
  Homebrew or Nix one, and one in a directory the user cannot write stay as
  they are, with a note on how to update.
- New `spider-agent update` command. It installs the newest release in the
  foreground, reports on stderr, and exits 0, 1, 2, 6 or 7.
- New `--no-update` flag and `SPIDER_AGENT_NO_UPDATE` variable. Either one
  turns off the check, the download and the install of a staged update.
- `spider_cloud_agent::auth::store` gains `spider_dir`, `ensure_spider_dir`
  and `write_private_file`. They write into `~/.spider` with the credentials
  file's modes and its write-then-rename. The CLI keeps its update state there.
- Self update refuses any release whose `SHA256SUMS.txt` lacks a valid minisign
  signature from the key pinned in `spider-agent-cli/src/update/release-keys.pub`
  (key id `43EBB605B452BC13`), or whose signed trusted comment is not
  `spider-agent v<version> SHA256SUMS.txt` for the tag being installed. The check
  runs before the sums file is read. Releases now carry `SHA256SUMS.txt.minisig`.
- With `CI` set to a non-empty value, a run starts no background check and does
  not install a staged update. `spider-agent update` still works.
- The CLI depends on `reqwest`, `sha2`, `flate2` and `minisign-verify` directly.

## 0.4.0 (2026-09-16)

- Reject redirects in the built-in API transport with `Error::Transport` before
  sending a second request. Until now the client followed them, because F1 landed
  without the `redirect::Policy::none()` an earlier draft carried. The API is a
  JSON POST API, so following a 302 is never what the caller asked for: reqwest
  rewrites the POST as a GET and drops the body, a same-host hop resends the
  bearer to a path nobody named, a cross-host hop strips it and arrives
  unauthenticated, and either way two requests happen inside one attempt, so the
  attempt and cost accounting undercount what was spent. Removing the policy is
  what `a_302_redirect_is_a_transport_error_after_one_request` was shown red
  against: the call came back `Ok` with a page fetched from the `Location`
  address. Callers who pass their own client through `Transport::with_client`
  keep its redirect policy. Truncated bodies and a connection closed mid body
  already fail as `Error::Transport`, chunked bodies decode, and a gzip body is
  not decoded and fails as `Error::Decode`, because the built-in client does not
  enable reqwest's gzip feature.

- The API plane error codes now cross a real socket in `tests/wire.rs`: 401 and
  402 stop after one request, 403 stops after one, and 500 retries once per
  ladder rung until the five-attempt cap, with every attempt keeping its API
  status. The same four codes in a page-shaped body take the page path instead,
  which is the F1 classification held in place. The stub can write raw bytes, so
  a body shorter than its declared length, a connection closed mid body, chunked
  framing, a gzip body and a 302 each have a case that names the terminal result
  and the request count. Every one of these errors arrives inside
  `Error::Accounted`, so the tests read the variant through `Error::cause` and
  check that the attempt trail has one entry per request the stub saw, with the
  API status on each entry and the charge marked unknown when the body never
  decoded.

- Fixtures for `/links`, `/transform`, `/fetch/{domain}/{path}`, `/data/{table}`
  and for 401, 402, 429 and 503 error envelopes, each the output of
  `cargo run --locked -p xtask -- redact` over a recording held outside the repo.
  The error records carry their HTTP status and the headers the send loop reads,
  so a recorded 429 proves the one-second `retry-after` beats the two-second
  `ratelimit-reset` fallback. `every_fixture` now recurses, so `fixtures/thrift/`
  is inside "every fixture parses" and "documentation hosts only" rather than
  beside it, and a coverage manifest in `tests/endpoints.rs` maps every builder
  route to a fixture and checks the fixture holds that route's answer, by the
  fields only that answer carries.
- A page the site refused now arrives with what the site sent. `FailedPage`
  carries the body, metadata, links, headers and cookies the way `Page` does,
  filtered by what the request asked for, so a caller can tell a block page
  from a login wall by reading it. `Page` keeps the `error` text the service
  attaches to a page it still served. Nothing new is requested. The thrift plan
  is unchanged and the budget bands in `tests/thrift_budget.rs` still hold. The
  refused shape is `tests/fixtures/refused_markdown.json` and the wire test
  `a_refused_page_keeps_the_markdown_the_need_asked_for_and_nothing_else`.
- The fields a request can ask for beside the page come back. `json_data`, the
  event tracker's `request_map` and `response_map`, and the phase `trace` are
  read off the wire as `serde_json::Value` and kept only when the request set
  their switch. Asking for extraction fields and a page format together no
  longer loses the page. `Body::WithFields` holds both, and `Body::fields()`
  and `Body::as_str()` read either side. `Page::duration` is now the service's
  own time on the page, an `Option<Duration>` read from `duration_elasped_ms`,
  and `Page::call_elapsed` is the wall time of the call that used to sit there.
  Every request parameter that asks for a field now has a field to land in, so
  none was removed. Covered by `tests/fixtures/page_diagnostics.json`.
- `Metadata` keeps what the service sends. `original_url`, `final_url`,
  `crawl_id` and `embedding` are typed; everything else, including a video
  transcript, a maps place and any field added later, lands in a flattened
  `extra` map under its own key. A multi-format reply keys its metadata by
  format, so `Metadata::for_format("markdown")` reads one block out instead of
  the formats being merged into one struct and lost. `Costs` gains a typed
  `vendor` block (provider, route, vendor cost, billed cost, byok, attempts),
  is `Clone` rather than `Copy` for it, and its doc says why `total()` can
  exceed `sum_of_parts()`, which is that the vendor's charge is in the total
  and in no part.
  Covered by `tests/fixtures/multi_format_metadata.json` and the cost tests.
- `RequestParams::cache` is now `Option<Cache>`, an untagged enum that goes out
  as a bool or as a `CacheControl` object with the service's own fields
  (`max_age` in milliseconds, `allow_stale`, `skip_browser`, an RFC 3339
  `period`, and a flattened map for anything added later), plus a `Value`
  escape hatch. `Some(true)` becomes `Some(true.into())` and sends the same
  bytes. It stays behind `params_mut()` and adds no curated knob.
- `spider-agent` records carry the same. A `page` record adds `error`,
  `headers`, `cookies`, `json_data`, `request_map`, `response_map`, `trace`,
  `call_elapsed_ms` and a `vendor` line, each only when present; `duration_ms`
  is now the service's time and null on a converted document. A `failed`
  record carries the page fields under the same rules, and a refused body goes
  to a file under `--output-dir` like a served one. `spider-agent schema`
  lists every field.
- `xtask redact` now rewrites hosts in object keys and hosts standing bare
  outside a URL, such as a `domain` field or a request map keyed by address.
  The first pass over the new fixtures left both untouched.

- Recheck retry and escalation waits against the operation deadline after observer
  work. Refuse waits that no longer fit instead of consuming the remaining wall.
  `f2_wait_admission_uses_time_spent_outside_the_policy` checks the exact boundary
  with a paused clock.
  `f1_retry_sleep_uses_the_operation_deadline` fixes its backoff so per-client
  jitter cannot turn the deadline regression into a different two-call scenario.
- Check attempt and credit room before every page or search send, including the
  first call. Retry and escalation estimates use the same cost floor as preflight,
  and remaining caps are mirrored onto each request. `f2_zero_caps_send_nothing_on_scrape_and_search`
  and the preflight table in `policy_sim` hold zero caps and exhausted attempts.
- Add `RunBudget` and `SpiderBuilder::run_budget` for shared credit admission across
  operations and cloned clients. Atomic reservations exclude concurrent spend and
  settlement replaces estimates with known bills. Unknown charges and cancellation
  retain reservations. Run errors include aggregate call counts and known spend;
  operation errors keep their full attempt trail. The `f2_run_credits`,
  `f2_concurrent_operations` wire tests and reservation unit tests hold these rules.
  Account reads remain free and raw transport remains outside policy admission.
- Return paid successes with `Outcome::overrun`, identifying a page, operation or run cap
  and the reported spend beyond it. Keep this through outcome mapping and single-page
  selection. `f2_paid_success` and `f2_concurrent_bills` hold both overrun scopes.
- Preserve decode, authentication, API and transport error trails in `Error::Accounted`.
  `Error::spent` reads known charges, `attempts` exposes uncertain charges, and `cause`
  retains the original variant and recovery advice. `f2_decode_failure` and
  `f2_search_decode` hold previously paid and newly recovered bills. The CLI uses the
  shared library cap and records error spend before classifying the underlying error;
  its run-wide budget and wall surface tests keep their existing behavior.
- Seed the default client's retry jitter once outside the pure policy engine.
  `SpiderBuilder::jitter_seed` makes it reproducible; explicitly supplied policy
  backoff settings stay deterministic. Add bounded positive jitter after a server
  wait and never shorten that wait to the curve's ceiling. The seeded 429 wire test,
  oversized wait test and policy simulator hold the waits and wall refusal. Clarify
  that the atomic rate limit snapshot is for callers of `Spider::rate_limit`.
- Release verification requires a readable private denylist with at least one term
  and cargo-deny. Ordinary verification keeps the private-list note and uses cached
  advisories when cargo-deny is installed. Private-list regression tests run inside
  the unit test executable so concurrent checkouts cannot substitute an older CLI.
- Ship Cargo.lock and declare Rust 1.88, the floor required by the locked ICU crates.
  Test and package with the lockfile, audit dependencies, dry-run all three crates
  in dependency order, and run the client and route allocation baselines.
- Add a release-only live gate that requires credentials, an explicit endpoint and
  the deployed service revision. It accounts for all nine tests and records the
  selector-name service failure as the tracked F7a exception, never as a pass.
  Explicit live test runs without a key now fail.
- Breaking: `Error::Auth` is now `Auth { cause: AuthCause, message }`, with the
  causes `NoKey`, `EmptyKey`, `Refused`, `SignInFailed` and `Local`, so a key
  the service refused can be told from a key that was never there.
  `Error::Exhausted` gained `reason: StopReason` and
  `source: Option<Box<Error>>`, and its message now says why the walk stopped.
  A walk that got a page back and then stopped, on a refusal, a rate limit or
  a failed call, ends in `Exhausted` with that call error as its source. A walk
  that never got a page back still fails with the call error itself. The new
  `Error::recovery()` answers whether to wait, sign in again, or stop.
- A 502, 504 or 408 from the service is retried the way a 503 is: up to three
  times, honoring `Retry-After`, and never climbing the ladder, so a gateway
  failure no longer pays for a heavier page request. The statuses are named once
  by the new `ApiStatus::is_transient` (408, 500, 502, 503, 504), and
  `Error::is_retryable` reads it, so `is_retryable` now includes 408. A test fails
  when a transient status loses its retry rule or the two disagree.
- Request and builder `Debug` output hides caller cookies, every header value,
  proxy credentials and other free-form credential input. Header names and proxy
  endpoints remain visible. Serialization still sends the original values.
  Regression tests cover all seven operation builders and nested request types.
- Site memory capacity 0 disables the store without allocating a table. Reads
  return no record and writes do nothing. Unit tests cover disabled storage, and
  a loopback routing test compares repeated calls with capacities 0 and 16.

- `spider-agent run --plan` now validates typed plan values before making a call.
  Explicit flags override the plan, including `--goal markdown` and `--expand 0`.
  A quoted or negative budget leaves with code 2 instead of dropping the cap.
  Plan addresses accumulate with positional URLs and `--urls-from`.
- `spider-agent schema` now emits clap's command tree with argument types, arity,
  defaults, choices, required flags, conflicts and requirements, plus the plan
  format. Command prose lives under `command_notes`; `commands` contains structured
  subcommands. The exit table uses the labels from the process exit code type.
- `spider-agent transform` leaves with code 1 and names the failed conversion
  when its attempts produce no usable document. It previously used the site
  refusal code even though transform fetches no site.

### Breaking schema output changes

`commands` now maps names to structured command objects instead of prose. Readers
that need the old command descriptions must use `command_notes`. `exit_codes`
now maps numbers to bare labels such as `budget`, replacing descriptions such as
`budget: a cap stopped the run`. These labels match error records.

- Re-anchor every principle to its named code or check. The anchor gate checks
  symbols within two lines and requires at least 48 citations.
  Moving the bearer anchor to line 1 was rejected; restoring it passed all 52 anchors.
- Gate the router's normal dependencies and production source, and the policy's
  freedom from I/O. Each source check counts the files it visits.
- Check every ladder rung and standard step for exactly its documented changed
  keys, and make curated method membership and its vocabulary rows explicit.
- Walk router modules recursively for host access and assert the exact inventory.
- Correct the fixture host allowlist promise and document that no model
  configuration exists yet. Principle 3 names F7a's private release gate.
- Every operation ends. `Budget::wall` defaults to fifteen minutes, which
  leaves room for five browser attempts and the waits between them, and the
  wall is one deadline over every send and every sleep in the walk rather
  than a check between calls. Account reads keep their own minute, or the
  client's wall when it is shorter. `SpiderBuilder::without_wall` and
  `Budget::without_wall` are the opt-out; only the builder's lifts the read
  wall. `Spider::raw` is unchanged and has no wall.
- The API base must be `https`. A base that is not is refused at build time
  with `Error::Config`, except a literal loopback address, which is what a
  test stub listens on, and a base the builder was told to accept with
  `allow_insecure_http(true)`. `SPIDER_API_URL` is held to the same rule.
- Nothing caps the size of an answer unless the client is built with
  `max_response_bytes`. An answer past that cap ends the operation in
  `Error::Exhausted` with `Error::ResponseTooLarge` as its source and the
  cut-off call among its attempts, so what the walk spent before it is still
  on the error. Raw calls are never capped.
- An empty 204 is an empty `Pages` from `send_all` rather than a decode
  failure. `send` has no single page to return and ends in `Error::Exhausted`
  with no last page.
- A page with no status of its own reports an unknown status, code zero,
  rather than a copy of the call's status. On a page route that is a failed
  page. On `transform`, whose documents were never fetched, it is the
  document, and `Page::status` says so in its doc.
- A 401 or 402 whose body is a page, with a `url` and a `status`, is the site
  refusing the fetch: it walks the ladder and keeps its cost. A 401 or 402
  with an error envelope and no page is still the account being refused,
  and stops after one request. An attempt whose status was mirrored from the
  page records an unknown API status rather than one made from the page.
- `Page::cookies` is a map from name to value. The service sends cookies as
  a map, and the crate read them as a string, so asking for cookies dropped
  the page and its cost. A string on the wire is still accepted and split
  into the map.

## 0.3.1 (2026-09-16)

`spider-agent --budget` and `--wall` now cap the whole run on every command. They were
handed to each operation afresh, and a command that works a list of addresses runs one
operation per address, so `scrape` over a hundred addresses under `--budget 1` paid for a
hundred pages and left with code 0. Only `run` carried the spend across pages. The check
is now made before every page on `scrape`, `crawl`, `extract`, `links` and `screenshot`,
what is left is handed to the next operation as its cap, and a run a cap stopped leaves
with code 4 and `stopped` set on the report. The first page still goes out under a credit
cap, because a price is not known until it is asked for. A wall that is already spent
stops the run before anything is sent.

- A reader that closes stdout early, `spider-agent ... | head -1`, ends the run quietly
  with code 0 and no further page is fetched. It was reported as an output failure, code
  7, with `Broken pipe` on stderr.
- A progress note written to a stderr nobody is reading is dropped. It panicked, and the
  release profile turns a panic into an abort.
- `-o -` writes to stdout. It created a file called `-`.
- A byte order mark at the start of an address list, a selector map or a plan is dropped.
- `--budget` and `--max-per-page` refuse `nan`, `inf` and a negative number as a usage
  failure. `nan` was read as a cap that never stopped anything.

Every call is now held to the wall budget. A service that accepted a request and never
answered held `scrape`, `crawl`, `fetch`, `search` and the account reads for as long as
the socket stayed open, because the wall was only looked at between calls. A call that
runs out of wall returns `BudgetExceeded` with kind `Time`. The account reads fall back to
60 seconds when no wall is set, and the default client gives up on a connection that has
not opened after 30 seconds.

- The wait before a retry comes from the answer being retried. It came from the client's
  last rate limit snapshot, so one `ratelimit-reset: 20` made every later retry on that
  client sleep 20 seconds.
- A base URL with a path and no trailing slash keeps its path. `https://proxy.example/spider`
  sent requests to `https://proxy.example/scrape`.
- A rate limit count past `u32::MAX` saturates. It wrapped to zero.
- A negative or unreadable cost no longer lowers what a walk has spent. A negative cost
  read as a refund and let the walk keep escalating past its credit cap.
- A cost line that is `null` or a quoted number reads as a cost. Either one failed the
  whole page, which had already been paid for. A search result with a `null` url no
  longer loses the rest of the list.
- Exploration is skipped on a call where the caller pinned a setting. The wire kept the
  pin, but the outcome and the recorded row reported the explored mode.
- The session step on the ladder can fire. Nothing outside the tests marked whether a
  request carried cookies, so a login wall never got its second call.
- A trim never cuts inside a zero width joiner sequence or a flag, and `max_tokens` never
  reads below `approx_tokens` on whitespace outside ASCII.
- `TokenBudget::split` no longer overflows on large costs. In a release build it handed
  out shares far larger than the total.
- `Pages::digest` counts its own headings against the total, measures pages the way it
  caps them, and honours a per page cap set without a total. It went over its total, and
  cut pages that fit.
- Signing in reads callback connections side by side, so a local connection that sends
  nothing no longer holds up the browser.
- The credentials file is written to a temporary file and renamed into place. Two writers
  could mix their keys, a crash could leave the file empty, and a symlink at the path
  was written through. A credentials file over 4 KiB is not read.
- `spider-agent login --print --json` carries the key. It printed a record without one,
  and `--print` does not store the key, so it was lost.
- `spider-route` reads a NaN success rate as no history and a NaN confidence as zero. The
  first landed in the highest success band.

## 0.3.0 (2026-09-15)

A page and the links on it are one call. `return_page_links` was set in two places inside
the crate and was nowhere on the curated surface, so a caller who wanted both paid for two
calls. The service never asked for that. Measured against https://spider.cloud on
2026-09-15, one scrape asking for both came back with 4,704 bytes of markdown and 91 links
for 3.5393 credits, where the same page without the links cost 3.5180 and a links call on
its own costs about 0.36. A crawl that is already paying for pages can now read the link
graph for half a percent more.

- `page_links(bool)` is on `scrape`, `crawl`, `fetch`, `screenshot` and `search`. It is not
  on `links`, which asks for them already, and not on `transform`, which fetches nothing.
- `spider-agent --with-links` does the same from the command line, on `scrape`, `crawl`,
  `fetch`, `extract`, `screenshot` and `search`. The links are written on the `page` record
  beside the content.
- `Pages::links()` reads the whole set as one list, in the order the links were found and
  with repeats removed. `Spider::links` returns that same list and is unchanged.
- `ThriftReport` counts the links it handed back as payload. It counted the text, the
  extractions and the metadata, so a request that returned ninety addresses and no body
  read as a hundred per cent saving, which is a true number and a dishonest one.

A mode the caller named now survives an escalation. Every rung of the ladder renders the
page, and a rung was written over the request after the caller's own settings, so someone
who asked for plain HTTP to hold the bill down was sent up to a browser and billed for it.
The router already respected that pin, twice over, which is what made the gap in the
ladder easy to miss. The three modes reach the wire as `http`, `smart` and `browser`, and
there are tests on the socket for all of it now. An unrecognised `--mode` is a usage
failure rather than a value the service quietly reads as `http`.

`spider-agent table <name>` is gone. It took any name and read it under `/data`, which
made the tool a way to ask the service which tables it holds and what is in them. That is
a wider reach than a command line tool needs, and nothing anybody used it for needed the
name to be free.

What to use instead, if you are on 0.2.0:

- `spider-agent table websites` is now `spider-agent sites`. One row per site configured
  on the account, with the settings the service holds for it: anti_bot, blacklist, cache,
  crawl_budget, created_at, domain, fts, full_resources, gpt_config, headless, id,
  last_checked_at, metadata, proxy_enabled, return_format, scheme, smart_mode, subdomains,
  tld, updated_at, url, user_id, whitelist.
- `spider-agent table api_keys` is now `spider-agent keys`. Metadata about the keys on the
  account and no key: created_at, id, last_used, team_id, team_member_id, token_name,
  updated_at, user_id. There is no token, secret or hash column in that reply, and
  token_name is the label you gave a key rather than any part of it.
- `spider-agent table profiles` is now `spider-agent profile`. One row: plan limits, usage
  totals, billing caps and the account email. `credits` is still the shorter answer for
  what is left to spend.
- `spider-agent table crawl_logs` was already `spider-agent logs`, and did not change.

All three take `--json`, `--ndjson`, `-o` and `-d` like the rest, and all three write
`row` records. `profile` takes no `--limit` or `--page`, because one row does not page.
`spider-agent schema` names the three and no longer names `table`.

- `Spider::table(name)` stays. The command was the problem, not the endpoint: a client
  library that can reach an endpoint the service has is what a client library is for, and
  `Spider::raw` could reach `/data/{table}` whether or not the builder existed, so removing
  it would have cost a caller the paging and the row unwrapping and taken away nothing
  else. It is documented as the escape hatch for `/data`. What the caller owns is written
  down there: the name is a constant at a call site rather than a string that arrived from
  outside the program, the columns belong to the service, and whether to read a given table
  at all is a decision the library does not make.
- A path argument carrying a `.` or `..` segment is refused before a request is built.
  Slashes survive encoding so that one argument can be a whole path, and the price of that
  was a dot segment: `Url::join` resolves it, so `/data/{table}` filled in with
  `../v1/scrape` called `/v1/scrape`. The route is supposed to decide which part of the API
  a call reaches. `/fetch/{domain}/{path}` had the same hole and is closed by the same
  check. A dot inside a segment is still a filename, so `docs/a.b.html` is unaffected.
- A `/data` read that answers with one object rather than a list unwraps to one row with
  its own columns. `/data/profiles` sends `{"data": {...}}` where the crawl record sends
  `{"data": [...]}`, and the second shape was the only one being unwrapped, so a profile
  arrived as one row whose only column was `data`.

## 0.2.0 (2026-09-15)

The operation called `fetch` was posting to `/scrape`. It came back with pages and nobody
noticed, because a scrape is what most callers wanted. Two things were wrong underneath
it. There was no way to say `scrape`, which is the crate's main operation and now has its
own name. And `/fetch`, a different endpoint the route table already listed, could not be
reached at all: no builder named it, and it was declared a get, which the server answers
with a 400 before the handler runs. The route as shipped on 0.1.0 and 0.1.1 had never
worked and could not have.

What to rename if you are on 0.1.1:

- `Spider::fetch(url)` is now `Spider::scrape(url)`, and `ops::fetch::Fetch` is
  `ops::scrape::Scrape`. Same endpoint, same parameters, same result. Replacing `.fetch(`
  with `.scrape(` is the whole migration for most callers.
- `spider-agent fetch <url>` is now `spider-agent scrape <url>`. The bare
  `spider-agent <url>` form still scrapes and did not change.

Neither one keeps a deprecated alias. The name `fetch` is not retired, it is reused for
the endpoint it always named, so the old spelling would leave two things called `fetch`
doing different work. The crates are a day old, and a compiler error naming the
replacement is a better hour than a silent change of endpoint.

- `Spider::fetch(domain, path)` reaches `POST /fetch/{domain}/{path}`. It takes a host and
  a path instead of an address, because that is what the endpoint takes. The service
  answers with a config it holds for that path, which fields to pull, whether the page
  needs a browser, what to wait for, and reads the request body as overrides on top of
  that rather than as the whole request. The first call on a path nobody has asked for yet
  goes away and works one out, which is far slower than a scrape and can fail with a 503
  while it tries. The query string is not part of the target. `spider-agent fetch <domain>
  [path]` is the same thing from the command line, and its goal defaults to raw so the
  stored config decides. Naming a goal argues with that config and generally wins.
  Measured against example.com on 2026-09-15, asking for markdown cost 0.1087 credits and
  still came back as fields, against 0.0090 for the same answer with the goal left alone.
- `route::FETCH` is a post. It was a get, and a get there is a 400.
- The wire tests assert the request line, not only that a call succeeded. A test that
  checked the pages came back passed against this bug for two releases.
- Fourteen routes in the table have no builder: the six `/v1/` twins, the three
  `unlimited` paths and the five `ai` ones. That is on purpose, `tests/endpoints.rs` now
  says so in writing, and it fails on a route that is in neither list. All fourteen are
  reachable through `Spider::raw`.
- `spider-agent schema` lists `scrape` and `fetch` separately and says which is which, and
  a test fails if a command is added without a line there.

## 0.1.1 (2026-09-15)

Four fixes, every one of them found by driving the library from the command line
tool against the live service rather than by reading it. The first one is a bill.

- `links()` made five calls for one answer and then failed. The endpoint returns
  addresses and no page, the send loop read that as a blank page, and the walk
  climbed the whole ladder against an answer it already had. Measured on
  2026-09-15: five attempts, 164 seconds and 0.4446 credits, ending in
  `Error::Exhausted`, for links the first attempt returned in 820 ms for 0.0087
  credits. Anyone calling `links()` on 0.1.0 pays about fifty times the price of
  the call and gets an error instead of the links. The request now says that no
  body is wanted, which is the thing principle 7 is about, and one call is one
  call.
- `transform()` could not read its own answer. The endpoint sends one object
  whose `content` is a list of converted documents, one string per document sent,
  and reading that list as a page body asked for bytes, so every call came back
  as `invalid type: string, expected u8`. Each document now arrives as its own
  result. The endpoint was unusable on 0.1.0.
- A screenshot comes back as a picture. Asked for nothing in particular the
  endpoint sends the image as base64 text, so `Body::Screenshot` was never built
  and a caller writing the body to a file got base64 in something named `.png`.
  The request now asks for bytes and the service sends a PNG. Nothing decodes
  base64 and no dependency was added, because the fix is in the request.
- A search reports what it cost. An answer that is not a page recorded
  `Credits::ZERO` whatever the body said, so a search spent nothing as far as the
  report and the credit budget were concerned. The cost block is now read from
  the body and reported. One thing this does not fix: the live service sends no
  cost block with a result list, and the 10 credits a query costs appear in
  neither search path, so a search still reports less than it spends.

- `spider-agent-cli`, a third crate, producing the `spider-agent` binary. It is
  separate from the library so that clap and its dependency tree do not reach a
  program that only wanted the client. Results go to stdout and diagnostics to
  stderr, `--ndjson` streams a line per result, and the exit code says which of
  auth, budget, a refusing site, transport and output stopped a run.
- The release profile is tuned for the binary: `opt-level = "z"`, fat LTO, one
  codegen unit, `panic = "abort"` and symbols stripped. The stripped binary goes
  from 6,389,704 bytes to 2,378,976, and the build from 43 s to 157 s. Startup
  did not move. `[profile.bench]` keeps the library benches on the settings
  they were recorded under.
