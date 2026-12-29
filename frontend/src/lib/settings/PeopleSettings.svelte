<script lang="ts">
  import { Accordion } from 'bits-ui';
  import { api, type User } from '../api';
  import { withVerification } from '../authentication';
  import { pageData } from '../page-data.svelte';
  import type { ApprovalUser } from '../services/feature';
  import { captureSession } from '../session';
  import UserAdministration from '../UserAdministration.svelte';
  import Button from '../ui/Button.svelte';
  import ContentSkeleton from '../ui/ContentSkeleton.svelte';
  import FormField from '../ui/FormField.svelte';
  import Notice from '../ui/Notice.svelte';
  import SettingsCard from '../ui/SettingsCard.svelte';
  import { cardBlockClass, formControlClass } from '../ui/styles';

  let { user }: { user: User } = $props();
  const people = pageData({
    load: async (_key, signal) => {
      const [{ items: users }, approval] = await Promise.all([
        api<{ items: User[] }>('/users', 'GET', undefined, signal),
        api<{ items: ApprovalUser[] }>(
          '/admin/acquisition/users',
          'GET',
          undefined,
          signal,
        ).then(
          ({ items }) => ({ items, error: '' }),
          (caught: unknown) => ({ items: [], error: String(caught) }),
        ),
      ]);
      return {
        users,
        // Who may request without review, keyed by user id. Only users the
        // server lists get a toggle.
        approvals: Object.fromEntries(
          approval.items.map((entry) => [entry.id, entry.enabled]),
        ),
        approvalError: approval.error,
      };
    },
    stale: 'settings',
  });
  let busy = $state(false);
  let newUsername = $state(''),
    newPassword = $state(''),
    newRole = $state<'admin' | 'user'>('user'),
    expandedUser = $state('');
  const ownsSession = captureSession();
  async function createUser() {
    busy = true;
    people.error = '';
    try {
      await withVerification(async () => {
        await api('/users', 'POST', {
          username: newUsername,
          password: newPassword,
          role: newRole,
        });
        if (!ownsSession()) return;
        newUsername = newPassword = '';
        await people.refresh();
      });
    } catch (caught) {
      if (ownsSession()) people.error = String(caught);
    } finally {
      if (ownsSession()) busy = false;
    }
  }
</script>

<SettingsCard
  title="Add user"
  description="New users sign in with a username and password. They can add passkeys or link an identity provider later."
  padded
>
  <form
    class="flex flex-wrap items-end gap-3 compact:flex-col compact:items-stretch [&_label]:m-0 [&_label]:min-w-[min(180px,100%)] [&_label]:flex-1 compact:[&_label]:w-full"
    aria-label="Create user"
    onsubmit={(e) => {
      e.preventDefault();
      void createUser();
    }}
  >
    <FormField
      >Username<input
        class={formControlClass}
        bind:value={newUsername}
        required
        autocomplete="off"
      /></FormField
    ><FormField
      >Password<input
        class={formControlClass}
        bind:value={newPassword}
        type="password"
        required
        minlength="8"
        autocomplete="new-password"
      /></FormField
    ><FormField
      >Role<select class={formControlClass} bind:value={newRole}
        ><option value="user">User</option><option value="admin"
          >Administrator</option
        ></select
      ></FormField
    ><Button size="form" type="submit" disabled={busy}>Add user</Button>
  </form>
  {#if people.error}<Notice variant="error" role="alert" class="mt-3 mb-0"
      >{people.error}</Notice
    >{/if}
</SettingsCard>
<SettingsCard
  title="User access"
  description="Roles, automatic request approval, recovery links and removal for every user on this server."
>
  {#if !people.value && !people.error}<div class={cardBlockClass}>
      <ContentSkeleton label="Loading users" />
    </div>{/if}
  {#if people.value?.approvalError}<div class={cardBlockClass}>
      <Notice
        variant="error"
        role="alert"
        aria-label="Request approval settings load error"
        class="mb-0"
        >Failed to load request approval settings. {people.value
          .approvalError}</Notice
      >
    </div>{/if}
  <Accordion.Root
    type="single"
    bind:value={expandedUser}
    class="divide-y divide-line"
  >
    {#each people.value?.users ?? [] as listed (listed.id)}<UserAdministration
        user={listed}
        approval={people.value?.approvals[listed.id]}
        currentId={user.id}
        changed={people.refresh}
        close={() => (expandedUser = '')}
      />{/each}
  </Accordion.Root>
</SettingsCard>
