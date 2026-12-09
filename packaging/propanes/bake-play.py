#!/usr/bin/env python3
"""Publish the current web build's fitted moving colliders and mass records beside a hosted model."""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import struct
import tempfile
import time
from urllib.parse import urlencode, urljoin, urlsplit

from playwright.sync_api import sync_playwright

# Observe the existing compute-worker protocol during a publisher's real Play run.
# A mass request batches length-prefixed native solids. Each result is independent.
CAPTURE = """
window.playBake = { pending: [], entries: new Map() };
// Split a worker's JSON array without re-encoding any measured floats.
function massValues(bytes) {
  const out = []; let start = 1, depth = 0, quoted = false, escaped = false;
  for (let i = 1; i < bytes.length; ++i) {
    const c = bytes[i];
    if (quoted) {
      if (escaped) escaped = false;
      else if (c === 92) escaped = true;
      else if (c === 34) quoted = false;
    } else if (c === 34) quoted = true;
    else if (depth === 0 && (c === 44 || c === 93)) {
      out.push(bytes.slice(start,i)); start = i + 1;
    } else if (c === 123 || c === 91) ++depth;
    else if (c === 125 || c === 93) --depth;
  }
  return out;
}
const NativeWorker = window.Worker;
window.Worker = class extends NativeWorker {
  constructor(...args) {
    super(...args);
    this.jobs = new Map();
    this.addEventListener('message', ({data}) => {
      if (!(data instanceof Uint8Array) || ![9, 11].includes(data[4])) return;
      const id = new DataView(data.buffer, data.byteOffset).getBigUint64(5, true);
      const job = this.jobs.get(id);
      if (!job) return;
      this.jobs.delete(id);
      playBake.pending.push((async () => {
        const outputs = data[4] === 9 ? [data.subarray(13)] :
          massValues(data.subarray(13));
        const keys = await job;
        if (keys.length !== outputs.length) throw Error('Incomplete physics result');
        for (const [i, digest] of keys.entries()) {
          const key = Array.from(digest, x => x.toString(16).padStart(2,'0')).join('');
          playBake.entries.set(key, outputs[i]);
        }
      })());
    });
  }
  postMessage(msg,...args) {
    if (msg instanceof Uint8Array && [8,10].includes(msg[4])) {
      const view = new DataView(msg.buffer, msg.byteOffset, msg.byteLength);
      const records = [];
      if (msg[4] === 8) records.push(msg.subarray(13));
      else for (let p=13; p<msg.length;) {
        const n = view.getUint32(p,true); p+=4;
        records.push(msg.subarray(p,p+n)); p+=n;
      }
      this.jobs.set(view.getBigUint64(5,true), Promise.all(records.map(async r => {
        const input = new Uint8Array(r.length+1); input[0]=msg[4]; input.set(r,1);
        return new Uint8Array(await crypto.subtle.digest('SHA-256',input));
      })));
    }
    return super.postMessage(msg,...args);
  }
};
void 0;
"""


def wait_for_result(page, expression, seconds, failure):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if page.evaluate(expression):
            return
        time.sleep(0.3)
    raise TimeoutError(failure)


def bake(site, model, output, chromium):
    origin = urlsplit(site)
    url = urlsplit(urljoin(site, model))
    if (origin.scheme, origin.netloc) != (url.scheme, url.netloc):
        raise ValueError("The published model must be on the app's origin")
    with tempfile.TemporaryDirectory() as profile, sync_playwright() as p:
        context = p.chromium.launch_persistent_context(
            profile,
            viewport={"width": 800, "height": 560},
            executable_path=chromium,
            args=[
                "--use-gl=angle",
                "--use-angle=swiftshader",
                "--enable-unsafe-swiftshader",
            ],
        )
        page = context.pages[0] if context.pages else context.new_page()
        # Bypass only the optional preparation download during republishing.
        page.add_init_script("""const fetchModel = window.fetch.bind(window);
            window.fetch = (input, init) => {
                const url = new URL(input instanceof Request ? input.url : input, location.href);
                if (url.origin === location.origin && url.pathname.endsWith('.sc.play'))
                    return Promise.resolve(new Response(null, {status: 404}));
                return fetchModel(input, init);
            };""")
        page.goto(
            site.rstrip("/") + "/?" + urlencode({"webgl": 1, "open": url.geturl()}),
            wait_until="domcontentloaded",
        )
        # Wait for the linked design's open operation before starting Play.
        page.wait_for_function("!!window.solidcraft", timeout=120000)
        wait_for_result(
            page,
            "async()=> (await solidcraft.execute('component.list',{compact:true})).components?.some(c => c.bodies > 0)",
            900,
            "The linked design did not open with any bodies",
        )
        build = (
            page.locator('link[rel="modulepreload"][href*="solidcraft-web"]')
            .first.get_attribute("href")
            .split("/")[-1]
        )
        print("Preparing", url.path, "with", build, flush=True)
        page.evaluate(CAPTURE)
        started = time.monotonic()
        page.evaluate("solidcraft.request('ui.start',{command:'play.start'})")
        wait_for_result(
            page,
            "async()=> (await solidcraft.execute('play.state',{compact:true})).playing",
            900,
            "The published model did not enter Play",
        )
        elapsed = round(time.monotonic() - started, 2)
        page.evaluate("solidcraft.execute('play.stop',{})")
        page.evaluate("Promise.all(playBake.pending).then(()=>true)")
        keys = page.evaluate("Array.from(playBake.entries.keys()).sort()")
        if not keys or len(keys) > 16384:
            raise ValueError(f"Unexpected number of baked entries: {len(keys)}")
        blob = bytearray(
            b"SCPLAY01"
            + hashlib.sha256(build.encode()).digest()
            + struct.pack("<I", len(keys))
        )
        for start in range(0, len(keys), 128):
            part = keys[start : start + 128]
            values = page.evaluate(
                """keys=>keys.map(k=>{
                const b=playBake.entries.get(k); let s='';
                for(let i=0;i<b.length;i+=8192)s+=String.fromCharCode(...b.subarray(i,i+8192));
                return btoa(s);
            })""",
                part,
            )
            for key, value in zip(part, values, strict=True):
                data = base64.b64decode(value, validate=True)
                if not 0 < len(data) <= 1024 * 1024:
                    raise ValueError("Invalid preparation record size")
                blob.extend(bytes.fromhex(key) + struct.pack("<I", len(data)) + data)
                if len(blob) + 32 > 32 * 1024 * 1024:
                    raise ValueError("Preparation pack exceeds its size limit")
        blob.extend(hashlib.sha256(blob).digest())
        context.close()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as tmp:
        tmp.write(blob)
    Path(tmp.name).chmod(0o644)
    Path(tmp.name).replace(output)
    print(
        json.dumps(
            {
                "prepare_seconds": elapsed,
                "entries": len(keys),
                "bytes": len(blob),
                "build": build,
                "output": str(output),
            }
        ),
        flush=True,
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site")
    parser.add_argument("model")
    parser.add_argument("output", type=Path)
    parser.add_argument("--chromium")
    opts = parser.parse_args()
    bake(opts.site, opts.model, opts.output, opts.chromium)
