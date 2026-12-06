'use strict';
// Exports: every file is saved where the user chooses (when the system offers a "Save as"
// dialog; otherwise it goes to the downloads folder), and the score can be saved as a PDF
// with its title and details at the top.

const FILE_KINDS = {
  gp: { label: 'Guitar Pro', mime: 'application/octet-stream', ext: '.gp' },
  midi: { label: 'MIDI', mime: 'audio/midi', ext: '.mid' },
  txt: { label: 'Text', mime: 'text/plain', ext: '.txt' },
  pdf: { label: 'PDF', mime: 'application/pdf', ext: '.pdf' },
  guitab: { label: 'Guitab', mime: 'application/octet-stream', ext: '.guitab' },
};
const fileName = (title, ext) => (title || t('export.filename')).replace(/[\\/:*?"<>|]/g, '_').trim().slice(0, 120) + ext;

// Asks where to save first (the dialog must follow the click closely), then makes the file.
// Returns false when the user cancels.
async function saveAs(title, kind, make) {
  const { label, mime, ext } = FILE_KINDS[kind], name = fileName(title, ext);
  let handle = null;
  if (window.showSaveFilePicker) {
    try { handle = await window.showSaveFilePicker({ suggestedName: name, types: [{ description: label, accept: { [mime]: [ext] } }] }); }
    catch (e) { if (e && e.name === 'AbortError') return false; }      // any other refusal: plain download
  }
  const blob = await make();
  if (handle) {
    const out = await handle.createWritable();
    await out.write(blob); await out.close();
    return true;
  }
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob); a.download = name;
  document.body.append(a); a.click(); a.remove();
  setTimeout(() => URL.revokeObjectURL(a.href), 4000);
  return true;
}
async function fetchBlob(path) {
  const response = await fetch(path);
  if (!response.ok) throw failure(apiMessage((await response.json().catch(() => ({}))).detail), response.status);
  return response.blob();
}
async function exportWith(button, title, kind, make, failed) {
  if (button.disabled) return;
  button.disabled = true;
  try { await saveAs(title, kind, make); }
  catch (e) { showError((e && e.msg) || M(failed || 'msg.export')); }
  button.disabled = false;
}

// ------------------------------------------------------------------ PDF
// The score is drawn again for paper (black ink, page width) on canvases, laid out on A4
// pages under a header, and each page is stored in the PDF as an image.
const PDF = { width: 2480, height: 3508, margin: 190, top: 170, bottom: 190 };      // A4 at 300 dpi

function renderForPaper() {
  return new Promise((resolve, reject) => {
    const host = document.createElement('div');
    host.style.cssText = `position:fixed; left:-20000px; top:0; width:${PDF.width - 2 * PDF.margin}px; background:#fff;`;
    document.body.append(host);
    const off = name => [alphaTab.NotationElement[name], false];
    let paper;
    const done = setTimeout(() => { reject(new Error('timeout')); }, 60000);
    try {
      paper = new alphaTab.AlphaTabApi(host, {
        core: { engine: 'html5', fontDirectory: '/vendor/alphatab/font/', enableLazyLoading: false },
        display: { scale: 2, resources: {
          barNumberFont: '11px "Segoe UI", Arial, sans-serif', tablatureFont: '13px "Segoe UI", Arial, sans-serif', ...scoreColors('light') } },
        notation: { elements: new Map(['GuitarTuning', 'TrackNames', 'EffectLetRing', 'ScoreTitle', 'ScoreSubTitle', 'ScoreArtist', 'ScoreAlbum',
          'ScoreWords', 'ScoreMusic', 'ScoreWordsAndMusic', 'ScoreCopyright'].filter(n => n in alphaTab.NotationElement).map(off)) },
        player: { enablePlayer: false, enableCursor: false, enableUserInteraction: false },
      });
    } catch (e) { clearTimeout(done); host.remove(); return reject(e); }
    const finish = () => {
      clearTimeout(done);
      const origin = host.getBoundingClientRect();
      const pieces = [...host.querySelectorAll('canvas')].map(canvas => {
        const r = canvas.getBoundingClientRect();
        return { canvas, x: r.left - origin.left, y: r.top - origin.top, w: r.width, h: r.height };
      }).filter(p => p.w > 0 && p.h > 0).sort((a, b) => a.y - b.y || a.x - b.x);
      resolve({ pieces, dispose: () => { try { paper.destroy(); } catch (e) {} host.remove(); } });
    };
    paper.postRenderFinished.on(() => setTimeout(finish, 50));
    paper.error.on(e => { clearTimeout(done); host.remove(); reject(e); });
    paper.renderScore(api.score, [0]);
  });
}
function wrapText(ctx, text, width) {
  const lines = []; let line = '';
  for (const word of text.split(/(?<=\s)/)) {
    if (line && ctx.measureText(line + word).width > width) { lines.push(line.trimEnd()); line = word; } else line += word;
  }
  if (line.trim()) lines.push(line.trimEnd());
  return lines;
}
async function scorePdf(title, details) {
  const { pieces, dispose } = await renderForPaper();
  try {
    // rows of the score: pieces drawn side by side share a top
    const rows = [];
    for (const piece of pieces) {
      const row = rows[rows.length - 1];
      if (row && Math.abs(row.y - piece.y) < 2) { row.pieces.push(piece); row.h = Math.max(row.h, piece.h); }
      else rows.push({ y: piece.y, h: piece.h, pieces: [piece] });
    }
    const font = '"Segoe UI", "Hiragino Sans", "Noto Sans", Arial, sans-serif', inner = PDF.width - 2 * PDF.margin;
    const pages = [];
    let ctx = null, y = 0;
    const newPage = () => {
      const canvas = document.createElement('canvas'); canvas.width = PDF.width; canvas.height = PDF.height;
      ctx = canvas.getContext('2d'); ctx.fillStyle = '#fff'; ctx.fillRect(0, 0, PDF.width, PDF.height);
      pages.push(canvas); y = PDF.top;
    };
    newPage();
    ctx.fillStyle = '#000'; ctx.textBaseline = 'top'; ctx.textAlign = 'center';
    ctx.font = `600 64px ${font}`;
    for (const line of wrapText(ctx, title, inner)) { ctx.fillText(line, PDF.width / 2, y); y += 84; }
    ctx.font = `34px ${font}`; ctx.fillStyle = '#333'; y += 10;
    for (const line of wrapText(ctx, details, inner)) { ctx.fillText(line, PDF.width / 2, y); y += 50; }
    y += 40;
    for (const row of rows) {
      if (y + row.h > PDF.height - PDF.bottom && y > PDF.top) newPage();
      for (const piece of row.pieces) ctx.drawImage(piece.canvas, PDF.margin + piece.x, y, piece.w, piece.h);
      y += row.h;
    }
    const images = [];
    for (const [index, canvas] of pages.entries()) {
      const page = canvas.getContext('2d');
      page.fillStyle = '#555'; page.textAlign = 'center'; page.textBaseline = 'alphabetic'; page.font = `30px ${font}`;
      page.fillText(`${index + 1} / ${pages.length}`, PDF.width / 2, PDF.height - 90);
      const blob = await new Promise(resolve => canvas.toBlob(resolve, 'image/jpeg', 0.9));
      images.push(new Uint8Array(await blob.arrayBuffer()));
    }
    return pdfOfImages(images, title);
  } finally { dispose(); }
}
// A minimal PDF: one A4 page per JPEG image.
function pdfOfImages(images, title) {
  const encoder = new TextEncoder(), parts = [], offsets = [];
  let length = 0;
  const push = data => { const bytes = typeof data === 'string' ? encoder.encode(data) : data; parts.push(bytes); length += bytes.length; };
  const object = (number, write) => { offsets[number] = length; push(`${number} 0 obj\n`); write(); push('\nendobj\n'); };
  const hex = [...title].flatMap(ch => { const out = []; for (let i = 0; i < ch.length; i++) out.push(ch.charCodeAt(i).toString(16).padStart(4, '0')); return out; }).join('');
  const W = 595.28, H = 841.89, count = images.length;
  push('%PDF-1.4\n%Guitab\n');
  object(1, () => push('<< /Type /Catalog /Pages 2 0 R >>'));
  object(2, () => push(`<< /Type /Pages /Count ${count} /Kids [${images.map((_, i) => `${4 + 3 * i} 0 R`).join(' ')}] >>`));
  object(3, () => push(`<< /Title <FEFF${hex}> /Producer (Guitab) >>`));
  images.forEach((jpeg, i) => {
    const page = 4 + 3 * i, content = `q ${W} 0 0 ${H} 0 0 cm /Im0 Do Q`;
    object(page, () => push(`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${W} ${H}] /Resources << /XObject << /Im0 ${page + 2} 0 R >> >> /Contents ${page + 1} 0 R >>`));
    object(page + 1, () => push(`<< /Length ${content.length} >>\nstream\n${content}\nendstream`));
    object(page + 2, () => { push(`<< /Type /XObject /Subtype /Image /Width ${PDF.width} /Height ${PDF.height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${jpeg.length} >>\nstream\n`); push(jpeg); push('\nendstream'); });
  });
  const xref = length, total = 4 + 3 * count;
  push(`xref\n0 ${total}\n0000000000 65535 f \n`);
  for (let n = 1; n < total; n++) push(String(offsets[n]).padStart(10, '0') + ' 00000 n \n');
  push(`trailer\n<< /Size ${total} /Root 1 0 R /Info 3 0 R >>\nstartxref\n${xref}\n%%EOF\n`);
  return new Blob(parts, { type: 'application/pdf' });
}

// ------------------------------------------------------------------ the export menu
$('dlGp').addEventListener('click', e => exportWith(e.currentTarget, state.title, 'gp', async () => {
  api.score.title = state.title || api.score.title || '';
  return new Blob([new alphaTab.exporter.Gp7Exporter().export(api.score, api.settings)], { type: 'application/octet-stream' });
}, 'msg.gpExport'));
$('dlMidi').addEventListener('click', e => exportWith(e.currentTarget, state.title, 'midi', () => fetchBlob(`/api/jobs/${state.jobId}/file/midi`)));
$('dlTxt').addEventListener('click', e => exportWith(e.currentTarget, state.title, 'txt', () => fetchBlob(`/api/jobs/${state.jobId}/file/txt`)));
$('dlPdf').addEventListener('click', e => {
  if (!api || !api.score) return;
  const details = [...$('chips').children].map(chip => chip.textContent.trim()).filter(Boolean).join('   ·   ');
  exportWith(e.currentTarget, state.title, 'pdf', () => scorePdf(state.title || t('export.filename'), details), 'msg.pdfExport');
});
