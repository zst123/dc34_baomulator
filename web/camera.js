/* Baomulator camera bridge — host webcam / still image -> emulated GC2145.
 *
 * The badge's camera pipeline wants UYVY frames from the sensor. This module
 * grabs images from whatever source the user picked (webcam, a dropped file,
 * or the built-in QR target), converts them to UYVY at the sensor's own
 * resolution, and hands them to the emulator over the two camera exports:
 *
 *   emu_camera_frame(e, data, w, h) -> bool   push one w*h*2-byte UYVY frame
 *   emu_camera_active(e)            -> bool   guest has the camera enabled
 *
 * Both are feature-detected: an emulator build without them still loads this
 * page, the capture UI still works, and the frames are simply converted and
 * dropped (the status line says so).
 *
 * No UI markup lives in index.html beyond an empty <div id="campanel">; this
 * file builds the panel, so camtest.html can reuse the exact same code path.
 */

(function () {
  "use strict";

  const CAM = {
    // The badge configures its GC2145 for 320x240 and the firmware slices the
    // 256x240 it actually wants out of that, so capture at the sensor's
    // resolution and let the emulated device do the slicing.
    width: 320,
    height: 240,
    // Capture is paced off the guest, not off requestAnimationFrame: 30 fps is
    // more than the QR scanner can consume, and it keeps the ~1 ms conversion
    // well clear of the emulator's 12 ms frame budget. `emu_run` is never made
    // to wait for a frame — this runs on its own timer.
    fps: 30,
    builtinImage: "qr-test.png",
  };

  // Every wasm-capable platform is little-endian, but the fast conversion path
  // writes whole UYVY words through a Uint32Array, which is platform-endian —
  // so check rather than assume, and keep a byte-at-a-time fallback.
  const LE = (function () {
    const b = new ArrayBuffer(4);
    new Uint32Array(b)[0] = 1;
    return new Uint8Array(b)[0] === 1;
  })();

  let wasm = null;              // wasm exports, or a mock in camtest.html
  let emu = 0;                  // Emulator pointer
  let haveFrameAbi = false;
  let haveActiveAbi = false;

  let cap = null, capCtx = null;   // capture surface, doubles as the preview
  // Staging buffer in JS memory. Converting straight into linear memory is
  // tempting but wrong twice over: `emu_alloc` promises no particular
  // alignment (so the Uint32Array fast path may not be constructible there),
  // and `emu_run` can grow memory, which detaches every view taken before the
  // growth. Convert here, then one .set() into a freshly taken view.
  let stage = null, stage8 = null, stage32 = null;
  let bufPtr = 0, bufLen = 0;      // allocated once, reused for every frame

  let video = null, stream = null;
  let source = "none";             // none | webcam | still
  let sourceLabel = "";
  let stillReady = false;
  let timer = null;
  let state = "off";
  let detail = "";
  let pushed = 0, rejected = 0, converted = 0;
  let guestActive = false;

  let els = {};                    // panel elements, if a panel was built

  // ---------- conversion ----------

  /* RGBA -> UYVY (byte order U Y0 V Y1, i.e. luma in the ODD offsets, which is
   * the order the GC2145 delivers and the order bao_video reads).
   *
   * Luma uses the standard integer approximation (77*R + 150*G + 29*B) >> 8 —
   * BT.601 weights over the FULL 0..255 range rather than the 16..235 studio
   * swing, because the guest thresholds the image looking for QR modules and
   * more contrast is strictly better. No floating point anywhere.
   *
   * Chroma is left at neutral 0x80 on purpose: bao_video only ever reads bytes
   * 1 and 3 of each 32-bit UYVY word, so a real U/V would be arithmetic that
   * nothing in the guest can observe. Getting luma right is the whole job.
   */
  function rgbaToUyvy(rgba, w, h, out8, out32) {
    const pairs = (w * h) >> 1;
    if (out32 && LE) {
      for (let i = 0, p = 0; i < pairs; i++, p += 8) {
        const y0 = (77 * rgba[p] + 150 * rgba[p + 1] + 29 * rgba[p + 2]) >> 8;
        const y1 = (77 * rgba[p + 4] + 150 * rgba[p + 5] + 29 * rgba[p + 6]) >> 8;
        out32[i] = 0x80 | (y0 << 8) | (0x80 << 16) | (y1 << 24);
      }
    } else {
      for (let i = 0, p = 0, q = 0; i < pairs; i++, p += 8, q += 4) {
        out8[q] = 0x80;
        out8[q + 1] = (77 * rgba[p] + 150 * rgba[p + 1] + 29 * rgba[p + 2]) >> 8;
        out8[q + 2] = 0x80;
        out8[q + 3] = (77 * rgba[p + 4] + 150 * rgba[p + 5] + 29 * rgba[p + 6]) >> 8;
      }
    }
  }

  function ensureSurfaces() {
    if (cap) return;
    cap = document.createElement("canvas");
    cap.width = CAM.width;
    cap.height = CAM.height;
    cap.className = "campreview";
    // getImageData every frame; tell the engine so it keeps a readable backing
    // store instead of round-tripping the GPU.
    capCtx = cap.getContext("2d", { willReadFrequently: true });
    capCtx.fillStyle = "#000";
    capCtx.fillRect(0, 0, CAM.width, CAM.height);
    stage = new ArrayBuffer(CAM.width * CAM.height * 2);
    stage8 = new Uint8Array(stage);
    stage32 = new Uint32Array(stage);
  }

  // Fit the source into the sensor frame WITHOUT cropping, letterboxing on a
  // light background.
  //
  // This used to be a "cover" fit (scale to fill, crop the overflow), which is
  // right for a viewfinder and wrong for a scanner. A 260x239 QR image scales
  // by 1.231 to fill 320x240, becomes 320x294, and loses 54 rows — finder
  // patterns and quiet zone with them. Measured: the same picture decodes in 2
  // frames when it arrives whole, and not at all in 235 frames after a cover
  // crop. Aspect ratio is still preserved, so nothing is squashed.
  //
  // The letterbox is white because a QR needs a light quiet zone around it;
  // black bars butted against the symbol's edge can defeat the finder.
  function drawContain(src, sw, sh) {
    if (!sw || !sh) return false;
    const s = Math.min(CAM.width / sw, CAM.height / sh);
    const dw = sw * s, dh = sh * s;
    capCtx.fillStyle = "#fff";
    capCtx.fillRect(0, 0, CAM.width, CAM.height);
    capCtx.drawImage(src, (CAM.width - dw) / 2, (CAM.height - dh) / 2, dw, dh);
    return true;
  }

  function convertSurface() {
    const img = capCtx.getImageData(0, 0, CAM.width, CAM.height);
    rgbaToUyvy(img.data, CAM.width, CAM.height, stage8, stage32);
    converted++;
  }

  // ---------- wasm side ----------

  function pushFrame() {
    if (!haveFrameAbi) return false;
    const len = CAM.width * CAM.height * 2;
    if (bufPtr === 0 || bufLen !== len) {
      if (bufPtr) wasm.emu_free(bufPtr, bufLen);
      bufPtr = wasm.emu_alloc(len);
      bufLen = len;
    }
    new Uint8Array(wasm.memory.buffer, bufPtr, len).set(stage8);
    const ok = !!wasm.emu_camera_frame(emu, bufPtr, CAM.width, CAM.height);
    if (ok) pushed++; else rejected++;
    return ok;
  }

  function freeBuffer() {
    if (bufPtr && wasm && wasm.emu_free) wasm.emu_free(bufPtr, bufLen);
    bufPtr = 0;
    bufLen = 0;
  }

  // ---------- pacing ----------

  function startPump() {
    if (timer === null) timer = setInterval(pump, Math.round(1000 / CAM.fps));
  }

  function stopPump() {
    if (timer !== null) clearInterval(timer);
    timer = null;
  }

  function pump() {
    if (source === "none" || !wasm) return;
    // Drive capture from the guest's needs. While it is not capturing there is
    // nothing to feed, so skip the getImageData entirely rather than burning
    // CPU next to the emulator.
    const active = haveActiveAbi ? !!wasm.emu_camera_active(emu) : true;
    if (active !== guestActive) { guestActive = active; render(); }
    if (!active) return;
    if (source === "webcam") {
      if (!video || video.readyState < 2 /* HAVE_CURRENT_DATA */) return;
      if (!drawContain(video, video.videoWidth, video.videoHeight)) return;
      convertSurface();
    } else if (!stillReady) {
      return;                    // still image: already converted, just resend
    }
    pushFrame();
    if ((pushed & 31) === 0) render();
  }

  // ---------- sources ----------

  function stopStream() {
    if (stream) stream.getTracks().forEach((t) => t.stop());
    stream = null;
    if (video) { video.srcObject = null; video = null; }
  }

  async function startWebcam() {
    ensureSurfaces();
    // Ask only when the user opts in — never on page load.
    if (!window.isSecureContext) return setState("insecure");
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      return setState("unsupported");
    }
    stopStream();
    setState("requesting");
    let s;
    try {
      s = await navigator.mediaDevices.getUserMedia({
        audio: false,
        video: {
          width: { ideal: CAM.width },
          height: { ideal: CAM.height },
          facingMode: { ideal: "environment" },
        },
      });
    } catch (e) {
      const n = (e && e.name) || "";
      if (n === "NotAllowedError" || n === "SecurityError" ||
          n === "PermissionDeniedError") return setState("denied");
      if (n === "NotFoundError" || n === "OverconstrainedError" ||
          n === "DevicesNotFoundError") return setState("nodevice");
      if (n === "NotReadableError" || n === "TrackStartError" ||
          n === "AbortError") return setState("busy", String(e.message || e));
      return setState("error", n ? n + ": " + (e.message || "") : String(e));
    }
    stream = s;
    video = document.createElement("video");
    video.autoplay = true;
    video.muted = true;
    video.playsInline = true;
    video.srcObject = stream;
    try { await video.play(); } catch (e) { /* autoplay of a muted stream */ }
    const track = stream.getVideoTracks()[0];
    const st = track && track.getSettings ? track.getSettings() : {};
    source = "webcam";
    stillReady = false;
    sourceLabel = ((track && track.label) || "camera") +
      (st.width ? ` (${st.width}x${st.height})` : "");
    setState("streaming");
    startPump();
  }

  function useStill(img, label) {
    ensureSurfaces();
    stopStream();
    const w = img.naturalWidth || img.width, h = img.naturalHeight || img.height;
    if (!drawContain(img, w, h)) return setState("error", "image has no size");
    convertSurface();
    stillReady = true;
    source = "still";
    sourceLabel = label + ` (${w}x${h})`;
    setState("still");
    startPump();
    return true;
  }

  function loadImageFile(file) {
    if (!file) return;
    if (file.type && file.type.indexOf("image/") !== 0) {
      return setState("error", "not an image: " + file.name);
    }
    const url = URL.createObjectURL(file);
    const img = new Image();
    img.onload = () => { URL.revokeObjectURL(url); useStill(img, file.name); };
    img.onerror = () => {
      URL.revokeObjectURL(url);
      setState("error", "could not decode " + file.name);
    };
    img.src = url;
  }

  function useBuiltin() {
    return new Promise((resolve) => {
      const img = new Image();
      img.onload = () => { useStill(img, "built-in QR target"); resolve(true); };
      img.onerror = () => {
        setState("error", "missing " + CAM.builtinImage);
        resolve(false);
      };
      img.src = CAM.builtinImage;
    });
  }

  function stop() {
    stopPump();
    stopStream();
    freeBuffer();
    source = "none";
    stillReady = false;
    sourceLabel = "";
    if (capCtx) { capCtx.fillStyle = "#000"; capCtx.fillRect(0, 0, CAM.width, CAM.height); }
    setState("off");
  }

  // ---------- UI ----------

  const MESSAGES = {
    off: () => "camera off — the badge sees nothing",
    requesting: () => "requesting camera permission…",
    streaming: () => "streaming " + sourceLabel,
    still: () => "still image: " + sourceLabel,
    denied: () => "permission denied — allow camera access for this page " +
                  "(padlock icon in the address bar), or use “image…”",
    nodevice: () => "no camera found — use “image…” or “test QR”",
    busy: () => "camera is in use by another application",
    unsupported: () => "this browser has no navigator.mediaDevices.getUserMedia",
    insecure: () => "getUserMedia is unavailable on this origin (" +
                    location.origin + "). Browsers only expose it in a secure " +
                    "context: https, or http on localhost/127.0.0.1. A LAN IP " +
                    "such as http://192.168.x.x is NOT secure — use “image…” / " +
                    "“test QR”, an SSH tunnel, or serve over https.",
    error: () => "camera error",
  };

  function setState(s, d) {
    state = s;
    detail = d || "";
    render();
    return false;
  }

  function render() {
    if (!els.status) return;
    let line = (MESSAGES[state] || MESSAGES.error)();
    if (detail) line += " — " + detail;
    els.status.textContent = line;
    els.status.className = "camstate cam-" + state;

    let sub;
    if (!wasm) {
      sub = "emulator not attached yet";
    } else if (!haveFrameAbi) {
      sub = "this emulator build has no emu_camera_frame export — frames are " +
            "converted and discarded";
    } else if (source === "none") {
      sub = "badge camera: " + (haveActiveAbi ? "waiting for a source" : "ready");
    } else if (!guestActive) {
      sub = "badge is not capturing — press ● (Enter) to open its camera; " +
            "frames are held back until it does";
    } else {
      sub = `feeding the badge · ${pushed} frames pushed` +
            (rejected ? `, ${rejected} rejected` : "");
    }
    els.sub.textContent = sub;
  }

  function build() {
    const panel = document.getElementById("campanel");
    if (!panel || els.status) return;
    ensureSurfaces();

    const row = document.createElement("div");
    row.className = "camrow";
    const mk = (label, title, fn) => {
      const b = document.createElement("button");
      b.textContent = label;
      b.title = title;
      b.addEventListener("click", fn);
      row.appendChild(b);
      return b;
    };
    els.webcam = mk("◉ webcam", "ask for the host webcam and stream it to the badge",
      () => startWebcam());
    els.file = mk("▤ image…", "feed a still image instead of a live camera",
      () => els.input.click());
    els.qr = mk("▦ test QR", "feed the built-in QR target (no hardware needed)",
      () => useBuiltin());
    els.stop = mk("stop", "stop feeding frames and release the camera", () => stop());

    els.input = document.createElement("input");
    els.input.type = "file";
    els.input.accept = "image/*";
    els.input.style.display = "none";
    els.input.addEventListener("change", (ev) => {
      loadImageFile(ev.target.files[0]);
      ev.target.value = "";       // same file twice in a row must re-trigger
    });
    row.appendChild(els.input);

    els.status = document.createElement("div");
    els.status.className = "camstate";
    els.sub = document.createElement("div");
    els.sub.className = "camsub";

    const wrap = document.createElement("div");
    wrap.className = "camwrap";
    wrap.appendChild(cap);
    const text = document.createElement("div");
    text.className = "camtext";
    text.appendChild(row);
    text.appendChild(els.status);
    text.appendChild(els.sub);
    wrap.appendChild(text);
    panel.appendChild(wrap);

    // Drag-and-drop anywhere on the page, so a still is one gesture away even
    // on a machine with no camera at all.
    const over = (on) => (ev) => {
      ev.preventDefault();
      panel.classList.toggle("dragover", on);
    };
    document.addEventListener("dragover", over(true));
    document.addEventListener("dragleave", over(false));
    document.addEventListener("drop", (ev) => {
      ev.preventDefault();
      panel.classList.remove("dragover");
      const f = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
      if (f) loadImageFile(f);
    });

    window.addEventListener("pagehide", () => { stopPump(); stopStream(); });
    render();
  }

  // ---------- public surface ----------

  window.BaoCam = {
    config: CAM,
    /** Bind to an instantiated emulator (or a mock with the same exports). */
    attach(exports, emuPtr) {
      wasm = exports;
      emu = emuPtr;
      haveFrameAbi = typeof exports.emu_camera_frame === "function";
      haveActiveAbi = typeof exports.emu_camera_active === "function";
      render();
    },
    startWebcam,
    useStill,
    useBuiltin,
    loadImageFile,
    stop,
    pump,                       // exposed so a test can step it deterministically
    get state() { return state; },
    stats: () => ({
      state, source, sourceLabel, pushed, rejected, converted,
      guestActive, haveFrameAbi, haveActiveAbi, bufPtr, bufLen,
    }),
    // Pure helpers, for camtest.html.
    _rgbaToUyvy: rgbaToUyvy,
    _stage: () => stage8,
    _canvas: () => cap,
  };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", build);
  } else {
    build();
  }
})();
