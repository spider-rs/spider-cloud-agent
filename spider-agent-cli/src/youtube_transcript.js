// Runs in the remote browser, on a small page of YouTube's own that has the
// video's id in its address. It asks for what the site shows a visitor under
// "Show transcript", and leaves the lines at the end of that page.
(async () => {
  const said = { lines: [] };
  try {
    said.id = new URLSearchParams(location.search).get('v');
    const field = (tag, text) => tag + String.fromCharCode(text.length) + text;
    const answer = await fetch('/youtubei/v1/get_panel?prettyPrint=false', {
      method: 'POST',
      credentials: 'omit',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        context: { client: { clientName: 'WEB', clientVersion: '2.20261222.00.00', hl: 'en' } },
        panelId: 'PAmodern_transcript_view',
        params: btoa(field('\xaa\x09', field('\n', said.id) + '\x18\x01')),
      }),
    });
    said.status = answer.status;
    const walk = (part) => {
      if (!part || typeof part !== 'object') return;
      const line = part.transcriptSegmentViewModel;
      if (line) said.lines.push([line.timestamp, line.simpleText]);
      else Object.values(part).forEach(walk);
    };
    walk(await answer.json());
  } catch (error) {
    said.error = String(error);
  }
  const shown = document.createElement('pre');
  shown.id = 'transcript';
  shown.textContent = JSON.stringify(said);
  document.body.append(shown);
})();
