// Content selection: which folders of a repository are downloaded.
// The selection is a skip list of repository-relative folder prefixes,
// mirroring `ContentSelection.skip` in the client config.

import type { TreeDir } from "./api";

export type Node = TreeDir & { name: string; depth: number; parent: Node | null; children: Node[]; directFiles: number };

export type Tree = { roots: Node[]; byPath: Map<string, Node>; bytes: number };

const lc = (s: string) => s.toLowerCase();

/** Whether `path` equals `prefix` or lies below it (case-insensitive). */
export function isUnder(path: string, prefix: string): boolean {
  const p = lc(path);
  const q = lc(prefix);
  return p === q || p.startsWith(q + "/");
}

export function buildTree(dirs: TreeDir[], totalBytes: number): Tree {
  const byPath = new Map<string, Node>();
  const roots: Node[] = [];
  const sorted = [...dirs].sort((a, b) => a.path.split("/").length - b.path.split("/").length || a.path.localeCompare(b.path));
  for (const d of sorted) {
    const i = d.path.lastIndexOf("/");
    const parent = i < 0 ? null : (byPath.get(lc(d.path.slice(0, i))) ?? null);
    const n: Node = { ...d, name: d.path.slice(i + 1), depth: parent ? parent.depth + 1 : 0, parent, children: [], directFiles: d.files };
    byPath.set(lc(d.path), n);
    (parent ? parent.children : roots).push(n);
  }
  for (const n of byPath.values()) {
    n.children.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
    n.directFiles = n.files - n.children.reduce((s, c) => s + c.files, 0);
  }
  roots.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: "base" }));
  return { roots, byPath, bytes: totalBytes };
}

/** Deduplicated entries that are not below another entry. */
function topLevel(skip: string[]): string[] {
  const uniq = [...new Map(skip.map((s) => [lc(s), s])).values()];
  return uniq.filter((s) => !uniq.some((o) => lc(o) !== lc(s) && isUnder(s, o)));
}

export const isSkipped = (skip: string[], path: string) => skip.some((s) => isUnder(path, s));

/** Not skipped itself, but something below it is. */
export const isPartial = (skip: string[], path: string) => !isSkipped(skip, path) && skip.some((s) => isUnder(s, path));

/** Collapse folders whose children are all skipped (and hold no files of their own). */
export function normalize(tree: Tree, skip: string[]): string[] {
  let out = topLevel(skip);
  let changed = true;
  while (changed) {
    changed = false;
    for (const s of out) {
      const p = tree.byPath.get(lc(s))?.parent;
      if (!p || isSkipped(out, p.path) || p.directFiles > 0) continue;
      if (p.children.every((c) => isSkipped(out, c.path))) {
        out = [...out.filter((o) => !isUnder(o, p.path)), p.path];
        changed = true;
        break;
      }
    }
  }
  return out.sort((a, b) => a.localeCompare(b, undefined, { sensitivity: "base" }));
}

/** Exclude a folder (and everything below it). */
export function skipPath(tree: Tree, skip: string[], path: string): string[] {
  return normalize(tree, [...skip.filter((s) => !isUnder(s, path)), path]);
}

/** Include a folder again: drops skip entries below it and splits an
 *  excluded ancestor so only this branch comes back. */
export function unskipPath(tree: Tree, skip: string[], path: string): string[] {
  let out = skip.filter((s) => !isUnder(s, path));
  const anc = out.find((s) => isUnder(path, s));
  if (anc) {
    out = out.filter((s) => s !== anc);
    // Walk from the excluded ancestor down to `path`, keeping siblings excluded.
    let cur = tree.byPath.get(lc(anc));
    while (cur && lc(cur.path) !== lc(path)) {
      const next = cur.children.find((c) => isUnder(path, c.path));
      for (const c of cur.children) if (c !== next) out.push(c.path);
      cur = next;
    }
  }
  return normalize(tree, out);
}

/** Bytes downloaded with this skip list. */
export function selectedBytes(tree: Tree, skip: string[]): number {
  return tree.bytes - topLevel(skip).reduce((sum, s) => sum + (tree.byPath.get(lc(s))?.bytes ?? 0), 0);
}
