#!/usr/bin/env python3
"""Build the inline GIF, seekable MP4 and still from the recorded CLI scenes."""
import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory
from xml.sax.saxutils import escape

OUT = Path(__file__).resolve().parents[1] / "out"
WIDTH, HEIGHT, FPS = 1536, 536, 24
MARGIN, HEADER = 32, 96
BACKGROUND = "0x10151e"
SPEED, HOLD_SECONDS = 2, 2
SCENES = [
    ("first-run", "Install the CLI and scrape a page"),
    ("store-to-rows", "Extract book titles and prices"),
    ("setup", "Connect your coding agents"),
    ("mcp-in-claude", "Search and read a page with MCP"),
    ("claude-calls-agent", "Run the CLI from Claude Code"),
]


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", *args],
                   check=True)


def duration(path):
    return float(subprocess.check_output([
        "ffprobe", "-v", "error", "-show_entries", "format=duration",
        "-of", "csv=p=0", path,
    ]))


def header(path, title, index, count):
    """Keep the chapter visible while the recording plays, even without audio."""
    svg = f"""<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEADER}">
      <rect width="100%" height="100%" fill="#10151e"/>
      <path fill="#22c55e" d="M33 36 C29 30 36 25 41 30 Q50 42 59 30
        C64 25 71 30 67 36 L57 48 Q54 52 54 57 V62 A4 4 0 0 1 46 62
        V57 Q46 52 43 48 Z"/>
      <g font-family="Menlo, monospace" font-size="30">
        <text x="86" y="58" fill="#fff" font-weight="bold">Spider Agent</text>
        <text x="362" y="57" fill="#e0e6ef">{escape(title)}</text>
        <text x="{WIDTH - MARGIN}" y="56" text-anchor="end" font-size="26"
          fill="#a5b3c5"><tspan fill="#4ade80">{index:02}</tspan> / {count:02}</text>
      </g>
      <path stroke="#435064" stroke-width="2" d="M332 30 V65"/>
      <rect y="{HEADER - 4}" width="100%" height="4" fill="#2c3747"/>
    </svg>"""
    subprocess.run(["rsvg-convert", "-o", path], input=svg, text=True, check=True)


def assemble(scratch, scenes):
    # Read each 12 fps recording once. At double speed these give us 24 fps
    # without a second lossy encode of the original terminal text.
    inputs, filters, labels = [], [], []
    seconds = 0
    for i, (name, title) in enumerate(scenes):
        clip = OUT / f"{name}.gif"
        banner = scratch / f"{name}.png"
        header(banner, title, i + 1, len(scenes))
        inputs += ["-ignore_loop", "1", "-i", clip, "-i", banner]
        seconds += duration(clip) / SPEED + HOLD_SECONDS
        filters.append(
            f"[{2*i}:v]format=rgb24,setpts=(PTS-STARTPTS)/{SPEED},fps={FPS},"
            f"tpad=stop_mode=clone:stop_duration={HOLD_SECONDS},"
            f"scale=w='min({WIDTH - 2*MARGIN},iw)':h='min({HEIGHT - HEADER - 2*MARGIN},ih)'"
            ":force_original_aspect_ratio=decrease,"
            f"pad={WIDTH}:{HEIGHT}:(ow-iw)/2:{HEADER + MARGIN}:color={BACKGROUND},"
            f"setsar=1[body{i}];[body{i}][{2*i+1}:v]overlay=0:0:format=rgb[chapter{i}]")
        labels.append(f"[chapter{i}]")

    # Normalize the time base after concat. Progress keeps moving while the
    # last lines of each recording stay on screen long enough to read.
    filters += [
        "".join(labels) + f"concat=n={len(scenes)}:v=1:a=0,fps={FPS}[chapters]",
        f"color=c=0x22c55e:s={WIDTH}x4:r={FPS}[bar]",
        f"[chapters][bar]overlay=x='W*(t/{seconds}-1)':y={HEADER-4}:shortest=1:format=rgb[out]",
    ]
    # A lossless intermediate keeps compression noise out of the GIF palette.
    master = scratch / "edit.mov"
    ffmpeg(*inputs, "-filter_complex", ";".join(filters), "-map", "[out]",
           "-c:v", "qtrle", master)

    video = scratch / "walkthrough.mp4"
    ffmpeg("-i", master, "-c:v", "libx264", "-crf", "20", "-pix_fmt", "yuv420p",
           "-g", str(5 * FPS), "-movflags", "+faststart", video)

    # Use two passes so palette generation never buffers the whole movie.
    palette = scratch / "palette.png"
    ffmpeg("-i", master, "-vf", "fps=12,palettegen=max_colors=48:stats_mode=diff",
           "-frames:v", "1", palette)
    ffmpeg("-i", master, "-i", palette, "-filter_complex",
           "[0:v]fps=12[v];[v][1:v]paletteuse=dither=none:diff_mode=rectangle",
           "-loop", "0", scratch / "walkthrough.gif")
    poster_time = duration(OUT / f"{scenes[0][0]}.gif") / SPEED
    ffmpeg("-ss", str(poster_time), "-i", master, "-frames:v", "1",
           scratch / "walkthrough.png")
    # A still or a cut that stops at the first scene must not replace the demo.
    for path in (scratch / "walkthrough.gif", video):
        runtime = duration(path)
        if abs(runtime - seconds) > 0.25:
            raise SystemExit(f"{path.name} runs {runtime:.2f}s, expected {seconds:.2f}s")
    return runtime


def cut():
    scenes = [scene for scene in SCENES if (OUT / f"{scene[0]}.gif").is_file()]
    if not scenes:
        raise SystemExit("no standing scene to cut a walkthrough from")

    with TemporaryDirectory(dir=OUT) as directory:
        scratch = Path(directory)
        seconds = assemble(scratch, scenes)
        if (scratch / "walkthrough.gif").stat().st_size >= 2_000_000:
            raise SystemExit("walkthrough.gif exceeds 2 MB")
        for path in scratch.glob("walkthrough.*"):
            path.replace(OUT / path.name)

    print(json.dumps({"scenes": [name for name, _ in scenes],
                      "missing": [scene[0] for scene in SCENES if scene not in scenes],
                      "seconds": round(seconds, 2)}))


if __name__ == "__main__":
    cut()
