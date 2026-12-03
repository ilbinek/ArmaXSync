<script lang="ts">
  // Folder input for a repository's storage, validated on the server as you type.
  import { Field, Alert, bytes, errorText } from "@axs/kit";
  import { checkStorage, type StorageCheck } from "../api";

  let {
    value = $bindable(""),
    result = $bindable<StorageCheck | null>(null),
    checking = $bindable(false),
    slug,
    purpose = "create",
    label = "Storage folder",
    required = false,
    placeholder = "/srv/arma/mods",
    hint,
  }: {
    value?: string;
    result?: StorageCheck | null;
    checking?: boolean;
    slug?: string;
    purpose?: "create" | "relocate";
    label?: string;
    required?: boolean;
    placeholder?: string;
    hint?: string;
  } = $props();

  let seq = 0;
  $effect(() => {
    const path = value.trim();
    const s = slug;
    const n = ++seq;
    result = null;
    if (!path) {
      checking = false;
      return;
    }
    checking = true;
    const t = setTimeout(async () => {
      let r: StorageCheck;
      try {
        r = await checkStorage(path, s, purpose);
      } catch (e) {
        r = { ok: false, error: errorText(e) };
      }
      if (n !== seq) return;
      result = r;
      checking = false;
    }, 400);
    return () => clearTimeout(t);
  });

  const error = $derived(result && !result.ok ? result.error : null);
  const info = $derived(result?.ok ? result.info : null);
</script>

<Field {label} {required} {error} {hint}>
  {#snippet children(id)}<input {id} class="mono" bind:value {placeholder} autocomplete="off" spellcheck="false" />{/snippet}
</Field>
{#if info && purpose === "create"}
  {#if !info.exists}
    <p class="small muted">The folder will be created.</p>
  {:else if info.files > 0}
    <Alert tone="info" title={`${info.files.toLocaleString()} files (${bytes(info.bytes)}) already here`}>
      They become the first revision{info.repository ? " (existing ArmA3Sync metadata is replaced)" : ""}. A mirror only downloads what differs from them.
    </Alert>
  {:else}
    <p class="small muted">Empty folder.</p>
  {/if}
{/if}
