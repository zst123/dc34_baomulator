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
  // instruction budget per inner step
  sliceInsns: 250_000,
};

let E = 0;
let wasm = null;
let running = true;
let lastInsnTotal = 0;
let lastRateT = 0;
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

  setupButtons();
  requestAnimationFrame(tick);
  setInterval(drainConsole, 250);
}

function tick() {
  if (running) {
    const t0 = performance.now();
    while (performance.now() - t0 < 12) {
      wasm.emu_run(E, CONFIG.sliceInsns, CONFIG.nsPerInsn);
    }
  }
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
    consoleEl.textContent += new TextDecoder().decode(bytes);
    consoleEl.scrollTop = consoleEl.scrollHeight;
    wasm.emu_console_clear(E);
  }
  const t = performance.now();
  if (t - lastRateT > 1000) {
    lastRateT = t;
    statusEl.textContent =
      `pc=0x${wasm.emu_dbg_pc(E).toString(16).padStart(8, "0")} ` +
      `t=${(Number(wasm.emu_time_ns(E)) / 1e9).toFixed(1)}s`;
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
      wasm.emu_set_button(E, i, down);
    };
    el.addEventListener("pointerdown", (ev) => { ev.preventDefault(); set(true); });
    el.addEventListener("pointerup", () => set(false));
    el.addEventListener("pointerleave", () => set(false));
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
}

boot().catch((e) => { statusEl.textContent = "boot failed: " + e; });
