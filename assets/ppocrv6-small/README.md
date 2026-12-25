# PP-OCRv6 Small

ReTalk uses these Apache 2.0 models for local OCR. Packaged builds read the
verified files in `ocr-models/ppocrv6-small/` next to the executable or in
`/usr/share/retalk/ocr-models/ppocrv6-small/` on Linux. No weights are compiled
into the executable. The fallback cache is in the following per-user directory.

- Linux: `$XDG_DATA_HOME/ocr-models/ppocrv6-small/`, normally
  `~/.local/share/ocr-models/ppocrv6-small/`
- Windows: `%LOCALAPPDATA%\ocr-models\ppocrv6-small\`

ReTalk checks all three file sizes and SHA-256 digests locally. If needed it
locks `.download.lock`, downloads only the pinned public assets and atomically
renames verified files into the cache. For offline use, place the complete set
in one of the locations above and set `RETALK_OCR_OFFLINE=1`. Run
`retalk --check` or `check.cmd` to verify the installation.

The ONNX files are unchanged copies of the upstream `inference.onnx` files.

- [Text detector](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/tree/28fe5895c24fd108c19eb3e8479f4ab385fbfc62)
- [Text recognizer and character dictionary](https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/tree/b8f84f0b80c529de40b4fbb3544b84fa7233a513)

To recreate `keys.txt` from the recognizer's `inference.yml`, run the following
with PyYAML. Preserve the order, whitespace and all 18,708 entries. The decoder
adds CTC blank at index zero and a space at the end.

```python
from pathlib import Path
import yaml

model = yaml.safe_load(Path("inference.yml").read_text(encoding="utf-8"))
keys = model["PostProcess"]["character_dict"]
Path("keys.txt").write_bytes(("\n".join(keys) + "\n").encode("utf-8"))
```

## SHA-256

```text
d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e  det.onnx
5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634  rec.onnx
b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d  keys.txt
```

ReTalk uses [ONNX Runtime 1.24.2](https://github.com/microsoft/onnxruntime/tree/v1.24.2)
via [ort 2.0.0-rc.12](https://crates.io/crates/ort/2.0.0-rc.12). Windows x64
loads the packaged CPU runtime. Linux supports a bundled shared library or
a statically linked runtime.
See `LICENSE-APACHE`, `LICENSE-ONNXRUNTIME`, `LICENSE-ORT` and
`ThirdPartyNotices.txt` for license terms and third-party notices.
