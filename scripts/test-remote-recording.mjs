// Run the shipped viewer controls with synthetic images and a fake encoder.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import vm from "node:vm";

const source = readFileSync(new URL("../crates/sheprd-remote-control/src/web/assets/app.js", import.meta.url), "utf8");
const controller = source.slice(source.indexOf("let vmClip ="), source.indexOf("function syncVmAction("));

function browser(format) {
  const button = { classList: { toggle() {} } };
  const panel = { querySelector: (key) => key === "[data-vm-record]" ? button : null };
  const img = { naturalWidth: 320, naturalHeight: 240, src: "blob:live" };
  const downloads = [], messages = [];
  let writer, releases = 0;
  const canvas = {
    getContext: () => ({ drawImage() {} }),
    captureStream: () => ({ getTracks: () => [{ stop() { releases++; } }] }),
  };
  class MediaRecorder {
    static isTypeSupported(type) { return type === format; }
    start() { writer = this; this.state = "recording"; }
    stop() { this.state = "inactive"; }
  }
  const context = vm.createContext({
    Blob, MediaRecorder, flash: (message) => messages.push(message),
    vmLive: { open: true, blobUrl: img.src },
    URL: { createObjectURL: () => "blob:video", revokeObjectURL() {} },
    setTimeout() {}, clearTimeout() {}, setInterval() {}, clearInterval() {},
    document: {
      getElementById: () => panel,
      querySelector: () => img,
      createElement: (kind) => kind === "canvas" ? canvas : { click() { downloads.push(this.download); } },
    },
  });
  vm.runInContext(controller, context);
  return { context, button, img, downloads, messages, writer: () => writer, releases: () => releases };
}

test("one click starts and one stops, keeping the MP4 local", () => {
  const b = browser("video/mp4");
  b.context.toggleVmClip();
  assert.match(b.button.textContent, /Stop/);
  b.context.toggleVmClip();
  assert.equal(b.button.disabled, true);
  b.writer().ondataavailable({ data: new Blob(["video"]) });
  b.writer().onstop();
  assert.equal(b.releases(), 1);
  assert.equal(b.button.textContent, "Record");
  assert.match(b.downloads[0], /\.mp4$/);
});

test("switching to another target ends the old capture, including WebM fallback", () => {
  const b = browser("video/webm");
  b.context.toggleVmClip();
  b.context.clearVmPreview(null);
  assert.equal(b.writer().state, "inactive");
  b.writer().ondataavailable({ data: new Blob(["video"]) });
  b.writer().onstop();
  assert.match(b.downloads[0], /\.webm$/);
  b.context.toggleVmClip();
  assert.match(b.messages.at(-1), /Wait/);
});

test("encoder errors and unsupported formats release capture and never offer a broken file", () => {
  for (const format of [null, "video/mp4"]) {
    const b = browser(format);
    b.context.toggleVmClip();
    if (format) {
      b.writer().onerror();
      b.writer().onstop();
    }
    assert.equal(b.releases(), 1);
    assert.equal(b.downloads.length, 0);
    assert.equal(b.messages.length, 1);
  }
});

test("rejects an unavailable frame and stops when the browser budget fills", () => {
  const b = browser("video/mp4");
  b.context.vmLive.unavailable = true;
  b.context.toggleVmClip();
  assert.equal(b.writer(), undefined);
  b.context.vmLive.unavailable = false;
  b.context.toggleVmClip();
  b.writer().ondataavailable({ data: { size: 96 * 1024 * 1024 } });
  assert.equal(b.writer().state, "inactive");
});
