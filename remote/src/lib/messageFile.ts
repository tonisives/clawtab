import { Buffer } from "buffer";
import markdownDocument from "./messageMarkdownDocument.generated";

export type MessageFile = { name: string; mime: string; bytes: Uint8Array<ArrayBuffer> };
type Command = (command: Record<string, unknown>) => Promise<any>;

const CHUNK = 256 * 1024;

/** Fetches a file from the computer the agent runs on, one piece at a time. */
export async function downloadMessageFile(command: Command, file: { id: string; index: number; name: string },
  progress: (fraction: number) => void, cancelled: () => boolean): Promise<MessageFile | null> {
  const request = { op: "file", id: file.id, index: file.index };
  const { size, mime } = await command({ ...request, offset: 0, length: 0 });
  if (!Number.isSafeInteger(size) || size <= 0) throw new Error("This file is empty");
  const bytes = new Uint8Array(size);
  let offset = 0;
  while (offset < size) {
    if (cancelled()) return null;
    const piece = await command({ ...request, offset, length: Math.min(CHUNK, size - offset) });
    const part = Buffer.from(String(piece.data), "base64");
    if (piece.size !== size || piece.offset !== offset || !part.length || offset + part.length > size) {
      throw new Error("The file changed while it was loading. Open it again.");
    }
    bytes.set(part, offset);
    offset += part.length;
    progress(offset / size);
  }
  return { name: file.name, mime, bytes };
}

const escapeHtml = (text: string) => text.replace(/[&<>]/g, ch => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;" })[ch]!);
const page = (body: string) => `<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<style>:root{color-scheme:dark}body{margin:0;background:#161616;color:#e4e4e4}img{display:block;max-width:100%;margin:auto}pre{margin:0;padding:16px;font:13px/1.5 ui-monospace,Menlo,monospace;white-space:pre-wrap;overflow-wrap:anywhere}</style></head><body>${body}</body></html>`;

/** The page that shows a file, or null when the platform has its own viewer for it. */
export function messageFileDocument({ mime, bytes }: MessageFile): string | null {
  const data = Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (mime === "text/html") return data.toString("utf8");
  if (mime === "text/markdown") {
    const text = JSON.stringify(data.toString("utf8")).replace(/</g, "\\u003c");
    return markdownDocument.replace("/* FILE_TEXT */", () => text);
  }
  if (mime.startsWith("text/")) return page(`<pre>${escapeHtml(data.toString("utf8"))}</pre>`);
  if (mime.startsWith("image/")) return page(`<img alt="" src="data:${mime};base64,${data.toString("base64")}">`);
  return null;
}
