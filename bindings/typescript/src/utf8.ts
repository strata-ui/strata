/**
 * UTF-8 without `TextEncoder`: the package needs nothing beyond ES2022, so it runs on Node,
 * Deno, Bun and in the browser alike (spec 23.6).
 */

/**
 * Encodes text as UTF-8; lone surrogates become U+FFFD.
 * @param text - The text.
 * @returns Its UTF-8 bytes.
 */
export function encodeUtf8(text: string): Uint8Array {
  const out: number[] = [];
  for (let i = 0; i < text.length; i++) {
    let code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const low = text.charCodeAt(i + 1);
      if (low >= 0xdc00 && low <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (low - 0xdc00);
        i++;
      } else {
        code = 0xfffd;
      }
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      code = 0xfffd;
    }
    if (code < 0x80) {
      out.push(code);
    } else if (code < 0x800) {
      out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
    } else if (code < 0x10000) {
      out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
    } else {
      out.push(
        0xf0 | (code >> 18),
        0x80 | ((code >> 12) & 0x3f),
        0x80 | ((code >> 6) & 0x3f),
        0x80 | (code & 0x3f),
      );
    }
  }
  return Uint8Array.from(out);
}

/**
 * Decodes UTF-8; malformed sequences become U+FFFD.
 * @param bytes - The bytes.
 * @returns The text.
 */
export function decodeUtf8(bytes: Uint8Array): string {
  let out = "";
  let i = 0;
  while (i < bytes.length) {
    const first = bytes[i] ?? 0;
    if (first < 0x80) {
      out += String.fromCharCode(first);
      i++;
      continue;
    }
    let need = -1;
    if (first >= 0xc2 && first < 0xe0) {
      need = 1;
    } else if (first >= 0xe0 && first < 0xf0) {
      need = 2;
    } else if (first >= 0xf0 && first < 0xf5) {
      need = 3;
    }
    if (need < 0 || i + need >= bytes.length) {
      out += "�";
      i++;
      continue;
    }
    let code = first & (0x3f >> need);
    let ok = true;
    for (let k = 1; k <= need; k++) {
      const next = bytes[i + k] ?? 0;
      if ((next & 0xc0) !== 0x80) {
        ok = false;
        break;
      }
      code = (code << 6) | (next & 0x3f);
    }
    const shortest = [0, 0x80, 0x800, 0x10000][need] ?? 0;
    if (!ok || code < shortest || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff)) {
      out += "�";
      i++;
      continue;
    }
    out += String.fromCodePoint(code);
    i += need + 1;
  }
  return out;
}
