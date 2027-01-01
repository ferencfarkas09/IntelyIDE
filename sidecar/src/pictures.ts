// Pictures a tool returned, as the host wants them: next to the `tool.result` event, never in it. The host checks the bytes, puts
// them into the attachment store and leaves references in the event (crates/agent_host/src/pictures.rs).
import type { ImageBlob } from './types.js';

type Raw = Record<string, any>;

const TYPES = new Set(['image/png', 'image/jpeg', 'image/gif', 'image/webp']);
/** The host keeps pictures of at most 5 MB, and twelve of one result: nothing bigger or more is worth sending. */
const MAX_BASE64 = Math.ceil((5 * 1024 * 1024) / 3) * 4;
const MAX_PICTURES = 12;

const baseName = (p: unknown): string | undefined => (typeof p === 'string' ? p.split(/[\\/]/).filter(Boolean).pop()?.slice(0, 200) : undefined);

/**
 * The image blocks of a tool's content: Anthropic's (`source.data`, `source.media_type`) and MCP's (`data`, `mimeType`) spelling.
 * `path` names the file when the tool read exactly one.
 */
export function picturesOf(content: unknown, path?: unknown): ImageBlob[] {
  if (!Array.isArray(content)) return [];
  const out: ImageBlob[] = [];
  for (const b of content as Raw[]) {
    if (b?.type !== 'image') continue;
    const mime = b.source?.media_type ?? b.mimeType;
    const data = b.source ? (b.source.type === 'base64' ? b.source.data : undefined) : b.data;
    if (typeof data === 'string' && data && data.length <= MAX_BASE64 && TYPES.has(mime)) out.push({ mime, data });
    if (out.length === MAX_PICTURES) break;
  }
  const name = out.length === 1 ? baseName(path) : undefined;
  return name ? [{ ...out[0]!, name }] : out;
}

/** `{ blobs }` for an event, or nothing at all: an event without pictures stays exactly as it was. */
export const withPictures = (blobs: ImageBlob[]): { blobs?: ImageBlob[] } => (blobs.length ? { blobs } : {});
