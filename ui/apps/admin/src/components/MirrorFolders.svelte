<script lang="ts">
  // Pick the upstream folders a mirror copies, from the upstream manifest.
  import { Modal, Button, Switch, Alert, Spinner, FolderPicker, buildTree, normalize, toInclude, fromInclude, errorText } from "@axs/kit";
  import { untrack } from "svelte";
  import { RotateCw } from "@lucide/svelte";
  import { post, mirrorsNew, type MirrorBrowse, type MirrorSelection } from "../api";

  let {
    open = $bindable(false),
    repo,
    url,
    login,
    password,
    value,
    onapply,
  }: {
    open?: boolean;
    /** Existing repository: its saved URL / credentials fill in blanks. */
    repo?: string;
    url: string;
    login?: string | null;
    password?: string;
    value: MirrorSelection;
    onapply: (sel: MirrorSelection, data: MirrorBrowse) => void;
  } = $props();

  let data = $state<MirrorBrowse | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  let skip = $state<string[]>([]);
  let includeNew = $state(true);

  async function load() {
    loading = true;
    error = null;
    data = null;
    try {
      const d = await post<MirrorBrowse>("/mirror/browse", { repo, url: url.trim() || undefined, login: login || undefined, password: password || undefined });
      const tree = buildTree(d.tree, d.size);
      includeNew = mirrorsNew(value);
      skip = includeNew ? normalize(tree, value.skip.filter((s) => tree.byPath.has(s.toLowerCase()))) : fromInclude(tree, value.include, value.skip);
      data = d;
    } catch (e) {
      error = errorText(e);
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    if (open) untrack(load);
  });

  const tree = $derived(data ? buildTree(data.tree, data.size) : null);
  const picked = $derived(tree && !includeNew ? toInclude(tree, skip) : null);
  const nothing = $derived(!!tree && tree.roots.every((r) => skip.some((s) => s.toLowerCase() === r.path.toLowerCase())));

  function apply() {
    if (!data || !tree) return;
    const sel: MirrorSelection = includeNew ? { include: [], skip: normalize(tree, skip), include_new: true } : { ...toInclude(tree, skip), include_new: false };
    onapply(sel, data);
    open = false;
  }
</script>

<Modal bind:open title="Folders to mirror" description={data ? `${data.name} · revision ${data.revision} · ${data.files.toLocaleString()} files` : url} size="lg">
  {#if loading}
    <div class="center"><Spinner /> <span class="muted small">Reading the source repository…</span></div>
  {:else if error}
    <Alert tone="err" title="Could not read the source repository">
      {error}
      <Button size="sm" icon={RotateCw} onclick={load}>Retry</Button>
    </Alert>
  {:else if data}
    <div class="card flushcard">
      <FolderPicker dirs={data.tree} total={data.size} bind:skip newPaths={data.new} localTitle={["Mirrored now", "Mirrored now, removed on the next pull"]} verb="Mirror" maxHeight="50vh">
        {#snippet extra()}
          <Switch bind:checked={includeNew} label="Mirror new addons automatically" hint={includeNew ? "Addons added to the source later are mirrored too." : "Only the ticked folders are mirrored. New addons in the source wait until you tick them."} />
        {/snippet}
      </FolderPicker>
    </div>
    {#if nothing}<Alert tone="warn">Tick at least one folder.</Alert>{/if}
    {#if picked && !nothing}<p class="xs subtle">Mirrors {picked.include.length} folder{picked.include.length === 1 ? "" : "s"}{picked.skip.length ? `, without ${picked.skip.length} subfolder${picked.skip.length === 1 ? "" : "s"}` : ""}.</p>{/if}
  {/if}
  {#snippet footer()}
    <Button onclick={() => (open = false)}>Cancel</Button>
    <Button variant="primary" disabled={!data || nothing} onclick={apply}>Apply</Button>
  {/snippet}
</Modal>

<style>
  .center { display: flex; align-items: center; gap: 10px; padding: 30px 0; justify-content: center; }
  .flushcard { padding: 0; overflow: hidden; }
</style>
