// web.blocks hero: types the headline's last words, one after another; the last one stays.
// The page reads the whole sentence without it (the heading's aria-label and its last word).
(() => {
  for (const el of document.querySelectorAll(".hero .typed[data-typed]")) {
    let words;
    try { words = JSON.parse(el.dataset.typed); } catch { continue; }
    if (!Array.isArray(words) || words.length < 2) continue;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) continue;
    let w = 0, i = 0, del = false;
    const tick = () => {
      const word = String(words[w]);
      if (!del) {
        el.textContent = word.slice(0, ++i);
        if (i === word.length) {
          if (w === words.length - 1) return;
          del = true; return setTimeout(tick, 1200);
        }
      } else {
        el.textContent = word.slice(0, --i);
        if (i === 0) { del = false; w++; }
      }
      setTimeout(tick, del ? 40 : 90);
    };
    el.textContent = ""; tick();
  }
})();
