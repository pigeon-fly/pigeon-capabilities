// A throwaway trial of the media container on Cloudflare (README.md). It makes its own video,
// touches no space, and is deleted afterwards.
import { DurableObject, WorkerEntrypoint } from "cloudflare:workers";

const HOST = "media.internal";
const MIB = 1024 * 1024;
const PART = 64 * MIB;
const X264 = [
  "-c:v", "libx264", "-preset", "medium", "-crf", "23", "-pix_fmt", "yuv420p", "-g", "60",
  "-keyint_min", "60", "-sc_threshold", "0", "-threads", "4", "-flags:v", "+bitexact",
];
const FF = ["ffmpeg", "-nostdin", "-hide_banner", "-v", "error", "-y"];
const hex = (b) => [...new Uint8Array(b)].map((x) => x.toString(16).padStart(2, "0")).join("");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const text = (b) => new TextDecoder().decode(b).trim().slice(-600);

/** What the container's requests to `media.internal` reach: its only way out. */
export class Media extends WorkerEntrypoint {
  async fetch(request) {
    const path = new URL(request.url).pathname;
    const trial = this.env.TRIAL.get(this.env.TRIAL.idFromName("trial"));
    if (request.method === "PUT" && path.startsWith("/out/")) {
      const done = await this.put(path.slice(1), request.body);
      await trial.note({ put: path, chunked: !request.headers.has("content-length"), ...done });
      return new Response(null, { status: 201 });
    }
    if (request.method !== "GET" || path !== "/source.mp4") {
      return new Response(null, { status: 404 });
    }
    const asked = request.headers.get("range");
    const object = await this.env.FILES.get("source.mp4", asked ? { range: request.headers } : {});
    if (!object) return new Response(null, { status: 404 });
    const from = object.range?.offset ?? 0;
    const length = object.range?.length ?? object.size - from;
    await trial.note({ get: asked, from, length });
    const headers = { "accept-ranges": "bytes", "content-type": "video/mp4" };
    if (asked) headers["content-range"] = `bytes ${from}-${from + length - 1}/${object.size}`;
    const { readable, writable } = new FixedLengthStream(length);
    // ffmpeg hangs up when it seeks: that ends the copy, and is no error.
    this.ctx.waitUntil(object.body.pipeTo(writable).catch(() => {}));
    return new Response(readable, { status: asked ? 206 : 200, headers });
  }

  /** Stores a body of unknown length, hashed on the way: an R2 put needs a length. */
  async put(key, body) {
    const digest = new crypto.DigestStream("SHA-256");
    const hash = digest.getWriter();
    const upload = await this.env.FILES.createMultipartUpload(key);
    const parts = [];
    let size = 0;
    let buffer = new Uint8Array(8 * MIB);
    let held = 0;
    try {
      for await (const chunk of body) {
        await hash.write(chunk);
        size += chunk.byteLength;
        let rest = chunk;
        while (rest.byteLength) {
          const n = Math.min(rest.byteLength, buffer.byteLength - held);
          buffer.set(rest.subarray(0, n), held);
          held += n;
          rest = rest.subarray(n);
          if (held === buffer.byteLength) {
            parts.push(await upload.uploadPart(parts.length + 1, buffer));
            buffer = new Uint8Array(8 * MIB);
            held = 0;
          }
        }
      }
      if (held) parts.push(await upload.uploadPart(parts.length + 1, buffer.subarray(0, held)));
      await hash.close();
      await upload.complete(parts);
    } catch (e) {
      await upload.abort().catch(() => {});
      throw e;
    }
    return { size, sha256: hex(await digest.digest) };
  }
}

/** Runs the steps, one an alarm, so each has an invocation of its own. */
export class Trial extends DurableObject {
  notes = [];

  note(n) {
    this.notes.push(n);
  }

  async run(gb) {
    if (await this.ctx.storage.get("next") !== undefined) return "already started";
    await this.ctx.storage.put({ next: 0, gb, results: [] });
    await this.ctx.storage.setAlarm(Date.now());
    return "started";
  }

  async results() {
    const s = await this.ctx.storage.get(["next", "gb", "results"]);
    const next = s.get("next");
    return {
      done: next === undefined ? false : next >= STEPS.length,
      step: STEPS[next] ?? null,
      gb: s.get("gb"),
      results: s.get("results") ?? [],
    };
  }

  async clean() {
    await this.ctx.storage.deleteAlarm();
    if (this.ctx.container.running) await this.ctx.container.destroy();
    let n = 0;
    for (;;) {
      const page = await this.env.FILES.list();
      if (!page.objects.length) break;
      await this.env.FILES.delete(page.objects.map((o) => o.key));
      n += page.objects.length;
    }
    await this.ctx.storage.deleteAll();
    return n;
  }

  async alarm() {
    const next = await this.ctx.storage.get("next");
    const step = STEPS[next];
    if (!step) return;
    this.notes = [];
    const began = Date.now();
    let result;
    try {
      result = await this[step]();
    } catch (e) {
      result = { failed: String(e) };
    }
    const results = (await this.ctx.storage.get("results")) ?? [];
    results.push({ step, ms: Date.now() - began, ...result, requests: this.notes.slice(0, 20) });
    await this.ctx.storage.put({ results, next: next + 1 });
    if (STEPS[next + 1]) await this.ctx.storage.setAlarm(Date.now());
    else if (this.ctx.container.running) await this.ctx.container.destroy();
  }

  async up() {
    const c = this.ctx.container;
    if (c.running) return false;
    await c.interceptOutboundHttp(HOST, this.ctx.exports.Media);
    c.start({ image: c.images.tools, instance: "standard-4", enableInternet: false });
    this.ended = c.monitor().then(() => "exit 0", (e) => `${e} (exit ${e?.exitCode})`);
    await c.setInactivityTimeout(10 * 60 * 1000);
    return true;
  }

  async exec(cmd, stdout = "pipe") {
    await this.up();
    return this.ctx.container.exec(cmd, { stdout, stderr: "pipe", signal: AbortSignal.timeout(12 * 60 * 1000) });
  }

  async sh(cmd) {
    const out = await (await this.exec(cmd)).output();
    if (out.exitCode !== 0) throw new Error(`exit ${out.exitCode}: ${text(out.stderr)}`);
    return text(out.stdout);
  }

  pieceArgs(at, name) {
    return [
      ...FF, "-ss", `${at}`, "-t", "30", "-i", `http://${HOST}/source.mp4`, "-map", "0:v:0", "-vf",
      "scale=w=1920:h=1920:force_original_aspect_ratio=decrease:force_divisible_by=2,fps=30",
      ...X264, "-fflags", "+bitexact", "-output_ts_offset", `${at}`, "-f", "mpegts", "-method", "PUT",
      `http://${HOST}/out/${name}`,
    ];
  }

  /** ffmpeg may end before its put is stored: its exit alone does not say the output is kept. */
  async stored(name) {
    for (let i = 0; i < 300; i++) {
      const put = this.notes.find((n) => n.put === `/out/${name}`);
      if (put) return put;
      await sleep(200);
    }
    throw new Error(`${name} was not stored within 60 s of the tool's end`);
  }

  async piece(at, name) {
    const began = Date.now();
    await this.sh(this.pieceArgs(at, name));
    const ended = Date.now();
    const { size, sha256 } = await this.stored(name);
    return { at, ms: Date.now() - began, stored_after_ms: Date.now() - ended, size, sha256 };
  }

  // The steps.

  async start() {
    const began = Date.now();
    await this.up();
    await this.sh(["true"]);
    const ready = Date.now() - began;
    const versions = await this.sh(["grep", "-E", "^(ffmpeg|libx264-164|libvips-tools) ", "/etc/pigeon-media-versions"]);
    return { ready_ms: ready, versions, cpus: await this.sh(["nproc"]), user: await this.sh(["id", "-un"]) };
  }

  async no_internet() {
    const out = await (await this.exec(["timeout", "10", "ffprobe", "-v", "error", "http://1.1.1.1/"])).output();
    return { reached: out.exitCode === 0, said: text(out.stderr) };
  }

  async make_source() {
    const gb = await this.ctx.storage.get("gb");
    await this.sh([
      ...FF, "-f", "lavfi", "-i", "testsrc2=s=3840x2160:r=60:d=8,noise=alls=12:allf=t+u:all_seed=7",
      "-f", "lavfi", "-i", "sine=440:r=48000:d=8", "-c:v", "libx264", "-preset", "ultrafast", "-b:v", "40M",
      "-c:a", "aac", "/tmp/clip.mp4",
    ]);
    const clip = Number(await this.sh(["stat", "-c", "%s", "/tmp/clip.mp4"]));
    const loops = Math.max(0, Math.ceil((gb * 1e9) / clip) - 1);
    // Its index is at the end, as a camera leaves it.
    await this.sh([...FF, "-stream_loop", `${loops}`, "-i", "/tmp/clip.mp4", "-c", "copy", "/tmp/source.mp4"]);
    const size = Number(await this.sh(["stat", "-c", "%s", "/tmp/source.mp4"]));
    const began = Date.now();
    const upload = await this.env.FILES.createMultipartUpload("source.mp4");
    const parts = [];
    for (let at = 0; at < size; at += PART) {
      const length = Math.min(PART, size - at);
      const p = await this.exec([
        "dd", "if=/tmp/source.mp4", "bs=1M", `skip=${at / MIB}`, `count=${PART / MIB}`, "status=none",
      ]);
      const fixed = new FixedLengthStream(length);
      const [part] = await Promise.all([
        upload.uploadPart(parts.length + 1, fixed.readable),
        p.stdout.pipeTo(fixed.writable),
      ]);
      parts.push(part);
    }
    await upload.complete(parts);
    const ms = Date.now() - began;
    await this.sh(["rm", "/tmp/source.mp4", "/tmp/clip.mp4"]);
    return { size, stdout_to_r2_mb_s: Math.round(size / 1e3 / ms) };
  }

  async probe() {
    const out = await this.sh(["ffprobe", "-v", "error", "-show_entries", "format=duration,size", "-of", "csv=p=0", `http://${HOST}/source.mp4`]);
    const duration = Number(out.split(",")[0]);
    await this.ctx.storage.put("duration", duration);
    return { duration };
  }

  async pieces() {
    const d = Math.floor(await this.ctx.storage.get("duration"));
    const at = [0, Math.floor(d / 2), Math.max(0, d - 40)];
    const pieces = [];
    for (const [i, a] of at.entries()) pieces.push(await this.piece(a, `p${i}.ts`));
    return { pieces };
  }

  async same_again() {
    const first = await this.middle();
    const again = await this.piece(first.at, "again.ts");
    return { ...again, same: again.sha256 === first.sha256 };
  }

  /** Reads and puts with no encoding: the outbound handler's own speed, near its 100 MiB limit. */
  async copy_speed() {
    const began = Date.now();
    await this.sh([
      ...FF, "-t", "16", "-i", `http://${HOST}/source.mp4`, "-map", "0:v:0", "-c", "copy", "-f", "mpegts",
      "-method", "PUT", `http://${HOST}/out/copy.ts`,
    ]);
    const { size } = await this.stored("copy.ts");
    return { size, mb_s: Math.round(size / 1e3 / (Date.now() - began)) };
  }

  async images_and_audio() {
    await this.sh([...FF, "-f", "lavfi", "-i", "testsrc2=s=4032x3024", "-frames:v", "1", "/tmp/p.png"]);
    const twice = async (cmd, file) => {
      const sums = [];
      for (let i = 0; i < 2; i++) {
        await this.sh(cmd);
        sums.push((await this.sh(["sha256sum", file])).slice(0, 64));
      }
      return { sha256: sums[0], same: sums[0] === sums[1] };
    };
    return {
      webp: await twice(["vipsthumbnail", "/tmp/p.png", "-s", "2560x2560>", "-o", "/tmp/p.webp[Q=82,strip]"], "/tmp/p.webp"),
      opus: await twice([...FF, "-t", "60", "-i", `http://${HOST}/source.mp4`, "-vn", "-c:a", "libopus", "-b:a", "64k", "-flags:a", "+bitexact", "-fflags", "+bitexact", "/tmp/a.opus"], "/tmp/a.opus"),
    };
  }

  /** Only the tool dies, while it puts. Is the part that was sent kept as if it were whole? */
  async tool_killed() {
    const p = await this.exec([
      ...FF, "-re", "-i", `http://${HOST}/source.mp4`, "-map", "0:v:0", "-c", "copy", "-f", "mpegts",
      "-method", "PUT", `http://${HOST}/out/cut.ts`,
    ]);
    await sleep(5000);
    p.kill(9);
    const { exitCode } = await p.output();
    await sleep(5000);
    const kept = await this.env.FILES.head("out/cut.ts");
    return { exit: exitCode, part_kept_as_whole: kept !== null, size: kept?.size ?? null };
  }

  /** The container dies under a piece, as when its host stops. What does the object see? */
  async killed() {
    const first = await this.middle();
    if (this.ctx.container.running) await this.ctx.container.destroy();
    await this.up();
    const p = await this.exec(this.pieceArgs(first.at, "killed.ts"));
    const tool = p.output().then((o) => `exit ${o.exitCode}`, (e) => String(e));
    await sleep(5000);
    const began = Date.now();
    this.ctx.container.signal(9);
    const late = sleep(60000).then(() => "nothing in 60 s");
    const seen = {
      container: await Promise.race([this.ended, late]),
      tool: await Promise.race([tool, late]),
      noticed_ms: Date.now() - began,
      running: this.ctx.container.running,
      left_behind: (await this.env.FILES.head("out/killed.ts")) !== null,
    };
    const again = await this.piece(first.at, "killed.ts");
    return { ...seen, again, same: again.sha256 === first.sha256 };
  }

  /** The object itself restarts while its container works, as on a deploy. */
  async object_restarts() {
    if (!(await this.ctx.storage.get("aborted"))) {
      await this.up();
      await this.exec(["sh", "-c", "sleep 20; touch /tmp/finished"], "ignore");
      await this.ctx.storage.put("aborted", Date.now());
      await this.ctx.storage.setAlarm(Date.now() + 1000);
      await this.ctx.storage.sync();
      this.ctx.abort("trial: the object restarts");
      await sleep(60000);
    }
    const running = this.ctx.container.running;
    if (!running) return { still_running: false };
    await sleep(25000);
    const out = await (await this.exec(["test", "-e", "/tmp/finished"])).output();
    const still_reads = await this.probe().then((p) => p.duration > 0, (e) => String(e));
    return { still_running: true, work_went_on: out.exitCode === 0, still_reads };
  }

  async middle() {
    const results = await this.ctx.storage.get("results");
    const p = results.find((r) => r.step === "pieces")?.pieces?.[1];
    if (!p) throw new Error("the pieces step gave nothing to compare with");
    return p;
  }
}

const STEPS = [
  "start", "no_internet", "make_source", "probe", "pieces", "same_again", "copy_speed",
  "images_and_audio", "tool_killed", "killed", "object_restarts",
];

export default {
  async fetch(request, env) {
    const key = request.headers.get("x-trial-key") ?? "";
    if (!env.TRIAL_KEY || key !== env.TRIAL_KEY) return new Response(null, { status: 404 });
    const trial = env.TRIAL.get(env.TRIAL.idFromName("trial"));
    const url = new URL(request.url);
    const at = `${request.method} ${url.pathname}`;
    if (at === "POST /run") {
      const gb = Math.min(8, Math.max(0.05, Number(url.searchParams.get("gb")) || 6));
      return Response.json({ run: await trial.run(gb) });
    }
    if (at === "GET /results") return Response.json(await trial.results());
    if (at === "POST /clean") return Response.json({ deleted: await trial.clean() });
    return new Response(null, { status: 404 });
  },
};
