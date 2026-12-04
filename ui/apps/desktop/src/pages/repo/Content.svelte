<script lang="ts">
  import { Section, Button, Switch, Skeleton, EmptyState, FolderPicker, bytes, toast, toastError, confirmDialog } from "@axs/kit";
  import { FolderTree, Save, Undo2, CircleAlert, RotateCw } from "@lucide/svelte";
  import { call, type RepoConfig, type RepoInfo } from "../../api";
  import { refresh } from "../../store.svelte";

  let { repo, info, loading, error, onretry, onsaved }: { repo: RepoConfig; info: RepoInfo | null; loading: boolean; error: string | null; onretry: () => void; onsaved: () => void } = $props();

  // Working copy of the selection; reset when the saved one changes.
  let skip = $state<string[]>([]);
  let includeNew = $state(true);
  $effect.pre(() => {
    skip = [...(info?.content.skip ?? repo.content.skip)];
    includeNew = info?.content.include_new ?? repo.content.include_new;
  });
  const saved = $derived(info?.content ?? repo.content);
  const dirty = $derived(includeNew !== saved.include_new || [...skip].sort().join("\n") !== [...saved.skip].sort().join("\n"));
  let saving = $state(false);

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
    {#if loading && !info}
      <div class="pad"><Skeleton lines={6} /></div>
    {:else if info}
      <FolderPicker dirs={info.tree} total={info.size} bind:skip newPaths={saved.new_skipped} localTitle={["On disk", "On disk, no longer updated"]} verb="Download">
        {#snippet extra()}
          <Switch bind:checked={includeNew} label="Download new mods automatically" hint="When off, addons added to the repository later stay excluded until you tick them." />
        {/snippet}
      </FolderPicker>
    {/if}
    {#snippet footer()}
      <Button icon={Undo2} disabled={!dirty || saving} onclick={revert}>Revert</Button>
      <Button variant="primary" icon={Save} loading={saving} disabled={!dirty} onclick={save}>Save selection</Button>
    {/snippet}
  </Section>
</div>

<style>
  .pad { padding: 10px 16px; }
</style>
