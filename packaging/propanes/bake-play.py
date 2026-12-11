#!/usr/bin/env python3
"""Prepare a hosted assembly and publish its Play cache inside a portable .sc."""

import argparse
import hashlib
import io
import os
from pathlib import Path
import shutil
import tempfile
import time
from urllib.parse import urlencode, urljoin, urlsplit
from zipfile import ZIP_DEFLATED, ZipFile

from playwright.sync_api import sync_playwright

PART = "cache/play.bin"


def publish(source, saved, output):
    # Preserve the source document, geometry, metadata and other package parts.
    # Save As can rename a design or update its modelling cache.
    with ZipFile(saved) as baked:
        info = baked.getinfo(PART)
        if info.file_size > 32 * 1024 * 1024:
            raise ValueError("Play preparation exceeds its size limit")
        payload = baked.read(info)
        world_part = "cache/play-world.bin"
        world = None
        if world_part in baked.namelist():
            if baked.getinfo(world_part).file_size > 64 << 20:
                raise ValueError("Oversized Play world")
            world = baked.read(world_part)
            if len(world) < 64 or hashlib.sha256(world[64:]).digest() != world[32:64]:
                raise ValueError("Invalid Play world recipe")
        mass_part = "cache/play-mass.bin"
        mass = None
        if mass_part in baked.namelist():
            if baked.getinfo(mass_part).file_size > 1 << 20:
                raise ValueError("Oversized Play mass table")
            mass = baked.read(mass_part)
            if len(mass) < 64 or hashlib.sha256(mass[64:]).digest() != mass[32:64]:
                raise ValueError("Invalid Play mass table")
    if (
        payload[:8] != b"SCPLAY01"
        or hashlib.sha256(payload[:-32]).digest() != payload[-32:]
    ):
        raise ValueError("The browser saved invalid Play preparation")
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as tmp:
        staged = Path(tmp.name)
    try:
        with ZipFile(io.BytesIO(source)) as original, ZipFile(staged, "w") as result:
            result.comment = original.comment
            for item in original.infolist():
                if item.filename not in (PART, mass_part, world_part):
                    with original.open(item) as reader, result.open(
                        item, "w"
                    ) as writer:
                        shutil.copyfileobj(reader, writer)
            result.writestr(PART, payload, compress_type=ZIP_DEFLATED)
            if world is not None:
                result.writestr(world_part, world, compress_type=ZIP_DEFLATED)
            if mass is not None:
                result.writestr(mass_part, mass, compress_type=ZIP_DEFLATED)
        staged.chmod(0o644)
        os.replace(staged, output)
    finally:
        staged.unlink(missing_ok=True)
    return len(payload)


def wait_for(page, expression, seconds):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if page.evaluate(expression):
            return
        time.sleep(0.3)
    raise TimeoutError(f"Timed out waiting for {expression}")


def bake(site, model, output, chromium):
    origin = urlsplit(site)
    url = urlsplit(urljoin(site, model))
    if (origin.scheme, origin.netloc) != (url.scheme, url.netloc):
        raise ValueError("The published design must be on the app's origin")
    if output.suffix != ".sc":
        raise ValueError("The output must be a .sc design")
    with tempfile.TemporaryDirectory() as tmp, sync_playwright() as p:
        context = p.chromium.launch_persistent_context(
            tmp,
            executable_path=chromium,
            service_workers="block",
            viewport={"width": 800, "height": 560},
            args=[
                "--use-gl=angle",
                "--use-angle=swiftshader",
                "--enable-unsafe-swiftshader",
            ],
        )
        page = context.pages[0]
        # Keep the actual source bytes. DevTools can evict a large model response.
        response = context.request.get(url.geturl(), timeout=180000)
        if not response.ok:
            raise ValueError(f"Model download returned HTTP {response.status}")
        source = response.body()
        page.route(
            url.geturl(),
            lambda route: route.fulfill(
                status=200, content_type="application/octet-stream", body=source
            ),
        )
        page.goto(
            site.rstrip("/") + "/?" + urlencode({"webgl": 1, "open": url.geturl()}),
            wait_until="domcontentloaded",
        )
        page.wait_for_function("!!window.solidcraft", timeout=120000)
        wait_for(
            page,
            "async()=> (await solidcraft.execute('component.list',{compact:true})).components?.some(c=>c.bodies>0)",
            900,
        )
        print("Preparing", url.path, flush=True)
        started = time.monotonic()
        page.evaluate("solidcraft.request('ui.start',{command:'play.start'})")
        wait_for(
            page,
            "async()=> (await solidcraft.execute('play.state',{compact:true})).playing",
            900,
        )
        elapsed = round(time.monotonic() - started, 2)
        print(f"Saving prepared design after {elapsed} seconds", flush=True)
        # Let the UI attach the completed preparation before saving the design.
        page.evaluate(
            "new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(()=>resolve(true))))"
        )
        page.evaluate("solidcraft.execute('play.stop',{})")
        with page.expect_download(timeout=180000) as download:
            page.evaluate(
                "solidcraft.execute('file.save_as',{path:'/downloads/prepared.sc'})"
            )
        saved = Path(tmp) / "prepared.sc"
        download.value.save_as(saved)
        size = publish(source, saved, output)
        print(
            f"Published {output} with {size} bytes of preparation. Play took {elapsed} seconds.",
            flush=True,
        )
        context.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site")
    parser.add_argument("model")
    parser.add_argument("output", type=Path)
    parser.add_argument("--chromium")
    opts = parser.parse_args()
    bake(opts.site, opts.model, opts.output, opts.chromium)
