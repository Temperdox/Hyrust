# Blockly 13.5.0, vendored

The booru's search builder (settings page). Copied unchanged from the npm
packages, checked against the registry's sha512 and npm provenance (built by
`.github/workflows/publish.yml` in github.com/RaspberryPiFoundation/blockly):

| file | from |
| --- | --- |
| `blockly_compressed.js` | `blockly@13.5.0` `blockly_compressed.js` |
| `en.js` | `blockly@13.5.0` `msg/en.js` |
| `media/` | `blockly@13.5.0` `media/`, without the `.mp3` sounds (sounds are off) |
| `block-dynamic-connection.js` | `@blockly/block-dynamic-connection@13.5.0` `dist/index.js` |
| `LICENSE` | both packages (Apache-2.0, identical) |

hyrustd builds these into the binary (`crates/hyrust-api/src/booru.rs`) and
serves them under `/vendor/blockly-13.5.0/`, gzipped. To update: download the
new tarballs from registry.npmjs.org, check the integrity hash and
provenance, read the diff, record it in docs/ARCHITECTURE.md, and rename this
folder (the version is in the URL, so browsers never mix versions).
