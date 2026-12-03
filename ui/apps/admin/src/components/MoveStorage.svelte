<script lang="ts">
  // "Move storage": move a managed repository's files to another folder.
  import { Modal, Button, Field, SegmentedControl, Alert, toast, errorText } from "@axs/kit";
  import { post, type RepoDetail, type StorageCheck } from "../api";
  import { openJob } from "../session.svelte";
  import StorageField from "./StorageField.svelte";

  let { open = $bindable(false), repo }: { open?: boolean; repo: RepoDetail } = $props();

  let target = $state<"custom" | "default">("custom");
  let path = $state("");
  let check = $state<StorageCheck | null>(null);
  let checking = $state(false);
  let error = $state("");
  let busy = $state(false);

  $effect(() => {
    if (open) {
      path = error = "";
      target = "custom";
    }
  });

  const valid = $derived(target === "default" ? repo.storage === "custom" : !!path.trim() && !checking && !!check?.ok);

  async function move() {
    if (!valid) return;
    busy = true;
    error = "";
    try {
      const r = await post<{ job: number }>(`/repos/${encodeURIComponent(repo.slug)}/relocate`, {
        path: target === "default" ? null : path.trim(),
      });
      open = false;
      toast("Moving storage", "ok", { detail: "Players can keep downloading while the files are moved." });
      openJob(r.job);
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<Modal bind:open title={`Move storage of ${repo.name}`} persistent={busy}>
  <form class="stack" onsubmit={(e) => (e.preventDefault(), move())}>
    <Field label="Currently stored in">
      {#snippet children(id)}<input {id} class="mono" value={repo.path ?? ""} readonly />{/snippet}
    </Field>
    {#if repo.storage === "custom"}
      <Field label="Move to">
        {#snippet children()}
          <SegmentedControl bind:value={target} options={[{ value: "custom", label: "Another folder" }, { value: "default", label: "Default location" }]} />
        {/snippet}
      </Field>
    {/if}
    {#if target === "default"}
      <Field label="Default location">
        {#snippet children(id)}<input {id} class="mono" value={repo.default_path} readonly />{/snippet}
      </Field>
    {:else}
      <StorageField bind:value={path} bind:result={check} bind:checking slug={repo.slug} purpose="relocate" label="New folder" required hint="An empty or new folder on the server." />
    {/if}
    <Alert tone="info">
      Files are moved instantly when both folders are on the same disk, otherwise copied and verified first. Players keep downloading
      during the move; uploads and pushes wait until it finishes. The old folder is deleted afterwards.
    </Alert>
    {#if error}<Alert tone="err">{error}</Alert>{/if}
  </form>
  {#snippet footer()}
    <Button onclick={() => (open = false)} disabled={busy}>Cancel</Button>
    <Button variant="primary" loading={busy} disabled={!valid} onclick={move}>Move files</Button>
  {/snippet}
</Modal>
