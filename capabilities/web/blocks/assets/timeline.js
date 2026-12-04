// web.blocks timeline: the key's switches show and hide a track's items. Without it, every
// track that is not off is shown and the key is a legend.
(() => {
  for (const tl of document.querySelectorAll(".tl")) {
    for (const b of tl.querySelectorAll(".tl-switch[data-tracks]")) {
      b.addEventListener("click", () => {
        const on = b.getAttribute("aria-pressed") !== "true";
        b.setAttribute("aria-pressed", String(on));
        for (const li of tl.querySelectorAll(".tl-item")) {
          if (li.dataset.track === b.dataset.tracks) li.hidden = !on;
        }
      });
    }
  }
})();
