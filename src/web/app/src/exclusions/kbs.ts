// Copyright (C), 2026 Quartz Systems. Some rights reserved. This work is
// licensed under the terms of the MIT license which can be found in the
// root directory of this project.

/**
 * The KB numbers in what somebody typed or pasted, one per line or separated
 * by commas or spaces, and the first piece that is none.
 */
export function readKbs(text: string): { kbs: string[]; wrong: string | null } {
  const pieces = text.split(/[\s,;]+/).filter((p) => p !== "");
  // The limits are the server's (core/model exclusion.rs).
  const wrong = pieces.find((p) => !/^(kb)?[0-9]{1,9}$/i.test(p)) ?? null;
  return { kbs: [...new Set(pieces.map((p) => p.replace(/^kb/i, "")))], wrong };
}
