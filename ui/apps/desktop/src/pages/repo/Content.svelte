<script lang="ts">
  import { Section, Button, Switch, Alert, Skeleton, EmptyState, bytes, toast, toastError, confirmDialog } from "@axs/kit";
  import { FolderTree, ChevronRight, Package, Folder, HardDrive, TriangleAlert, Save, Undo2, CircleAlert, RotateCw } from "@lucide/svelte";
  import { call, type RepoConfig, type RepoInfo } from "../../api";
  import { refresh } from "../../store.svelte";
  import { buildTree, isSkipped, isPartial, skipPath, unskipPath, selectedBytes, type Node } from "../../content";

  let { repo, info, loading, error, onretry, onsaved }: { repo: RepoConfig; info: RepoInfo | null; loading: boolean; error: string | null; onretry: () => void; onsaved: () => void } = $props();

  const tree = $derived(info ? buildTree(info.tree, info.size) : null);
  // Working copy of the selection; reset when the saved one changes.
  let skip = $state<string[]>([]);
  let includeNew = $state(true);
  $effect.pre(() => {
    skip = [...(info?.content.skip ?? repo.content.skip)];
    includeNew = info?.content.include_new ?? repo.content.include_new;
  });
  const saved = $derived(info?.content ?? repo.content);
  const dirty = $derived(includeNew !== saved.include_new || [...skip].sort().join("\n") !== [...saved.skip].sort().join("\n"));
  const newOnes = $derived(new Set(saved.new_skipped.map((s) => s.toLowerCase())));

  let expanded = $state<Record<string, boolean>>({});
  let filter = $state("");
  let saving = $state(false);

  type Row = { n: Node; depth: number };
  const rows = $derived.by(() => {
    if (!tree) return [] as Row[];
    const out: Row[] = [];
    const q = filter.trim().toLowerCase();
    if (q) {
      for (const n of tree.byPath.values()) if (n.name.toLowerCase().includes(q)) out.push({ n, depth: 0 });
      out.sort((a, b) => a.n.path.localeCompare(b.n.path));
      return out.slice(0, 300);
    }
    const walk = (ns: Node[]) => {
      for (const n of ns) {
        out.push({ n, depth: n.depth });
        if (expanded[n.path] && n.children.length) walk(n.children);
      }
    };
    walk(tree.roots);
    return out;
  });

  const selBytes = $derived(tree ? selectedBytes(tree, skip) : 0);
  // Addons with some, but not all, of their folders excluded.
  const partialAddons = $derived(tree ? [...tree.byPath.values()].filter((n) => n.addon && isPartial(skip, n.path)) : []);

  function toggle(n: Node) {
    if (!tree) return;
    skip = isSkipped(skip, n.path) ? unskipPath(tree, skip, n.path) : skipPath(tree, skip, n.path);
  }
  function selectAll(v: boolean) {
    if (!tree) return;
    skip = v ? [] : tree.roots.map((r) => r.path);
  }

  async function save() {
    saving = true;
    try {
      const local = await call<{ path: string; bytes: number }[]>("repo_content_save", { name: repo.name, skip: $state.snapshot(skip), include_new: includeNew });
      await refresh();
      onsaved();
      toast("Content selection saved");
      if (local.length) {
        const total = local.reduce((s, l) => s + l.bytes, 0);
        const ok = await confirmDialog({
          title: `Delete ${bytes(total)} of local files?`,
          message: `${local.length === 1 ? "This excluded folder is" : `These ${local.length} excluded folders are`} still in your download folder. Keep them to use them as they are (they will no longer be updated), or delete them to free space.`,
          details: local.map((l) => `${l.path} (${bytes(l.bytes)})`),
          confirmLabel: "Delete files",
          cancelLabel: "Keep files",
          danger: true,
        });
        if (ok) {
          const freed = await call<number>("repo_purge", { name: repo.name, paths: local.map((l) => l.path) });
          toast(`Freed ${bytes(freed)}`);
          onsaved();
        }
      }
    } catch (e) {
      toastError(e);
    } finally {
      saving = false;
    }
  }

  function revert() {
    skip = [...saved.skip];
    includeNew = saved.include_new;
  }
</script>

<div class="stack loose">
  {#if error}
    <div class="card">
      <EmptyState icon={CircleAlert} title="Could not read the repository" description={error} compact>
        <Button icon={RotateCw} onclick={onretry}>Retry</Button>
      </EmptyState>
    </div>
  {/if}

  <Section title="Content to download" icon={FolderTree} description="Untick addons or folders you don't want. Excluded folders are neither downloaded, updated nor deleted." flush>
    {#snippet actions()}
      <input type="search" placeholder="Filter folders…" bind:value={filter} style="width:200px" />
      <Button size="sm" variant="ghost" onclick={() => selectAll(true)}>All</Button>
      <Button size="sm" variant="ghost" onclick={() => selectAll(false)}>None</Button>
    {/snippet}
    {#if loading && !info}
      <div class="pad"><Skeleton lines={6} /></div>
    {:else if tree}
      <div class="summary pad row">
        <span class="strong tabular">{bytes(selBytes)}</span>
        <span class="muted small">of {bytes(tree.bytes)} selected{skip.length ? ` · ${skip.length} folder${skip.length === 1 ? "" : "s"} excluded` : ""}</span>
        <div class="spacer"></div>
        <Switch bind:checked={includeNew} label="Download new mods automatically" hint="When off, addons added to the repository later stay excluded until you tick them." />
      </div>
      {#if partialAddons.length}
        <div class="pad">
          <Alert tone="warn" icon={TriangleAlert} title="Partially selected mods">
            {partialAddons.map((n) => n.name).join(", ")} {partialAddons.length === 1 ? "is" : "are"} only partly downloaded and may not work in game.
          </Alert>
        </div>
      {/if}
      <ul class="tree" role="tree">
        {#each rows as { n, depth } (n.path)}
          {@const off = isSkipped(skip, n.path)}
          {@const part = isPartial(skip, n.path)}
          <li role="treeitem" aria-selected={!off} aria-expanded={n.children.length && !filter ? !!expanded[n.path] : undefined} class:off style={`--d:${depth}`}>
            {#if n.children.length && !filter}
              <button class="tw" aria-label={expanded[n.path] ? "Collapse" : "Expand"} onclick={() => (expanded[n.path] = !expanded[n.path])}>
                <ChevronRight size={14} style={expanded[n.path] ? "transform:rotate(90deg)" : ""} />
              </button>
            {:else}<span class="tw"></span>{/if}
            <input type="checkbox" checked={!off && !part} indeterminate={part} aria-label={`Download ${n.path}`} onchange={() => toggle(n)} />
            <span class="ic">{#if n.addon}<Package size={14} />{:else}<Folder size={14} />{/if}</span>
            <span class="name mono ellipsis" title={n.path}>{filter ? n.path : n.name}</span>
            {#if newOnes.has(n.path.toLowerCase())}<span class="badge new">new</span>{/if}
            {#if n.addon && part}<span class="warn" title="Only part of this mod is downloaded"><TriangleAlert size={13} /></span>{/if}
            {#if n.local}<span class="disk" title={off ? "On disk, no longer updated" : "On disk"}><HardDrive size={12} /></span>{/if}
            <span class="sz tabular small">{bytes(n.bytes)}</span>
          </li>
        {:else}
          <li class="muted small pad">{filter ? "No matching folders." : "This repository has no folders."}</li>
        {/each}
      </ul>
    {/if}
    {#snippet footer()}
      <Button icon={Undo2} disabled={!dirty || saving} onclick={revert}>Revert</Button>
      <Button variant="primary" icon={Save} loading={saving} disabled={!dirty} onclick={save}>Save selection</Button>
    {/snippet}
  </Section>
</div>

<style>
  .pad { padding: 10px 16px; }
  .summary { gap: 8px; border-bottom: 1px solid var(--line); }
  .tree { list-style: none; margin: 0; padding: 4px 8px 8px; max-height: 60vh; overflow: auto; }
  .tree li { display: flex; align-items: center; gap: 7px; min-height: 30px; padding: 0 8px 0 calc(8px + var(--d) * 20px); border-radius: var(--r-sm); }
  .tree li:hover { background: var(--surface-2); }
  .tw { width: 18px; height: 18px; display: grid; place-items: center; background: none; border: 0; padding: 0; color: var(--fg-3); cursor: pointer; flex-shrink: 0; }
  .ic { color: var(--accent-text); display: grid; place-items: center; }
  .off .ic, .off .name, .off .sz { color: var(--fg-3); }
  .off .name { text-decoration: line-through; }
  .name { font-size: 12.5px; flex: 1; min-width: 0; }
  .sz { width: 80px; text-align: right; color: var(--fg-2); }
  .badge.new { font-size: 11px; font-weight: 600; padding: 1px 6px; border-radius: var(--r-sm); color: var(--info); background: var(--info-soft); }
  .warn { color: var(--warn); display: grid; place-items: center; }
  .disk { color: var(--fg-3); display: grid; place-items: center; }
  .tree :global(.muted.pad) { display: block; }
</style>
