/* Baomulator web driver.
 * Loads the WASM core + firmware chunks, runs the emulation in time slices,
 * renders the SH1107 OLED framebuffer to a canvas, and wires up button input.
 * Button order matches BUTTONS in src/lib.rs (DKPC node indices).
 */

const CONFIG = {
  lcd: { width: 128, height: 128 },
  // DC34 badge: TS-1513B rocker (Up/Down/Select) + 3 push buttons
  // (Right/Left/Center). Middle button = camera/QR on real badge.
  buttons: [
    { label: "↓", key: "ArrowDown", name: "Down" },
    { label: "∴", key: "s", name: "Select" },
    { label: "↑", key: "ArrowUp", name: "Up" },
    { label: "▷", key: "ArrowRight", name: "Right" },
    { label: "◁", key: "ArrowLeft", name: "Left" },
    { label: "●", key: "Enter", name: "Center", mid: true },
  ],
  firmwareManifest: "fw/manifest.json",
  wasm: "baomulator.wasm",
  // virtual ns per executed instruction (100 MHz core)
  nsPerInsn: 10,
  // wall-clock budget for emulation inside one animation frame
  frameBudgetMs: 12,
  // `emu_run` is synchronous, so the frame overruns by however long the last
  // slice takes. A fixed 250k-instruction slice was that whole budget and more:
  // measured in Firefox (see tools/wasmbench.py) the core runs ~10-14 MIPS, so
  // 250k instructions is 18-24 ms — one slice already blew a 12 ms budget, and
  // on a phone at a few MIPS it is most of a second. The slice is therefore
  // sized from the throughput actually observed, aiming at a quarter of the
  // budget so the overrun is bounded by 3 ms instead of a whole slice.
  sliceTargetFraction: 0.25,
  minSliceInsns: 10_000,
  maxSliceInsns: 1_000_000,
  // characters of console kept in the DOM (the wasm side is capped separately)
  consoleMaxChars: 200_000,
  // Pace emulated time against wall-clock time.
  //
  // Without this the badge's clock races. The emulator's only way to outrun
  // real time is the WFI fast-forward in `Cpu::run_slice`: while the guest is
  // asleep each step advances the virtual clock by `nsPerInsn * 2048` (20.5 us)
  // instead of 10 ns, so host CPU is not burned spinning on a sleeping core.
  // That is fine while the badge is busy — measured over 3e9->4e9 instructions
  // it averages 119 ns/instruction, only ~2-3x real time — but a *fully* idle
  // badge advances ~276 s of emulated time per wall second at browser speeds.
  // The clock visibly leaps, and anything the guest times against it (idle
  // timeouts, animations, the ticktimer) fires far too early.
  //
  // So: run at most `realtime` emulated nanoseconds per wall nanosecond.
  // Running BEHIND is always allowed — the emulator is slower than the real
  // 350 MHz part during any busy stretch and must never be throttled for that.
  // Only the getting-ahead case is clamped.
  paceRealtime: true,
  // Badge type, strapped on the SAO pins BEFORE the first instruction.
  //
  // dc34-vault reads SAO_GPIO[..3] = [(PC,5), (PC,6), (PC,14)] once, early, and
  // builds `bits |= 1 << i` for each pin reading HIGH (config.rs:510). Our IOX
  // floats every input high, so an unstrapped badge reads 0b111 = 7 = None,
  // which makes AttachState FactoryNew and the initial VaultMode FactoryTest —
  // the factory self-test walkthrough, not the normal UI.
  //
  // Strapping ANY real type flips attach_state to FirstMate and the initial
  // mode to Idle. Verified against the firmware with `badgetype`:
  //   PC5 low -> bits 6 -> "badge type measured: Goon"
  //   PC6 low -> bits 5 -> "badge type measured: Human"
  //
  // Set to null to leave the pins floating and get the factory-test flow back.
  badgeType: "Human",
  // bit index -> [port, pin]; port 2 = PC. Low pin = 0 bit.
  badgeTypePins: [[2, 5], [2, 6], [2, 14]],
  badgeTypeCodes: { Uber: 0, Other: 1, Community: 2, Village: 3, CtfContest: 4,
                    Human: 5, Goon: 6, None: 7 },
  // Minimum EMULATED time a button must stay down before its release is
  // delivered. Measured with `shot --press`: a press spanning 10 ms of emulated
  // time gives dkpc pushes=2 pops=1 — the guest never consumes the second event
  // — while 40 ms and above give pushes=2 pops=2. The guest samples the key
  // matrix periodically, so a press that does not survive a scan is simply not
  // seen.
  //
  // Wall time is the wrong unit here. The emulator runs BELOW real time during
  // any busy stretch (~0.135x in a browser), so a normal 100 ms click can span
  // barely 13 ms of emulated time and vanish. Holding for a minimum emulated
  // duration makes input independent of how fast the host happens to be.
  minKeyHoldNs: 100e6,  // 100 ms emulated, ~2.5x the measured threshold
  // Cap on how much lost time may be made up in one frame. Without it, a
  // backgrounded tab (rAF stops firing) returns owing minutes of emulated time
  // and sprints to repay it, which is the very behaviour being fixed.
  maxCatchUpMs: 50,
};

let E = 0;
let wasm = null;
let running = true;
let lastRateT = 0;
let insnsPerMs = 0;        // observed emulation throughput
let sliceInsns = 50_000;   // retuned every frame from `insnsPerMs`
let lastFrameT = 0;        // performance.now() of the previous frame
let paceTargetNs = 0;      // absolute emulated ns the pacer is aiming at
// Per-button deferred releases: emulated-ns timestamp at which a release that
// arrived too early becomes due. null = nothing pending for that button.
const releaseDueNs = new Array(6).fill(null);
const pressedAtNs = new Array(6).fill(0);
let consoleText = "";      // mirror of the console DOM, kept bounded
const statusEl = document.getElementById("status");
const consoleEl = document.getElementById("console");
const lcd = document.getElementById("lcd");
const lcdCtx = lcd.getContext("2d");

async function boot() {
  const { instance } = await WebAssembly.instantiateStreaming(fetch(CONFIG.wasm), {});
  wasm = instance.exports;
  E = wasm.emu_new();

  const manifest = await (await fetch(CONFIG.firmwareManifest)).json();
  for (const image of manifest.images) {
    for (const chunk of image.chunks) {
      const bytes = new Uint8Array(await (await fetch("fw/" + chunk.file)).arrayBuffer());
      const ptr = wasm.emu_alloc(bytes.length);
      new Uint8Array(wasm.memory.buffer, ptr, bytes.length).set(bytes);
      const ok = wasm.emu_load(E, chunk.addr, ptr, bytes.length);
      wasm.emu_free(ptr, bytes.length);
      if (!ok) console.warn("chunk outside memory map:", chunk);
    }
  }
  if (manifest.entry !== undefined) wasm.emu_set_pc(E, manifest.entry);

  // Strap the badge type before a single instruction executes: the vault
  // samples these pins once and caches the answer, so setting them later has
  // no effect at all.
  applyBadgeType();

  // Debug handle. `wasm`/`E` are script-scoped `let`s, so they are invisible to
  // other scripts and to the console; tests and manual poking need a way in.
  window.baomulator = { get wasm() { return wasm; }, get E() { return E; },
                        get pressed() { return releaseDueNs.map((d, i) => d !== null); },
                        config: CONFIG };

  setupButtons();
  // Camera bridge (web/camera.js). It feature-detects the camera exports, so
  // this is safe against an emulator build that has none, and it paces itself
  // off `emu_camera_active` rather than off this loop.
  if (window.BaoCam) window.BaoCam.attach(wasm, E);
  requestAnimationFrame(tick);
  setInterval(drainConsole, 250);
}

// Drive the SAO straps for CONFIG.badgeType. See the notes on `badgeType`.
function applyBadgeType() {
  const name = CONFIG.badgeType;
  if (name === null || name === undefined) return;
  const code = CONFIG.badgeTypeCodes[name];
  if (code === undefined) { console.warn("unknown badgeType", name); return; }
  if (typeof wasm.emu_set_pin !== "function") return;   // older module
  CONFIG.badgeTypePins.forEach(([port, pin], i) => {
    wasm.emu_set_pin(E, port, pin, ((code >> i) & 1) === 1);
  });
}

function tick() {
  if (running) {
    const t0 = performance.now();
    // Budget of emulated time for this frame: the wall time since the last
    // one, so 1 s of emulated badge time takes 1 s of real time. `deadlineNs`
    // is absolute emulated time, not a delta, so a frame that under-runs its
    // budget is naturally made up by the next one — up to `maxCatchUpMs`.
    let deadlineNs = 0;
    if (CONFIG.paceRealtime) {
      const nowNs = Number(wasm.emu_time_ns(E));
      const wallDeltaMs = lastFrameT ? t0 - lastFrameT : 0;
      // Clamp the target to a window around where the guest actually is.
      //   lower bound  nowNs                    - never ask for time already spent
      //   upper bound  nowNs + maxCatchUpMs     - bound the DEBT
      // The upper bound is the important one. During boot the emulator runs
      // well below real time, so an unclamped target accumulates minutes of
      // arrears; the instant the badge idled, the WFI fast-forward would sprint
      // to repay them and the clock would leap again — the original bug wearing
      // a different hat. Arrears beyond the cap are simply forgiven.
      paceTargetNs = Math.min(
        Math.max(paceTargetNs + wallDeltaMs * 1e6, nowNs),
        nowNs + CONFIG.maxCatchUpMs * 1e6);
      deadlineNs = paceTargetNs;
      // Already ahead of the wall clock (the guest is idling and the WFI
      // fast-forward has run away with the clock): do no work at all this
      // frame. This is the case that produced "jumping 100 s per second".
      if (nowNs >= deadlineNs) {
        lastFrameT = t0;
        paintAndSchedule();
        return;
      }
    }
    lastFrameT = t0;
    let ran = 0, elapsed = 0;
    do {
      wasm.emu_run(E, sliceInsns, CONFIG.nsPerInsn);
      ran += sliceInsns;
      elapsed = performance.now() - t0;
      if (deadlineNs && Number(wasm.emu_time_ns(E)) >= deadlineNs) break;
    } while (elapsed < CONFIG.frameBudgetMs);
    if (elapsed > 0) {
      // Smooth the estimate: a single frame that lost the CPU to something
      // else must not collapse the slice to the floor for the next one.
      insnsPerMs = insnsPerMs ? insnsPerMs * 0.8 + (ran / elapsed) * 0.2 : ran / elapsed;
      sliceInsns = Math.min(CONFIG.maxSliceInsns, Math.max(CONFIG.minSliceInsns,
        Math.round(insnsPerMs * CONFIG.frameBudgetMs * CONFIG.sliceTargetFraction)));
    }
  }
  paintAndSchedule();
}

// Drive a badge button, guaranteeing a minimum EMULATED hold.
//
// A release that arrives before `minKeyHoldNs` of emulated time has passed is
// deferred rather than dropped: the guest keeps seeing the key down until the
// hold is satisfied, then `flushDueReleases` lets go. Pressing the same button
// again cancels any pending release for it, so a fast double-tap still produces
// two distinct presses instead of merging.
function pressButton(i, down) {
  const nowNs = Number(wasm.emu_time_ns(E));
  if (down) {
    releaseDueNs[i] = null;
    pressedAtNs[i] = nowNs;
    wasm.emu_set_button(E, i, true);
    return;
  }
  const heldNs = nowNs - (pressedAtNs[i] ?? nowNs);
  if (heldNs >= CONFIG.minKeyHoldNs) {
    wasm.emu_set_button(E, i, false);
    releaseDueNs[i] = null;
  } else {
    releaseDueNs[i] = (pressedAtNs[i] ?? nowNs) + CONFIG.minKeyHoldNs;
  }
}

// Apply any deferred releases whose emulated hold has now elapsed. Called once
// per frame, after emulation has advanced the clock.
function flushDueReleases() {
  let nowNs = -1;
  for (let i = 0; i < releaseDueNs.length; i++) {
    if (releaseDueNs[i] === null) continue;
    if (nowNs < 0) nowNs = Number(wasm.emu_time_ns(E));
    if (nowNs >= releaseDueNs[i]) {
      wasm.emu_set_button(E, i, false);
      releaseDueNs[i] = null;
    }
  }
}

// Blit the LCD if the emulator marked it dirty, then queue the next frame.
// Split out of `tick` so the pacer's "already ahead, skip this frame" path
// still repaints and still schedules — skipping emulation must not freeze the
// display or stop the loop.
function paintAndSchedule() {
  flushDueReleases();
  if (wasm.emu_fb_take_dirty(E)) {
    const len = wasm.emu_fb_len(E);
    if (len > 0) {
      const fb = new Uint8ClampedArray(wasm.memory.buffer, wasm.emu_fb_ptr(E), len);
      lcdCtx.putImageData(new ImageData(fb, CONFIG.lcd.width, CONFIG.lcd.height), 0, 0);
    }
  }
  requestAnimationFrame(tick);
}

function drainConsole() {
  const len = wasm.emu_console_len(E);
  if (len > 0) {
    const bytes = new Uint8Array(wasm.memory.buffer, wasm.emu_console_ptr(E), len);
    // The wasm side caps its own buffer, but the DOM side never did: a tab left
    // running accumulated every byte the guest ever printed into one text node,
    // and each drain recopied the lot. Keep a bounded tail instead.
    consoleText += new TextDecoder().decode(bytes);
    if (consoleText.length > CONFIG.consoleMaxChars) {
      consoleText = consoleText.slice(-CONFIG.consoleMaxChars);
    }
    consoleEl.textContent = consoleText;
    consoleEl.scrollTop = consoleEl.scrollHeight;
    wasm.emu_console_clear(E);
  }
  const t = performance.now();
  if (t - lastRateT > 1000) {
    lastRateT = t;
    statusEl.textContent =
      `pc=0x${wasm.emu_dbg_pc(E).toString(16).padStart(8, "0")} ` +
      `t=${(Number(wasm.emu_time_ns(E)) / 1e9).toFixed(1)}s ` +
      `${(insnsPerMs / 1000).toFixed(1)} MIPS`;
  }
}

function setupButtons() {
  const holder = document.getElementById("buttons");
  const labels = document.getElementById("blabels");
  const mkGroup = (btns) => {
    const g = document.createElement("div");
    g.className = "bgroup";
    btns.forEach((i) => g.appendChild(CONFIG.buttons[i]._el = mkButton(i)));
    holder.appendChild(g);
    btns.forEach((i) => {
      const s = document.createElement("span");
      s.textContent = CONFIG.buttons[i].name;
      labels.appendChild(s);
    });
  };
  const mkButton = (i) => {
    const b = CONFIG.buttons[i];
    const el = document.createElement("button");
    el.className = "hw" + (b.mid ? " mid" : "");
    el.textContent = b.label;
    const set = (down) => {
      el.classList.toggle("active", down);
      pressButton(i, down);
    };
    // Pointer capture keeps the press attached to this button once it starts:
    // without it, sliding a few pixels off a 52 px control fires pointerleave
    // and releases early, which on a touchscreen is most of the time.
    el.addEventListener("pointerdown", (ev) => {
      ev.preventDefault();
      try { el.setPointerCapture(ev.pointerId); } catch (_) {}
      set(true);
    });
    el.addEventListener("pointerup", (ev) => {
      try { el.releasePointerCapture(ev.pointerId); } catch (_) {}
      set(false);
    });
    // No pointerleave handler: with capture held it cannot fire mid-press, and
    // it used to deliver a second release on every ordinary click.
    el.addEventListener("pointercancel", () => set(false));
    b._set = set;
    return el;
  };
  mkGroup([0, 1, 2]);
  mkGroup([3, 4, 5]);

  window.addEventListener("keydown", (ev) => {
    const i = CONFIG.buttons.findIndex((b) => b.key === ev.key ||
      (b.key === "s" && ev.key.toLowerCase() === "s"));
    if (i >= 0 && !ev.repeat) { ev.preventDefault(); CONFIG.buttons[i]._set(true); }
  });
  window.addEventListener("keyup", (ev) => {
    const i = CONFIG.buttons.findIndex((b) => b.key === ev.key ||
      (b.key === "s" && ev.key.toLowerCase() === "s"));
    if (i >= 0) { ev.preventDefault(); CONFIG.buttons[i]._set(false); }
  });
  document.getElementById("power").addEventListener("click", () => location.reload());
  document.getElementById("runbox").addEventListener("change", (ev) => { running = ev.target.checked; });
  // Zoom is presentation only: it scales the already-rendered canvas via CSS,
  // so the emulator still draws 128x128 and image-rendering:pixelated keeps the
  // pixels crisp rather than smoothing them.
  const zoombox = document.getElementById("zoombox");
  if (zoombox) {
    const applyZoom = () => lcd.parentElement.classList.toggle("zoom", zoombox.checked);
    zoombox.addEventListener("change", applyZoom);
    applyZoom();   // honour a checked-by-default or browser-restored state
  }
}

boot().catch((e) => { statusEl.textContent = "boot failed: " + e; });
