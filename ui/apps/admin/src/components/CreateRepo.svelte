<script lang="ts">
  import { Modal, Button, Field, SegmentedControl, Alert, PasswordInput, toast, navigate, errorText, bytes, buildTree, selectedBytes, fromInclude } from "@axs/kit";
  import { FolderTree } from "@lucide/svelte";
  import { post, mirrorsNew, type StorageCheck, type MirrorSelection, type MirrorBrowse } from "../api";
  import { openJob } from "../session.svelte";
  import StorageField from "./StorageField.svelte";
  import MirrorFolders from "./MirrorFolders.svelte";

  let { open = $bindable(false) }: { open?: boolean } = $props();

  let name = $state("");
  let slug = $state("");
  let slugTouched = $state(false);
  let description = $state("");
  let game = $state<"arma3" | "reforger">("arma3");
  let source = $state<"upload" | "mirror" | "external">("upload");
  let path = $state("");
  let mirror = $state("");
  let mirrorLogin = $state("");
  let mirrorPassword = $state("");
  const everything: MirrorSelection = { include: [], skip: [], include_new: true };
  let selection = $state<MirrorSelection>({ ...everything });
  let upstream = $state<MirrorBrowse | null>(null);
  let pickerOpen = $state(false);
  const mirrorUrlOk = $derived(/^(https?|ftp):\/\//.test(mirror.trim()));
  const selectionText = $derived.by(() => {
    if (mirrorsNew(selection) && !selection.skip.length) return "Everything";
    let t = mirrorsNew(selection) ? `Everything except ${selection.skip.length} folder${selection.skip.length === 1 ? "" : "s"}` : `Only ${selection.include.length} folder${selection.include.length === 1 ? "" : "s"}`;
    if (upstream) {
      const tree = buildTree(upstream.tree, upstream.size);
      const skip = mirrorsNew(selection) ? selection.skip : fromInclude(tree, selection.include, selection.skip);
      t += ` · ${bytes(selectedBytes(tree, skip))} of ${bytes(upstream.size)}`;
    }
    return t;
  });
  // Optional own storage folder for managed (upload / mirror) repositories.
  let storage = $state("");
  let storageCheck = $state<StorageCheck | null>(null);
  let storageChecking = $state(false);
  let error = $state("");
  let busy = $state(false);

  $effect(() => {
    if (open) {
      name = slug = description = path = mirror = mirrorLogin = mirrorPassword = storage = error = "";
      selection = { ...everything };
      upstream = null;
      slugTouched = false;
      game = "arma3";
      source = "upload";
    }
  });
  const auto = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "").slice(0, 48);
  $effect(() => {
    if (!slugTouched) slug = auto(name);
  });
  const slugErr = $derived(slug && !/^[a-z0-9][a-z0-9-]*$/.test(slug) ? "Lowercase letters, digits and dashes" : null);
  const storageOk = $derived(source === "external" || !storage.trim() || (!storageChecking && !!storageCheck?.ok));
  const valid = $derived(!!name.trim() && !!slug && !slugErr && (source !== "external" || !!path.trim()) && (source !== "mirror" || mirrorUrlOk) && storageOk);

  async function create() {
    if (!valid) return;
    error = "";
    busy = true;
    try {
      const settings =
        source === "mirror"
          ? { visibility: "public", compress: false, compressed_only: false, connections: 3, partial_transfer: true, embed_credentials: true, listed: true, mirror: { url: mirror.trim(), login: mirrorLogin.trim() || null, import_events: true, import_hidden: true, ...$state.snapshot(selection) } }
          : undefined;
      const r = await post<{ slug: string; job: number | null }>("/repos", {
        slug,
        name: name.trim(),
        description,
        game,
        mode: source === "external" ? "external" : "managed",
        path: source === "external" ? path.trim() : storage.trim() || undefined,
        settings,
        mirror_password: source === "mirror" && mirrorPassword ? mirrorPassword : undefined,
      });
      open = false;
      toast(`Repository ${name.trim()} created`);
      // Mirrors start pulling right away.
      if (source === "mirror") {
        const m = await post<{ job: number }>(`/repos/${r.slug}/mirror`).catch(() => null);
        if (m?.job) openJob(m.job);
      }
      navigate(`/repos/${encodeURIComponent(r.slug)}${source === "upload" ? "?tab=files" : ""}`);
    } catch (e) {
      error = errorText(e);
    } finally {
      busy = false;
    }
  }
</script>

<Modal bind:open title="New repository" persistent={busy}>
  <form class="stack" onsubmit={(e) => (e.preventDefault(), create())}>
    <div class="form-grid">
      <Field label="Name" required>{#snippet children(id)}<input {id} bind:value={name} placeholder="Main modpack" data-autofocus />{/snippet}</Field>
      <Field label="URL name" required error={slugErr} hint={slug ? `/r/${slug}` : "Used in the repository URL."}>
        {#snippet children(id)}<input {id} class="mono" bind:value={slug} oninput={() => (slugTouched = true)} placeholder="main" />{/snippet}
      </Field>
    </div>
    <Field label="Description" hint="Shown on the public page.">{#snippet children(id)}<input {id} bind:value={description} />{/snippet}</Field>
    <Field label="Game">
      {#snippet children()}<SegmentedControl bind:value={game} options={[{ value: "arma3", label: "Arma 3" }, { value: "reforger", label: "Arma Reforger" }]} />{/snippet}
    </Field>
    <Field label="Content">
      {#snippet children()}
        <SegmentedControl bind:value={source} options={[{ value: "upload", label: "Upload / push" }, { value: "mirror", label: "Mirror another repository" }, { value: "external", label: "Existing folder" }]} />
      {/snippet}
    </Field>
    {#if source === "upload"}
      <p class="small muted">Upload files in the web UI or push from the desktop app / CLI with an API token.</p>
    {:else if source === "mirror"}
      <Field label="Source repository" required hint="ArmA3Sync or ArmaXSync URL or auto-config URL. The first pull starts right away.">
        {#snippet children(id)}<input {id} class="mono" bind:value={mirror} placeholder="https://mods.example.com/arma3/main" />{/snippet}
      </Field>
      <div class="form-grid">
        <Field label="Login">{#snippet children(id)}<input {id} bind:value={mirrorLogin} placeholder="anonymous" autocomplete="off" />{/snippet}</Field>
        <Field label="Password">{#snippet children(id)}<PasswordInput {id} bind:value={mirrorPassword} />{/snippet}</Field>
      </div>
      <Field label="Folders to mirror" hint="Optional. Pick folders from the source repository before the first pull.">
        {#snippet children()}
          <div class="row sel">
            <span class="small grow">{selectionText}</span>
            <Button size="sm" icon={FolderTree} disabled={!mirrorUrlOk} onclick={() => (pickerOpen = true)}>Choose folders…</Button>
          </div>
        {/snippet}
      </Field>
    {/if}
    {#if source !== "external"}
      <details class="adv" open={!!storage}>
        <summary class="small">Storage folder</summary>
        <div class="stack tight">
          <StorageField
            bind:value={storage}
            bind:result={storageCheck}
            bind:checking={storageChecking}
            slug={slug || undefined}
            label="Folder on the server"
            placeholder="Default: the server's repositories folder"
            hint="Optional. Store this repository's files in a folder of your choice, e.g. on a larger disk. Files already in it are kept."
          />
        </div>
      </details>
    {:else}
      <Field label="Folder on the server" required hint="Content you edit over SFTP/SMB. Rebuild after changes.">
        {#snippet children(id)}<input {id} class="mono" bind:value={path} placeholder="/srv/arma/mods" />{/snippet}
      </Field>
    {/if}
    {#if error}<Alert tone="err">{error}</Alert>{/if}
  </form>
  {#snippet footer()}
    <Button onclick={() => (open = false)} disabled={busy}>Cancel</Button>
    <Button variant="primary" loading={busy} disabled={!valid} onclick={create}>Create repository</Button>
  {/snippet}
</Modal>

<!-- Outside the dialog above: a modal inside another would be positioned
     relative to it. -->
<MirrorFolders
  bind:open={pickerOpen}
  url={mirror}
  login={mirrorLogin}
  password={mirrorPassword}
  value={selection}
  onapply={(sel, data) => {
    selection = sel;
    upstream = data;
  }}
/>

<style>
  .sel { gap: 10px; padding: 8px 10px; border: 1px solid var(--line); border-radius: var(--r-sm); background: var(--surface-2); }
  .adv summary { cursor: pointer; color: var(--muted); user-select: none; }
  .adv[open] summary { margin-bottom: 8px; }
</style>
