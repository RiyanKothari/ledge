// Downloads the offline speech engine and models into src-tauri/voice (about
// 65 MB to download, 72 MB unpacked). They're too big for git. Every archive is pinned by its SHA-256.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const out = join(dirname(fileURLToPath(import.meta.url)), "..", "src-tauri", "voice");
const base = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
const lib = "sherpa-onnx-v2.0.4-win-x64-shared-MT-Release-lib";
const wake = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01";
const words = "sherpa-onnx-moonshine-tiny-en-quantized-2026-02-27";
const part = "epoch-12-avg-2-chunk-16-left-64";

const archives = [
  { url: `${base}/v2.0.4/${lib}.tar.bz2`, sha256: "895a0160132486804490370626028fc97eac9c2fa3fcf6284b838ebbe4d15050",
    files: { [`${lib}/lib/onnxruntime.dll`]: "onnxruntime.dll", [`${lib}/lib/sherpa-onnx-c-api.dll`]: "sherpa-onnx-c-api.dll" } },
  { url: `${base}/kws-models/${wake}.tar.bz2`, sha256: "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a",
    files: { [`${wake}/encoder-${part}.int8.onnx`]: "wake-encoder.onnx", [`${wake}/decoder-${part}.onnx`]: "wake-decoder.onnx",
      [`${wake}/joiner-${part}.int8.onnx`]: "wake-joiner.onnx", [`${wake}/tokens.txt`]: "wake-tokens.txt" } },
  { url: `${base}/asr-models/${words}.tar.bz2`, sha256: "9ec31b342d8fa3240c3b81b8f82e1cf7e3ac467c93ca5a999b741d5887164f8d",
    files: { [`${words}/encoder_model.ort`]: "words-encoder.ort", [`${words}/decoder_model_merged.ort`]: "words-decoder.ort",
      [`${words}/tokens.txt`]: "words-tokens.txt", [`${words}/LICENSE`]: "LICENSE-moonshine.txt" } },
];

mkdirSync(out, { recursive: true });
const local = process.argv[2]; // a folder that already has the archives
for (const a of archives) {
  if (Object.values(a.files).every((f) => existsSync(join(out, f)))) continue;
  const name = a.url.split("/").pop();
  console.log(`voice: ${name}`);
  let data;
  if (local) data = readFileSync(join(local, name));
  else {
    const r = await fetch(a.url);
    if (!r.ok) throw new Error(`${name}: HTTP ${r.status}`);
    data = Buffer.from(await r.arrayBuffer());
  }
  const got = createHash("sha256").update(data).digest("hex");
  if (got !== a.sha256) throw new Error(`${name}: checksum ${got}, expected ${a.sha256}`);
  const tmp = mkdtempSync(join(tmpdir(), "ledge-voice-"));
  try {
    writeFileSync(join(tmp, "a.tar.bz2"), data);
    // Windows' own tar: Git's can't read drive letters.
    const tar = process.platform === "win32" ? join(process.env.SystemRoot, "System32", "tar.exe") : "tar";
    execFileSync(tar, ["-xjf", "a.tar.bz2"], { cwd: tmp });
    for (const [from, to] of Object.entries(a.files)) copyFileSync(join(tmp, from), join(out, to));
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}
console.log("voice: ready");
