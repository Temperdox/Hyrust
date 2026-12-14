"""Hyrust fingerprint maps for ComfyUI.

Two nodes:

- **Hyrust Fingerprint Map (build)** reads the pictures a Hyrust search
  finds (``source:e621``, ``species:fox``...), looks at each with two CLIP
  vision encoders and sends the results to Hyrust, which keeps the map:

  1. pass one: an aesthetic score (the LAION predictor on CLIP ViT-L/14)
     and the small vector of the IP-Adapter's encoder (CLIP ViT-H/14);
  2. Hyrust ranks the scores into tiers (high 20 %, mid 50 %, low 30 % by
     default) and averages each tag's vectors, per tier where a tier has
     enough pictures;
  3. pass two: the detailed vectors (what an IP-Adapter Plus reads) of the
     most used tags' pictures, which Hyrust sums into the same groups.

  A build that stops (cancelled, ComfyUI restarted) carries on where it was
  when run again with the same settings.

- **Hyrust Fingerprint** gives the fingerprint of some tags at a tier, as
  ``EMBEDS`` for IP-Adapter Plus's "IPAdapter Embeds" node, with its
  negative side (``neg_embeds``: the encoder's view of a blank picture,
  which the builder stores with the map). Wire both, and leave that node's
  clip_vision empty: then no image encoder is loaded while making
  pictures. Loading CLIP-ViT-H beside SDXL fills a 12 GB card, and the
  driver then spills into system memory and a step takes minutes.

The access key is read from the ``HYRUST_ACCESS_KEY`` environment variable
or from ``hyrust-key.txt`` beside this file. The node's own access_key box
also works, but anything typed in a node is saved in the workflow and in
every picture made with it.

Only the standard library, torch, numpy and Pillow (all already in ComfyUI).
"""

import base64
import hashlib
import io
import json
import os
import struct
import time
import urllib.error
import urllib.parse
import urllib.request
from concurrent.futures import ThreadPoolExecutor

import numpy as np
import torch
from PIL import Image, ImageOps

import comfy.model_management
import comfy.utils

HERE = os.path.dirname(os.path.abspath(__file__))
AESTHETIC = os.path.join(HERE, "weights", "aesthetic-v2-l14-linearMSE.safetensors")
# the LAION improved aesthetic predictor (sac+logos+ava1-l14-linearMSE),
# converted from its pickle to safetensors; checked before it is loaded
AESTHETIC_SHA256 = "beb2d27d0086ac6b8d96738591f2d39bc2c3cdd9971e5723742a8eabe7b2fbc5"
TIERS = ["high", "mid", "low", "all"]
KINDS = ["detailed (IP-Adapter Plus)", "pooled (IP-Adapter)"]
CLIP_SIZE = 224


# ---- talking to Hyrust ----

def _key(given):
    given = (given or "").strip()
    if given:
        return given
    env = os.environ.get("HYRUST_ACCESS_KEY", "").strip()
    if env:
        return env
    path = os.path.join(HERE, "hyrust-key.txt")
    if os.path.exists(path):
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    return ""


class Hyrust:
    def __init__(self, url, key):
        url = (url or "").strip().rstrip("/")
        if not url.startswith(("http://", "https://")):
            raise ValueError(f"the Hyrust address must start with http:// or https://, not {url!r}")
        self.base = url + "/api/v1"
        self.key = _key(key)

    def call(self, method, path, body=None, raw=None, content_type=None, timeout=120):
        data, headers = None, {}
        if self.key:
            headers["Hyrust-Access-Key"] = self.key
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        elif raw is not None:
            data = raw
            headers["Content-Type"] = content_type or "application/octet-stream"
        req = urllib.request.Request(self.base + path, data=data, method=method, headers=headers)
        try:
            with urllib.request.urlopen(req, timeout=timeout) as res:
                return res.read(), dict(res.headers)
        except urllib.error.HTTPError as e:
            text = e.read().decode("utf-8", "replace")
            try:
                text = json.loads(text).get("error", text)
            except (ValueError, AttributeError):
                pass
            if e.code in (401, 403):
                raise RuntimeError(f"Hyrust refused the key ({e.code}): {text}. Give a key that may search and import files.") from None
            raise RuntimeError(f"Hyrust answered {e.code} to {method} {path}: {text}") from None
        except urllib.error.URLError as e:
            raise RuntimeError(f"could not reach Hyrust at {self.base}: {e.reason}") from None

    def json(self, method, path, body=None):
        got, _ = self.call(method, path, body=body)
        return json.loads(got) if got else None

    def map_path(self, name):
        return "/fingerprints/" + urllib.parse.quote(name, safe="")


def _f16_base64(t):
    return base64.b64encode(t.detach().to("cpu", torch.float16).contiguous().numpy().astype("<f2").tobytes()).decode()


def _terms(text):
    out = []
    for line in (text or "").replace(",", "\n").splitlines():
        line = line.strip()
        if line:
            out.append(line)
    return out


# ---- looking at pictures ----

def _square(data):
    """A picture as the CLIP encoders see it: its middle square at 224 px."""
    img = Image.open(io.BytesIO(data))
    img.seek(0)
    img = ImageOps.exif_transpose(img)
    if img.mode in ("RGBA", "LA", "P"):
        img = img.convert("RGBA")
        back = Image.new("RGBA", img.size, (255, 255, 255, 255))
        img = Image.alpha_composite(back, img)
    img = img.convert("RGB")
    side = min(img.size)
    left, top = (img.width - side) // 2, (img.height - side) // 2
    img = img.crop((left, top, left + side, top + side)).resize((CLIP_SIZE, CLIP_SIZE), Image.BICUBIC)
    return torch.from_numpy(np.asarray(img, dtype=np.float32) / 255.0)


class Aesthetic(torch.nn.Module):
    """The LAION improved aesthetic predictor: a score of about 1 to 10
    from a CLIP ViT-L/14 picture vector, normalised first."""

    def __init__(self):
        super().__init__()
        self.layers = torch.nn.Sequential(
            torch.nn.Linear(768, 1024), torch.nn.Dropout(0.2),
            torch.nn.Linear(1024, 128), torch.nn.Dropout(0.2),
            torch.nn.Linear(128, 64), torch.nn.Dropout(0.1),
            torch.nn.Linear(64, 16), torch.nn.Linear(16, 1),
        )

    def forward(self, x):
        return self.layers(x)


_aesthetic = None


def _aesthetic_model():
    global _aesthetic
    if _aesthetic is None:
        if not os.path.exists(AESTHETIC):
            raise RuntimeError(f"the aesthetic predictor is missing: put aesthetic-v2-l14-linearMSE.safetensors in {os.path.dirname(AESTHETIC)}")
        with open(AESTHETIC, "rb") as f:
            got = hashlib.sha256(f.read()).hexdigest()
        if got != AESTHETIC_SHA256:
            raise RuntimeError(f"{AESTHETIC} is not the expected file (sha256 {got})")
        model = Aesthetic()
        model.load_state_dict(comfy.utils.load_torch_file(AESTHETIC, safe_load=True))
        _aesthetic = model.eval()
    return _aesthetic


# ---- the nodes ----

class HyrustFingerprintBuilder:
    @classmethod
    def INPUT_TYPES(cls):
        return {
            "required": {
                "clip_vision": ("CLIP_VISION", {"tooltip": "The IP-Adapter's encoder: CLIP-ViT-H-14 for the SDXL vit-h adapters."}),
                "scorer_clip_vision": ("CLIP_VISION", {"tooltip": "CLIP ViT-L/14 (OpenAI), which the aesthetic predictor reads."}),
                "hyrust_url": ("STRING", {"default": "http://127.0.0.1:8787"}),
                "map_name": ("STRING", {"default": "e621"}),
                "tags": ("STRING", {"default": "source:e621", "multiline": True, "tooltip": "Search terms, one a line or comma separated: the pictures the map is made of."}),
                "min_short_side": ("INT", {"default": 512, "min": 0, "max": 8192, "tooltip": "Pictures smaller than this on their short side are left out."}),
                "min_group": ("INT", {"default": 20, "min": 1, "max": 100000, "tooltip": "A tag's tier needs this many pictures, or it uses the tag's average over all tiers."}),
                "detailed_tags": ("INT", {"default": 500, "min": 0, "max": 100000, "tooltip": "How many of the most used tags also get the detailed fingerprint (IP-Adapter Plus)."}),
                "high_percent": ("FLOAT", {"default": 20.0, "min": 0.0, "max": 100.0, "step": 1.0}),
                "low_percent": ("FLOAT", {"default": 30.0, "min": 0.0, "max": 100.0, "step": 1.0}),
                "batch_size": ("INT", {"default": 16, "min": 1, "max": 128}),
                "start_over": ("BOOLEAN", {"default": False, "tooltip": "Make the map again from nothing instead of carrying on."}),
            },
            "optional": {
                "access_key": ("STRING", {"default": "", "tooltip": "Better left empty: HYRUST_ACCESS_KEY or hyrust-key.txt beside the node. Typed here it is saved in the workflow and every picture."}),
            },
        }

    RETURN_TYPES = ("STRING",)
    RETURN_NAMES = ("summary",)
    FUNCTION = "build"
    OUTPUT_NODE = True
    CATEGORY = "Hyrust"
    DESCRIPTION = "Builds a fingerprint map in Hyrust from a search: per tag and quality tier, the average of what the pictures look like to the IP-Adapter's encoder."

    @classmethod
    def IS_CHANGED(cls, **_):
        # always look: a map carries on where it was, so a finished one is quick
        return float("nan")

    def build(self, clip_vision, scorer_clip_vision, hyrust_url, map_name, tags, min_short_side, min_group, detailed_tags, high_percent, low_percent, batch_size, start_over, access_key=""):
        h = Hyrust(hyrust_url, access_key)
        name = map_name.strip()
        terms = _terms(tags)
        if not name or not terms:
            raise ValueError("the map needs a name and at least one search term")
        settings = {"min_short_side": min_short_side, "min_group": min_group, "detailed_tags": detailed_tags, "high_percent": float(high_percent), "low_percent": float(low_percent)}
        path = h.map_path(name)
        existing = None
        if not start_over:
            try:
                existing = h.json("GET", path)
            except RuntimeError:
                existing = None
        same = existing and existing["terms"] == terms and all(abs(float(existing["settings"][k]) - float(v)) < 1e-6 for k, v in settings.items())
        if not same:
            existing = h.json("POST", "/fingerprints", {"name": name, "terms": terms, "settings": settings, "encoder": "CLIP-ViT-H-14 (ComfyUI clip_vision)", "scorer": "LAION improved aesthetic predictor v2, CLIP ViT-L/14"})
            print(f"[hyrust] fingerprint map {name!r}: {existing['files']} pictures")
        else:
            print(f"[hyrust] fingerprint map {name!r}: carrying on ({existing['stage']})")
        scorer = _aesthetic_model()
        # the negative side for IP-Adapter Plus: the encoder's view of a
        # blank picture, so making pictures needs no encoder loaded
        blank = clip_vision.encode_image(torch.zeros([1, CLIP_SIZE, CLIP_SIZE, 3]), crop=False)["penultimate_hidden_states"][0]
        raw = blank.detach().to("cpu", torch.float16).contiguous().numpy().astype("<f2").tobytes()
        h.call("POST", f"{path}/uncond?tokens={blank.shape[-2]}&width={blank.shape[-1]}", raw=raw)
        bar, stage, started = None, None, time.time()
        pool = ThreadPoolExecutor(max_workers=8)
        try:
            while True:
                comfy.model_management.throw_exception_if_processing_interrupted()
                nxt = h.json("GET", f"{path}/next?limit={batch_size}")
                if nxt["stage"] != stage:
                    stage = nxt["stage"]
                    bar = comfy.utils.ProgressBar(max(1, nxt["left"])) if nxt["left"] else None
                    if stage != "done":
                        print(f"[hyrust] {stage}: {nxt['left']} pictures")
                if stage == "done" or not nxt["files"]:
                    break
                files = nxt["files"]
                fetched = list(pool.map(lambda f: self._fetch(h, f["id"]), files))
                good = [(f, img) for f, img in zip(files, fetched) if img is not None]
                bad = [f["id"] for f, img in zip(files, fetched) if img is None]
                if stage == "scoring":
                    items = []
                    if good:
                        batch = torch.stack([img for _, img in good])
                        out = clip_vision.encode_image(batch, crop=False)
                        seen = scorer_clip_vision.encode_image(batch, crop=False)["image_embeds"].float().cpu()
                        seen = seen / seen.norm(dim=-1, keepdim=True)
                        with torch.no_grad():
                            scores = scorer(seen).squeeze(-1)
                        for (f, _), vec, score in zip(good, out["image_embeds"], scores):
                            items.append({"id": f["id"], "score": float(score), "vector": _f16_base64(vec)})
                    h.json("POST", f"{path}/scores", {"items": items, "skipped": bad})
                else:
                    if bad:
                        raise RuntimeError(f"pictures {bad} could be read in pass one but not now")
                    batch = torch.stack([img for _, img in good])
                    hidden = clip_vision.encode_image(batch, crop=False)["penultimate_hidden_states"]
                    for (f, _), states in zip(good, hidden):
                        tokens, width = states.shape[-2], states.shape[-1]
                        raw = states.detach().to("cpu", torch.float16).contiguous().numpy().astype("<f2").tobytes()
                        h.call("POST", f"{path}/detail/{f['id']}?tokens={tokens}&width={width}", raw=raw)
                if bar:
                    bar.update(len(files))
        finally:
            pool.shutdown(wait=False)
        info = h.json("GET", path)
        took = time.time() - started
        summary = (
            f"map {info['name']!r}: {info['files']} pictures ({info['skipped']} would not read), "
            f"{info['tags']} tags, {info['detailed_tags']} with the detailed fingerprint; "
            f"high from score {info['high_from']}, mid from {info['mid_from']}; {info['stage']} in {took:.0f} s"
        )
        print("[hyrust] " + summary)
        return {"ui": {"text": [summary]}, "result": (summary,)}

    @staticmethod
    def _fetch(h, file_id):
        try:
            data, _ = h.call("GET", f"/files/{file_id}/content", timeout=300)
            return _square(data)
        except (OSError, ValueError, RuntimeError, Image.DecompressionBombError) as e:
            print(f"[hyrust] file {file_id}: {e}")
            return None


class HyrustFingerprint:
    @classmethod
    def INPUT_TYPES(cls):
        return {
            "required": {
                "hyrust_url": ("STRING", {"default": "http://127.0.0.1:8787"}),
                "map_name": ("STRING", {"default": "e621"}),
                "tags": ("STRING", {"default": "", "multiline": True, "tooltip": "Tags, one a line or comma separated: their fingerprints are averaged. A tag not in the map is left out."}),
                "tier": (TIERS, {"default": "high"}),
                "kind": (KINDS, {"default": KINDS[0], "tooltip": "Detailed for IP-Adapter Plus models, pooled for the plain ones. Only the most used tags have a detailed one."}),
                "rescale": ("BOOLEAN", {"default": True, "tooltip": "Give the average the length of a real picture's vectors. A plain average of many pictures is short, which the IP-Adapter reads as a faint, washed-out picture."}),
            },
            "optional": {
                "access_key": ("STRING", {"default": ""}),
            },
        }

    RETURN_TYPES = ("EMBEDS", "EMBEDS", "STRING")
    RETURN_NAMES = ("embeds", "neg_embeds", "used")
    FUNCTION = "load"
    CATEGORY = "Hyrust"
    DESCRIPTION = "The fingerprint of some tags at a quality tier from a Hyrust map, for IPAdapter Embeds (pos_embed)."

    @classmethod
    def IS_CHANGED(cls, hyrust_url, map_name, tags, tier, kind, rescale=True, access_key=""):
        # the same inputs give the same fingerprint until the map is rebuilt
        try:
            h = Hyrust(hyrust_url, access_key)
            info = h.json("GET", h.map_path(map_name.strip()))
            return f"{info['id']}:{info['stage']}:{info['detailed']}:{tags}:{tier}:{kind}:{rescale}"
        except Exception:  # noqa: BLE001 - asked again when it runs
            return float("nan")

    def load(self, hyrust_url, map_name, tags, tier, kind, rescale=True, access_key=""):
        h = Hyrust(hyrust_url, access_key)
        wanted = _terms(tags)
        if not wanted:
            raise ValueError("give at least one tag")
        which = "detailed" if kind.startswith("detailed") else "pooled"
        q = urllib.parse.urlencode({"tags": ",".join(wanted), "tier": tier, "kind": which, "rescale": "true" if rescale else "false"})
        path = h.map_path(map_name.strip())
        embeds, headers = self._tensor(h, f"{path}/embed?{q}")
        neg, _ = self._tensor(h, f"{path}/uncond?kind={which}")
        shape = list(embeds.shape)
        used = [urllib.parse.unquote_plus(x) for x in headers.get("x-used", "").split(",") if x]
        missing = [urllib.parse.unquote_plus(x) for x in headers.get("x-missing", "").split(",") if x]
        text = "used " + ", ".join(used)
        if missing:
            text += "; not in the map: " + ", ".join(missing)
        print(f"[hyrust] fingerprint {shape}: {text}")
        return {"ui": {"text": [text]}, "result": (embeds, neg, text)}

    @staticmethod
    def _tensor(h, path):
        data, headers = h.call("GET", path)
        headers = {k.lower(): v for k, v in headers.items()}
        shape = [int(x) for x in headers["x-shape"].split(",")]
        return torch.from_numpy(np.frombuffer(data, dtype="<f2").astype(np.float32).copy()).reshape(shape), headers


NODE_CLASS_MAPPINGS = {
    "HyrustFingerprintBuilder": HyrustFingerprintBuilder,
    "HyrustFingerprint": HyrustFingerprint,
}

NODE_DISPLAY_NAME_MAPPINGS = {
    "HyrustFingerprintBuilder": "Hyrust Fingerprint Map (build)",
    "HyrustFingerprint": "Hyrust Fingerprint",
}
