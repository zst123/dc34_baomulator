/* Baomulator browser throughput benchmark.
 *
 * The native harness (`boot_test N`) is the only thing perf work has ever been
 * measured against, but the browser is the product. This page runs the exact
 * same workload through the exact same ABI so the two numbers are comparable:
 * real firmware from a cold reset, `emu_run` in 1,000,000-instruction slices at
 * 10 ns of virtual time per instruction.
 *
 * Deliberately on the main thread, not in a Worker: that is where `main.js`
 * drives the emulator, so that is where the product's throughput lives.
 *
 * Query parameters (for scripted/headless runs):
 *   ?auto=1              start immediately on load
 *   &wasm=other.wasm     module to benchmark
 *   &warmup=N&insns=N&reps=N
 *   &post=/bench-result  POST the result JSON here when finished
 */

const SLICE = 1_000_000;   // instructions per emu_run call — matches boot_test
const NS_PER_INSN = 10;    // 100 MHz virtual core — matches boot_test

const $ = (id) => document.getElementById(id);
const qs = new URLSearchParams(location.search);

const ui = {
  headline: $("headline"), phase: $("phase"), results: $("results"),
  console: $("console"), spark: $("spark"), run: $("run"),
};

function say(msg) { ui.phase.textContent = msg; }

/* ---------- one emulator instance, booted from reset ---------- */

async function newEmulator(wasmUrl) {
  const resp = await fetch(wasmUrl, { cache: "no-store" });
  if (!resp.ok) throw new Error(`fetch ${wasmUrl}: ${resp.status}`);
  const buf = await resp.arrayBuffer();
  const t0 = performance.now();
  const { instance, module } = await WebAssembly.instantiate(buf, {});
  const instantiateMs = performance.now() - t0;

  const w = instance.exports;
  const E = w.emu_new();

  const manifest = await (await fetch("fw/manifest.json")).json();
  for (const image of manifest.images) {
    for (const chunk of image.chunks) {
      const bytes = new Uint8Array(await (await fetch("fw/" + chunk.file)).arrayBuffer());
      const ptr = w.emu_alloc(bytes.length);
      new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
      if (!w.emu_load(E, chunk.addr, ptr, bytes.length)) {
        throw new Error("chunk outside memory map: " + chunk.file);
      }
      w.emu_free(ptr, bytes.length);
    }
  }
  if (manifest.entry !== undefined) w.emu_set_pc(E, manifest.entry);

  return { w, E, module, wasmBytes: buf.byteLength, instantiateMs };
}

/* ---------- the measured loop ---------- */

/** Run `total` instructions in SLICE-sized chunks.
 *  Returns {ms, slices[]} where slices[i] is the ms spent in emu_run for slice i.
 *  Yields to the event loop between slices so the tab stays alive; the yield is
 *  outside the timed region. */
async function runInsns(emu, total, label, timed) {
  const { w, E } = emu;
  const slices = [];
  let done = 0, busy = 0;
  let lastPaint = performance.now();
  while (done < total) {
    const n = Math.min(SLICE, total - done);
    const t0 = performance.now();
    w.emu_run(E, n, NS_PER_INSN);
    const dt = performance.now() - t0;
    busy += dt;
    if (timed) slices.push({ n, ms: dt });
    done += n;
    if (performance.now() - lastPaint > 250) {
      lastPaint = performance.now();
      say(`${label}: ${(done / 1e6).toFixed(0)}M / ${(total / 1e6).toFixed(0)}M insns` +
          ` (${(done / busy / 1000).toFixed(2)} MIPS so far)`);
      await new Promise((r) => setTimeout(r, 0));
    }
  }
  return { ms: busy, slices };
}

/* ---------- reporting ---------- */

function mips(insns, ms) { return insns / ms / 1000; }

function median(xs) {
  const s = [...xs].sort((a, b) => a - b);
  return s.length ? s[s.length >> 1] : NaN;
}

function drawSpark(slices) {
  const c = ui.spark, ctx = c.getContext("2d");
  ctx.clearRect(0, 0, c.width, c.height);
  if (!slices.length) return;
  const vals = slices.map((s) => mips(s.n, s.ms));
  const hi = Math.max(...vals) * 1.08, lo = 0;
  ctx.strokeStyle = "#4ade80";
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  vals.forEach((v, i) => {
    const x = (i / Math.max(1, vals.length - 1)) * (c.width - 2) + 1;
    const y = c.height - 2 - ((v - lo) / (hi - lo)) * (c.height - 6);
    i ? ctx.lineTo(x, y) : ctx.moveTo(x, y);
  });
  ctx.stroke();
  ctx.fillStyle = "#888";
  ctx.font = "10px ui-monospace,monospace";
  ctx.fillText(hi.toFixed(1) + " MIPS", 4, 11);
}

function table(rows) {
  ui.results.innerHTML =
    "<tbody>" +
    rows.map(([k, v]) => `<tr><th>${k}</th><td class="n">${v}</td></tr>`).join("") +
    "</tbody>";
}

function consoleTail(emu, bytes = 1200) {
  const { w, E } = emu;
  const len = w.emu_console_len(E);
  if (!len) return "(console empty)";
  const ptr = w.emu_console_ptr(E);
  const start = Math.max(0, len - bytes);
  const view = new Uint8Array(w.memory.buffer, ptr + start, len - start);
  return new TextDecoder().decode(view);
}

/* ---------- driver ---------- */

async function bench(opts) {
  const reps = [];
  let emu = null, tail = "", stats = null;

  for (let r = 0; r < opts.reps; r++) {
    say(`rep ${r + 1}/${opts.reps}: instantiating ${opts.wasmUrl}…`);
    emu = await newEmulator(opts.wasmUrl);

    if (opts.warmup > 0) {
      await runInsns(emu, opts.warmup, `rep ${r + 1} warm-up`, false);
    }
    const res = await runInsns(emu, opts.insns, `rep ${r + 1} measuring`, true);
    reps.push({ ...res, instantiateMs: emu.instantiateMs });
    drawSpark(res.slices);

    tail = consoleTail(emu);
    ui.console.textContent = tail;
    const { w, E } = emu;
    stats = {
      pc: w.emu_dbg_pc(E) >>> 0,
      virtualMs: Number(w.emu_time_ns(E) / 1000000n),
      blocks: w.emu_stat_blocks ? Number(w.emu_stat_blocks(E)) : null,
      builds: w.emu_stat_builds ? Number(w.emu_stat_builds(E)) : null,
      codeInval: w.emu_code_inval ? Number(w.emu_code_inval(E)) : null,
      heapBytes: w.memory.buffer.byteLength,
    };
  }

  // Best rep wins: contention and background tabs only ever make a run slower.
  const best = reps.reduce((a, b) => (a.ms <= b.ms ? a : b));
  const overall = mips(opts.insns, best.ms);
  // Steady state = median slice of the last 60%, after any engine tier-up.
  const tailSlices = best.slices.slice(Math.floor(best.slices.length * 0.4));
  const steady = median(tailSlices.map((s) => mips(s.n, s.ms)));
  const first = best.slices.length ? mips(best.slices[0].n, best.slices[0].ms) : NaN;

  ui.headline.innerHTML = `${overall.toFixed(2)}<small> MIPS</small>`;
  document.title = `${overall.toFixed(2)} MIPS — Baomulator wasm bench`;

  const rows = [
    ["throughput (whole measured window)", `${overall.toFixed(2)} MIPS`],
    ["steady state (median slice, last 60%)", `${steady.toFixed(2)} MIPS`],
    ["first slice (cold, pre tier-up)", `${first.toFixed(2)} MIPS`],
    ["measured instructions", opts.insns.toLocaleString()],
    ["wall time in emu_run", `${(best.ms / 1000).toFixed(2)} s`],
    ["warm-up instructions", opts.warmup.toLocaleString()],
    ["reps (best shown)", `${opts.reps}`],
    ["module", `${opts.wasmUrl} (${emu.wasmBytes.toLocaleString()} B)`],
    ["WebAssembly.instantiate", `${best.instantiateMs.toFixed(1)} ms`],
    ["wasm linear memory", `${(stats.heapBytes / 1048576).toFixed(1)} MiB`],
    ["final pc", "0x" + stats.pc.toString(16).padStart(8, "0")],
    ["virtual time reached", `${stats.virtualMs} ms`],
  ];
  if (stats.blocks !== null) {
    rows.push(["decoded blocks entered", stats.blocks.toLocaleString()]);
    rows.push(["block builds", stats.builds.toLocaleString()]);
    rows.push(["insns per block entry",
      stats.blocks ? ((opts.warmup + opts.insns) / stats.blocks).toFixed(1) : "—"]);
    rows.push(["code invalidations", stats.codeInval.toLocaleString()]);
  }
  if (opts.reps > 1) {
    rows.push(["all reps (MIPS)",
      reps.map((r) => mips(opts.insns, r.ms).toFixed(2)).join(", ")]);
  }
  table(rows);
  say("done");

  return {
    ua: navigator.userAgent,
    wasm: opts.wasmUrl,
    wasmBytes: emu.wasmBytes,
    warmup: opts.warmup,
    insns: opts.insns,
    reps: opts.reps,
    mipsOverall: overall,
    mipsSteady: steady,
    mipsFirstSlice: first,
    msInEmuRun: best.ms,
    instantiateMs: best.instantiateMs,
    allRepsMips: reps.map((r) => mips(opts.insns, r.ms)),
    sliceMips: best.slices.map((s) => mips(s.n, s.ms)),
    ...stats,
    consoleTail: tail.slice(-800),
  };
}

function readOpts() {
  return {
    wasmUrl: qs.get("wasm") || $("wasmUrl").value.trim(),
    warmup: Number(qs.get("warmup") ?? $("warmup").value),
    insns: Number(qs.get("insns") ?? $("insns").value),
    reps: Number(qs.get("reps") ?? $("reps").value),
  };
}

async function go() {
  ui.run.disabled = true;
  const opts = readOpts();
  $("wasmUrl").value = opts.wasmUrl;
  $("warmup").value = opts.warmup;
  $("insns").value = opts.insns;
  $("reps").value = opts.reps;
  let out;
  try {
    out = await bench(opts);
  } catch (e) {
    say("FAILED: " + e);
    ui.headline.innerHTML = `<small style="color:#f87171">${e}</small>`;
    out = { error: String(e), ua: navigator.userAgent };
  }
  ui.run.disabled = false;
  const post = qs.get("post");
  if (post) {
    try {
      await fetch(post, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(out),
      });
    } catch (e) { say("done (POST failed: " + e + ")"); }
  }
  window.__benchResult = out;   // for a driver that reads it back instead
}

ui.run.addEventListener("click", go);
if (qs.get("auto")) window.addEventListener("load", go);
