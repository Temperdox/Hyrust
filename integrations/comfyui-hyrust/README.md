# Hyrust nodes for ComfyUI: fingerprint maps

A fingerprint map is what the pictures under each tag look like to an
image encoder, averaged by tag and by quality tier. Fed to an IP-Adapter
next to the prompt, a tag's fingerprint nudges a picture toward what the
library's pictures with that tag look like. That helps most for rare tags
the checkpoint barely knows.

ComfyUI does the looking, on its own GPU. Hyrust keeps the map and does
the sums (`crates/hyrust-library/src/fingerprints.rs`).

## How a map is built

1. **The pictures.** These are the ones a Hyrust search finds, such as
   `source:e621`. Videos are left out, and so are pictures whose short side
   is under 512 px.
2. **Pass one.** Each picture is cropped to its middle square and given an
   aesthetic score by the LAION improved aesthetic predictor (on CLIP
   ViT-L/14). It also gets its small vector from the IP-Adapter's encoder
   (CLIP ViT-H/14).
3. **Tiers.** Hyrust ranks the scores. The top 20 % is the high tier, the
   next 50 % is mid and the bottom 30 % is low. Ranking by percentile, not
   by fixed scores, keeps the tiers balanced however the scores drift.
4. **Averages.** Each tag gets an average over all its pictures (`all`).
   Each tier with at least 20 of the tag's pictures also gets its own.
   Asking for a tier a tag doesn't have gives its `all`.
5. **Pass two.** The 500 most used tags also get the detailed fingerprint,
   which is what an IP-Adapter **Plus** reads (257 × 1280 per picture).
   Each picture is sent once, however many groups it's in.

Every number above is a setting on the builder node. A build that stops
because it was cancelled or ComfyUI restarted carries on where it was when
it's run again with the same settings. `start_over` makes the map from
nothing.

## What it needs

Everything goes into SwarmUI's `Models` folder (ComfyUI's `models` works
too):

| File | Folder | From |
|---|---|---|
| `CLIP-ViT-H-14-laion2B-s32B-b79K.safetensors` | `clip_vision` | `h94/IP-Adapter`, `models/image_encoder/model.safetensors` |
| `clip-vit-large-patch14.safetensors` | `clip_vision` | `openai/clip-vit-large-patch14`, `model.safetensors` |
| `ip-adapter-plus_sdxl_vit-h.safetensors` | `ipadapter` | `h94/IP-Adapter`, `sdxl_models/` |
| `ip-adapter_sdxl_vit-h.safetensors` | `ipadapter` | the same (for `pooled` fingerprints) |

It also needs these nodes:

- **IP-Adapter Plus**, `cubiq/ComfyUI_IPAdapter_plus`.
- **The aesthetic predictor** at
  `weights/aesthetic-v2-l14-linearMSE.safetensors` beside this file. It is
  `sac+logos+ava1-l14-linearMSE.pth` from
  `christophschuhmann/improved-aesthetic-predictor`, loaded once with
  `torch.load(..., weights_only=True)` and saved as safetensors. The node
  checks its SHA-256 before loading it.

The IP-Adapters are for SDXL checkpoints (Illustrious, Pony...).

## The key

The nodes need a Hyrust access key that may search for and fetch files.
Building a map also needs import permission. Put the key in the
`HYRUST_ACCESS_KEY` environment variable, or in `hyrust-key.txt` beside
this file. Git ignores that file.

The nodes also have an `access_key` box, but anything typed into a node is
saved in the workflow and in every picture made with it.

## Making pictures with a fingerprint

```
Hyrust Fingerprint ── embeds ──────► IPAdapter Embeds (pos_embed)
                   └─ neg_embeds ──► IPAdapter Embeds (neg_embed)
IPAdapter Model Loader ────────────► IPAdapter Embeds (ipadapter)
checkpoint MODEL ──────────────────► IPAdapter Embeds (model) ──► KSampler
```

Leave IPAdapter Embeds' `clip_vision` input **empty**. The builder stores
the encoder's view of a blank picture with the map, and Hyrust Fingerprint
hands it out as `neg_embeds`. So no image encoder is loaded while making
pictures.

On a 12 GB card this is the difference between a working setup and a stuck
one. SDXL plus the 2.5 GB ViT-H encoder doesn't fit, so the driver spills
into system memory and a single step takes minutes. Without the encoder an
image took 20–26 s in testing.

What the first test on the e926 test library showed, with Illustrious XL,
one seed and the detailed fingerprint of `species:canine, fur, solo`:

- **Weight around 0.3 works.** The picture keeps its composition and takes
  on the set's look: fur detail, clothing, palette.
- **At 0.6 and above it washes out.** An average of many pictures is a
  generic "mean picture", and it pulls everything toward a pale, low
  contrast blur.
- **`rescale` changed little.** It gives each token the length a real
  picture's has (a plain average is shorter). It's on by default.
- **The high tier came out more coherent than the low one** at the same
  weight, so the tiers do carry something.

To compare with and without a fingerprint, run the same seed both ways:
`examples/generate-plain-same-seed.json` and
`examples/generate-with-fingerprint.json`.

## Examples

These are in ComfyUI's API format. Open them with ComfyUI's
*Workflow → Open*, or queue them through its `/prompt` API.

- `build-fingerprint-map.json` builds a map named `e621` from `source:e621`.
- `generate-with-fingerprint.json` and `generate-plain-same-seed.json`
  generate one seed with and without the fingerprint.

## Hyrust's side

| Route (`/api/v1`) | What |
|---|---|
| `GET /fingerprints` | every map |
| `POST /fingerprints` | make one from a search (`name`, `terms`, `settings`); one of the same name is replaced |
| `GET /fingerprints/{name or id}` | how far it has got |
| `GET …/next?limit=` | the pictures to do next; asking moves the map on when a pass is done |
| `POST …/scores` | pass one: `{items: [{id, score, vector}], skipped}`; vectors are little-endian f16 in base64 |
| `POST …/detail/{file}?tokens=&width=` | pass two: one picture's detailed vector, raw f16 |
| `POST …/uncond?tokens=&width=`, `GET …/uncond?kind=` | the blank picture's vectors, the negative side |
| `GET …/tags` | the tags, how many pictures each has per tier, which are detailed |
| `GET …/embed?tags=a,b&tier=high&kind=detailed&rescale=true` | the fingerprint: raw f16, shape in `x-shape`, what was used in `x-used`, tags not in the map in `x-missing` |
| `GET …/file?kind=pooled\|detailed` | the whole map as a safetensors file |
| `DELETE /fingerprints/{name or id}` | remove it |

A map is stored in `fingerprints/<id>/` under the library folder, beside
the database and not in it. While pass two runs, the server holds about
1.3 MB of memory per detailed group, whatever the number of pictures. That
is up to 2.6 GB for 500 detailed tags with all four groups each.
