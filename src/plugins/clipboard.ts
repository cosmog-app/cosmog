// Host clipboard for plugin frames. The sandboxed frame has no clipboard of its own; the broker
// calls these only while the frame has focus (see answerClipboard in broker.ts).

import { readImage, readText, writeImage, writeText } from "@tauri-apps/plugin-clipboard-manager";
import type { PluginClipboard } from "../types";

async function rgbaToPng(rgba: Uint8Array, width: number, height: number): Promise<ArrayBuffer> {
  const canvas = new OffscreenCanvas(width, height);
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("no 2d canvas");
  ctx.putImageData(new ImageData(new Uint8ClampedArray(rgba), width, height), 0, 0);
  return (await canvas.convertToBlob({ type: "image/png" })).arrayBuffer();
}

export async function readClipboard(): Promise<PluginClipboard> {
  // Either may be empty or hold another kind of data; an empty side is just null.
  const text = await readText().catch(() => null);
  const png = await readImage()
    .then(async (img) => {
      // The Image is a Rust-side resource holding the full RGBA; close it or it leaks per read.
      try {
        const { width, height } = await img.size();
        return width > 0 && height > 0 ? await rgbaToPng(await img.rgba(), width, height) : null;
      } finally {
        await img.close().catch(() => {});
      }
    })
    .catch(() => null);
  return { text: text || null, png };
}

export async function writeClipboard(data: { text: string | null; png: ArrayBuffer | null }): Promise<void> {
  // One clipboard entry: an image wins, since editors copy a PNG export with a text fallback.
  if (data.png) await writeImage(new Uint8Array(data.png));
  else if (data.text !== null) await writeText(data.text);
}
