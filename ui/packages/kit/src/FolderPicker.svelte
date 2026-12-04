<script lang="ts">
  // Tick folders of a repository manifest. The selection is a skip list (see tree.ts).
  import type { Snippet } from "svelte";
  import { ChevronRight, Package, Folder, HardDrive, TriangleAlert } from "@lucide/svelte";
  import Alert from "./Alert.svelte";
  import Button from "./Button.svelte";
  import { bytes } from "./format";
  import { buildTree, isSkipped, isPartial, skipPath, unskipPath, selectedBytes, type TreeDir, type TreeNode } from "./tree";

  let {
    dirs,
    total,
    skip = $bindable([]),
    newPaths = [],
    localTitle = ["On disk", "On disk, not selected"],
    verb = "Select",
    maxHeight = "60vh",
    extra,
  }: {
    dirs: TreeDir[];
    total: number;
    skip?: string[];
    /** Paths marked "new". */
    newPaths?: string[];
    /** Tooltips of the `local` marker: [selected, not selected]. */
    localTitle?: [string, string];
    /** Checkbox label verb, e.g. "Download" → "Download @ace". */
    verb?: string;
    maxHeight?: string;
    /** Extra controls in the summary row (e.g. a switch). */
    extra?: Snippet;
  } = $props();

  const tree = $derived(buildTree(dirs, total));
  const newOnes = $derived(new Set(newPaths.map((s) => s.toLowerCase())));
  let expanded = $state<Record<string, boolean>>({});
  let filter = $state("");

  type Row = { n: TreeNode; depth: number };
  const rows = $derived.by(() => {
    const out: Row[] = [];
    const q = filter.trim().toLowerCase();
    if (q) {
      for (const n of tree.byPath.values()) if (n.name.toLowerCase().includes(q)) out.push({ n, depth: 0 });
      out.sort((a, b) => a.n.path.localeCompare(b.n.path));
      return out.slice(0, 300);
    }
    const walk = (ns: TreeNode[]) => {
      for (const n of ns) {
        out.push({ n, depth: n.depth });
        if (expanded[n.path] && n.children.length) walk(n.children);
      }
    };
    walk(tree.roots);
    return out;
  });

  const selBytes = $derived(selectedBytes(tree, skip));
  // Addons with some, but not all, of their folders selected.
  const partialAddons = $derived([...tree.byPath.values()].filter((n) => n.addon && isPartial(skip, n.path)));

  function toggle(n: TreeNode) {
    skip = isSkipped(skip, n.path) ? unskipPath(tree, skip, n.path) : skipPath(tree, skip, n.path);
  }
</script>

<div class="picker">
  <div class="bar row">
    <span class="strong tabular">{bytes(selBytes)}</span>
    <span class="muted small">of {bytes(tree.bytes)} selected{skip.length ? ` · ${skip.length} folder${skip.length === 1 ? "" : "s"} excluded` : ""}</span>
    <div class="spacer"></div>
    <input type="search" placeholder="Filter folders…" bind:value={filter} style="width:180px" />
    <Button size="sm" variant="ghost" onclick={() => (skip = [])}>All</Button>
    <Button size="sm" variant="ghost" onclick={() => (skip = tree.roots.map((r) => r.path))}>None</Button>
  </div>
  {#if extra}<div class="bar row">{@render extra()}</div>{/if}
  {#if partialAddons.length}
    <div class="pad">
      <Alert tone="warn" icon={TriangleAlert} title="Partially selected mods">
        {partialAddons.map((n) => n.name).join(", ")} {partialAddons.length === 1 ? "is" : "are"} only partly selected and may not work in game.
      </Alert>
    </div>
  {/if}
  <ul class="tree" role="tree" style={`max-height:${maxHeight}`}>
    {#each rows as { n, depth } (n.path)}
      {@const off = isSkipped(skip, n.path)}
      {@const part = isPartial(skip, n.path)}
      <li role="treeitem" aria-selected={!off} aria-expanded={n.children.length && !filter ? !!expanded[n.path] : undefined} class:off style={`--d:${depth}`}>
        {#if n.children.length && !filter}
          <button class="tw" aria-label={expanded[n.path] ? "Collapse" : "Expand"} onclick={() => (expanded[n.path] = !expanded[n.path])}>
            <ChevronRight size={14} style={expanded[n.path] ? "transform:rotate(90deg)" : ""} />
          </button>
        {:else}<span class="tw"></span>{/if}
        <input type="checkbox" checked={!off && !part} indeterminate={part} aria-label={`${verb} ${n.path}`} onchange={() => toggle(n)} />
        <span class="ic">{#if n.addon}<Package size={14} />{:else}<Folder size={14} />{/if}</span>
        <span class="name mono ellipsis" title={n.path}>{filter ? n.path : n.name}</span>
        {#if newOnes.has(n.path.toLowerCase())}<span class="new">new</span>{/if}
        {#if n.addon && part}<span class="warn" title="Only part of this mod is selected"><TriangleAlert size={13} /></span>{/if}
        {#if n.local}<span class="disk" title={off ? localTitle[1] : localTitle[0]}><HardDrive size={12} /></span>{/if}
        <span class="sz tabular small">{bytes(n.bytes)}</span>
      </li>
    {:else}
      <li class="muted small empty">{filter ? "No matching folders." : "This repository has no folders."}</li>
    {/each}
  </ul>
</div>

<style>
  .picker { display: flex; flex-direction: column; min-width: 0; }
  .bar { gap: 8px; padding: 10px 16px; border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  .pad { padding: 10px 16px 0; }
  .tree { list-style: none; margin: 0; padding: 4px 8px 8px; overflow: auto; }
  .tree li { display: flex; align-items: center; gap: 7px; min-height: 30px; padding: 0 8px 0 calc(8px + var(--d) * 20px); border-radius: var(--r-sm); }
  .tree li:hover { background: var(--surface-2); }
  .tree li.empty { display: block; padding: 10px 8px; }
  .tw { width: 18px; height: 18px; display: grid; place-items: center; background: none; border: 0; padding: 0; color: var(--fg-3); cursor: pointer; flex-shrink: 0; }
  .ic { color: var(--accent-text); display: grid; place-items: center; }
  .off .ic, .off .name, .off .sz { color: var(--fg-3); }
  .off .name { text-decoration: line-through; }
  .name { font-size: 12.5px; flex: 1; min-width: 0; }
  .sz { width: 80px; text-align: right; color: var(--fg-2); }
  .new { font-size: 11px; font-weight: 600; padding: 1px 6px; border-radius: var(--r-sm); color: var(--info); background: var(--info-soft); }
  .warn { color: var(--warn); display: grid; place-items: center; }
  .disk { color: var(--fg-3); display: grid; place-items: center; }
</style>
