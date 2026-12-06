// The console's one runtime script (site@1, variant "console"). Capabilities ship no script.
// It fetches the reads the host allows and places what the host draws, and runs the passkey
// ceremony for the console's three writes: a secret, an answer to a card, a revoke. It talks
// only to its own origin (connect-src 'self'): the space's Worker holds the tokens.
(() => {
  'use strict';
  const rootEl = document.querySelector('[data-pigeon-api]');
  if (!rootEl) return;
  const api = rootEl.getAttribute('data-pigeon-api');
  const ceremonyPage = rootEl.hasAttribute('data-pigeon-ceremony');
  let space = new URLSearchParams(location.search).get('space') || '';

  const b64u = (buf) => btoa(String.fromCharCode(...new Uint8Array(buf)))
    .replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
  const unb64u = (s) => Uint8Array.from(
    atob(s.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((s.length + 3) % 4)),
    (c) => c.charCodeAt(0));

  async function call(path, body) {
    const init = { credentials: 'same-origin', headers: { Accept: 'application/json' } };
    if (body !== undefined) {
      init.method = 'POST';
      init.headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(body);
    }
    const res = await fetch(api + path, init);
    const answer = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(answer.error || res.statusText || 'refused');
    return answer;
  }

  function place(slot, html) {
    document.querySelectorAll('[data-pigeon-slot="' + slot + '"]').forEach((el) => {
      el.innerHTML = html;
    });
  }

  function say(el, text, bad) {
    let line = el.querySelector('.pigeon-status');
    if (!line) {
      line = document.createElement('p');
      line.className = 'pigeon-status';
      line.setAttribute('role', 'status');
      el.appendChild(line);
    }
    line.textContent = text;
    line.classList.toggle('state-bad', !!bad);
  }

  // Which panels and blocks this space shows, as the host answered.
  function show(panels) {
    document.querySelectorAll('[data-pigeon-panel]').forEach((el) => {
      const p = panels.find((x) => x.capability === el.dataset.capability &&
        String(x.panel) === el.dataset.pigeonPanel);
      el.hidden = !p;
      el.querySelectorAll('[data-pigeon-read]').forEach((b) => {
        b.hidden = !p || !p.blocks.includes(Number(b.dataset.block));
      });
      el.querySelectorAll('[data-pigeon-form="secret"]').forEach((f) => {
        f.hidden = !p || !(p.secrets || []).includes(f.dataset.slot);
        f.dataset.space = space;
      });
    });
    document.querySelectorAll('[data-pigeon-area]').forEach((a) => {
      const any = a.querySelector('[data-pigeon-panel]:not([hidden])');
      a.hidden = !any && a.dataset.pigeonArea !== 'approvals';
      const link = document.querySelector('a[href="#area-' + a.dataset.pigeonArea + '"]');
      if (link) link.parentElement.hidden = a.hidden;
    });
  }

  function reads() {
    document.querySelectorAll('[data-pigeon-read]:not([hidden])').forEach((el) => {
      el.classList.add('loading');
      call('read', {
        space,
        capability: el.closest('[data-pigeon-panel]').dataset.capability,
        panel: Number(el.closest('[data-pigeon-panel]').dataset.pigeonPanel),
        block: Number(el.dataset.block),
      }).then((r) => { el.innerHTML = r.html; })
        .catch((e) => { say(el, e.message, true); })
        .finally(() => { el.classList.remove('loading'); });
    });
  }

  async function load() {
    const s = await call('spaces' + (space ? '?space=' + encodeURIComponent(space) : ''));
    space = s.space;
    place('spaces', s.html);
    show(s.panels || []);
    reads();
    const a = await call('approvals');
    place('approvals', a.html);
  }

  async function sha256(text) {
    return b64u(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(text.trim())));
  }

  async function passkey(options) {
    const cred = await navigator.credentials.get({
      publicKey: {
        challenge: unb64u(options.challenge),
        rpId: options.rpId,
        allowCredentials: (options.allowCredentials || [])
          .map((c) => ({ type: 'public-key', id: unb64u(c.id) })),
        userVerification: 'required',
        timeout: options.timeout,
      },
    });
    const r = cred.response;
    return {
      id: cred.id,
      clientDataJSON: b64u(r.clientDataJSON),
      authenticatorData: b64u(r.authenticatorData),
      signature: b64u(r.signature),
    };
  }

  // begin: the host binds the challenge to exactly what is sent; finish: the same, answered.
  async function ceremony(write, begin, finish) {
    const b = await call('write/' + write + '/begin', begin);
    const assertion = await passkey(b.options);
    return call('write/' + write + '/finish',
      Object.assign({}, finish, { challenge_id: b.challenge_id, assertion }));
  }

  document.addEventListener('submit', async (e) => {
    const f = e.target.closest('[data-pigeon-form]');
    if (!f) return;
    e.preventDefault();
    const at = f.dataset.space || space;
    const button = e.submitter;
    f.querySelectorAll('button').forEach((x) => { x.disabled = true; });
    try {
      let done;
      switch (f.dataset.pigeonForm) {
        case 'secret': {
          const value = f.elements.value.value;
          const t = { space: at, capability: f.dataset.capability, slot: f.dataset.slot };
          done = await ceremony('secret', Object.assign({ hash: await sha256(value) }, t),
            Object.assign({ value }, t));
          f.reset();
          break;
        }
        case 'approval': {
          // The card answers in place: its state is signing while the passkey is asked.
          const t = { space: at, approval: f.dataset.approval, digest: f.dataset.digest,
            answer: (button && button.value) || 'approve' };
          const was = f.dataset.state;
          f.dataset.state = 'signing';
          try {
            done = await ceremony('answer', t, t);
          } catch (err) {
            f.dataset.state = was;
            throw err;
          }
          f.dataset.state = t.answer === 'approve' ? 'approved' : 'refused';
          break;
        }
        case 'revoke': {
          const t = { space: at, grant: f.dataset.grant };
          done = await ceremony('revoke', t, t);
          break;
        }
        case 'confirm': {
          // The ceremony page: the CLI began the write; the passkey answers it here.
          const assertion = await passkey(JSON.parse(f.dataset.options));
          done = await call('finish', { challenge_id: f.dataset.challenge, assertion });
          break;
        }
        default:
          return;
      }
      say(f, (done && done.message) || 'Done.');
      if (done && done.back) location.assign(done.back);
      else if (!ceremonyPage) load().catch(() => {});
    } catch (err) {
      say(f, err.message || String(err), true);
    } finally {
      f.querySelectorAll('button').forEach((x) => { x.disabled = false; });
    }
  });

  if (ceremonyPage) {
    call('page' + location.search)
      .then((p) => place('ceremony', p.html))
      .catch((e) => place('ceremony', '<p class="state-bad">' + e.message.replace(/[<&]/g, '') + '</p>'));
  } else {
    load().catch((e) => say(rootEl, e.message, true));
  }
})();
