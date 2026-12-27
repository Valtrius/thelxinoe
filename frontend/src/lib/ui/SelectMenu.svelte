<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { Check } from '@lucide/svelte';
  import { eyebrowTextClass } from './styles';

  // The desktop webviews hand a native select's menu to the window toolkit, out
  // of reach of CSS. Rendered once, this replaces that menu for every select,
  // which stays the control: it keeps the value, the focus and its validation.
  type Item = { index: number; label: string; disabled: boolean };
  type Group = { label: string; items: Item[] };

  const id = $props.id();
  const viewportMargin = 8;
  const gap = 4;
  const tallest = 320;
  const pageStep = 10;

  let select = $state.raw<HTMLSelectElement | null>(null);
  let groups = $state.raw<Group[]>([]);
  let selected = $state(-1);
  let active = $state(-1);
  let menu = $state<HTMLDivElement | null>(null);
  // Touch keeps the system picker, which is built for fingers.
  let touch = false;
  let typed = '';
  let typedAt = 0;

  const items = $derived(groups.flatMap((group) => group.items));
  const enabled = $derived(items.filter((item) => !item.disabled));

  function read(control: HTMLSelectElement): Group[] {
    const result: Group[] = [];
    for (const option of control.options) {
      if (option.hidden) continue;
      const parent = option.parentElement;
      const group = parent instanceof HTMLOptGroupElement ? parent : null;
      const label = group?.label ?? '';
      if (!result.length || result.at(-1)!.label !== label)
        result.push({ label, items: [] });
      result.at(-1)!.items.push({
        index: option.index,
        label: option.label,
        disabled: option.disabled || !!group?.disabled,
      });
    }
    return result;
  }

  function supported(target: EventTarget | null) {
    const control = target instanceof Element ? target.closest('select') : null;
    return control &&
      !control.multiple &&
      control.size <= 1 &&
      !control.matches(':disabled')
      ? control
      : null;
  }

  function open(control: HTMLSelectElement) {
    typed = '';
    groups = read(control);
    selected = active = control.selectedIndex;
    select = control;
  }

  function close() {
    select = null;
  }

  function choose(index: number) {
    const control = select;
    close();
    if (!control || index < 0 || control.selectedIndex === index) return;
    control.selectedIndex = index;
    control.dispatchEvent(new Event('input', { bubbles: true }));
    control.dispatchEvent(new Event('change', { bubbles: true }));
  }

  function activate(index: number | undefined) {
    if (index === undefined) return;
    active = index;
    void tick().then(reveal);
  }

  function step(offset: number) {
    const from = enabled.findIndex((item) => item.index === active);
    const to = from < 0 ? 0 : from + offset;
    activate(enabled[Math.max(0, Math.min(enabled.length - 1, to))]?.index);
  }

  function type(character: string, now: number) {
    if (now - typedAt > 700) typed = '';
    typedAt = now;
    typed += character.toLowerCase();
    // Repeating one letter walks through the options that start with it.
    const repeated = [...typed].every((letter) => letter === typed[0]);
    const query = repeated ? typed[0] : typed;
    const from = enabled.findIndex((item) => item.index === active);
    const start = from + (repeated ? 1 : 0);
    const order = [...enabled.slice(start), ...enabled.slice(0, start)];
    activate(
      order.find((item) => item.label.toLowerCase().startsWith(query))?.index,
    );
  }

  function reveal() {
    const option = menu?.querySelector<HTMLElement>('[data-active]');
    if (!menu || !option) return;
    const top = option.offsetTop;
    const bottom = top + option.offsetHeight;
    if (top < menu.scrollTop) menu.scrollTop = top;
    else if (bottom > menu.scrollTop + menu.clientHeight)
      menu.scrollTop = bottom - menu.clientHeight;
  }

  function place(control: HTMLSelectElement, element: HTMLElement) {
    const anchor = control.getBoundingClientRect();
    const above = anchor.top - gap - viewportMargin;
    const below = innerHeight - anchor.bottom - gap - viewportMargin;
    const wanted = Math.min(tallest, element.scrollHeight + 2);
    const up = below < wanted && above > below;
    const { style } = element;
    style.minWidth = `${anchor.width}px`;
    style.maxHeight = `${Math.max(0, Math.min(tallest, up ? above : below))}px`;
    style.top = up ? 'auto' : `${anchor.bottom + gap}px`;
    style.bottom = up ? `${innerHeight - anchor.top + gap}px` : 'auto';
    const furthest = innerWidth - viewportMargin - element.offsetWidth;
    style.left = `${Math.max(viewportMargin, Math.min(anchor.left, furthest))}px`;
  }

  // A modal dialog makes the rest of the page inert, and a popover closes on a
  // press outside its content, so the menu joins the one its select is in.
  function show(element: HTMLElement) {
    const control = untrack(() => select)!;
    (control.closest('dialog, [data-popover-content]') ?? document.body).append(
      element,
    );
    element.showPopover();
    place(control, element);
    const option = element.querySelector<HTMLElement>('[data-active]');
    if (option)
      element.scrollTop =
        option.offsetTop - (element.clientHeight - option.offsetHeight) / 2;

    const options = new MutationObserver(() => {
      groups = read(control);
      selected = control.selectedIndex;
    });
    options.observe(control, {
      attributes: true,
      attributeFilter: ['disabled', 'label'],
      characterData: true,
      childList: true,
      subtree: true,
    });
    let frame = requestAnimationFrame(function follow() {
      if (!control.isConnected || control.matches(':disabled')) return close();
      place(control, element);
      frame = requestAnimationFrame(follow);
    });
    control.setAttribute('aria-expanded', 'true');
    control.setAttribute('aria-controls', id);
    return () => {
      cancelAnimationFrame(frame);
      options.disconnect();
      for (const name of [
        'aria-expanded',
        'aria-controls',
        'aria-activedescendant',
      ])
        control.removeAttribute(name);
      element.remove();
    };
  }

  $effect(() => {
    if (menu && active >= 0)
      select?.setAttribute('aria-activedescendant', `${id}-${active}`);
  });

  function onmousedown(event: MouseEvent) {
    if (event.target instanceof Node && menu?.contains(event.target)) return;
    const control = supported(event.target);
    if (!control || event.button !== 0 || touch) return close();
    event.preventDefault();
    if (control === select) return close();
    control.focus({ preventScroll: true });
    open(control);
  }

  function onkeydown(event: KeyboardEvent) {
    if (event.ctrlKey || event.metaKey || event.isComposing) return;
    if (!select) {
      const control = supported(event.target);
      if (
        !control ||
        ![' ', 'Enter', 'ArrowDown', 'ArrowUp', 'F4'].includes(event.key)
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      open(control);
      return;
    }
    if (event.key === 'Tab') return choose(active);
    const typing =
      typed !== '' && event.timeStamp - typedAt <= 700 && event.key === ' ';
    if (event.key === 'Escape' || event.key === 'F4') close();
    else if (event.key === 'Enter' || (event.key === ' ' && !typing))
      choose(active);
    else if (event.key === 'ArrowDown') step(1);
    else if (event.key === 'ArrowUp') step(-1);
    else if (event.key === 'PageDown') step(pageStep);
    else if (event.key === 'PageUp') step(-pageStep);
    else if (event.key === 'Home') activate(enabled[0]?.index);
    else if (event.key === 'End') activate(enabled.at(-1)?.index);
    else if (event.key.length === 1 && !event.altKey)
      type(event.key, event.timeStamp);
    else return;
    event.preventDefault();
    event.stopPropagation();
  }
</script>

<svelte:window onresize={close} />
<svelte:document
  onpointerdowncapture={(event) => (touch = event.pointerType === 'touch')}
  onmousedowncapture={onmousedown}
  onkeydowncapture={onkeydown}
  onfocusoutcapture={(event) => {
    if (event.target === select) close();
  }}
  onwheelcapture={(event) => {
    if (!(event.target instanceof Node && menu?.contains(event.target)))
      close();
  }}
/>

{#key select}{#if select}
    <div
      {id}
      bind:this={menu}
      {@attach show}
      popover="manual"
      role="listbox"
      tabindex="-1"
      aria-label="Options"
      class="fixed right-auto m-0 w-max max-w-[min(28rem,calc(100vw-1rem))] overflow-x-hidden overflow-y-auto overscroll-contain border border-line-strong bg-surface-strong p-1 text-[13px] text-foreground shadow-card outline-none [scrollbar-color:var(--line-strong)_transparent] [scrollbar-width:thin]"
      onmousedown={(event) => event.preventDefault()}
    >
      {#each groups as group, position (position)}
        <div role="group" aria-label={group.label || undefined}>
          {#if group.label}
            <div
              class={['px-2.5 pt-2 pb-1', eyebrowTextClass]}
              aria-hidden="true"
            >
              {group.label}
            </div>
          {/if}
          {#each group.items as item (item.index)}
            <!-- The select keeps the focus and handles the keys. -->
            <!-- svelte-ignore a11y_click_events_have_key_events -->
            <div
              id={`${id}-${item.index}`}
              role="option"
              tabindex="-1"
              aria-selected={item.index === selected}
              aria-disabled={item.disabled}
              data-active={item.index === active ? '' : undefined}
              class={[
                'flex min-h-8 items-center gap-2 px-2.5 py-1.5 leading-[1.4] outline-none',
                item.disabled
                  ? 'cursor-not-allowed opacity-46'
                  : 'cursor-pointer',
                item.index === selected && 'text-accent',
                item.index === active && !item.disabled && 'bg-accent-soft',
              ]}
              onpointermove={() => {
                if (!item.disabled) active = item.index;
              }}
              onclick={() => {
                if (!item.disabled) choose(item.index);
              }}
            >
              <span class="w-3.5 shrink-0"
                >{#if item.index === selected}<Check size={14} />{/if}</span
              >
              <span class="min-w-0 wrap-anywhere">{item.label}</span>
            </div>
          {/each}
        </div>
      {/each}
    </div>
  {/if}{/key}
