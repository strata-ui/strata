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
 * Decodes UTF-8 as WHATWG and Rust do: each maximal ill-formed subpart becomes one U+FFFD.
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
    // the bytes allowed after `first` (Unicode table 3-7): no overlong forms, no
    // surrogates, nothing above U+10FFFF
    let need: number;
    let lower = 0x80;
    let upper = 0xbf;
    let code: number;
    if (first >= 0xc2 && first <= 0xdf) {
      need = 1;
      code = first & 0x1f;
    } else if (first >= 0xe0 && first <= 0xef) {
      need = 2;
      code = first & 0x0f;
      lower = first === 0xe0 ? 0xa0 : 0x80;
      upper = first === 0xed ? 0x9f : 0xbf;
    } else if (first >= 0xf0 && first <= 0xf4) {
      need = 3;
      code = first & 0x07;
      lower = first === 0xf0 ? 0x90 : 0x80;
      upper = first === 0xf4 ? 0x8f : 0xbf;
    } else {
      out += "\ufffd";
      i++;
      continue;
    }
    let j = i + 1;
    let complete = true;
    for (let k = 0; k < need; k++) {
      const next = bytes[j];
      if (next === undefined || next < lower || next > upper) {
        complete = false;
        break;
      }
      code = (code << 6) | (next & 0x3f);
      lower = 0x80;
      upper = 0xbf;
      j++;
    }
    // an ill-formed sequence ends before the byte that broke it; that byte starts anew
    out += complete ? String.fromCodePoint(code) : "\ufffd";
    i = j;
  }
  return out;
}
