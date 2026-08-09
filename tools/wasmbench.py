#!/usr/bin/env python3
"""Drive web/bench.html and collect the result.

Serves `web/` (the bench page needs http:// — `fetch()` of the .wasm and the
firmware blobs is blocked on file:// URLs) and accepts the JSON the page POSTs
back when it finishes, so a browser run produces a number on stdout instead of
one you have to read off the screen.

    # print the URL and wait for you to open it
    python3 tools/wasmbench.py

    # let the script drive a browser itself
    python3 tools/wasmbench.py --browser /snap/bin/firefox --headless

    # compare two modules (copy the old build in as web/base.wasm first)
    python3 tools/wasmbench.py --wasm base.wasm --tag before
    python3 tools/wasmbench.py --wasm baomulator.wasm --tag after

Results are appended to `bench-results.jsonl` in the repo root unless
--no-record is given, so an A/B is just two runs and a diff.
"""

import argparse
import http.server
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.parse

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WEB = os.path.join(ROOT, "web")

result_box = []
done = threading.Event()
VERBOSE = False


class Handler(http.server.SimpleHTTPRequestHandler):
    def __init__(self, *a, **kw):
        super().__init__(*a, directory=WEB, **kw)

    def do_POST(self):
        if self.path.split("?")[0] != "/bench-result":
            self.send_error(404)
            return
        n = int(self.headers.get("content-length", 0))
        body = self.rfile.read(n)
        self.send_response(204)
        self.end_headers()
        try:
            result_box.append(json.loads(body))
        except Exception as e:  # keep the server alive; report and move on
            result_box.append({"error": f"bad result payload: {e}"})
        done.set()

    def end_headers(self):
        # Never let the browser reuse a stale .wasm between A/B runs.
        self.send_header("Cache-Control", "no-store")
        super().end_headers()

    def log_message(self, fmt, *a):
        # Quiet by default, but a run that never posts a result is almost
        # always a browser that never fetched the page — so make the request
        # log available rather than guessing.
        if VERBOSE:
            sys.stderr.write("  http: " + (fmt % a) + "\n")
            sys.stderr.flush()


def summarize(r, tag):
    if "error" in r and "mipsOverall" not in r:
        print(f"FAILED: {r['error']}")
        return
    if r.get("camtest"):            # web/camtest.html
        print()
        print("=== camera path self-test ===")
        for t in r.get("tests", []):
            mark = "SKIP" if t["ok"] == "skip" else ("ok  " if t["ok"] else "FAIL")
            print(f"  [{mark}] {t['name']}" + (f"   ({t['info']})" if t.get("info") else ""))
        print(f"  {r['pass']} passed, {r['fail']} failed, {r['skip']} skipped")
        print(f"  secure context: {r.get('isSecureContext')} at {r.get('origin')}")
        print(f"  UA              {r['ua']}")
        return
    if "mipsOverall" not in r:      # a --page that reports something else
        print(json.dumps(r, indent=2)[:4000])
        return
    print()
    print(f"=== browser wasm throughput{f' [{tag}]' if tag else ''} ===")
    print(f"  module              {r['wasm']}  ({r['wasmBytes']:,} B)")
    print(f"  throughput          {r['mipsOverall']:.2f} MIPS "
          f"over {r['insns']:,} instructions")
    print(f"  steady state        {r['mipsSteady']:.2f} MIPS (median 1M-insn slice)")
    print(f"  first slice (cold)  {r['mipsFirstSlice']:.2f} MIPS")
    print(f"  time in emu_run     {r['msInEmuRun']/1000:.2f} s")
    print(f"  instantiate         {r['instantiateMs']:.1f} ms")
    print(f"  linear memory       {r['heapBytes']/1048576:.1f} MiB")
    if r.get("blocks"):
        print(f"  block entries       {r['blocks']:,} "
              f"({(r['warmup']+r['insns'])/r['blocks']:.1f} insns/entry), "
              f"{r['builds']:,} builds, {r['codeInval']:,} invalidations")
    if r.get("allRepsMips") and len(r["allRepsMips"]) > 1:
        print("  all reps            " +
              ", ".join(f"{m:.2f}" for m in r["allRepsMips"]))
    print(f"  UA                  {r['ua']}")
    print("  console tail:")
    for line in r.get("consoleTail", "").splitlines()[-12:]:
        print("    | " + line)


FF_PREFS = """\
// Headless Firefox's software compositor fails to map a default framebuffer
// unless it is given an explicit size and told not to try the GPU; without
// these the browser starts, prints "RenderCompositorSWGL failed mapping
// default framebuffer", and then never loads the page at all.
user_pref("gfx.webrender.software", true);
user_pref("gfx.webrender.all", false);
user_pref("layers.acceleration.disabled", true);
// Keep first-run machinery out of the measurement.
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.startup.homepage_override.mstone", "ignore");
user_pref("datareporting.policy.dataSubmissionEnabled", false);
user_pref("toolkit.telemetry.reportingpolicy.firstRun", false);
user_pref("app.update.enabled", false);
user_pref("browser.sessionstore.resume_from_crash", false);
"""

# A headless browser has no webcam. Both engines can synthesise one (an
# animated test pattern) and auto-grant the permission prompt, which is what
# web/camtest.html needs to exercise getUserMedia for real.
FF_FAKE_CAM_PREFS = """\
user_pref("media.navigator.streams.fake", true);
user_pref("media.navigator.permission.disabled", true);
"""


def browser_cmd(args, url):
    """Build the launch command. Firefox needs a dedicated profile and the
    headless-compositor workaround above; anything else is launched plainly."""
    env = dict(os.environ)
    base = os.path.basename(args.browser)
    if "firefox" in base:
        # A snap-confined Firefox cannot read dot-directories under $HOME, so a
        # profile at ~/.baomulator-* makes it hang at startup with no output.
        # Its own SNAP_USER_COMMON is always readable; fall back to a plain
        # (non-hidden) directory for a deb/tarball Firefox.
        snap_common = os.path.expanduser("~/snap/firefox/common")
        home = snap_common if os.path.isdir(snap_common) else os.path.expanduser("~")
        # Per-port profile: a Firefox left behind by an interrupted run keeps
        # the profile lock, and the next launch then blocks forever with no
        # output at all rather than reporting the contention.
        prof = os.path.join(home, f"baomulator-benchprofile-{args.port}")
        # Always start from a brand-new profile. A Firefox that was killed at
        # the end of the previous run leaves the profile in a state where the
        # next launch neither loads the page nor prints anything — it just
        # sits there. A fresh profile is also the cleaner benchmark: no
        # carried-over HTTP or wasm code cache.
        shutil.rmtree(prof, ignore_errors=True)
        os.makedirs(prof, exist_ok=True)
        with open(os.path.join(prof, "user.js"), "w") as f:
            f.write(FF_PREFS + (FF_FAKE_CAM_PREFS if args.fake_webcam else ""))
        cmd = [args.browser]
        if args.headless:
            cmd.append("--headless")
            env["MOZ_HEADLESS"] = "1"
            env["MOZ_HEADLESS_WIDTH"] = "1280"
            env["MOZ_HEADLESS_HEIGHT"] = "1024"
            env["MOZ_ACCELERATED"] = "0"
            env["LIBGL_ALWAYS_SOFTWARE"] = "1"
            if args.no_content_sandbox:
                # Last resort if the content process will not start in this
                # container/VM. Off by default — it turns off a browser
                # security boundary for the sake of a benchmark.
                env["MOZ_DISABLE_CONTENT_SANDBOX"] = "1"
        cmd += ["--new-instance", "--no-remote", "--profile", prof,
                "--window-size", "1280,1024", url]
        return cmd, env
    cmd = [args.browser]
    if args.fake_webcam:
        cmd += ["--use-fake-device-for-media-stream",
                "--use-fake-ui-for-media-stream"]
    if args.headless:
        # Chrome/Chromium spelling; harmless for anything that ignores it.
        cmd += ["--headless=new", "--disable-gpu",
                "--user-data-dir=" +
                os.path.join(os.path.expanduser("~"), ".baomulator-benchchrome")]
    cmd.append(url)
    return cmd, env


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=8123)
    ap.add_argument("--wasm", default="baomulator.wasm",
                    help="module to benchmark, relative to web/")
    ap.add_argument("--insns", type=int, default=200_000_000)
    ap.add_argument("--warmup", type=int, default=100_000_000)
    ap.add_argument("--reps", type=int, default=1)
    ap.add_argument("--tag", default="", help="label for the record line")
    ap.add_argument("--page", default="bench.html",
                    help="page to open; anything that POSTs JSON to "
                         "/bench-result works, not just the benchmark")
    ap.add_argument("--browser", default="",
                    help="browser binary to launch (e.g. /snap/bin/firefox)")
    ap.add_argument("--headless", action="store_true",
                    help="pass --headless to the browser")
    ap.add_argument("--fake-webcam", action="store_true",
                    help="give the browser a synthetic webcam and auto-grant "
                         "the permission prompt (for --page camtest.html)")
    ap.add_argument("--timeout", type=int, default=1800)
    ap.add_argument("--no-content-sandbox", action="store_true",
                    help="set MOZ_DISABLE_CONTENT_SANDBOX; only if the browser "
                         "will not start otherwise")
    ap.add_argument("--browser-log", default="",
                    help="capture the browser's stdout/stderr to this file")
    ap.add_argument("--no-record", action="store_true")
    ap.add_argument("-v", "--verbose", action="store_true",
                    help="log every HTTP request the browser makes")
    args = ap.parse_args()
    global VERBOSE
    VERBOSE = args.verbose

    if not os.path.exists(os.path.join(WEB, args.wasm)):
        sys.exit(f"no such module: web/{args.wasm} (run ./build.sh?)")
    if not os.path.exists(os.path.join(WEB, "fw", "manifest.json")):
        sys.exit("web/fw/manifest.json missing — run ./build.sh first")

    srv = http.server.ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    threading.Thread(target=srv.serve_forever, daemon=True).start()

    q = urllib.parse.urlencode({
        "auto": 1, "wasm": args.wasm, "insns": args.insns,
        "warmup": args.warmup, "reps": args.reps, "post": "/bench-result",
    })
    url = f"http://127.0.0.1:{args.port}/{args.page}?{q}"

    proc = None
    if args.browser:
        cmd, env = browser_cmd(args, url)
        print("launching:", " ".join(cmd))
        sink = open(args.browser_log, "w") if args.browser_log \
            else subprocess.DEVNULL
        # Own process group so the whole browser tree dies with the run;
        # a survivor would hold the profile lock and wedge the next launch.
        proc = subprocess.Popen(cmd, env=env, stdout=sink,
                                stderr=subprocess.STDOUT if args.browser_log
                                else subprocess.DEVNULL,
                                start_new_session=True)
    else:
        print("Open this URL in the browser you want to measure:\n")
        print("   " + url + "\n")
        print("(or open http://127.0.0.1:%d/bench.html and press Run)" % args.port)
    print("waiting for the result…", flush=True)

    t0 = time.time()
    ok = done.wait(args.timeout)
    if proc:
        try:
            os.killpg(os.getpgid(proc.pid), signal.SIGTERM)
        except OSError:
            proc.terminate()
        try:
            proc.wait(10)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(os.getpgid(proc.pid), signal.SIGKILL)
            except OSError:
                proc.kill()
    if not ok:
        sys.exit(f"timed out after {args.timeout}s with no result posted")

    r = result_box[0]
    summarize(r, args.tag)
    if not args.no_record:
        r["tag"] = args.tag
        r["when"] = time.strftime("%Y-%m-%dT%H:%M:%S")
        r.pop("sliceMips", None)  # keep the record line readable
        with open(os.path.join(ROOT, "bench-results.jsonl"), "a") as f:
            f.write(json.dumps(r) + "\n")
        print("\nrecorded in bench-results.jsonl")
    print(f"(elapsed {time.time()-t0:.0f}s)")


if __name__ == "__main__":
    main()
