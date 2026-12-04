// Folder selection over a repository manifest, shared by the desktop Content
// tab and the server's mirror picker. A selection is a skip list of
// repository-relative folder prefixes ("everything except these").

/** One folder of a repository manifest, with recursive totals. */
export type TreeDir = { path: string; bytes: number; files: number; addon: boolean; local?: boolean };

export type TreeNode = TreeDir & { name: string; depth: number; parent: TreeNode | null; children: TreeNode[]; directFiles: number };

export type FolderTreeModel = { roots: TreeNode[]; byPath: Map<string, TreeNode>; bytes: number };

const lc = (s: string) => s.toLowerCase();
const byName = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base" });

/** Whether `path` equals `prefix` or lies below it (case-insensitive). */
export function isUnder(path: string, prefix: string): boolean {
  const p = lc(path);
  const q = lc(prefix);
  return p === q || p.startsWith(q + "/");
}

export function buildTree(dirs: TreeDir[], totalBytes: number): FolderTreeModel {
  const byPath = new Map<string, TreeNode>();
  const roots: TreeNode[] = [];
  const sorted = [...dirs].sort((a, b) => a.path.split("/").length - b.path.split("/").length || a.path.localeCompare(b.path));
  for (const d of sorted) {
    const i = d.path.lastIndexOf("/");
    const parent = i < 0 ? null : (byPath.get(lc(d.path.slice(0, i))) ?? null);
    const n: TreeNode = { ...d, name: d.path.slice(i + 1), depth: parent ? parent.depth + 1 : 0, parent, children: [], directFiles: d.files };
    byPath.set(lc(d.path), n);
    (parent ? parent.children : roots).push(n);
  }
  for (const n of byPath.values()) {
    n.children.sort((a, b) => byName(a.name, b.name));
    n.directFiles = n.files - n.children.reduce((s, c) => s + c.files, 0);
  }
  roots.sort((a, b) => byName(a.name, b.name));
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
export function normalize(tree: FolderTreeModel, skip: string[]): string[] {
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
  return out.sort(byName);
}

/** Exclude a folder (and everything below it). */
export function skipPath(tree: FolderTreeModel, skip: string[], path: string): string[] {
  return normalize(tree, [...skip.filter((s) => !isUnder(s, path)), path]);
}

/** Include a folder again: drops skip entries below it and splits an
 *  excluded ancestor so only this branch comes back. */
export function unskipPath(tree: FolderTreeModel, skip: string[], path: string): string[] {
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

/** Bytes selected with this skip list. */
export function selectedBytes(tree: FolderTreeModel, skip: string[]): number {
  return tree.bytes - topLevel(skip).reduce((sum, s) => sum + (tree.byPath.get(lc(s))?.bytes ?? 0), 0);
}

/** The selection as "only these folders" (`include`) plus exclusions inside
 *  them (`skip`), for selections that must not grow when new folders appear.
 *  Partly selected folders with files of their own are included whole, with
 *  their unselected subfolders in `skip`. */
export function toInclude(tree: FolderTreeModel, skip: string[]): { include: string[]; skip: string[] } {
  const include: string[] = [];
  const inner: string[] = [];
  const walk = (ns: TreeNode[]) => {
    for (const n of ns) {
      if (isSkipped(skip, n.path)) continue;
      if (!isPartial(skip, n.path)) include.push(n.path);
      else if (n.directFiles > 0 || !n.children.length) {
        include.push(n.path);
        inner.push(...skip.filter((s) => isUnder(s, n.path)));
      } else walk(n.children);
    }
  };
  walk(tree.roots);
  return { include: include.sort(byName), skip: topLevel(inner).sort(byName) };
}

/** Inverse of {@link toInclude}: the skip list selecting `include` minus `skip`. */
export function fromInclude(tree: FolderTreeModel, include: string[], skip: string[] = []): string[] {
  const out: string[] = [];
  const walk = (ns: TreeNode[]) => {
    for (const n of ns) {
      if (include.some((i) => isUnder(n.path, i))) continue;
      if (include.some((i) => isUnder(i, n.path))) walk(n.children);
      else out.push(n.path);
    }
  };
  walk(tree.roots);
  return normalize(tree, [...out, ...skip.filter((s) => tree.byPath.has(lc(s)))]);
}
