<script lang="ts">
  import { revisions } from '../server-events.svelte';
  import { onDestroy, untrack } from 'svelte';
  import { Globe, Laptop, Smartphone } from '@lucide/svelte';
  import { api } from '../api';
  import { withVerification } from '../authentication';
  import { formatTimestamp } from '../display.svelte';
  import { LatestRequest } from '../latest-request';
  import { isServerUpdateInterruption } from '../server-updates';
  import { captureSession } from '../session';
  import DeviceControls from './DeviceControls.svelte';
  import Button from '../ui/Button.svelte';
  import ContentSkeleton from '../ui/ContentSkeleton.svelte';
  import Notice from '../ui/Notice.svelte';
  import SettingRow from '../ui/SettingRow.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import StatusChip from '../ui/StatusChip.svelte';
  import { cardBlockClass } from '../ui/styles';

  let {
    sessionEnded,
  }: {
    sessionEnded: () => void;
  } = $props();
  type Session = {
    id: string;
    name: string;
    transport: string;
    last_seen: number;
    remembered?: boolean;
  };
  let sessions = $state<Session[] | null>(null),
    current = $state(''),
    busy = $state(false),
    error = $state('');
  const requests = new LatestRequest();
  const ownsSession = captureSession();
  onDestroy(() => requests.invalidate());
  $effect(() => {
    void revisions.settings;
    untrack(() => void load());
  });
  const transportIcon = (transport: string) =>
    transport === 'desktop'
      ? Laptop
      : transport === 'mobile'
        ? Smartphone
        : Globe;
  async function load() {
    const latest = requests.begin();
    try {
      const value = await api<{ items: Session[]; current: string }>(
        '/auth/sessions',
      );
      if (!latest()) return;
      sessions = value.items;
      current = value.current;
      error = '';
    } catch (caught) {
      if (latest() && !isServerUpdateInterruption(caught))
        error = String(caught);
    }
  }
  async function rename(session: Session, name: string) {
    busy = true;
    error = '';
    try {
      await api(`/auth/sessions/${session.id}`, 'PATCH', { name });
      if (ownsSession()) await load();
      return true;
    } catch (caught) {
      if (ownsSession()) error = String(caught);
      return false;
    } finally {
      if (ownsSession()) busy = false;
    }
  }
  async function revoke(session: Session) {
    busy = true;
    error = '';
    try {
      const revoked = await withVerification(async () => {
        await api(`/auth/sessions/${session.id}`, 'DELETE');
      });
      if (!revoked || !ownsSession()) return;
      if (session.id === current) sessionEnded();
      else await load();
    } catch (caught) {
      if (ownsSession()) error = String(caught);
    } finally {
      if (ownsSession()) busy = false;
    }
  }
</script>

<SettingsCard
  title="Your sessions"
  description="Browsers, desktop apps and Jellyfin clients signed in as you. Revoking this session signs you out."
>
  {#if error}<div class={cardBlockClass}>
      <Notice variant="error" role="alert" class="mb-0">{error}</Notice>
    </div>{/if}
  {#if !sessions && !error}<div class={cardBlockClass}>
      <ContentSkeleton label="Loading sessions" />
    </div>{/if}
  {#each sessions ?? [] as session (session.id)}
    {@const Icon = transportIcon(session.transport)}
    <SettingRow
      label={session.name}
      description={`${session.transport} · ${formatTimestamp(session.last_seen)}`}
    >
      {#snippet lead()}
        <Icon size={16} class="shrink-0 text-muted" aria-hidden="true" />
      {/snippet}
      {#snippet badge()}
        {#if session.id === current}<StatusChip tone="info" dot={false}
            >This session</StatusChip
          >{/if}
        {#if session.remembered}<StatusChip dot={false}>Remembered</StatusChip
          >{/if}
      {/snippet}
      <DeviceControls
        name={session.name}
        {busy}
        rename={(name) => rename(session, name)}
      >
        <Button
          size="form"
          variant="ghost"
          disabled={busy}
          onclick={() => void revoke(session)}>Revoke</Button
        >
      </DeviceControls>
    </SettingRow>
  {/each}
</SettingsCard>
