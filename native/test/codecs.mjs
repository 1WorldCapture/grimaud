import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { openApp, startSite, until } from "./lib.mjs";

// Generate short local fixtures. The audio is decoded offline, never sent to the speakers.
const bundle = resolve(process.argv[2]);
const encode = (args) => execFileSync("ffmpeg", [
  "-loglevel", "error", "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
  ...args, "-c:a", "aac", "-b:a", "48k", "-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1",
]).toString("base64");
const audio = encode([]);
const clip = encode(["-f", "lavfi", "-i", "color=blue:s=160x90:d=1", "-c:v", "libx264", "-profile:v", "main", "-level", "3.0"]);

async function playback(clip, audio) {
  const bytes = (base64) => Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  const mime = 'video/mp4; codecs="avc1.4D401E, mp4a.40.2"';
  const video = document.createElement("video");
  if (!video.canPlayType(mime) || !MediaSource.isTypeSupported(mime)) return "内核不支持 H.264 和 AAC";
  const context = new OfflineAudioContext(1, 44100, 44100);
  const sound = await context.decodeAudioData(bytes(audio).buffer);
  if (!sound.getChannelData(0).some((v) => Math.abs(v) > 0.01)) return "AAC 解码后没有声音";
  const media = new MediaSource();
  video.muted = true;
  document.body.append(video);
  video.src = URL.createObjectURL(media);
  try {
    return await new Promise((resolve) => {
      const timer = setTimeout(() => resolve("播放超时"), 6000);
      video.onerror = () => resolve(video.error.message);
      media.onsourceopen = () => {
        const buffer = media.addSourceBuffer(mime);
        buffer.onupdateend = () => media.endOfStream();
        buffer.appendBuffer(bytes(clip));
      };
      video.onended = () => {
        clearTimeout(timer);
        const canvas = document.createElement("canvas").getContext("2d");
        canvas.drawImage(video, 0, 0);
        const blue = canvas.getImageData(10, 10, 1, 1).data[2];
        resolve(blue > 220 && video.currentTime > 0.8 ? "通过" : "没有解码出预期画面");
      };
      video.play().catch((e) => resolve(e.message));
    });
  } finally {
    URL.revokeObjectURL(video.src);
    video.remove();
  }
}

const data = await mkdtemp(join(tmpdir(), "grimaud-codecs-"));
const site = await startSite();
let app;
try {
  app = await openApp(bundle, { data, background: true });
  await app.send(`add 媒体测试=${site.base}/login`);
  await until(() => app.send("eval location.pathname === '/login' && document.readyState === 'complete'"), "本地测试页");
  const run = `(${playback})('${clip}', '${audio}')`.replaceAll("\n", " ");
  assert.equal(await app.send("eval " + run), "通过");
  console.log("✓ H.264 和 AAC 分段播放、画面像素与音频采样检查通过");
} finally {
  site.close();
  await app?.quit();
  await rm(data, { recursive: true, force: true });
}
